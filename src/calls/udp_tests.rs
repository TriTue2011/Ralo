use super::*;
use base64::{Engine,engine::general_purpose::URL_SAFE_NO_PAD};

fn config()->UdpConfig {UdpConfig {incoming_init_backups:0,allow_loopback:true,ping_interval:Duration::from_millis(25),connected_ping_interval:Duration::from_millis(100),probe_delay:Duration::from_millis(5),..Default::default()}}
fn fake()->UdpSocket {let s=UdpSocket::bind("127.0.0.1:0").unwrap();s.set_read_timeout(Some(Duration::from_millis(500))).unwrap();s}
fn info(a:&UdpSocket,b:Option<&UdpSocket>)->RelayInfo {RelayInfo {rtp_address:a.local_addr().unwrap().to_string(),rtcp_address:a.local_addr().unwrap().to_string(),
    session_id:URL_SAFE_NO_PAD.encode([42;115]),token:URL_SAFE_NO_PAD.encode([42;115]),local_session:Some(0x11111111),peer_session:Some(0x22222222),codec:"opus".into(),
    srtp_key:Some(URL_SAFE_NO_PAD.encode([42;115]).as_bytes()[..30].to_vec()),srtp_key_candidates:Vec::new(),srtp_auto_plain:false,srtp_fallback_plain:false,is_mobile:false,
    backup_relays:b.map(|b|vec![RelayEndpoint {rtp_address:b.local_addr().unwrap().to_string(),rtcp_address:b.local_addr().unwrap().to_string()}]).unwrap_or_default()}}
fn next(s:&UdpSocket,predicate:impl Fn(&[u8])->bool)->(Vec<u8>,SocketAddr) {
    let start=Instant::now();let mut buf=[0;4096];loop {match s.recv_from(&mut buf){Ok((n,a)) if predicate(&buf[..n])=>return (buf[..n].to_vec(),a),Ok(_)=>(),Err(e) if e.kind()==std::io::ErrorKind::Interrupted=>(),Err(e)=>panic!("fake relay timeout: {e}")};assert!(start.elapsed()<Duration::from_secs(2));}   // EINTR (tín hiệu làm ngắt recv trên máy nặng) KHÔNG phải hết giờ: thử lại; hết giờ thật vẫn panic + trần 2 s giữ nguyên
}
fn accept(s:&UdpSocket,init:&[u8],client:SocketAddr,session:[u8;4]) {
    let tail=b"127.0.0.1|9999";let mut p=vec![0;35];p[..2].copy_from_slice(&[2,0x7e]);p[10..14].copy_from_slice(&init[10..14]);p[18..20].copy_from_slice(&init[18..20]);p[20]=2;
    p[25..29].copy_from_slice(&init[21..25]);p[29..33].copy_from_slice(&session);p[33..35].copy_from_slice(&(tail.len() as u16).to_le_bytes());p.extend(tail);s.send_to(&p,client).unwrap();
}
fn options(hold:bool,all:bool)->MediaOptions {MediaOptions {enabled:true,hold_media:hold,init_all_relays:all}}
fn phone(s:&UdpSocket,addr:SocketAddr,relay:&RelayInfo,own:bool) {
    let rtp=wire::rtp(1,320,if own{0x11111111}else{0x22222222},&[0xf8,0xff,0xfe],true,0);
    let mut crypto=Srtp::new(relay.srtp_key.as_ref().unwrap()).unwrap();let mut p=vec![4];p.extend(crypto.protect(&rtp).unwrap());s.send_to(&p,addr).unwrap();
}
fn wait_until(mut f:impl FnMut()->bool) {let at=Instant::now();while !f(){assert!(at.elapsed()<Duration::from_secs(2));thread::sleep(Duration::from_millis(5));}}

#[tokio::test]
async fn camera_lavfi_transmits_srtp_then_stops_independently_of_audio() {
    let relay = fake();
    let info = info(&relay, None);
    let media = UdpMedia::new(config());
    let (events, _rx) = mpsc::unbounded_channel();
    media.start(33, &info, CallRole::Caller, options(false,false), events).unwrap();
    media.send_init(33).unwrap();
    let (init, client) = next(&relay, |p| p.len()>31 && p[..2]==[1,0x7e]);
    accept(&relay, &init, client, [7;4]);
    let state = media.control(33, &MediaCommand {
        target:"video".into(), action:"start".into(),
        settings:json!({"camera_url":"test", "video":{"width":320,"height":180,"fps":15,"bitrate_kbps":200}}),
    }).unwrap();
    assert_eq!(state.video.unwrap()["alive"], false);
    // Yield so the FFmpeg task can run on the current-thread test runtime.
    let deadline = tokio::time::Instant::now()+Duration::from_secs(5);
    while media.snapshot(33).unwrap().counters["video_frames_tx"] == 0 {
        assert!(tokio::time::Instant::now()<deadline, "no video frame from ffmpeg");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let mut crypto = Srtp::new(info.srtp_key.as_ref().unwrap()).unwrap();
    let mut seq:Option<u16> = None;
    let mut timestamp = None;
    let mut observed = Vec::new();
    loop {
        let (packet,_) = next(&relay, |p| p[0]==0x0d);
        assert_eq!(packet[1..5],[7;4]);
        let rtp = crypto.unprotect(&packet[5..]).unwrap();
        assert_eq!(rtp[1]&127,98);
        assert_eq!(rtp[8..12],0x11111111u32.to_be_bytes());
        assert_eq!(rtp[12..17],[0xbe,0xde,0,1,0x51]);
        let current = u16::from_be_bytes(rtp[2..4].try_into().unwrap());
        if let Some(previous) = seq { assert_eq!(current,previous.wrapping_add(1)); }
        seq=Some(current);
        assert_eq!(&rtp[4..8],timestamp.get_or_insert_with(||rtp[4..8].to_vec()));
        observed.push(packet.iter().map(|b|format!("{b:02x}")).collect::<String>());
        if rtp[1]&128!=0 {break;}
    }
    next(&relay, |p| p.len()==29 && p[20]==7);
    let state = media.control(33, &MediaCommand {target:"video".into(),action:"stop".into(),settings:json!({})}).unwrap();
    assert!(state.video.is_none());
    next(&relay, |p| p.len()==29 && p[20]==8);
    next(&relay, |p| p[0]==3);
    media.stop(33).unwrap();
    std::fs::write("target/m11-video-observed.json",serde_json::to_vec(&observed).unwrap()).unwrap();
}

#[test]
fn caller_callee_init_ping_hold_release_and_goodbye() {
    for role in [CallRole::Caller,CallRole::Callee] {
        let relay=fake();let info=info(&relay,None);let media=UdpMedia::new(config());let (tx,_rx)=mpsc::unbounded_channel();
        media.start(7,&info,role,options(true,false),tx).unwrap();media.send_init(7).unwrap();
        for seq in 0..20u16 {let (probe,_)=next(&relay,|_|true);assert_eq!(probe[18..20],[5,0]);assert_eq!(probe[6..8],seq.to_le_bytes());}
        let (init,client)=next(&relay,|p|p.len()>31&&p[..2]==[1,0x7e]);
        assert_eq!(init,wire::init(0x11111111,wire::role_command(role),7,0x22222222,&info.token));
        accept(&relay,&init,client,[1,2,3,4]);let (ping1,_)=next(&relay,|p|p.len()==45);
        media.send_pcm(7,&[1;640]).unwrap();let (ping2,_)=next(&relay,|p|p.len()==45);
        assert_eq!(u16::from_le_bytes(ping2[6..8].try_into().unwrap()),u16::from_le_bytes(ping1[6..8].try_into().unwrap()).wrapping_add(1));
        assert_eq!(media.snapshot(7).unwrap().counters["rtp_tx"],0);
        media.set_hold_media(7,false).unwrap();let (rtp,_)=next(&relay,|p|p[0]==3);
        assert_eq!(&rtp[1..5],&[1,2,3,4]);let mut crypto=Srtp::new(info.srtp_key.as_ref().unwrap()).unwrap();assert!(crypto.unprotect(&rtp[5..]).is_some());
        media.stop(7).unwrap();let (bye,_)=next(&relay,|p|p[0]==5&&p.windows(2).any(|a|a==[0x81,203]));assert_eq!(&bye[1..5],&[1,2,3,4]);
        let (end,_)=next(&relay,|p|p.len()==25&&p[18]==3);assert_eq!(end,wire::end(0x11111111,[1,2,3,4],7));
        let (end2,_)=next(&relay,|p|p.len()==25&&p[18]==3);assert_eq!(end,end2);media.stop(7).unwrap();
    }
}

#[test]
fn extjoin_reply_alone_cannot_promote_alternate_but_peer_audio_can() {
    let primary=fake();
    let backup=fake();
    backup.set_read_timeout(Some(Duration::from_secs(4))).unwrap();
    let relay=info(&primary,Some(&backup));
    let media=UdpMedia::new(config());
    let (tx,mut events)=mpsc::unbounded_channel();
    media.start(34,&relay,CallRole::Callee,options(false,false),tx).unwrap();
    media.send_init(34).unwrap();
    let (init,client)=next(&primary,|p|p.len()>31&&p[..2]==[1,0x7e]);
    accept(&primary,&init,client,[1;4]);
    next(&backup,|p|p.len()>31&&p[18]==12);
    let (join,_)=next(&backup,|p|p.len()>31&&p[18]==13);
    assert_eq!(join,wire::init(0x11111111,13,34,0x22222222,&relay.token));
    accept(&backup,&join,client,[2;4]);
    next(&backup,|p|p.len()==45);
    assert_eq!(media.snapshot(34).unwrap().counters["relay_selected"],0);
    assert!(events.try_recv().is_err());
    phone(&backup,client,&relay,false);
    wait_until(||media.snapshot(34).unwrap().counters["relay_selected"]==1);
    assert_eq!(media.snapshot(34).unwrap().counters["alt_join_tx"],1);
    media.stop(34).unwrap();
}

#[test]
fn p2p_requires_matching_bind_and_authenticated_audio_from_offered_peer() {
    let relay=fake();
    let phone=fake();
    let stranger=fake();
    let info=info(&relay,None);
    let media=UdpMedia::new(config());
    let (tx,_rx)=mpsc::unbounded_channel();
    media.start(35,&info,CallRole::Callee,options(false,false),tx).unwrap();
    media.send_init(35).unwrap();
    let (init,client)=next(&relay,|p|p.len()>31&&p[..2]==[1,0x7e]);
    accept(&relay,&init,client,[7;4]);
    let offer=json!({"extendData":{"sP2P":1,"p2p":[{"ip":"127.0.0.1","port":phone.local_addr().unwrap().port()}]}});
    assert_eq!(media.configure_p2p(35,&offer,&["127.0.0.1".parse().unwrap()]),Some(client.port()));
    media.mark_answered(35);
    let (bind,_)=next(&phone,|p|p.first()==Some(&0x7f));
    assert_eq!(&bind[..9],&[0x7f,0,1,35,0,0,0,1,0]);
    let mut reply=bind;
    reply[2]=0;
    reply[7]=2;
    stranger.send_to(&reply,client).unwrap();
    phone.send_to(&reply,client).unwrap();
    next(&phone,|p|p.get(7)==Some(&3));
    assert_eq!(media.snapshot(35).unwrap().counters["p2p_media_tx"],0);
    let plain=wire::rtp(1,320,0x22222222,&[0xf8,0xff,0xfe],true,0);
    let mut crypto=Srtp::new(info.srtp_key.as_ref().unwrap()).unwrap();
    let mut packet=p2p::media(35,&crypto.protect(&plain).unwrap());
    packet[2]=0;
    stranger.send_to(&packet,client).unwrap();
    phone.send_to(&packet,client).unwrap();
    let (out,_)=next(&phone,|p|p.get(7)==Some(&6));
    assert!(Srtp::new(info.srtp_key.as_ref().unwrap()).unwrap().unprotect(&out[9..]).is_some());
    assert_eq!(media.snapshot(35).unwrap().counters["p2p_media_rx"],1);
    media.stop(35).unwrap();
}

#[test]
fn twcc_feedback_is_emitted_for_authenticated_audio_extensions() {
    let relay=fake();let info=info(&relay,None);let media=UdpMedia::new(config());
    let (tx,_)=mpsc::unbounded_channel();
    media.start(36,&info,CallRole::Callee,options(false,false),tx).unwrap();media.send_init(36).unwrap();
    let (init,client)=next(&relay,|p|p.len()>31&&p[..2]==[1,0x7e]);accept(&relay,&init,client,[7;4]);
    let mut crypto=Srtp::new(info.srtp_key.as_ref().unwrap()).unwrap();
    let rtp=wire::rtp(1,320,0x22222222,&[0xf8,0xff,0xfe],false,42);
    let mut packet=vec![4];packet.extend(crypto.protect(&rtp).unwrap());relay.send_to(&packet,client).unwrap();
    let (feedback,_)=next(&relay,|p|p.len()>=25&&p[0]==5&&p[5..7]==[0x8f,205]);
    assert_eq!(feedback[1..5],[7;4]);assert_eq!(feedback[9..13],0x11111111u32.to_be_bytes());
    assert_eq!(feedback[13..17],0x22222222u32.to_be_bytes());assert_eq!(feedback[17..21],[0,42,0,1]);
    media.stop(36).unwrap();
}

#[test]
fn follows_phone_only_after_backup_init_never_own_echo_or_bad_packet() {
    let a=fake();let b=fake();let info=info(&a,Some(&b));let media=UdpMedia::new(config());let (tx,mut rx)=mpsc::unbounded_channel();
    media.start(9,&info,CallRole::Callee,options(true,true),tx).unwrap();media.send_init(9).unwrap();
    let (ia,client)=next(&a,|p|p.len()>31&&p[1]==0x7e);let (ib,_)=next(&b,|p|p.len()>31&&p[1]==0x7e);
    accept(&a,&ia,client,[1;4]);accept(&b,&ib,client,[2;4]);next(&b,|p|p.len()==45);
    phone(&b,client,&info,true);b.send_to(&[4,0x80],client).unwrap();thread::sleep(Duration::from_millis(30));
    assert_eq!(media.snapshot(9).unwrap().counters["relay_selected"],0);assert!(rx.try_recv().is_err());
    phone(&b,client,&info,false);wait_until(||media.snapshot(9).unwrap().counters["rtp_rx"]==1);
    assert_eq!(rx.try_recv().unwrap(),MediaEvent::RelayDropped {index:0});assert_eq!(rx.try_recv().unwrap(),MediaEvent::FirstPhonePacket);
    assert_eq!(media.snapshot(9).unwrap().counters["relay_selected"],1);
    // A fresh sequence on primary cannot switch the call back.
    let p=wire::rtcp(0x22222222,320,0,0,[1;4],1700000000.0,false);a.send_to(&p,client).unwrap();thread::sleep(Duration::from_millis(30));
    assert_eq!(media.snapshot(9).unwrap().counters["relay_selected"],1);media.stop(9).unwrap();
    next(&a,|p|p[0]==5&&p.windows(2).any(|w|w==[0x81,203]));
    next(&a,|p|p.len()==25&&p[18]==3);next(&a,|p|p.len()==25&&p[18]==3);
    next(&b,|p|p[0]==5&&p.windows(2).any(|w|w==[0x81,203]));
    next(&b,|p|p.len()==25&&p[18]==3);next(&b,|p|p.len()==25&&p[18]==3);
}

/// Như Python `_maybe_follow_phone`: một gói RTP âm thanh THÔ từ relay chính (kể cả gói hỏng, loại ở bước kiểm sau) đã đủ để KHÓA relay chính;
/// relay dự phòng gửi media điện thoại sau đó KHÔNG được kéo cuộc gọi sang (trước đây Rust chỉ khóa sau khi giải mã được tiếng).
#[test]
fn primary_raw_media_locks_the_relay_so_a_backup_cannot_pull_the_call_away() {
    let a=fake();let b=fake();let info=info(&a,Some(&b));let media=UdpMedia::new(config());let (tx,mut rx)=mpsc::unbounded_channel();
    media.start(11,&info,CallRole::Callee,options(true,true),tx).unwrap();media.send_init(11).unwrap();
    let (ia,client)=next(&a,|p|p.len()>31&&p[1]==0x7e);let (ib,_)=next(&b,|p|p.len()>31&&p[1]==0x7e);
    accept(&a,&ia,client,[1;4]);accept(&b,&ib,client,[2;4]);next(&b,|p|p.len()==45);
    a.send_to(&[4,0x80,0,0,0,0,0,0,0,0,0,0,0],client).unwrap();thread::sleep(Duration::from_millis(60));      // RTP thô từ relay chính (không giải mã được)
    phone(&b,client,&info,false);thread::sleep(Duration::from_millis(150));
    assert_eq!(media.snapshot(11).unwrap().counters["relay_selected"],0,"relay chính đã có media ⇒ không chuyển");
    assert!(!std::iter::from_fn(||rx.try_recv().ok()).any(|e|e==MediaEvent::RelayDropped {index:0}));
    media.stop(11).unwrap();
}

#[test]
fn peer_end_early_probes_backup_immediately_and_late_peer_end_ends_call() {
    let a=fake();let b=fake();let info=info(&a,Some(&b));let media=UdpMedia::new(config());let (tx,mut rx)=mpsc::unbounded_channel();
    media.start(10,&info,CallRole::Callee,options(true,false),tx).unwrap();media.send_init(10).unwrap();
    let (init,client)=next(&a,|p|p.len()>31&&p[1]==0x7e);accept(&a,&init,client,[1;4]);next(&a,|p|p.len()==45);
    let mut end=wire::end(0x22222222,[1;4],10);end[0]=2;a.send_to(&end,client).unwrap();
    let (backup,_)=next(&b,|p|p.len()>31&&p[1]==0x7e);accept(&b,&backup,client,[2;4]);next(&b,|p|p.len()==45);phone(&b,client,&info,false);
    wait_until(||media.snapshot(10).unwrap().counters["rtp_rx"]==1);
    let mut events=Vec::new();while let Ok(e)=rx.try_recv(){events.push(e);}assert!(!events.contains(&MediaEvent::PeerEnded));assert!(events.contains(&MediaEvent::FirstPhonePacket));
    end[14..18].copy_from_slice(&[2;4]);b.send_to(&end,client).unwrap();
    wait_until(||rx.try_recv().is_ok_and(|e|e==MediaEvent::PeerEnded));media.stop(10).unwrap();
}

#[test]
fn dead_media_armed_at_answer_rtcp_does_not_count_and_old_worker_stops() {
    let a=fake();let info=info(&a,None);let mut cfg=config();cfg.dead_media=Duration::from_millis(80);let media=UdpMedia::new(cfg);let (tx,mut rx)=mpsc::unbounded_channel();
    media.start(12,&info,CallRole::Callee,options(true,false),tx).unwrap();media.send_init(12).unwrap();let (init,client)=next(&a,|p|p.len()>31&&p[1]==0x7e);accept(&a,&init,client,[1;4]);
    thread::sleep(Duration::from_millis(100));assert!(rx.try_recv().is_err());media.mark_answered(12);
    a.send_to(&wire::rtcp(0x22222222,0,0,0,[1;4],1700000000.0,false),client).unwrap();
    wait_until(||rx.try_recv().is_ok_and(|e|e==MediaEvent::MediaLost));media.stop(12).unwrap();
    let (tx,mut rx)=mpsc::unbounded_channel();media.start(12,&info,CallRole::Callee,options(true,false),tx).unwrap();thread::sleep(Duration::from_millis(100));assert!(rx.try_recv().is_err());media.stop(12).unwrap();
}

#[test]
fn start_policy_validates_before_socket_and_secrets_are_redacted() {
    let a=fake();let relay=info(&a,None);let media=UdpMedia::new(UdpConfig::default());let (tx,_)=mpsc::unbounded_channel();
    assert_eq!(media.start(1,&relay,CallRole::Caller,options(false,false),tx),Err(MediaError::Start));
    let text=format!("{relay:?}");for secret in [&relay.token,&relay.session_id,&relay.rtp_address]{assert!(!text.contains(secret));}
    assert_eq!(UdpConfig::default().dead_media,Duration::from_secs(8));assert_eq!(UdpConfig::default().port,0);
}

fn wav_tone()->Vec<u8> {
    let n=3200u32;let mut p=audio::wav_header();p[4..8].copy_from_slice(&(36+n*2).to_le_bytes());p[40..44].copy_from_slice(&(n*2).to_le_bytes());
    for i in 0..n {let x=((f64::from(i)*440.0*std::f64::consts::TAU/16000.0).sin()*4000.0) as i16;p.extend(x.to_le_bytes());}p
}

#[tokio::test]
async fn local_mic_wav_loops_within_configured_root() {
    let fixture=crate::test_support::Fixture::new();
    let root=fixture.0.canonicalize().unwrap();
    let path=root.join("beep.wav");
    std::fs::write(&path,wav_tone()).unwrap();
    let source=super::super::source::Source::parse(path.to_str().unwrap(),Some(&root),false).unwrap();
    let (tx,mut rx)=mpsc::channel(100);
    let task=tokio::spawn(audio::mic(source,"auto".into(),false,tx));
    tokio::time::timeout(Duration::from_secs(5),async {
        for _ in 0..15 {
            let pcm=rx.recv().await.unwrap().samples;
            assert_eq!(pcm.len(),320);
            assert!(pcm.iter().any(|sample| sample.unsigned_abs()>1000));
        }
    }).await.unwrap();
    task.abort();
    assert!(task.await.unwrap_err().is_cancelled());
}

#[tokio::test(flavor="multi_thread",worker_threads=2)]
async fn real_file_opus_srtp_pacing_decode_and_token_revocation() {
    let pcm=tokio::time::timeout(Duration::from_secs(5),audio::file_pcm(wav_tone())).await.expect("decoder must close stdin and finish").unwrap();
    assert_eq!(pcm.len(),3200);assert!(pcm.iter().any(|x|i32::from(*x).abs()>200));
    let relay=fake();let info=info(&relay,None);let media=UdpMedia::new(config());let (tx,mut events)=mpsc::unbounded_channel();
    media.start(22,&info,CallRole::Callee,options(true,false),tx).unwrap();media.send_init(22).unwrap();let (init,client)=next(&relay,|p|p.len()>31&&p[1]==0x7e);accept(&relay,&init,client,[7;4]);next(&relay,|p|p.len()==45);
    let token=media.snapshot(22).unwrap().audio_token.unwrap();let mut out=media.subscribe_audio(&token).unwrap();let mut tap=media.subscribe_audio(&token).unwrap();
    assert!(media.subscribe_audio("invalid-token").is_none());
    phone(&relay,client,&info,false);wait_until(||media.snapshot(22).unwrap().counters["rtp_rx"]==1);
    assert_eq!(events.try_recv().unwrap(),MediaEvent::FirstPhonePacket);
    assert_eq!(out.try_recv().unwrap().len(),640);assert_eq!(tap.try_recv().unwrap().len(),640);
    media.send_audio(22,&wav_tone()).unwrap();media.set_hold_media(22,false).unwrap();media.mark_answered(22);
    let mut crypto=Srtp::new(info.srtp_key.as_ref().unwrap()).unwrap();let mut decoder=opus::Decoder::new(16000,opus::Channels::Mono).unwrap();let mut packets=Vec::new();let mut observed=Vec::new();let mut voiced=0;
    let at=Instant::now();
    while voiced<8 && at.elapsed()<Duration::from_secs(4) {
        let (packet,_)=next(&relay,|p|p[0]==3);let received=Instant::now();let plain=crypto.unprotect(&packet[5..]).unwrap();let n=wire::rtp_header(&plain).unwrap();let mut pcm=[0i16;1920];let count=decoder.decode(&plain[n..],&mut pcm,false).unwrap();assert_eq!(count,320);
        if pcm[..count].iter().any(|x|x.abs()>200){voiced+=1;}
        let seq=u16::from_be_bytes([plain[2],plain[3]]);let ts=u32::from_be_bytes(plain[4..8].try_into().unwrap());let ssrc=u32::from_be_bytes(plain[8..12].try_into().unwrap());assert_eq!(ssrc,0x11111111);
        packets.push((seq,ts,received));
        observed.push(json!({"packet":base64::engine::general_purpose::STANDARD.encode(&packet),"elapsed_us":received.duration_since(at).as_micros() as u64}));
    }
    assert!(voiced>=8,"real ffmpeg -> PCM -> Opus must produce tone");
    for pair in packets.windows(2){assert_eq!(pair[1].0,pair[0].0.wrapping_add(1));assert_eq!(pair[1].1,pair[0].1.wrapping_add(320));}
    assert!(packets.last().unwrap().2.duration_since(packets[0].2)>=Duration::from_millis(20*(packets.len() as u64-1)-15));
    std::fs::write("target/m4b-wire-observed.json",serde_json::to_vec(&json!({"key":base64::engine::general_purpose::STANDARD.encode(info.srtp_key.as_ref().unwrap()),"packets":observed})).unwrap()).unwrap();
    media.stop(22).unwrap();assert!(media.subscribe_audio(&token).is_none());
    println!("M4B_REAL_OPUS_SRTP_PACING_OK=1");
}

#[test]
fn rtcp_bye_peer_event_and_unknown_sender_never_proves_phone() {
    let relay=fake();let stranger=fake();let info=info(&relay,None);let media=UdpMedia::new(config());let (tx,mut events)=mpsc::unbounded_channel();
    media.start(23,&info,CallRole::Caller,options(true,false),tx).unwrap();media.send_init(23).unwrap();let (init,client)=next(&relay,|p|p.len()>31&&p[1]==0x7e);accept(&relay,&init,client,[1;4]);next(&relay,|p|p.len()==45);
    phone(&stranger,client,&info,false);thread::sleep(Duration::from_millis(30));assert!(events.try_recv().is_err());
    for _ in 0..3 {relay.send_to(&wire::rtcp(0x22222222,0,0,0,[1;4],1700000000.0,true),client).unwrap();}
    wait_until(||events.try_recv().is_ok_and(|e|e==MediaEvent::PeerEnded));media.stop(23).unwrap();assert!(events.try_recv().is_err());
}

#[tokio::test(flavor="multi_thread",worker_threads=2)]
async fn device_http_mic_speaker_gain_stop_keeps_idle_audio() {
    use axum::{Router,routing::{get,post},extract::Request,body::Body};
    use futures_util::StreamExt;
    let received=Arc::new(Mutex::new(Vec::new()));let sink=received.clone();
    let pcm=wav_tone()[44..].to_vec();
    let server=crate::test_support::FakeZalo::spawn(Router::new().route("/mic",get(move||{let pcm=pcm.clone();async move{Body::from(pcm)}}))
        .route("/api/r1_speaker/duplex/fake",post(move|request:Request|{let sink=sink.clone();async move {
            let mut stream=request.into_body().into_data_stream();if let Some(Ok(bytes))=stream.next().await{*sink.lock().unwrap()=bytes.to_vec();}"ok"
        }}))).await;
    let relay=fake();let info=info(&relay,None);let media=UdpMedia::new(config());let (tx,_)=mpsc::unbounded_channel();
    media.start(24,&info,CallRole::Callee,options(true,false),tx).unwrap();media.send_init(24).unwrap();let (init,client)=next(&relay,|p|p.len()>31&&p[1]==0x7e);accept(&relay,&init,client,[1;4]);next(&relay,|p|p.len()==45);
    let settings=json!({"mic_url":format!("http://{}/mic",server.addr),"mic_format":"s16le16k","speaker_url":format!("http://{}/api/r1_speaker/duplex/fake",server.addr),"mic_gain":100,"speaker_gain":100});
    media.control(24,&MediaCommand {action:"start".into(),target:"both".into(),settings:settings.clone()}).unwrap();media.set_hold_media(24,false).unwrap();
    phone(&relay,client,&info,false);
    tokio::time::timeout(Duration::from_secs(3),async{while received.lock().unwrap().is_empty(){tokio::time::sleep(Duration::from_millis(10)).await;}}).await.unwrap();
    assert_eq!(received.lock().unwrap().len(),640);
    media.control(24,&MediaCommand {action:"gain".into(),target:"mic".into(),settings:json!({"mic_gain":0,"speaker_gain":100})}).unwrap();
    media.control(24,&MediaCommand {action:"stop".into(),target:"mic".into(),settings}).unwrap();
    assert!(media.snapshot(24).unwrap().mic.is_none());next(&relay,|p|p[0]==3);next(&relay,|p|p.len()==45);
    assert!(media.send_pcm(24,&[0;641]).is_err());media.stop(24).unwrap();println!("M4B_HTTP_DEVICES_OK=1");
}

#[test]
fn ipv6_relay_handshake_uses_retained_ipv6_socket() {
    let relay=UdpSocket::bind("[::1]:0").unwrap();relay.set_read_timeout(Some(Duration::from_millis(500))).unwrap();
    let info=info(&relay,None);let media=UdpMedia::new(config());let (tx,_)=mpsc::unbounded_channel();
    media.start(25,&info,CallRole::Callee,options(true,false),tx).unwrap();media.send_init(25).unwrap();let (init,client)=next(&relay,|p|p.len()>31&&p[1]==0x7e);
    assert!(client.is_ipv6());accept(&relay,&init,client,[1;4]);let (_,ping_source)=next(&relay,|p|p.len()==45);assert_eq!(client,ping_source);media.stop(25).unwrap();
}

#[test]
fn caller_uses_first_accepted_relay_and_preferred_only_before_phone_media() {
    for early_phone in [false,true] {
    let a=fake();let b=fake();let info=info(&a,Some(&b));let media=UdpMedia::new(config());let (tx,mut events)=mpsc::unbounded_channel();
    media.start(26,&info,CallRole::Caller,options(false,false),tx).unwrap();media.send_init(26).unwrap();
    let (ia,client)=next(&a,|p|p.len()>31&&p[1]==0x7e);let (ib,_)=next(&b,|p|p.len()>31&&p[1]==0x7e);
    accept(&b,&ib,client,[2;4]);next(&b,|p|p[0]==3);assert_eq!(media.snapshot(26).unwrap().counters["relay_selected"],1);
    if early_phone {phone(&b,client,&info,false);wait_until(||media.snapshot(26).unwrap().counters["rtp_rx"]==1);assert_eq!(events.try_recv().unwrap(),MediaEvent::FirstPhonePacket);}
    accept(&a,&ia,client,[1;4]);next(&a,|p|p.len()==45);assert_eq!(media.snapshot(26).unwrap().counters["relay_selected"],u8::from(early_phone));
    media.stop(26).unwrap();
    }
}

#[test]
fn dual_family_advertisement_retains_primary_socket_and_filters_bad_backups() {
    let a=fake();let mut info=info(&a,None);info.backup_relays.push(RelayEndpoint {rtp_address:"[2001:4860:4860::8888]:14200".into(),rtcp_address:"[2001:4860:4860::8888]:14201".into()});
    let media=UdpMedia::new(config());let (tx,_)=mpsc::unbounded_channel();media.start(27,&info,CallRole::Callee,options(true,true),tx).unwrap();media.send_init(27).unwrap();
    let (init,client)=next(&a,|p|p.len()>31&&p[1]==0x7e);assert!(client.is_ipv4());accept(&a,&init,client,[1;4]);next(&a,|p|p.len()==45);media.stop(27).unwrap();
    info.backup_relays[0].rtp_address="[fc00::1]:14200".into();
    let (tx,_)=mpsc::unbounded_channel();media.start(27,&info,CallRole::Caller,options(true,true),tx).unwrap();media.send_init(27).unwrap();
    let (init,client)=next(&a,|p|p.len()>31&&p[1]==0x7e);accept(&a,&init,client,[1;4]);media.stop(27).unwrap();
    info.rtp_address="[fc00::1]:14200".into();let (tx,_)=mpsc::unbounded_channel();assert_eq!(media.start(27,&info,CallRole::Caller,options(true,true),tx),Err(MediaError::Start));
}

#[test]
fn camera_bursts_wait_for_media_cancel_old_state_and_stop() {
    let relay=fake();let info=info(&relay,None);let media=UdpMedia::new(config());let (tx,mut events)=mpsc::unbounded_channel();
    media.start(28,&info,CallRole::Callee,options(true,false),tx).unwrap();media.send_init(28).unwrap();
    let (init,client)=next(&relay,|p|p.len()>31&&p[1]==0x7e);accept(&relay,&init,client,[7;4]);next(&relay,|p|p.len()==45);
    phone(&relay,client,&info,false);wait_until(||media.snapshot(28).unwrap().counters["rtp_rx"]==1);
    thread::sleep(Duration::from_millis(220));let mut buffer=[0;4096];relay.set_nonblocking(true).unwrap();
    while let Ok((n,_))=relay.recv_from(&mut buffer){assert!(!(n==29&&matches!(buffer[20],7|8)));}relay.set_nonblocking(false).unwrap();
    media.set_hold_media(28,false).unwrap();let first=Instant::now();
    next(&relay,|p|p.len()==29&&p[20]==8);
    assert!(first.elapsed()<Duration::from_millis(100));
    media.camera_state(28,true).unwrap();let (on,_)=next(&relay,|p|p.len()==29&&p[20]==7);assert_eq!(on,wire::camera(0x11111111,[7;4],true));
    media.camera_state(28,false).unwrap();next(&relay,|p|p.len()==29&&p[20]==8);
    let mut peer=wire::camera(0x22222222,[7;4],true);peer[0]=2;relay.send_to(&peer,client).unwrap();
    wait_until(||events.try_recv().is_ok_and(|e|e==MediaEvent::PeerVideo {enabled:true}));
    media.stop(28).unwrap();let mut buf=[0;4096];relay.set_nonblocking(true).unwrap();while relay.recv_from(&mut buf).is_ok(){}
    thread::sleep(Duration::from_millis(180));assert_eq!(relay.recv_from(&mut buf).unwrap_err().kind(),std::io::ErrorKind::WouldBlock);
}

fn video_packet(seq:u16,ts:u32,payload:&[u8],marker:bool,ssrc:u32,crypto:&mut Option<Srtp>)->Vec<u8>{
    let mut rtp=wire::rtp(seq,ts,ssrc,payload,true,0);rtp[1]=98|if marker{128}else{0};
    let mut packet=vec![14];packet.extend(if let Some(crypto)=crypto{crypto.protect(&rtp).unwrap()}else{rtp});packet
}

#[test]
fn synthetic_video_srtp_separate_from_audio_reorder_pli_and_jpeg() {
    let relay=fake();let info=info(&relay,None);let media=UdpMedia::new(config());let (tx,mut events)=mpsc::unbounded_channel();
    media.start(29,&info,CallRole::Callee,options(false,false),tx).unwrap();media.send_init(29).unwrap();
    let (init,client)=next(&relay,|p|p.len()>31&&p[1]==0x7e);accept(&relay,&init,client,[7;4]);next(&relay,|p|p.len()==45);
    phone(&relay,client,&info,false);wait_until(||media.snapshot(29).unwrap().counters["rtp_rx"]==1);
    let mut crypto=info.srtp_key.as_deref().and_then(Srtp::new);
    relay.send_to(&video_packet(1,9000,&[0x41,1],true,0x22222222,&mut crypto),client).unwrap();
    let is_pli=|p:&[u8]|p[0]==15&&p.windows(2).any(|p|p==[0x81,206]);
    let (pli,_)=next(&relay,is_pli);let first_pli=Instant::now();assert_eq!(pli,wire::video_pli(0x11111111,0x22222222,[7;4]));
    let synthetic=video::synthetic_frames().remove(0);let parts:Vec<_>=synthetic.chunks(500).collect();let mut packets=Vec::new();
    for (i,part) in parts.iter().enumerate(){let mut payload=vec![0x1c,if i==0{0x80}else if i==parts.len()-1{0x40}else{0}];payload.extend_from_slice(part);
        packets.push(video_packet(i as u16+2,18000,&payload,i==parts.len()-1,0x22222222,&mut crypto));}
    assert!(packets.len()>=3);relay.send_to(&packets[0],client).unwrap();relay.send_to(&packets[2],client).unwrap();relay.send_to(&packets[1],client).unwrap();
    for packet in &packets[3..]{relay.send_to(packet,client).unwrap();}
    let at=Instant::now();loop {if media.video_snapshot(29).flatten().is_some(){break;}assert!(at.elapsed()<Duration::from_secs(5));thread::sleep(Duration::from_millis(20));}
    let state=media.snapshot(29).unwrap();assert_eq!(state.counters["video_pli_tx"],1);assert_eq!(state.peer_video.as_ref().unwrap()["frames"],1);
    let jpeg=media.video_snapshot(29).flatten().unwrap();assert!(jpeg.starts_with(&[0xff,0xd8]));assert!(jpeg.ends_with(&[0xff,0xd9]));
    let mut tampered=packets.last().unwrap().clone();*tampered.last_mut().unwrap()^=1;relay.send_to(&tampered,client).unwrap();
    wait_until(||media.snapshot(29).unwrap().peer_video.as_ref().unwrap()["bad"].as_u64().unwrap()>0);
    let dropped=state.peer_video.as_ref().unwrap()["dropped"].as_u64().unwrap();let seq=packets.len() as u16+2;
    relay.send_to(&video_packet(seq,27000,&[0x7c,0x81,1],false,0x22222222,&mut crypto),client).unwrap();
    relay.send_to(&video_packet(seq+2,27000,&[0x7c,0x41,3],true,0x22222222,&mut crypto),client).unwrap();
    wait_until(||media.snapshot(29).unwrap().peer_video.as_ref().unwrap()["dropped"].as_u64().unwrap()>dropped);
    let (recovery,_)=next(&relay,is_pli);assert_eq!(recovery,pli);assert!(first_pli.elapsed()>=Duration::from_millis(450));   // Đã hạ cooldown PLI từ 1500 ms xuống 500 ms theo libzrtc.so (0x6e1c18).
    wait_until(||media.snapshot(29).unwrap().counters["video_pli_tx"]==2);
    let token=state.video_token.unwrap();assert_eq!(token.len(),32);assert_ne!(token,state.audio_token.unwrap());let _viewer=media.subscribe_video(&token).unwrap();
    let mut observed=Vec::new();while let Ok(event)=events.try_recv(){observed.push(event);}assert!(observed.contains(&MediaEvent::PeerVideo {enabled:true}));
    let frames=media.snapshot(29).unwrap().peer_video.unwrap()["frames"].clone();
    let mut off=wire::camera(0x22222222,[7;4],false);off[0]=2;relay.send_to(&off,client).unwrap();
    wait_until(||media.snapshot(29).unwrap().peer_video.as_ref().unwrap()["on"]==false);
    assert!(media.video_snapshot(29).flatten().is_none());assert!(_viewer.borrow().is_none());
    assert_eq!(media.snapshot(29).unwrap().peer_video.unwrap()["frames"],frames);
    media.stop(29).unwrap();assert!(media.subscribe_video(&token).is_none());assert!(media.video_snapshot(29).is_none());
}

#[test]
fn video_only_plain_media_proves_phone_backup_and_avoids_dead_media() {
    let a=fake();let b=fake();let stranger=fake();let mut info=info(&a,Some(&b));info.srtp_key=None;
    let mut cfg=config();cfg.dead_media=Duration::from_millis(120);let media=UdpMedia::new(cfg);let (tx,mut events)=mpsc::unbounded_channel();
    media.start(30,&info,CallRole::Callee,options(false,true),tx).unwrap();media.send_init(30).unwrap();
    let (ia,client)=next(&a,|p|p.len()>31&&p[1]==0x7e);let (ib,_)=next(&b,|p|p.len()>31&&p[1]==0x7e);accept(&a,&ia,client,[1;4]);accept(&b,&ib,client,[2;4]);next(&b,|p|p.len()==45);
    let au=[0,0,0,1,0x67,1,0,0,0,1,0x68,2,0,0,0,1,0x65,3];let mut crypto=None;
    stranger.send_to(&video_packet(1,1,&au,true,0x22222222,&mut crypto),client).unwrap();
    b.send_to(&video_packet(1,1,&au,true,0x11111111,&mut crypto),client).unwrap();thread::sleep(Duration::from_millis(20));assert!(events.try_recv().is_err());
    let params=[0,0,0,1,0x67,1,0,0,0,1,0x68,2];
    b.send_to(&video_packet(1,1,&params,true,0x22222222,&mut crypto),client).unwrap();
    let (pli,_)=next(&b,|p|p[0]==15&&p.windows(2).any(|p|p==[0x81,206]));
    assert_eq!(pli,wire::video_pli(0x11111111,0x22222222,[2;4]));assert_eq!(media.snapshot(30).unwrap().counters["relay_selected"],0);
    b.send_to(&video_packet(3,2,&[0,0,0,1,0x65,3],true,0x22222222,&mut crypto),client).unwrap();
    wait_until(||media.snapshot(30).unwrap().peer_video.as_ref().unwrap()["frames"]==1);
    assert_eq!(media.snapshot(30).unwrap().counters["relay_selected"],1);media.mark_answered(30);thread::sleep(Duration::from_millis(150));
    let mut observed=Vec::new();while let Ok(event)=events.try_recv(){observed.push(event);}assert!(observed.contains(&MediaEvent::FirstPhonePacket));assert!(!observed.contains(&MediaEvent::MediaLost));media.stop(30).unwrap();
}

#[test]
fn camera_three_retries_match_timing_and_off_cancels_pending_on() {
    let relay=fake();let info=info(&relay,None);let media=UdpMedia::new(config());let (tx,_events)=mpsc::unbounded_channel();
    media.start(31,&info,CallRole::Callee,options(false,false),tx).unwrap();media.send_init(31).unwrap();
    let (init,client)=next(&relay,|p|p.len()>31&&p[1]==0x7e);accept(&relay,&init,client,[7;4]);next(&relay,|p|p.len()==45);
    thread::sleep(Duration::from_millis(220));relay.set_nonblocking(true).unwrap();let mut buffer=[0;4096];while let Ok((n,_))=relay.recv_from(&mut buffer){assert!(!(n==29&&matches!(buffer[20],7|8)));}relay.set_nonblocking(false).unwrap();
    let at=Instant::now();phone(&relay,client,&info,false);let (off,_)=next(&relay,|p|p.len()==29&&p[20]==8);let first=Instant::now();assert!(at.elapsed()>=Duration::from_millis(190));assert_eq!(off,wire::camera(0x11111111,[7;4],false));
    next(&relay,|p|p.len()==29&&p[20]==8);assert!(first.elapsed()>=Duration::from_millis(50));next(&relay,|p|p.len()==29&&p[20]==8);assert!(first.elapsed()>=Duration::from_millis(140));
    media.camera_state(31,true).unwrap();next(&relay,|p|p.len()==29&&p[20]==7);media.camera_state(31,false).unwrap();next(&relay,|p|p.len()==29&&p[20]==8);
    let end=Instant::now()+Duration::from_millis(220);relay.set_read_timeout(Some(Duration::from_millis(25))).unwrap();let mut offs=1;
    while Instant::now()<end {if let Ok((n,_))=relay.recv_from(&mut buffer){if n==29 {assert_eq!(buffer[20],8);offs+=1;}}}assert_eq!(offs,3);media.stop(31).unwrap();
}

#[test]
fn rtcp_sr_emits_receiver_report_with_lsr_dlsr_and_video_bye_never_ends_voice_call() {
    let relay=fake();relay.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
    let info=info(&relay,None);let media=UdpMedia::new(config());let (tx,mut events)=mpsc::unbounded_channel();
    media.start(41,&info,CallRole::Callee,options(false,false),tx).unwrap();media.send_init(41).unwrap();
    let (init,client)=next(&relay,|p|p.len()>31&&p[..2]==[1,0x7e]);accept(&relay,&init,client,[1;4]);next(&relay,|p|p.len()==45);

    // Send 2 peer audio RTP frames skipping seq=11 so cum_lost=1 and fraction>0
    let mut crypto=Srtp::new(info.srtp_key.as_ref().unwrap()).unwrap();
    for (seq,ts) in [(10u16,3200u32),(12,3840)] {
        let rtp=wire::rtp(seq,ts,0x22222222,&[0xf8,0xff,0xfe],true,0);
        let mut p=vec![4];p.extend(crypto.protect(&rtp).unwrap());relay.send_to(&p,client).unwrap();
    }
    // Send peer audio RTCP SR with known NTP timestamp so middle NTP = LSR
    let sr_pkt=wire::rtcp(0x22222222,3840,2,6,[1;4],1700000000.25,false);
    let expected_lsr=wire::parse_sr_middle_ntp(&sr_pkt[5..]).unwrap();
    relay.send_to(&sr_pkt,client).unwrap();
    wait_until(|| media.snapshot(41).unwrap().counters["rtp_rx"] == 2 && media.snapshot(41).unwrap().counters["rtcp_rx"] == 1);

    // Wait for outgoing RTCP SR with RC=1 carrying Receiver Report block
    let (rr,_)=next(&relay,|p|p[0]==5 && p.len()>=69 && (p[5]&0x1f)==1 && p[6]==200 && p[49..53]==expected_lsr.to_be_bytes());
    assert_eq!(&rr[33..37],&0x22222222u32.to_be_bytes());
    assert_eq!(&rr[38..41],&[0,0,1]); // cum_lost = 1
    assert!(rr[37]>0); // fraction lost > 0
    assert_eq!(&rr[49..53],&expected_lsr.to_be_bytes());

    // Video RTCP BYE (0x0f) must NOT end voice call
    let mut vbye=wire::rtcp(0x22222222,0,0,0,[1;4],1700000000.5,true);vbye[0]=15;
    relay.send_to(&vbye,client).unwrap();
    thread::sleep(Duration::from_millis(60));
    let mut seen=Vec::new();while let Ok(ev)=events.try_recv(){seen.push(ev);}
    assert!(!seen.contains(&MediaEvent::PeerEnded));
    assert!(media.snapshot(41).is_some());

    // Audio RTCP BYE (0x05) ends voice call
    let abye=wire::rtcp(0x22222222,0,0,0,[1;4],1700000000.5,true);
    relay.send_to(&abye,client).unwrap();
    wait_until(||events.try_recv().is_ok_and(|e|e==MediaEvent::PeerEnded));
    media.stop(41).unwrap();
}

#[test]
fn non_public_and_excess_backup_relays_do_not_crash_start_and_primary_still_enforced() {
    let primary=fake();let mut info=info(&primary,None);
    for addr in ["10.0.0.1:4200","192.168.1.5:4200","[::ffff:1.1.1.1]:4200","[fc00::1]:4200","bad-addr"] {
        info.backup_relays.push(RelayEndpoint {rtp_address:addr.into(),rtcp_address:addr.into()});
    }
    for port in 50001..=50018u16 {
        let addr=format!("127.0.0.1:{port}");
        info.backup_relays.push(RelayEndpoint {rtp_address:addr.clone(),rtcp_address:addr});
    }
    assert!(info.backup_relays.len()>15);
    let media=UdpMedia::new(config());let (tx,_)=mpsc::unbounded_channel();
    media.start(42,&info,CallRole::Callee,options(true,false),tx).unwrap();
    media.send_init(42).unwrap();
    let (init,client)=next(&primary,|p|p.len()>31&&p[..2]==[1,0x7e]);
    accept(&primary,&init,client,[3;4]);
    next(&primary,|p|p.len()==45);
    media.stop(42).unwrap();

    // Non-public primary still fails Start
    info.rtp_address="10.0.0.1:4200".into();info.rtcp_address="10.0.0.1:4201".into();
    let (tx,_)=mpsc::unbounded_channel();
    assert_eq!(media.start(42,&info,CallRole::Callee,options(true,false),tx),Err(MediaError::Start));
}

#[test]
fn outgoing_caller_is_not_killed_by_dead_media_after_sync_answer() {
    let relay=fake();let info=info(&relay,None);
    let mut cfg=config();cfg.dead_media=Duration::from_millis(60);
    let media=UdpMedia::new(cfg);let (tx,mut rx)=mpsc::unbounded_channel();
    media.start(43,&info,CallRole::Caller,options(true,false),tx).unwrap();
    media.send_init(43).unwrap();
    let (init,client)=next(&relay,|p|p.len()>31&&p[..2]==[1,0x7e]);
    accept(&relay,&init,client,[4;4]);
    media.mark_answered(43);
    thread::sleep(Duration::from_millis(140));
    assert!(rx.try_recv().is_err());
    assert!(media.snapshot(43).is_some());
    media.stop(43).unwrap();
}

#[test]
fn audio_jitter_buffer_strips_padding_reorders_and_voice_hold_suppresses_silence_gap() {
    let relay=fake();relay.set_read_timeout(Some(Duration::from_millis(400))).unwrap();
    let info=info(&relay,None);
    let mut cfg=config();cfg.voice_hold=Duration::from_millis(350);   // 350 (không phải 180): cửa sổ đo 100 ms bắt đầu khi LUỒNG TEST nhận gói thật, còn đồng hồ giữ chạy từ lúc gửi — máy nặng làm luồng test chậm >80 ms thì cửa sổ chạm hết hạn giữ (lỗi giả, đã gặp 2 lần ở b23/b31). Ngưỡng khẳng định (0 gói im lặng trong 100 ms) giữ nguyên.
    let media=UdpMedia::new(cfg);let (tx,_)=mpsc::unbounded_channel();
    media.start(44,&info,CallRole::Callee,options(false,false),tx).unwrap();
    media.send_init(44).unwrap();
    let (init,client)=next(&relay,|p|p.len()>31&&p[..2]==[1,0x7e]);
    accept(&relay,&init,client,[5;4]);next(&relay,|p|p.len()==45);

    let token=media.snapshot(44).unwrap().audio_token.unwrap();
    let mut out=media.subscribe_audio(&token).unwrap();

    // Build 3 valid Opus frames; packet seq=1 carries RFC 3550 padding (P=1, 4 padding bytes)
    let mut enc=opus::Encoder::new(16000,opus::Channels::Mono,opus::Application::Voip).unwrap();
    let mut encoded=[0u8;256];
    let n1=enc.encode(&[1000i16;320],&mut encoded).unwrap();
    let mut rtp1=wire::rtp(1,320,0x22222222,&encoded[..n1],true,0);
    rtp1[0]|=0x20;
    rtp1.extend_from_slice(&[0xaa,0xbb,0xcc,4]);
    let n2=enc.encode(&[2000i16;320],&mut encoded).unwrap();
    let rtp2=wire::rtp(2,640,0x22222222,&encoded[..n2],true,0);
    let n3=enc.encode(&[3000i16;320],&mut encoded).unwrap();
    let rtp3=wire::rtp(3,960,0x22222222,&encoded[..n3],true,0);

    let mut crypto=Srtp::new(info.srtp_key.as_ref().unwrap()).unwrap();
    for pkt in [rtp1,rtp3,rtp2] {
        let mut p=vec![4];p.extend(crypto.protect(&pkt).unwrap());relay.send_to(&p,client).unwrap();
    }
    wait_until(||media.snapshot(44).unwrap().counters["rtp_rx"]==3);
    assert_eq!(media.snapshot(44).unwrap().counters["jitter_reordered"],1);
    for _ in 0..3 {assert_eq!(out.try_recv().unwrap().len(),640);}

    // Drain any prior silence frames, send 1 real PCM frame, verify hold suppresses silence for >90ms, then resumes
    relay.set_nonblocking(true).unwrap();
    let mut buf=[0u8;4096];while relay.recv_from(&mut buf).is_ok(){}
    relay.set_nonblocking(false).unwrap();
    let pcm:Vec<u8>=(0..320).flat_map(|i|(((i as f64*0.2).sin()*3000.0) as i16).to_le_bytes()).collect();
    media.send_pcm(44,&pcm).unwrap();
    let _=next(&relay,|p|p[0]==3 && p.len()>45);
    let hold_check=Instant::now();
    relay.set_read_timeout(Some(Duration::from_millis(100))).unwrap();
    let mut early_audio=0usize;
    while hold_check.elapsed()<Duration::from_millis(100) {
        if let Ok((n,_))=relay.recv_from(&mut buf) {
            if n>0&&buf[0]==3 {early_audio+=1;}
        }
    }
    assert_eq!(early_audio,0,"voice_hold must suppress keepalive silence gap after real PCM");
    relay.set_read_timeout(Some(Duration::from_millis(500))).unwrap();
    let (resumed,_)=next(&relay,|p|p[0]==3);
    assert_eq!(resumed[0],3);
    media.stop(44).unwrap();
}

#[test]
fn ping_cadence_slows_after_first_phone_packet() {
    let relay=fake();let info=info(&relay,None);
    let mut cfg=config();cfg.ping_interval=Duration::from_millis(20);cfg.connected_ping_interval=Duration::from_millis(140);
    let media=UdpMedia::new(cfg);let (tx,_)=mpsc::unbounded_channel();
    media.start(45,&info,CallRole::Callee,options(true,false),tx).unwrap();
    media.send_init(45).unwrap();
    let (init,client)=next(&relay,|p|p.len()>31&&p[..2]==[1,0x7e]);
    accept(&relay,&init,client,[6;4]);

    let t0=Instant::now();let mut before=0usize;
    relay.set_read_timeout(Some(Duration::from_millis(30))).unwrap();
    let mut buf=[0u8;4096];
    while t0.elapsed()<Duration::from_millis(110) {
        if let Ok((n,_))=relay.recv_from(&mut buf) {if n==45{before+=1;}}
    }
    assert!(before>=3,"expected ~10Hz cadence before first media, got {before}");

    phone(&relay,client,&info,false);
    wait_until(||media.snapshot(45).unwrap().counters["rtp_rx"]==1);
    relay.set_nonblocking(true).unwrap();while relay.recv_from(&mut buf).is_ok(){}
    relay.set_nonblocking(false).unwrap();relay.set_read_timeout(Some(Duration::from_millis(30))).unwrap();

    let t1=Instant::now();let mut after=0usize;
    while t1.elapsed()<Duration::from_millis(210) {
        if let Ok((n,_))=relay.recv_from(&mut buf) {if n==45{after+=1;}}
    }
    assert!(after<=2,"expected slowed connected cadence after first media, got {after}");
    media.stop(45).unwrap();
}

#[test]
fn pcm_queue_drains_without_filling_when_unheld_before_relay_session() {
    let relay=fake();let info=info(&relay,None);
    let media=UdpMedia::new(config());let (tx,_)=mpsc::unbounded_channel();
    // Chưa gọi accept(): relays[0].session vẫn None trong khi hold_media=false.
    media.start(101,&info,CallRole::Caller,options(false,false),tx).unwrap();
    let batch=vec![7u8;640*40];
    for _ in 0..4 {
        media.send_pcm(101,&batch).unwrap();
        thread::sleep(Duration::from_millis(30));
    }
    media.stop(101).unwrap();
}

#[tokio::test]
async fn explicit_mute_gain_survives_subsequent_mic_start() {
    let relay=fake();let info=info(&relay,None);
    let media=UdpMedia::new(config());let (tx,_)=mpsc::unbounded_channel();
    media.start(102,&info,CallRole::Caller,options(false,false),tx).unwrap();
    media.send_init(102).unwrap();
    let (init,client)=next(&relay,|p|p.len()>31&&p[..2]==[1,0x7e]);
    accept(&relay,&init,client,[5;4]);

    media.control(102,&MediaCommand {action:"gain".into(),target:"mic".into(),settings:json!({"mic_gain":0})}).unwrap();
    media.control(102,&MediaCommand {action:"start".into(),target:"mic".into(),settings:json!({"mic_url":"test","mic_gain":0,"speaker_gain":0})}).unwrap();
    media.control(102,&MediaCommand {action:"start".into(),target:"mic".into(),settings:json!({"mic_url":"test","mic_gain":120,"speaker_gain":0})}).unwrap();
    let (mic_gain,speaker_gain)=media.with(102,|s|Ok((*s.mic_gain.lock().unwrap(),*s.speaker_gain.lock().unwrap()))).unwrap();
    assert_eq!(mic_gain,0.0);
    assert_eq!(speaker_gain,100.0);
    media.stop(102).unwrap();
}

#[tokio::test]
async fn allow_loopback_config_controls_local_media_sources_while_blocking_metadata() {
    assert!(crate::calls::source::Source::parse("http://localhost:8090/mic",None,false).is_err());
    assert!(crate::calls::source::Source::parse("http://localhost:8090/mic",None,true).is_ok());
    assert!(crate::calls::source::Source::parse("http://169.254.169.254/latest/meta-data",None,true).is_err());

    let relay_off=fake();let info_off=info(&relay_off,None);
    let cfg_off=UdpConfig {allow_loopback:false,allow_loopback_relays:true,..config()};
    let media_off=UdpMedia::new(cfg_off);let (tx1,_)=mpsc::unbounded_channel();
    media_off.start(103,&info_off,CallRole::Caller,options(false,false),tx1).unwrap();
    assert!(media_off.control(103,&MediaCommand {action:"start".into(),target:"mic".into(),settings:json!({"mic_url":"http://127.0.0.1:9999/mic"})}).is_err());
    media_off.stop(103).unwrap();

    let relay_on=fake();let info_on=info(&relay_on,None);
    let cfg_on=UdpConfig {allow_loopback:true,allow_loopback_relays:true,..config()};
    let media_on=UdpMedia::new(cfg_on);let (tx2,_)=mpsc::unbounded_channel();
    media_on.start(104,&info_on,CallRole::Caller,options(false,false),tx2).unwrap();
    assert!(media_on.control(104,&MediaCommand {action:"start".into(),target:"mic".into(),settings:json!({"mic_url":"http://127.0.0.1:9999/mic"})}).is_ok());
    assert!(media_on.control(104,&MediaCommand {action:"start".into(),target:"mic".into(),settings:json!({"mic_url":"http://169.254.169.254/latest/meta-data"})}).is_err());
    media_on.stop(104).unwrap();
}

#[tokio::test]
async fn speaker_url_enforces_allow_loopback_and_blocks_metadata() {
    let relay_off=fake();let info_off=info(&relay_off,None);
    let cfg_off=UdpConfig {allow_loopback:false,allow_loopback_relays:true,..config()};
    let media_off=UdpMedia::new(cfg_off);let (tx1,_)=mpsc::unbounded_channel();
    media_off.start(105,&info_off,CallRole::Caller,options(false,false),tx1).unwrap();
    for bad in [
        "http://169.254.169.254/latest/meta-data",
        "http://127.0.0.1:8080/internal",
        "http://localhost:8080/internal",
        "rtsp://192.168.1.50/a",
        "test",
    ] {
        assert!(media_off.control(105,&MediaCommand {action:"start".into(),target:"speaker".into(),settings:json!({"speaker_url":bad})}).is_err(),"{bad}");
    }
    assert!(media_off.control(105,&MediaCommand {action:"start".into(),target:"mic".into(),settings:json!({"mic_url":"test","speaker_url":"http://127.0.0.1:8080/api/r1_speaker/duplex/1"})}).is_err());
    assert!(media_off.control(105,&MediaCommand {action:"start".into(),target:"speaker".into(),settings:json!({"speaker_url":"http://192.168.1.50:8080/speaker"})}).is_ok());
    media_off.stop(105).unwrap();

    let relay_on=fake();let info_on=info(&relay_on,None);
    let cfg_on=UdpConfig {allow_loopback:true,allow_loopback_relays:true,..config()};
    let media_on=UdpMedia::new(cfg_on);let (tx2,_)=mpsc::unbounded_channel();
    media_on.start(106,&info_on,CallRole::Caller,options(false,false),tx2).unwrap();
    assert!(media_on.control(106,&MediaCommand {action:"start".into(),target:"speaker".into(),settings:json!({"speaker_url":"http://127.0.0.1:8080/internal"})}).is_ok());
    assert!(media_on.control(106,&MediaCommand {action:"start".into(),target:"speaker".into(),settings:json!({"speaker_url":"http://169.254.169.254/latest/meta-data"})}).is_err());
    media_on.stop(106).unwrap();
}

#[test]
fn b7_silent_relay_records_probe_tx_local_bind_family_and_zero_rx() {
    let silent=fake();
    let info=info(&silent,None);
    let media=UdpMedia::new(config());
    let (tx,_rx)=mpsc::unbounded_channel();
    media.start(201,&info,CallRole::Callee,options(true,false),tx).unwrap();
    media.send_init(201).unwrap();
    wait_until(||media.diagnostics(201).is_some_and(|d|d["probe_tx"].as_u64().unwrap_or(0)>=21));
    let live_diag=media.diagnostics(201).unwrap();
    assert!(live_diag["probe_tx"].as_u64().unwrap()>=21);
    assert_eq!(live_diag["setup_init_tx"],1);
    assert_eq!(live_diag["type02_rx"],0);
    assert_eq!(live_diag["unknown_rx"],0);
    assert_eq!(live_diag["recv_errors"],0);
    assert_eq!(live_diag["send_errors"],0);
    assert_eq!(live_diag["rx_total"],0);
    assert_eq!(live_diag["relay_addr_family"],json!(["v4"]));
    let lb=live_diag["local_bind"].as_str().unwrap();
    assert!(lb.starts_with("0.0.0.0:")&&lb.len()>8,"{lb}");
    assert!(live_diag["bind_error"].is_null());
    assert_eq!(live_diag["relays"][0]["family"],"v4");
    assert!(live_diag["relays"][0]["probe_tx"].as_u64().unwrap()>=21);
    media.stop(201).unwrap();
    let stopped_diag=media.diagnostics(201).unwrap();
    assert!(stopped_diag["probe_tx"].as_u64().unwrap()>=21);
    let srtp_b64=base64::engine::general_purpose::STANDARD.encode(info.srtp_key.as_ref().unwrap());
    let diag_text=stopped_diag.to_string();
    for secret in [&info.token,&info.session_id,&info.rtp_address,&srtp_b64] {
        assert!(!diag_text.contains(secret),"{secret} leaked in {diag_text}");
    }
}

#[test]
fn b7_type02_reply_selects_relay_and_tracks_unknown_and_counters() {
    let relay=fake();
    let info_ok=info(&relay,None);
    let media=UdpMedia::new(config());
    let (tx,_rx)=mpsc::unbounded_channel();
    media.start(202,&info_ok,CallRole::Callee,options(true,false),tx).unwrap();
    let sel_rx=media.relay_selected(202).unwrap();
    media.send_init(202).unwrap();
    let (init,client)=next(&relay,|p|p.len()>31&&p[..2]==[1,0x7e]);
    accept(&relay,&init,client,[7;4]);
    relay.send_to(&[0x55,1,2,3],client).unwrap();
    wait_until(||media.diagnostics(202).is_some_and(|d|d["type02_rx"].as_u64().unwrap_or(0)>=1&&d["unknown_rx"].as_u64().unwrap_or(0)>=1));
    assert!(sel_rx.borrow().is_some());
    let d_ok=media.diagnostics(202).unwrap();
    assert!(d_ok["probe_tx"].as_u64().unwrap()>=21);
    assert_eq!(d_ok["type02_rx"],1);
    assert!(d_ok["unknown_rx"].as_u64().unwrap()>=1);
    assert!(d_ok["rx_total"].as_u64().unwrap()>=2);
    assert!(d_ok["bind_error"].is_null());
    assert!(d_ok["local_bind"].as_str().unwrap().starts_with("0.0.0.0:"));
    media.stop(202).unwrap();

    // type-02 với call_id sai -> type02_rx==1 nhưng không chọn được relay
    let bad_relay=fake();
    let info_bad=info(&bad_relay,None);
    let (tx2,_rx2)=mpsc::unbounded_channel();
    media.start(203,&info_bad,CallRole::Callee,options(true,false),tx2).unwrap();
    let sel_rx2=media.relay_selected(203).unwrap();
    media.send_init(203).unwrap();
    let (mut bad_init,client2)=next(&bad_relay,|p|p.len()>31&&p[..2]==[1,0x7e]);
    bad_init[21..25].copy_from_slice(&[9,9,9,9]);
    accept(&bad_relay,&bad_init,client2,[8;4]);
    wait_until(||media.diagnostics(203).is_some_and(|d|d["type02_rx"].as_u64().unwrap_or(0)>=1));
    assert!(sel_rx2.borrow().is_none());
    let d_bad=media.diagnostics(203).unwrap();
    assert_eq!(d_bad["type02_rx"],1);
    assert_eq!(d_bad["last_recv_error"],"type-02 rejected by parser");
    media.stop(203).unwrap();
}

#[test]
fn b7_bind_busy_port_records_bind_error_in_diagnostics_without_leaking_secrets() {
    let occupant=UdpSocket::bind("0.0.0.0:0").unwrap();
    let busy_port=occupant.local_addr().unwrap().port();
    let relay=fake();
    let info=info(&relay,None);
    let mut cfg=config();
    cfg.port=busy_port;
    let media=UdpMedia::new(cfg);
    let (tx,_rx)=mpsc::unbounded_channel();
    assert_eq!(media.start(204,&info,CallRole::Callee,options(true,false),tx),Err(MediaError::Start));
    let diag=media.diagnostics(204).unwrap();
    assert_eq!(diag["bind_error"],"Address in use");
    assert!(diag["local_bind"].is_null());
    assert_eq!(diag["probe_tx"],0);
    assert_eq!(diag["relay_addr_family"],json!(["v4"]));
    let srtp_b64=base64::engine::general_purpose::STANDARD.encode(info.srtp_key.as_ref().unwrap());
    let diag_text=diag.to_string();
    for secret in [&info.token,&info.session_id,&info.rtp_address,&srtp_b64] {
        assert!(!diag_text.contains(secret),"{secret} leaked in {diag_text}");
    }
}

/// Mỗi điều kiện đầu vào làm media_start thất bại phải để lại LÝ DO riêng (trước đây đều là «media_start_failed» trơn, không biết cái nào sai).
#[test]
fn media_start_rejections_leave_a_specific_reason_in_the_diagnostics() {
    let relay=fake();
    let cases:Vec<(&str,Box<dyn Fn(&mut RelayInfo)>)>=vec![
        ("thieu_local_session",Box::new(|i|i.local_session=None)),
        ("token_khong_hop_le",Box::new(|i|i.token="khong+phai/base64url=".into())),
        ("session_id_khong_hop_le",Box::new(|i|i.session_id="ngan".into())),
        ("khoa_srtp_sai_do_dai",Box::new(|i|i.srtp_key=Some(vec![1;29]))),
        ("codec_khong_phai_opus",Box::new(|i|i.codec="pcmu".into())),
        ("rtp_address_sai",Box::new(|i|i.rtp_address="khong-phai-dia-chi".into())),
    ];
    for (why,mutate) in cases {
        let media=UdpMedia::new(config());let (tx,_events)=mpsc::unbounded_channel();
        let mut bad=info(&relay,None);mutate(&mut bad);
        assert!(media.start(7,&bad,CallRole::Callee,options(false,false),tx).is_err(),"{why}");
        let diag=media.diagnostics(7).unwrap_or_else(||panic!("không có chẩn đoán cho {why}"));
        assert_eq!(diag["bind_error"],format!("khoi_dong_media:{why}"),"{why}: {diag}");
    }
}

/// Độ trễ mic trình duyệt bị chặn: gửi dồn 5 giây âm thanh liên tục, hàng đợi không bao giờ vượt 160 ms, phần dư được đếm, không báo lỗi.
#[test]
fn browser_mic_backlog_is_bounded_to_160ms_and_never_errors() {
    assert_eq!(browser_pcm_room(0,2),2);assert_eq!(browser_pcm_room(7,2),1,"chỉ còn chỗ cho 1 khung");assert_eq!(browser_pcm_room(8,5),0);assert_eq!(browser_pcm_room(100,5),0,"đã vượt: không nhận thêm, không tràn số");
    let relay=fake();let info=info(&relay,None);let media=UdpMedia::new(config());let (tx,_events)=mpsc::unbounded_channel();
    media.start(31,&info,CallRole::Callee,options(true,false),tx).unwrap();
    // Gửi 250 khung (5 giây) mà KHÔNG ai rút: trước đây 100 khung nằm hàng đợi (2 s trễ), giờ tối đa 8.
    for _ in 0..125 {assert!(media.send_pcm(31,&[1u8;1280]).is_ok(),"dư thì bỏ êm, không trả lỗi");}
    let diag=media.snapshot(31).unwrap().counters;
    assert_eq!(diag["mic_skipped"],250-8,"đúng 8 khung được giữ, còn lại đếm là bỏ: {diag}");
    assert!(diag["mic_level_db"].is_number()&&diag["echo_blocked"].is_number(),"có chỉ số chẩn đoán mic: {diag}");
    media.stop(31).unwrap();
}

#[test]
fn callee_early_peer_end_promotes_ready_backup_and_emits_peer_ended_when_all_relays_drop() {
    let a=fake();let b=fake();let info=info(&a,Some(&b));
    let media=UdpMedia::new(config());let (tx,mut rx)=mpsc::unbounded_channel();
    media.start(301,&info,CallRole::Callee,options(true,true),tx).unwrap();
    let sel_rx=media.relay_selected(301).unwrap();
    media.send_init(301).unwrap();
    let (ia,client)=next(&a,|p|p.len()>31&&p[..2]==[1,0x7e]);
    let (ib,_)=next(&b,|p|p.len()>31&&p[..2]==[1,0x7e]);
    accept(&a,&ia,client,[1;4]);
    next(&a,|p|p.len()==45);
    accept(&b,&ib,client,[2;4]);
    next(&b,|p|p.len()==45);
    assert_eq!(media.snapshot(301).unwrap().counters["relay_selected"],0);
    assert_eq!(sel_rx.borrow().as_ref().map(|e|e.rtp_address.as_str()),Some(info.rtp_address.as_str()));

    let mut end=wire::end(0x22222222,[1;4],301);end[0]=2;
    a.send_to(&end,client).unwrap();
    wait_until(||media.snapshot(301).unwrap().counters["relay_selected"]==1);
    assert_eq!(sel_rx.borrow().as_ref().map(|e|e.rtp_address.as_str()),Some(info.backup_relays[0].rtp_address.as_str()));
    assert_eq!(rx.try_recv().unwrap(),MediaEvent::RelayDropped {index:0});
    assert!(rx.try_recv().is_err());

    end[14..18].copy_from_slice(&[2;4]);
    b.send_to(&end,client).unwrap();
    let mut seen=Vec::new();
    wait_until(||{while let Ok(ev)=rx.try_recv(){seen.push(ev);}seen.contains(&MediaEvent::PeerEnded)});
    assert!(seen.contains(&MediaEvent::RelayDropped {index:1}));
    wait_until(||media.set_hold_media(301,false).is_err());
    media.stop(301).unwrap();
}

#[test]
fn unselected_backup_audio_cannot_poison_srtp_replay_window_of_selected_relay() {
    let a=fake();let b=fake();let info_callee=info(&a,Some(&b));
    let media=UdpMedia::new(config());let (tx,mut rx)=mpsc::unbounded_channel();
    media.start(302,&info_callee,CallRole::Callee,options(false,true),tx).unwrap();
    media.send_init(302).unwrap();
    let (ia,client)=next(&a,|p|p.len()>31&&p[..2]==[1,0x7e]);
    let (ib,_)=next(&b,|p|p.len()>31&&p[..2]==[1,0x7e]);
    accept(&a,&ia,client,[1;4]);next(&a,|p|p.len()==45);
    accept(&b,&ib,client,[2;4]);next(&b,|p|p.len()==45);
    a.send_to(&[4,0x80,0,0,0,0,0,0,0,0,0,0,0],client).unwrap();
    wait_until(||media.snapshot(302).unwrap().counters["relays"][0]["rx_total"]==2);

    let mut crypto=Srtp::new(info_callee.srtp_key.as_ref().unwrap()).unwrap();
    let high_rtp=wire::rtp(500,160000,0x22222222,&[0xf8,0xff,0xfe],true,0);
    let mut high_pkt=vec![4];high_pkt.extend(crypto.protect(&high_rtp).unwrap());
    b.send_to(&high_pkt,client).unwrap();
    wait_until(||media.snapshot(302).unwrap().counters["relays"][1]["rx_total"]==2);

    phone(&a,client,&info_callee,false);
    wait_until(||media.snapshot(302).unwrap().counters["rtp_rx"]==1);
    assert_eq!(media.snapshot(302).unwrap().counters["relay_selected"],0);
    assert_eq!(media.snapshot(302).unwrap().counters["rtp_rx_dropped"],0);
    assert_eq!(rx.try_recv().unwrap(),MediaEvent::FirstPhonePacket);
    media.stop(302).unwrap();

    let c1=fake();let c2=fake();let info_caller=info(&c1,Some(&c2));
    let (tx2,_rx2)=mpsc::unbounded_channel();
    media.start(303,&info_caller,CallRole::Caller,options(false,true),tx2).unwrap();
    media.send_init(303).unwrap();
    let (ic1,client2)=next(&c1,|p|p.len()>31&&p[..2]==[1,0x7e]);
    let (ic2,_)=next(&c2,|p|p.len()>31&&p[..2]==[1,0x7e]);
    accept(&c1,&ic1,client2,[3;4]);next(&c1,|p|p.len()==45);
    accept(&c2,&ic2,client2,[4;4]);next(&c2,|p|p.len()==45);

    let mut crypto2=Srtp::new(info_caller.srtp_key.as_ref().unwrap()).unwrap();
    let high_rtp2=wire::rtp(500,160000,0x22222222,&[0xf8,0xff,0xfe],true,0);
    let mut high_pkt2=vec![4];high_pkt2.extend(crypto2.protect(&high_rtp2).unwrap());
    c2.send_to(&high_pkt2,client2).unwrap();
    wait_until(||media.snapshot(303).unwrap().counters["relays"][1]["rx_total"]==2);

    phone(&c1,client2,&info_caller,false);
    wait_until(||media.snapshot(303).unwrap().counters["rtp_rx"]==1);
    assert_eq!(media.snapshot(303).unwrap().counters["relay_selected"],0);
    assert_eq!(media.snapshot(303).unwrap().counters["rtp_rx_dropped"],0);
    media.stop(303).unwrap();
}

#[tokio::test]
async fn speaker_url_enforces_loopback_and_blocks_cloud_metadata() {
    let relay_off=fake();let info_off=info(&relay_off,None);
    let cfg_off=UdpConfig {allow_loopback:false,allow_loopback_relays:true,..config()};
    let media_off=UdpMedia::new(cfg_off);let (tx1,_)=mpsc::unbounded_channel();
    media_off.start(304,&info_off,CallRole::Caller,options(false,false),tx1).unwrap();
    for bad in [
        "http://127.0.0.1:9999/spk",
        "http://localhost:9999/spk",
        "http://169.254.169.254/latest/meta-data",
        "http://metadata.google.internal/computeMetadata",
        "rtsp://127.0.0.1:554/spk",
    ] {
        assert_eq!(
            media_off.control(304,&MediaCommand {action:"start".into(),target:"speaker".into(),settings:json!({"speaker_url":bad})}).err(),
            Some(MediaError::Control),
            "{bad}"
        );
    }
    media_off.stop(304).unwrap();

    let relay_on=fake();let info_on=info(&relay_on,None);
    let cfg_on=UdpConfig {allow_loopback:true,allow_loopback_relays:true,..config()};
    let media_on=UdpMedia::new(cfg_on);let (tx2,_)=mpsc::unbounded_channel();
    media_on.start(305,&info_on,CallRole::Caller,options(false,false),tx2).unwrap();
    for bad in [
        "http://169.254.169.254/latest/meta-data",
        "http://metadata.google.internal/computeMetadata",
        "rtsp://127.0.0.1:554/spk",
    ] {
        assert_eq!(
            media_on.control(305,&MediaCommand {action:"start".into(),target:"speaker".into(),settings:json!({"speaker_url":bad})}).err(),
            Some(MediaError::Control),
            "{bad}"
        );
    }
    assert!(media_on.control(305,&MediaCommand {action:"start".into(),target:"speaker".into(),settings:json!({"speaker_url":"http://127.0.0.1:9999/spk"})}).is_ok());
    media_on.stop(305).unwrap();
}

#[test]
fn wrong_ssrc_and_wrong_srtp_key_increment_distinct_rx_failure_counters() {
    let relay = fake();
    let mut info = info(&relay, None);
    let key_a = info.srtp_key.clone().unwrap();
    info.local_session = Some(0x11111111);
    info.peer_session = Some(0x22222222);
    info.srtp_key = Some(key_a.clone());
    let mut key_b = key_a.clone();
    key_b[0] ^= 0xff;
    let media = UdpMedia::new(config());
    let (tx, _rx) = mpsc::unbounded_channel();
    media.start(306, &info, CallRole::Callee, options(false, false), tx).unwrap();
    media.send_init(306).unwrap();
    let (init, client) = next(&relay, |p| p.len() > 31 && p[..2] == [1, 0x7e]);
    accept(&relay, &init, client, [7; 4]);
    next(&relay, |p| p.len() == 45);

    phone(&relay, client, &info, true);
    wait_until(|| media.snapshot(306).unwrap().counters["rx_total"].as_u64().unwrap_or(0) >= 2);
    assert_eq!(media.snapshot(306).unwrap().counters["rtp_rx_ssrc_mismatch"], 0);
    assert_eq!(media.snapshot(306).unwrap().counters["rtp_rx"], 0);

    let mut crypto_a = Srtp::new(&key_a).unwrap();
    let wrong_ssrc = wire::rtp(1, 320, 0x33333333, &[0xf8, 0xff, 0xfe], true, 0);
    let mut wrong_ssrc_pkt = vec![4];
    wrong_ssrc_pkt.extend(crypto_a.protect(&wrong_ssrc).unwrap());
    relay.send_to(&wrong_ssrc_pkt, client).unwrap();
    wait_until(|| media.snapshot(306).unwrap().counters["rtp_rx_ssrc_mismatch"] == 1);
    assert_eq!(media.snapshot(306).unwrap().counters["rtp_rx"], 0);

    let mut crypto_b = Srtp::new(&key_b).unwrap();
    let bad_key_audio = wire::rtp(2, 640, 0x22222222, &[0xf8, 0xff, 0xfe], true, 0);
    let mut bad_key_audio_pkt = vec![4];
    bad_key_audio_pkt.extend(crypto_b.protect(&bad_key_audio).unwrap());
    relay.send_to(&bad_key_audio_pkt, client).unwrap();
    wait_until(|| media.snapshot(306).unwrap().counters["rtp_rx_srtp_fail"] == 1);
    let counters = media.snapshot(306).unwrap().counters;
    assert_eq!(counters["rtp_rx_dropped"], 1);
    assert_eq!(counters["rtp_rx"], 0);

    let bad_key_video = wire::video_rtp(1, 9000, 0x22222222, &[0x41, 1], true, true, 0);
    let mut bad_key_video_pkt = vec![14];
    bad_key_video_pkt.extend(crypto_b.protect(&bad_key_video).unwrap());
    relay.send_to(&bad_key_video_pkt, client).unwrap();
    wait_until(|| media.snapshot(306).unwrap().counters["video_bad"] == 1);
    let counters = media.snapshot(306).unwrap().counters;
    assert_eq!(counters["video_rx"], 0);
    assert_eq!(counters["rtp_rx"], 0);

    media.stop(306).unwrap();
}

// ---- Tài nguyên (B-cuocgoi): phiên media phải trả socket/task/luồng khi kết thúc; phiên mồ côi bị dọn ----

#[test]
fn orphaned_finished_worker_session_is_reaped_by_the_next_start_instead_of_blocking_calls() {
    let a=fake();let info=info(&a,None);let mut cfg=config();cfg.dead_media=Duration::from_millis(80);let media=UdpMedia::new(cfg);
    let (tx,mut rx)=mpsc::unbounded_channel();
    media.start(31,&info,CallRole::Callee,options(true,false),tx).unwrap();media.send_init(31).unwrap();
    let (init,client)=next(&a,|p|p.len()>31&&p[1]==0x7e);accept(&a,&init,client,[1;4]);
    media.mark_answered(31);
    wait_until(||rx.try_recv().is_ok_and(|e|e==MediaEvent::MediaLost));
    // Không ai gọi stop(31): luồng worker tự thoát, phiên vẫn nằm trong khe.
    wait_until(||media.session.lock().unwrap().as_ref().is_some_and(|s|s.worker.is_finished()));
    let (tx2,_rx2)=mpsc::unbounded_channel();
    media.start(32,&info,CallRole::Callee,options(true,false),tx2).expect("phiên mồ côi phải được dọn khi bắt đầu cuộc gọi kế tiếp");
    assert!(media.snapshot(31).is_none());
    assert!(media.snapshot(32).is_some());
    media.stop(32).unwrap();
    assert!(media.session.lock().unwrap().is_none());
}

#[tokio::test]
async fn start_and_stop_many_calls_release_socket_tasks_and_shared_state() {
    for id in 40..52u32 {
        let relay=fake();let info=info(&relay,None);let media=UdpMedia::new(config());
        let (tx,_rx)=mpsc::unbounded_channel();
        media.start(id,&info,CallRole::Caller,options(false,false),tx).unwrap();
        let (weak,port)={let slot=media.session.lock().unwrap();let shared=&slot.as_ref().unwrap().shared;(Arc::downgrade(shared),shared.local_socket.port())};
        media.control(id,&MediaCommand {action:"start".into(),target:"mic".into(),settings:json!({"mic_url":"test"})}).unwrap();
        tokio::time::sleep(Duration::from_millis(30)).await;   // task mic chạy và nạp khung
        assert!(weak.upgrade().is_some(),"đang gọi thì trạng thái dùng chung còn sống");
        media.stop(id).unwrap();
        tokio::time::sleep(Duration::from_millis(30)).await;   // runtime dọn các task đã bị abort
        assert!(weak.upgrade().is_none(),"sau stop không task/luồng nào còn giữ Shared (task mic bị abort, worker đã join)");
        let rebound=UdpSocket::bind(("0.0.0.0",port));
        assert!(rebound.is_ok(),"cổng UDP của cuộc gọi phải được trả lại sau stop: {rebound:?}");
    }
}

#[test]
fn video_pacing_budget_and_schedule_spread_large_frames_within_cap() {
    assert_eq!(pacing_budget(1, 15.0), Duration::ZERO);
    assert_eq!(pacing_budget(3, 15.0), Duration::from_millis(4));
    assert_eq!(pacing_budget(192, 25.0), Duration::from_millis(36));
    assert_eq!(pacing_budget(192, 5.0), Duration::from_millis(100));
    assert_eq!(pacing_budget(192, f64::NAN), Duration::from_millis(60));
    assert_eq!(pacing_budget(192, 0.0), Duration::from_millis(100));

    let budget = Duration::from_millis(36);
    assert_eq!(paced_target_sent(0, Duration::ZERO, budget), 0);
    assert_eq!(paced_target_sent(192, Duration::ZERO, budget), 1);
    let mid = paced_target_sent(192, Duration::from_millis(18), budget);
    assert!((95..=97).contains(&mid), "unexpected midpoint count: {mid}");
    assert_eq!(paced_target_sent(192, budget, budget), 192);
    assert_eq!(paced_target_sent(192, budget + Duration::from_millis(10), budget), 192);

    let mut prev = 0usize;
    for ms in 0..=40u64 {
        let target = paced_target_sent(192, Duration::from_millis(ms), budget);
        assert!(target >= prev && target <= 192);
        prev = target;
    }
    assert_eq!(prev, 192);
}

#[test]
fn large_200kb_keyframe_is_paced_over_time_and_tracks_keyframes_and_rtcp_feedback() {
    let relay = fake();
    let info = info(&relay, None);
    let media = UdpMedia::new(config());
    let (tx, mut events) = mpsc::unbounded_channel();
    let call_id = 307u32;
    media.start(call_id, &info, CallRole::Caller, options(false, false), tx).unwrap();
    media.send_init(call_id).unwrap();
    let (init, client) = next(&relay, |p| p.len() > 31 && p[..2] == [1, 0x7e]);
    accept(&relay, &init, client, [7; 4]);
    next(&relay, |p| p.len() == 45);

    let source_info = VideoSourceInfo {
        passthrough: true,
        width: 1920,
        height: 1080,
        fps: 25,
        kbps: Some(3400),
        level: 0,
        restarts: 0,
        pli_restarts: 0,
        reason: None,
        target_level: None,
        target_kbps: None,
        target_fps: None,
        target_tier: None,
    };
    let (video_tx, active_gen) = media
        .with(call_id, |s| {
            s.video_generation.store(1, Ordering::Release);
            let active_gen = s.video_generation.load(Ordering::Acquire);
            *s.video_source_info.lock().unwrap() = Some((active_gen, source_info));
            s.video_active.store(true, Ordering::Release);
            Ok((s.video_tx.clone(), active_gen))
        })
        .unwrap();

    let mut annexb = Vec::with_capacity(204_800);
    annexb.extend_from_slice(&[0x00, 0x00, 0x00, 0x01, 0x67, 0x42, 0x00, 0x2a]);
    annexb.extend_from_slice(&[0x00, 0x00, 0x00, 0x01, 0x68, 0xce, 0x3c, 0x80]);
    annexb.extend_from_slice(&[0x00, 0x00, 0x00, 0x01, 0x65]);
    annexb.resize(204_800, 0x55);

    video_tx
        .try_send(video::VideoFrame {
            bytes: annexb,
            key: true,
            generation: active_gen,
        })
        .unwrap();

    let mut crypto = Srtp::new(info.srtp_key.as_ref().unwrap()).unwrap();
    let mut seq: Option<u16> = None;
    let mut timestamp: Option<[u8; 4]> = None;
    let mut times = Vec::with_capacity(192);

    for idx in 0..192usize {
        let (packet, _) = next(&relay, |p| !p.is_empty() && p[0] == 0x0d);
        let received_at = Instant::now();
        assert_eq!(&packet[1..5], &[7; 4]);
        let rtp = crypto.unprotect(&packet[5..]).unwrap();
        assert_eq!(rtp[1] & 127, 98);
        assert_eq!(rtp[1] & 128 != 0, idx == 191);
        assert_eq!(&rtp[8..12], &0x11111111u32.to_be_bytes());
        let cur_seq = u16::from_be_bytes([rtp[2], rtp[3]]);
        if let Some(prev_seq) = seq {
            assert_eq!(cur_seq, prev_seq.wrapping_add(1));
        }
        seq = Some(cur_seq);
        let ts_bytes: [u8; 4] = rtp[4..8].try_into().unwrap();
        assert_eq!(ts_bytes, *timestamp.get_or_insert(ts_bytes));
        let payload = wire::rtp_payload(&rtp).unwrap();
        assert_eq!(payload[0], 0x1c);
        let expected_fu_header = if idx == 0 {
            0x80
        } else if idx == 191 {
            0x40
        } else {
            0x00
        };
        assert_eq!(payload[1], expected_fu_header);
        times.push(received_at);
    }

    let spread = times[191].duration_since(times[0]);
    assert!(spread >= Duration::from_millis(20), "spread too short: {spread:?}");
    assert!(spread < Duration::from_secs(1), "spread too long: {spread:?}");

    wait_until(|| {
        let c = media.snapshot(call_id).unwrap().counters;
        c["video_keyframes_tx"] == 1 && c["video_mode"] == "passthrough"
    });
    let counters = media.snapshot(call_id).unwrap().counters;
    assert_eq!(counters["video_tx"], 192);
    assert_eq!(counters["video_frames_tx"], 1);
    assert_eq!(counters["video_keyframes_tx"], 1);
    assert_eq!(counters["video_mode"], "passthrough");
    assert_eq!(counters["video_w"], 1920);
    assert_eq!(counters["video_h"], 1080);
    assert_eq!(counters["video_fps"], 25);
    assert_eq!(counters["video_kbps"], 3400);
    assert_eq!(counters["video_level"], 0);
    assert_eq!(counters["video_restarts"], 0);
    assert_eq!(counters["video_pli_restarts"], 0);

    let mut rtcp = wire::video_rr(0x22222222, 0x11111111, [7; 4], 42, 0);
    rtcp[17] = 13;
    rtcp[25..29].copy_from_slice(&3600u32.to_be_bytes());
    let pli = wire::video_pli(0x22222222, 0x11111111, [7; 4]);
    rtcp.extend_from_slice(&pli[13..]);
    rtcp.extend_from_slice(&[0x81, 205, 0, 2]);
    rtcp.extend_from_slice(&0x22222222u32.to_be_bytes());
    rtcp.extend_from_slice(&0x11111111u32.to_be_bytes());
    relay.send_to(&rtcp, client).unwrap();

    wait_until(|| {
        let c = media.snapshot(call_id).unwrap().counters;
        c["video_rtcp_blocks"] == 1
            && c["video_rtcp_loss"] == 13
            && c["video_rtcp_jitter"] == 3600
            && c["video_rtcp_pli"] == 1
            && c["video_rtcp_nack"] == 1
    });

    let mut seen_video_source = false;
    wait_until(|| {
        while let Ok(ev) = events.try_recv() {
            if let MediaEvent::VideoSource { info: ev_info, .. } = ev {
                if ev_info == source_info {
                    seen_video_source = true;
                }
            }
        }
        seen_video_source
    });

    media.stop(call_id).unwrap();
}

#[test]
fn peer_video_skips_ffmpeg_without_viewers_and_toggles_on_subscribe_drop() {
    let call_id = 307u32;
    let relay = fake();
    let info = info(&relay, None);
    let media = UdpMedia::new(config());
    let (tx, mut events) = mpsc::unbounded_channel();
    media.start(call_id, &info, CallRole::Callee, options(false, false), tx).unwrap();
    media.send_init(call_id).unwrap();
    let (init, client) = next(&relay, |p| p.len() > 31 && p[1] == 0x7e);
    accept(&relay, &init, client, [7; 4]);
    next(&relay, |p| p.len() == 45);
    phone(&relay, client, &info, false);
    wait_until(|| media.snapshot(call_id).unwrap().counters["rtp_rx"] == 1);

    let mut crypto = info.srtp_key.as_deref().and_then(Srtp::new);
    let mut seq = 1u16;
    let mut next_ts_idx = 1u32;
    let mut send_synthetic = || -> usize {
        let frames = video::synthetic_frames();
        let count = frames.len();
        for frame in frames {
            let ts = next_ts_idx * 9000;
            next_ts_idx += 1;
            if frame.len() <= 1200 {
                relay
                    .send_to(&video_packet(seq, ts, &frame, true, 0x22222222, &mut crypto), client)
                    .unwrap();
                seq = seq.wrapping_add(1);
            } else {
                let parts: Vec<_> = frame.chunks(500).collect();
                for (i, part) in parts.iter().enumerate() {
                    let flag = if i == 0 {
                        0x80
                    } else if i + 1 == parts.len() {
                        0x40
                    } else {
                        0
                    };
                    let mut payload = vec![0x1c, flag];
                    payload.extend_from_slice(part);
                    relay
                        .send_to(
                            &video_packet(seq, ts, &payload, i + 1 == parts.len(), 0x22222222, &mut crypto),
                            client,
                        )
                        .unwrap();
                    seq = seq.wrapping_add(1);
                }
            }
        }
        count
    };
    send_synthetic();

    wait_until(|| {
        media
            .snapshot(call_id)
            .unwrap()
            .peer_video
            .as_ref()
            .is_some_and(|pv| pv["frames"].as_u64().unwrap_or(0) >= 4)
    });
    thread::sleep(Duration::from_millis(150));
    let state = media.snapshot(call_id).unwrap();
    assert_eq!(state.video_viewers, 0);
    assert_eq!(media.video_decoder_stats(call_id), Some((0, 0)));
    while let Ok(ev) = events.try_recv() {
        assert!(!matches!(ev, MediaEvent::VideoDecode { .. }), "unexpected {ev:?}");
    }

    let token = state.video_token.unwrap();
    let viewer = media.subscribe_video(&token).unwrap();
    assert_eq!(media.snapshot(call_id).unwrap().video_viewers, 1);

    let decode_start = Instant::now();
    while !(media
        .video_decoder_stats(call_id)
        .is_some_and(|(active, spawns)| active == 1 && spawns >= 1)
        && viewer.borrow().is_some())
    {
        assert!(decode_start.elapsed() < Duration::from_secs(5), "decoder did not start for viewer");
        thread::sleep(Duration::from_millis(10));
    }
    let mut saw_on = false;
    while let Ok(ev) = events.try_recv() {
        if ev == (MediaEvent::VideoDecode { on: true, viewers: 1, reason: "nguoi_xem" }) {
            saw_on = true;
        }
    }
    assert!(saw_on);
    let (initial_pli, _) = next(&relay, |p| p[0] == 15 && p.windows(2).any(|b| b == [0x81, 206]));
    assert_eq!(initial_pli, wire::video_pli(0x11111111, 0x22222222, [7; 4]));

    drop(viewer);
    assert_eq!(media.snapshot(call_id).unwrap().video_viewers, 0);
    let stop_start = Instant::now();
    while !media
        .video_decoder_stats(call_id)
        .is_some_and(|(active, _)| active == 0)
    {
        assert!(stop_start.elapsed() < Duration::from_secs(3), "decoder did not stop after viewer drop");
        thread::sleep(Duration::from_millis(10));
    }
    let mut saw_off = false;
    wait_until(|| {
        while let Ok(ev) = events.try_recv() {
            if ev == (MediaEvent::VideoDecode { on: false, viewers: 0, reason: "het_nguoi_xem" }) {
                saw_off = true;
            }
        }
        saw_off
    });
    wait_until(|| media.video_decoder_stats(call_id).is_some_and(|(active, _)| active == 0));
    while events.try_recv().is_ok() {}
    let shared = media.session.lock().unwrap().as_ref().unwrap().shared.clone();
    let gop_before = shared.pictures.gop_pushed.load(Ordering::Acquire);
    let fresh_count = send_synthetic();
    wait_until(|| {
        shared.pictures.gop_pushed.load(Ordering::Acquire) >= gop_before + fresh_count as u64
    });
    let before_spawns = media.video_decoder_stats(call_id).unwrap().1;
    // Bỏ các cờ PLI cũ và bật decoder trực tiếp: không đi qua subscribe_video (vốn tự đặt keyframe).
    shared.keyframe.store(false, Ordering::Release);
    shared.pictures.want_pli.store(false, Ordering::Release);
    let before = media.snapshot(call_id).unwrap().counters["video_pli_tx"].as_u64().unwrap();
    let resumed = shared.pictures.subscribe().unwrap();
    assert!(!shared.keyframe.load(Ordering::Acquire));
    let mut saw_resumed_on = false;
    let resume_start = Instant::now();
    loop {
        while let Ok(ev) = events.try_recv() {
            if ev == (MediaEvent::VideoDecode { on: true, viewers: 1, reason: "nguoi_xem" }) {
                saw_resumed_on = true;
            }
        }
        if saw_resumed_on
            && media
                .video_decoder_stats(call_id)
                .is_some_and(|(active, spawns)| active == 1 && spawns > before_spawns)
        {
            break;
        }
        assert!(
            resume_start.elapsed() < Duration::from_secs(5),
            "decoder did not resume from cached GOP"
        );
        thread::sleep(Duration::from_millis(10));
    }
    // Bộ đếm chỉ tăng sau khi gửi PLI thành công; không lấy mẫu cờ want_pli
    // vì worker có thể swap cờ về false giữa hai lần đọc của test.
    let start = Instant::now();
    while media.snapshot(call_id).unwrap().counters["video_pli_tx"].as_u64().unwrap() <= before {
        assert!(start.elapsed() < Duration::from_secs(3), "resume must send PLI even with cached GOP");
        thread::sleep(Duration::from_millis(10));
    }
    let (pli, _) = next(&relay, |p| p[0] == 15 && p.windows(2).any(|b| b == [0x81, 206]));
    assert_eq!(pli, wire::video_pli(0x11111111, 0x22222222, [7; 4]));
    drop(resumed);
    media.stop(call_id).unwrap();
}

#[test]
fn video_bad_packets_are_reported_without_any_valid_video_rx() {
    let call_id = 2913;
    let relay = fake();
    let info = info(&relay, None);
    let media = UdpMedia::new(config());
    let (tx, mut events) = mpsc::unbounded_channel();
    media.start(call_id, &info, CallRole::Callee, options(false, false), tx).unwrap();
    media.send_init(call_id).unwrap();
    let (init, client) = next(&relay, |p| p.len() > 31 && p[1] == 0x7e);
    accept(&relay, &init, client, [7; 4]);
    next(&relay, |p| p.len() == 45);

    let mut rtp = wire::rtp(1, 9000, 0x22222222, &[0xf8, 0xff, 0xfe], true, 0);
    rtp[1] = 0x80 | 96; // Hợp lệ về RTP/SRTP nhưng payload type không phải video đã thương lượng.
    let mut crypto = Srtp::new(info.srtp_key.as_ref().unwrap()).unwrap();
    let mut packet = vec![14];
    packet.extend(crypto.protect(&rtp).unwrap());
    relay.send_to(&packet, client).unwrap();

    wait_until(|| media.snapshot(call_id).unwrap().counters["video_bad"] == 1);
    let report_start = Instant::now();
    loop {
        if let Ok(MediaEvent::VideoReceive { packets, bad, .. }) = events.try_recv() {
            assert_eq!(packets, 0);
            assert_eq!(bad, 1);
            break;
        }
        assert!(report_start.elapsed() < Duration::from_secs(2), "missing receive report for rejected video packet");
        thread::sleep(Duration::from_millis(10));
    }
    media.stop(call_id).unwrap();
}

#[test]
fn peer_camera_on_reports_video_receive_with_zero_packets_and_bad() {
    let call_id = 2914;
    let relay = fake();
    let info = info(&relay, None);
    let media = UdpMedia::new(config());
    let (tx, mut events) = mpsc::unbounded_channel();
    media.start(call_id, &info, CallRole::Callee, options(false, false), tx).unwrap();
    media.send_init(call_id).unwrap();
    let (init, client) = next(&relay, |p| p.len() > 31 && p[1] == 0x7e);
    accept(&relay, &init, client, [7; 4]);
    next(&relay, |p| p.len() == 45);
    assert!(!media.session.lock().unwrap().as_ref().unwrap().shared.video_active.load(Ordering::Acquire));

    let mut peer = wire::camera(0x22222222, [7; 4], true);
    peer[0] = 2;
    relay.send_to(&peer, client).unwrap();

    let mut saw_peer_video = false;
    let mut saw_video_receive = false;
    let report_start = Instant::now();
    while !(saw_peer_video && saw_video_receive) {
        while let Ok(ev) = events.try_recv() {
            match ev {
                MediaEvent::PeerVideo { enabled: true } => saw_peer_video = true,
                MediaEvent::VideoReceive { packets, bad, .. } => {
                    assert_eq!(packets, 0);
                    assert_eq!(bad, 0);
                    saw_video_receive = true;
                }
                _ => {}
            }
        }
        assert!(
            report_start.elapsed() < Duration::from_secs(2),
            "missing PeerVideo or VideoReceive report (peer_video={saw_peer_video}, video_receive={saw_video_receive})"
        );
        thread::sleep(Duration::from_millis(10));
    }
    media.stop(call_id).unwrap();
}

#[test]
fn incoming_init_backups_three_initializes_four_but_keeps_event_relay_selected() {
    // P0-1/P0-5 (port tu nhanh cuu, khong kem vong cuu): init som chinh + toi da 3 backup;
    // ACK cua backup den truoc chinh van khong gianh relay_selected cua event.
    let sockets:Vec<_>=(0..5).map(|_|fake()).collect();
    let mut relay=info(&sockets[0],None);
    relay.backup_relays=sockets.iter().skip(1).map(|s|RelayEndpoint {
        rtp_address:s.local_addr().unwrap().to_string(),rtcp_address:s.local_addr().unwrap().to_string()
    }).collect();
    let media=UdpMedia::new(UdpConfig {incoming_init_backups:3,..config()});let (tx,_)=mpsc::unbounded_channel();
    media.start(2911,&relay,CallRole::Callee,options(true,false),tx).unwrap();media.send_init(2911).unwrap();
    let mut initial=Vec::new();
    for s in sockets.iter().take(4) {initial.push(next(s,|p|p.len()>31&&p[..2]==[1,0x7e]));}
    // ACK backup trước chính vẫn không thay relay_selected của event.
    for i in (0..4).rev(){accept(&sockets[i],&initial[i].0,initial[i].1,[i as u8+1;4]);}
    wait_until(||media.diagnostics(2911).unwrap()["relays"][0]["joined"]==true);
    let diag=media.diagnostics(2911).unwrap();assert_eq!(diag["setup_init_tx"],4);assert_eq!(diag["relay_selected"],0);
    assert_eq!(diag["relays"][4]["probe_tx"],0);media.stop(2911).unwrap();
}

#[test]
fn incoming_init_backups_zero_keeps_single_init() {
    let a=fake();let b=fake();let relay=info(&a,Some(&b));let media=UdpMedia::new(config());let (tx,_)=mpsc::unbounded_channel();
    media.start(2912,&relay,CallRole::Callee,options(true,false),tx).unwrap();media.send_init(2912).unwrap();
    next(&a,|p|p.len()>31&&p[..2]==[1,0x7e]);
    let diag=media.diagnostics(2912).unwrap();assert_eq!(diag["setup_init_tx"],1);assert_eq!(diag["relays"][1]["probe_tx"],0);
    media.stop(2912).unwrap();
}

#[test]
fn incoming_init_count_caps_early_backups_at_three() {
    // P0-1/P0-5: cuoc goi den init som chinh + toi da 3 backup; caller hoac init_all thi init het.
    assert_eq!(incoming_init_count(5, false, false, 3), 4);
    assert_eq!(incoming_init_count(5, false, false, 0), 1);
    assert_eq!(incoming_init_count(2, false, false, 3), 2);
    assert_eq!(incoming_init_count(5, true, false, 0), 5);
    assert_eq!(incoming_init_count(5, false, true, 0), 5);
}

#[test]
fn srtp_auto_plain_needs_ten_valid_candidates_on_one_ssrc() {
    let mut probe = SrtpAutoProbe::new(true);
    for n in 1..10 { assert!(!probe.observe_plain(true, 77), "committed at {n}"); }
    assert!(probe.observe_plain(true, 77));
    assert_eq!(probe.packets, 10);
}

#[test]
fn srtp_auto_plain_keeps_srtp_after_authenticated_packet() {
    let mut probe = SrtpAutoProbe::new(true);
    for _ in 0..9 { assert!(!probe.observe_plain(true, 77)); }
    probe.authenticated();
    for _ in 0..10 { assert!(!probe.observe_plain(true, 77)); }
    assert!(probe.authenticated);
}

#[test]
fn srtp_auto_plain_is_disabled_for_explicit_mode() {
    let mut probe = SrtpAutoProbe::new(false);
    for _ in 0..12 { assert!(!probe.observe_plain(true, 77)); }
    assert_eq!(probe.packets, 0);
}

#[test]
fn srtp_auto_plain_restarts_count_when_ssrc_changes() {
    let mut probe = SrtpAutoProbe::new(true);
    for _ in 0..9 { assert!(!probe.observe_plain(true, 77)); }
    assert!(!probe.observe_plain(true, 88));
    for _ in 0..8 { assert!(!probe.observe_plain(true, 88)); }
    assert!(probe.observe_plain(true, 88));
}

fn auto_probe_opus_payload() -> Vec<u8> {
    let mut encoder = opus::Encoder::new(16000, opus::Channels::Mono, opus::Application::Voip).unwrap();
    let samples: Vec<i16> = (0..320).map(|i| ((i * 997 % 20000) - 10000) as i16).collect();
    let mut encoded = [0u8;1275];
    let len = encoder.encode(&samples, &mut encoded).unwrap();
    assert!(len >= 10, "probe must reach SRTP tag validation");
    let mut decoder = opus::Decoder::new(16000, opus::Channels::Mono).unwrap();
    assert!(decoder.decode(&encoded[..len], &mut [0i16;1920], false).unwrap() > 0);
    encoded[..len].to_vec()
}

#[test]
fn ten_valid_plain_opus_packets_commit_incoming_call_to_plain_rtp() {
    for (pt, skip_allocation) in [(112u8, false), (113, false), (113, true)] {
        let relay = fake();
        let allocated = if skip_allocation { RelayInfo::default() } else { info(&relay, None) };
        let offer = json!({"act":"request", "session":URL_SAFE_NO_PAD.encode([42;115]),
            "uidTo":0x11111111u32, "uidFrom":0x22222222u32,
            "rtpAddress":relay.local_addr().unwrap().to_string(),
            "codec":r#"[{"name":"opus/16000/1","payload":112,"frmPtime":20}]"#});
        let mut info = super::super::relay::incoming(&offer, &allocated);
        info.codec = super::super::relay::negotiate_codec_with(offer["codec"].as_str().unwrap(), None).unwrap();
        assert!(info.srtp_auto_plain);
        assert!(info.codec.contains("112"));
        let media = UdpMedia::new(config());
        let (tx, mut rx) = mpsc::unbounded_channel();
        media.start(4120, &info, CallRole::Callee, options(false, false), tx).unwrap();
        media.send_init(4120).unwrap();
        let (init, client) = next(&relay, |p| p.len()>31 && p[..2]==[1,0x7e]);
        accept(&relay, &init, client, [7;4]);
        next(&relay, |p| p.len()==45);
        let encoded = auto_probe_opus_payload();
        for seq in 1..=10u16 {
            let mut rtp = wire::rtp(seq, u32::from(seq) * 320, 0x22222222, &encoded, true, 0);
            rtp[1] = pt;
            assert_eq!(Srtp::new(info.srtp_key.as_ref().unwrap()).unwrap().diagnose_fail(&rtp).as_str(), "tag");
            let mut packet = vec![4];
            packet.extend(rtp);
            relay.send_to(&packet, client).unwrap();
            if seq < 10 {
                wait_until(|| media.snapshot(4120).unwrap().counters["rtp_rx_srtp_fail"] == u64::from(seq));
                assert_eq!(media.snapshot(4120).unwrap().counters["rtp_rx"], 0);
                assert!(media.snapshot(4120).unwrap().srtp_wired);
            }
        }
        wait_until(|| media.snapshot(4120).unwrap().counters["rtp_rx"] == 1);
        let deadline = Instant::now()+Duration::from_secs(1);
        let mut committed = false;
        while Instant::now()<deadline {
            if let Ok(event)=rx.try_recv() {
                if matches!(event, MediaEvent::SrtpAuto { result:"plain", packets:10 }) { committed=true;break; }
            }
            thread::sleep(Duration::from_millis(5));
        }
        assert!(committed);
        assert_eq!(media.snapshot(4120).unwrap().counters["rtp_rx_srtp_fail"], 9);
        let (out, _) = next(&relay, |p| p[0]==3 && wire::rtp_header(&p[5..]) == Some(12));
        assert_eq!(wire::rtp_header(&out[5..]), Some(12));
        let mut old_srtp_rx = Srtp::new(info.srtp_key.as_ref().unwrap()).unwrap();
        assert!(old_srtp_rx.unprotect(&out[5..]).is_none(), "audio TX remains plain after commit");
        media.stop(4120).unwrap();
    }
}

#[test]
fn authenticated_video_before_plain_audio_locks_srtp_for_the_call() {
    let relay = fake();
    let mut info = info(&relay, None);
    info.srtp_auto_plain = true;
    info.codec = r#"[{"name":"opus/16000/1","payload":112,"frmPtime":20}]"#.into();
    let media = UdpMedia::new(config());
    let (tx, mut rx) = mpsc::unbounded_channel();
    media.start(4121, &info, CallRole::Callee, options(false, false), tx).unwrap();
    media.send_init(4121).unwrap();
    let (init, client) = next(&relay, |p| p.len()>31 && p[..2]==[1,0x7e]);
    accept(&relay, &init, client, [7;4]);
    next(&relay, |p| p.len()==45);
    let mut video_crypto = Srtp::new(info.srtp_key.as_ref().unwrap());
    // An authenticated RTP video packet is sufficient; no decoder/FFmpeg needed.
    relay.send_to(&video_packet(1, 3000, &[0x09,0x10], true, 0x33333333, &mut video_crypto), client).unwrap();
    wait_until(|| media.snapshot(4121).unwrap().counters["video_rx"] == 1);
    let payload = auto_probe_opus_payload();
    for seq in 1..=10u16 {
        let mut packet = vec![4];
        packet.extend(wire::rtp(seq, u32::from(seq)*320, 0x22222222, &payload, true, 0));
        relay.send_to(&packet, client).unwrap();
        wait_until(|| media.snapshot(4121).unwrap().counters["rtp_rx_srtp_fail"] == u64::from(seq));
    }
    assert_eq!(media.snapshot(4121).unwrap().counters["rtp_rx"], 0);
    assert!(media.snapshot(4121).unwrap().srtp_wired);
    while let Ok(event) = rx.try_recv() { assert!(!matches!(event, MediaEvent::SrtpAuto { .. })); }
    phone(&relay, client, &info, false);
    wait_until(|| media.snapshot(4121).unwrap().counters["rtp_rx"] == 1);
    let (out, _) = next(&relay, |p| p[0]==3);
    assert!(Srtp::new(info.srtp_key.as_ref().unwrap()).unwrap().unprotect(&out[5..]).is_some());
    media.stop(4121).unwrap();
}

#[test]
fn incoming_plain_offer_receives_plain_and_transmits_plain() {
    let relay = fake();
    let allocated = info(&relay, None);
    let offer = json!({"srtpMode":0});
    let info = super::super::relay::incoming(&offer, &allocated);
    assert!(info.srtp_key.is_none());
    let media = UdpMedia::new(config());
    let (tx, _rx) = mpsc::unbounded_channel();
    media.start(410, &info, CallRole::Callee, options(false, false), tx).unwrap();
    media.send_init(410).unwrap();
    let (init, client) = next(&relay, |p| p.len()>31 && p[..2]==[1,0x7e]);
    accept(&relay, &init, client, [7;4]);
    next(&relay, |p| p.len()==45);
    let rtp = wire::rtp(1, 320, 0x22222222, &[0xf8,0xff,0xfe], true, 0);
    let mut packet = vec![4];
    packet.extend(&rtp);
    relay.send_to(&packet, client).unwrap();
    wait_until(|| media.snapshot(410).unwrap().counters["rtp_rx"] == 1);
    assert_eq!(media.snapshot(410).unwrap().counters["rtp_rx_srtp_fail"], 0);
    let (out, _) = next(&relay, |p| p[0]==3);
    let header = wire::rtp_header(&out[5..]).unwrap();
    let mut decoder = opus::Decoder::new(16000, opus::Channels::Mono).unwrap();
    assert!(decoder.decode(&out[5+header..], &mut [0i16;1920], false).unwrap()>0);
    media.stop(410).unwrap();
}

#[test]
fn srtp_bad_tag_never_falls_back_to_plain_opus() {
    let relay = fake();
    let info = info(&relay, None);
    let media = UdpMedia::new(config());
    let (tx, _rx) = mpsc::unbounded_channel();
    media.start(411, &info, CallRole::Callee, options(false, false), tx).unwrap();
    media.send_init(411).unwrap();
    let (init, client) = next(&relay, |p| p.len()>31 && p[..2]==[1,0x7e]);
    accept(&relay, &init, client, [7;4]);
    next(&relay, |p| p.len()==45);
    // Valid Opus in an unprotected RTP packet must still fail in SRTP mode.
    let mut packet = vec![4];
    packet.extend(wire::rtp(1, 320, 0x22222222, &[0xf8,0xff,0xfe], true, 0));
    relay.send_to(&packet, client).unwrap();
    wait_until(|| media.snapshot(411).unwrap().counters["rtp_rx_srtp_fail"] == 1);
    let mut crypto = Srtp::new(info.srtp_key.as_ref().unwrap()).unwrap();
    let mut sealed = crypto.protect(&wire::rtp(2, 640, 0x22222222, &[0xf8,0xff,0xfe], true, 0)).unwrap();
    *sealed.last_mut().unwrap() ^= 1;
    let mut packet = vec![4]; packet.extend(sealed);
    relay.send_to(&packet, client).unwrap();
    wait_until(|| media.snapshot(411).unwrap().counters["rtp_rx_srtp_fail"] == 2);
    assert_eq!(media.snapshot(411).unwrap().counters["rtp_rx"], 0);
    media.stop(411).unwrap();
}

fn srtp_key_probe_call(relay: &UdpSocket, role: CallRole) -> (UdpMedia, RelayInfo, Vec<u8>, mpsc::UnboundedReceiver<MediaEvent>, SocketAddr) {
    let allocated = info(relay, None);
    let session = URL_SAFE_NO_PAD.encode([43; 115]);
    let key = super::super::relay::key_from_session(&session).unwrap();
    let mut offer = json!({"srtpMode":1, "session":session});
    if role == CallRole::Callee {
        offer["rtpAddress"] = json!(relay.local_addr().unwrap().to_string());
    }
    // Without an event endpoint the incoming call can use the allocation's Caller wire role.
    let info = super::super::relay::incoming(&offer, &allocated);
    assert_eq!(info.srtp_key, allocated.srtp_key);
    assert_eq!(info.srtp_key_candidates.len(), 2);
    let media = UdpMedia::new(config());
    let (tx, rx) = mpsc::unbounded_channel();
    media.start(4130, &info, role, options(false, false), tx).unwrap();
    media.send_init(4130).unwrap();
    let (init, client) = next(relay, |p| p.len()>31 && p[..2]==[1,0x7e]
        && p[18..20]==wire::role_command(role).to_le_bytes());
    accept(relay, &init, client, [7;4]);
    next(relay, |p| p.len()==45);
    (media, info, key, rx, client)
}

fn srtp_probe_audio(seq: u16, crypto: &mut Srtp) -> Vec<u8> {
    srtp_probe_audio_pt(seq, crypto, 112)
}

fn srtp_probe_audio_pt(seq: u16, crypto: &mut Srtp, pt: u8) -> Vec<u8> {
    let mut rtp = wire::rtp(seq, u32::from(seq) * 320, 0x22222222, &[0xf8,0xff,0xfe], true, 0);
    rtp[1] = (rtp[1] & 0x80) | (pt & 127);
    let mut packet = vec![4];
    packet.extend(crypto.protect(&rtp).unwrap());
    packet
}

/// Chờ tối đa 2 s cho sự kiện thử khoá: luồng nhận UDP chạy song song, try_recv ngay sau khi gửi gói sẽ đua
/// (đỏ thật trên ha200 05/12). Ca kỳ vọng `None` chỉ chậm thêm 2 s, không đổi kết quả.
fn next_srtp_probe_event(events: &mut mpsc::UnboundedReceiver<MediaEvent>) -> Option<MediaEvent> {
    let at = Instant::now();
    loop {
        while let Ok(event) = events.try_recv() {
            if matches!(event, MediaEvent::SrtpKeyProbe { .. }) { return Some(event); }
        }
        if at.elapsed() >= Duration::from_secs(2) { return None; }
        thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn srtp_key_probe_switches_after_three_packets_and_preserves_rx_rollover() {
    let relay = fake();
    let (media, info, key, mut events, client) = srtp_key_probe_call(&relay, CallRole::Callee);
    let mut audio_tx = Srtp::new(&key).unwrap();
    let mut video_tx = Srtp::new(&key);
    let mut old_rx = Srtp::new(info.srtp_key.as_deref().unwrap()).unwrap();
    let (out, _) = next(&relay, |p| p[0]==3);
    assert!(old_rx.unprotect(&out[5..]).is_some());

    relay.send_to(&srtp_probe_audio(u16::MAX - 1, &mut audio_tx), client).unwrap();
    wait_until(|| media.snapshot(4130).unwrap().counters["rtp_rx_srtp_fail"] == 1);
    relay.send_to(&video_packet(400, 3000, &[0x09,0x10], true, 0x33333333, &mut video_tx), client).unwrap();
    wait_until(|| media.snapshot(4130).unwrap().counters["video_bad"] == 1);
    assert_eq!(media.snapshot(4130).unwrap().counters["rtp_rx"], 0);
    assert_eq!(media.snapshot(4130).unwrap().counters["video_rx"], 0);

    relay.send_to(&srtp_probe_audio(u16::MAX, &mut audio_tx), client).unwrap();
    wait_until(|| media.snapshot(4130).unwrap().counters["rtp_rx"] == 1);
    assert_eq!(next_srtp_probe_event(&mut events), Some(MediaEvent::SrtpKeyProbe {
        tried: vec!["alloc", "session_relay"], ok: "session_relay", packets: 3,
    }));
    relay.send_to(&srtp_probe_audio(0, &mut audio_tx), client).unwrap();
    wait_until(|| media.snapshot(4130).unwrap().counters["rtp_rx"] == 2);
    relay.send_to(&video_packet(401, 6000, &[0x09,0x10], true, 0x33333333, &mut video_tx), client).unwrap();
    wait_until(|| media.snapshot(4130).unwrap().counters["video_rx"] == 1);

    let mut new_rx = old_rx.clone();
    new_rx.rekey_sender(&Srtp::new(&key).unwrap());
    let (out, _) = next(&relay, |p| p[0]==3 && new_rx.matches_tag_len(&p[5..], 10));
    assert!(old_rx.unprotect(&out[5..]).is_none());
    assert!(new_rx.unprotect(&out[5..]).is_some());
    let mut old_tx = Srtp::new(info.srtp_key.as_deref().unwrap()).unwrap();
    for seq in 1..=3 {
        relay.send_to(&srtp_probe_audio(seq, &mut old_tx), client).unwrap();
        wait_until(|| media.snapshot(4130).unwrap().counters["rtp_rx_srtp_fail"] == u32::from(seq + 1));
    }
    assert_eq!(media.snapshot(4130).unwrap().counters["rtp_rx"], 2);
    media.stop(4130).unwrap();
    assert_eq!(next_srtp_probe_event(&mut events), None);
}

#[test]
fn srtp_key_probe_tamper_and_replay_break_the_streak() {
    let relay = fake();
    let (media, info, key, mut events, client) = srtp_key_probe_call(&relay, CallRole::Caller);
    let mut candidate = Srtp::new(&key).unwrap();
    let first = srtp_probe_audio(1, &mut candidate);
    let second = srtp_probe_audio(2, &mut candidate);
    let third = srtp_probe_audio(3, &mut candidate);
    let mut tampered = second.clone();
    tampered[13..].fill(0xa5);
    for (index, packet) in [&first, &tampered, &first, &second, &third].into_iter().enumerate() {
        relay.send_to(packet, client).unwrap();
        wait_until(|| media.snapshot(4130).unwrap().counters["rtp_rx_srtp_fail"] == (index + 1) as u32);
    }
    assert_eq!(media.snapshot(4130).unwrap().counters["rtp_rx"], 0);
    phone(&relay, client, &info, false);
    wait_until(|| media.snapshot(4130).unwrap().counters["rtp_rx"] == 1);
    assert_eq!(next_srtp_probe_event(&mut events), Some(MediaEvent::SrtpKeyProbe {
        tried: vec!["alloc", "session_relay"], ok: "none", packets: 5,
    }));
    media.stop(4130).unwrap();
}

#[test]
fn srtp_key_probe_survives_current_key_authentication_on_secondary_relay() {
    for secondary_video in [false, true] {
        let primary = fake();
        let allocated_relay = fake();
        let allocated = info(&allocated_relay, None);
        let session = URL_SAFE_NO_PAD.encode([43; 115]);
        let key = super::super::relay::key_from_session(&session).unwrap();
        let mut info = super::super::relay::incoming(&json!({
            "srtpMode": 1, "session": session,
            "rtpAddress": primary.local_addr().unwrap().to_string(),
        }), &allocated);
        // Production sanitization excludes loopback backups; install the test allocation relay.
        info.backup_relays = vec![RelayEndpoint {
            rtp_address: allocated.rtp_address.clone(), rtcp_address: allocated.rtcp_address.clone(),
        }];
        assert_eq!(info.srtp_key, allocated.srtp_key);
        assert_eq!(info.srtp_key_candidates.len(), 2);
        let media = UdpMedia::new(config());
        let (tx, mut events) = mpsc::unbounded_channel();
        media.start(4131, &info, CallRole::Callee, options(false, true), tx).unwrap();
        media.send_init(4131).unwrap();
        let (init, client) = next(&primary, |p| p.len()>31 && p[..2]==[1,0x7e]);
        let (backup_init, _) = next(&allocated_relay, |p| p.len()>31 && p[..2]==[1,0x7e]);
        accept(&primary, &init, client, [7;4]);
        next(&primary, |p| p.len()==45);
        accept(&allocated_relay, &backup_init, client, [8;4]);
        next(&allocated_relay, |p| p.len()==45);

        // Authenticate on the backup without playable media that would select that relay.
        let mut alloc_tx = Srtp::new(allocated.srtp_key.as_deref().unwrap()).unwrap();
        let mut packet = srtp_probe_audio_pt(1, &mut alloc_tx, 96);
        if secondary_video { packet[0] = 14; }
        allocated_relay.send_to(&packet, client).unwrap();
        let counter = if secondary_video { "video_bad" } else { "rtp_rx_dropped" };
        wait_until(|| media.snapshot(4131).unwrap().counters[counter] == 1);
        assert_eq!(media.snapshot(4131).unwrap().counters["relay_selected"], 0);

        let mut caller_tx = Srtp::new(&key).unwrap();
        for seq in 2..=4u16 {
            primary.send_to(&srtp_probe_audio(seq, &mut caller_tx), client).unwrap();
            if seq < 4 {
                wait_until(|| media.snapshot(4131).unwrap().counters["rtp_rx_srtp_fail"] == u32::from(seq - 1));
            }
        }
        wait_until(|| media.snapshot(4131).unwrap().counters["rtp_rx"] == 1);
        assert_eq!(next_srtp_probe_event(&mut events), Some(MediaEvent::SrtpKeyProbe {
            tried: vec!["alloc", "session_relay"], ok: "session_relay", packets: 3,
        }));
        assert_eq!(media.snapshot(4131).unwrap().counters["relay_selected"], 0);
        media.stop(4131).unwrap();
    }
}

#[test]
fn srtp_key_probe_is_never_used_after_current_key_authenticates() {
    let relay = fake();
    let (media, info, key, mut events, client) = srtp_key_probe_call(&relay, CallRole::Caller);
    phone(&relay, client, &info, false);
    wait_until(|| media.snapshot(4130).unwrap().counters["rtp_rx"] == 1);
    let mut alternate = Srtp::new(&key).unwrap();
    for seq in 2..=4 {
        relay.send_to(&srtp_probe_audio(seq, &mut alternate), client).unwrap();
        wait_until(|| media.snapshot(4130).unwrap().counters["rtp_rx_srtp_fail"] == u32::from(seq - 1));
    }
    assert_eq!(media.snapshot(4130).unwrap().counters["rtp_rx"], 1);
    media.stop(4130).unwrap();
    assert_eq!(next_srtp_probe_event(&mut events), None);
}

#[test]
fn srtp_key_probe_uses_authentication_for_unrecognized_audio_payload_type() {
    let relay = fake();
    let (media, _info, key, mut events, client) = srtp_key_probe_call(&relay, CallRole::Caller);
    let mut candidate = Srtp::new(&key).unwrap();
    for seq in 1..=3u16 {
        let packet = srtp_probe_audio_pt(seq, &mut candidate, 96);
        relay.send_to(&packet, client).unwrap();
        wait_until(|| media.snapshot(4130).unwrap().counters["rtp_rx_srtp_fail"] == u64::from(seq.min(2)));
    }
    // Gói 3 không làm đổi bộ đếm srtp_fail (vẫn 2) nên vòng chờ trên không đợi được nó — next_srtp_probe_event tự chờ.
    let probe = next_srtp_probe_event(&mut events);
    assert_eq!(media.snapshot(4130).unwrap().counters["rtp_rx"], 0);
    assert_eq!(probe, Some(MediaEvent::SrtpKeyProbe {
        tried: vec!["alloc", "session_relay"], ok: "session_relay", packets: 3,
    }));

    relay.send_to(&srtp_probe_audio(4, &mut candidate), client).unwrap();
    wait_until(|| media.snapshot(4130).unwrap().counters["rtp_rx"] == 1);
    media.stop(4130).unwrap();
}

#[test]
fn video_rtx_cache_respects_gap_retries_age_wrap_and_context() {
    let t0 = Instant::now();
    let session = [1u8, 2, 3, 4];
    let other_session = [5u8, 6, 7, 8];
    let mut cache = VideoRtxCache::new();

    cache.insert(10u16, session, 1u64, vec![0x0d, 10], t0);
    assert_eq!(cache.retransmit(10u16, other_session, 1u64, t0), None);
    assert_eq!(cache.retransmit(10u16, session, 2u64, t0), None);
    assert_eq!(cache.retransmit(11u16, session, 1u64, t0), None);

    // First retransmission succeeds immediately; second within VIDEO_RTX_MIN_GAP is rejected.
    assert_eq!(cache.retransmit(10u16, session, 1u64, t0), Some([0x0d, 10].as_slice()));
    assert_eq!(
        cache.retransmit(10u16, session, 1u64, t0 + VIDEO_RTX_MIN_GAP - Duration::from_millis(1)),
        None
    );

    // Subsequent retries succeed once VIDEO_RTX_MIN_GAP elapses, up to VIDEO_RTX_MAX_RETRIES.
    let t1 = t0 + VIDEO_RTX_MIN_GAP;
    assert_eq!(cache.retransmit(10u16, session, 1u64, t1), Some([0x0d, 10].as_slice()));
    let t2 = t1 + VIDEO_RTX_MIN_GAP;
    assert_eq!(cache.retransmit(10u16, session, 1u64, t2), Some([0x0d, 10].as_slice()));
    let t3 = t2 + VIDEO_RTX_MIN_GAP;
    assert_eq!(cache.retransmit(10u16, session, 1u64, t3), None);

    // Slot collision / sequence wrap modulo VIDEO_RTX_SLOTS replaces old entry.
    let wrapped_seq = 10u16.wrapping_add(VIDEO_RTX_SLOTS as u16);
    cache.insert(wrapped_seq, session, 1u64, vec![0x0d, 99], t0);
    assert_eq!(cache.retransmit(10u16, session, 1u64, t0), None);
    assert_eq!(
        cache.retransmit(wrapped_seq, session, 1u64, t0 + VIDEO_RTX_MAX_AGE),
        Some([0x0d, 99].as_slice())
    );
    assert_eq!(
        cache.retransmit(wrapped_seq, session, 1u64, t0 + VIDEO_RTX_MAX_AGE + Duration::from_millis(1)),
        None
    );

    cache.clear();
    assert_eq!(cache.retransmit(wrapped_seq, session, 1u64, t0), None);
}

#[test]
fn should_drop_until_keyframe_allows_pli_immediately_after_idr() {
    let t0 = Instant::now();
    assert!(should_drop_until_keyframe(None, None, t0));

    // A lone PLI after a lost IDR must be delivered immediately.
    assert!(should_drop_until_keyframe(Some(t0), None, t0 + Duration::from_millis(100)));
    assert!(should_drop_until_keyframe(Some(t0), None, t0 + Duration::from_millis(499)));
    assert!(should_drop_until_keyframe(Some(t0), None, t0 + Duration::from_millis(500)));

    // Ignore repeated PLI within 1000 ms cooldown.
    assert!(!should_drop_until_keyframe(None, Some(t0), t0 + Duration::from_millis(999)));
    assert!(should_drop_until_keyframe(None, Some(t0), t0 + Duration::from_millis(1000)));

    // Repeated requests still limit how often UDP discards delta frames.
    let pli_at = t0 + Duration::from_millis(200);
    assert!(!should_drop_until_keyframe(Some(t0), Some(pli_at), t0 + Duration::from_millis(600)));
    assert!(should_drop_until_keyframe(Some(t0), Some(pli_at), t0 + Duration::from_millis(1200)));
}

#[test]
fn udp_send_control_emits_three_packet_burst_and_receives_peer_control() {
    let relay = fake();
    let info = info(&relay, None);
    let media = UdpMedia::new(config());
    let (events, mut rx) = mpsc::unbounded_channel();
    let session = [0xaa, 0xbb, 0xcc, 0xdd];
    media.start(4140, &info, CallRole::Caller, options(false, false), events).unwrap();
    media.send_init(4140).unwrap();
    let (init, client) = next(&relay, |p| p.len() > 31 && p[..2] == [1, 0x7e]);
    accept(&relay, &init, client, session);
    wait_until(|| media.relay_selected(4140).is_some_and(|r| r.borrow().is_some()));

    // 1. Independent fixed vectors: relay header + peerUid/callId/flag/u16 JSON/code.
    media
        .send_control(4140, wire::CTRL_VIDEO_UPGRADE_REQUEST as u8, Some(wire::VIDEO_UPGRADE_REQUEST_JSON))
        .unwrap();
    let expected_req = vec![0x01, 0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x11, 0x11, 0x11, 0x11, 0xaa, 0xbb, 0xcc, 0xdd, 0x20, 0x00, 0x02, 0x26, 0x00, 0x00, 0x00, 0x22, 0x22, 0x22, 0x22, 0x2c, 0x10, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x14, 0x00, 0x7b, 0x22, 0x72, 0x65, 0x61, 0x73, 0x6f, 0x6e, 0x22, 0x3a, 0x22, 0x48, 0x6f, 0x6d, 0x65, 0x41, 0x70, 0x70, 0x22, 0x7d, 0x02, 0x00, 0x00, 0x00];
    for _ in 0..3 {
        let (pkt, _) = next(&relay, |p| p.len() > 25 && p[..2] == [1, 1] && p[18] == 32 && p[20] == 2);
        assert_eq!(pkt, expected_req);
    }

    // 2. Outgoing code 10 (empty JSON, flag=1) followed immediately by code 11 (with reject JSON):
    //    code 11 must not overwrite code 10's 3-packet burst; all 3 code-10 packets emit before code 11.
    media.send_control(4140, wire::CTRL_VIDEO_UPGRADE_ACCEPT as u8, None).unwrap();
    media
        .send_control(4140, wire::CTRL_VIDEO_UPGRADE_REJECT as u8, Some(wire::VIDEO_UPGRADE_REJECT_JSON))
        .unwrap();
    let expected_acc = vec![0x01, 0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x11, 0x11, 0x11, 0x11, 0xaa, 0xbb, 0xcc, 0xdd, 0x20, 0x00, 0x0a, 0x12, 0x00, 0x00, 0x00, 0x22, 0x22, 0x22, 0x22, 0x2c, 0x10, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x0a, 0x00, 0x00, 0x00];
    assert_eq!(expected_acc.len(), 43);
    let expected_rej = vec![0x01, 0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x11, 0x11, 0x11, 0x11, 0xaa, 0xbb, 0xcc, 0xdd, 0x20, 0x00, 0x0b, 0x30, 0x00, 0x00, 0x00, 0x22, 0x22, 0x22, 0x22, 0x2c, 0x10, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x1e, 0x00, 0x7b, 0x22, 0x72, 0x65, 0x61, 0x73, 0x6f, 0x6e, 0x22, 0x3a, 0x22, 0x52, 0x65, 0x6a, 0x65, 0x63, 0x74, 0x53, 0x77, 0x69, 0x74, 0x63, 0x68, 0x56, 0x69, 0x64, 0x65, 0x6f, 0x22, 0x7d, 0x0b, 0x00, 0x00, 0x00];
    let is_decision = |p: &[u8]| {
        p.len() >= 43 && p[..2] == [1, 1] && p[18..20] == [32, 0]
            && ((p[20] == 10 && p.len() == 43) || (p[20] == 11 && p.len() == 73))
            && u32::from_le_bytes(p[21..25].try_into().unwrap()) as usize == p.len() - 25
    };
    assert!(!is_decision(&wire::ping(0x11111111, session, 1, 0)));
    let mut ctrl_codes = Vec::new();
    for _ in 0..6 {
        let (pkt, _) = next(&relay, &is_decision);
        if pkt[20] == 10 {
            assert_eq!(pkt, expected_acc);
        } else {
            assert_eq!(pkt, expected_rej);
        }
        ctrl_codes.push(pkt[20]);
    }
    assert_eq!(ctrl_codes, vec![10, 10, 10, 11, 11, 11]);

    // 3. Incoming relay forward kind 32 -> PeerControl (codes 2, 10, 11, 99), while ping is ignored and 7/8 emit PeerVideo.
    let mut ping_fwd = wire::ping(0x22222222, session, 1, 0);
    ping_fwd[0] = 2;
    relay.send_to(&ping_fwd, client).unwrap();

    let mut in_req = wire::relay_control(0x22222222, session, 2, Some(wire::VIDEO_UPGRADE_REQUEST_JSON));
    in_req[0] = 2;
    relay.send_to(&in_req, client).unwrap();

    let mut in_acc = wire::relay_control(0x22222222, session, 10, None);
    in_acc[0] = 2;
    relay.send_to(&in_acc, client).unwrap();

    let mut in_rej = wire::relay_control(0x22222222, session, 11, Some(wire::VIDEO_UPGRADE_REJECT_JSON));
    in_rej[0] = 2;
    relay.send_to(&in_rej, client).unwrap();

    let mut in_unk = wire::relay_control(0x22222222, session, 99, None);
    in_unk[0] = 2;
    relay.send_to(&in_unk, client).unwrap();

    let mut in_cam = wire::camera(0x22222222, session, true);
    in_cam[0] = 2;
    relay.send_to(&in_cam, client).unwrap();

    let mut got = Vec::new();
    let mut sends = Vec::new();
    let start = Instant::now();
    while got.len() < 5 && start.elapsed() < Duration::from_secs(2) {
        if let Ok(ev) = rx.try_recv() {
            if let MediaEvent::ControlSent { code, attempt, ok } = &ev {
                sends.push((*code, *attempt, *ok));
            }
            if matches!(ev, MediaEvent::PeerControl { .. } | MediaEvent::PeerVideo { .. }) {
                got.push(ev);
            }
        } else {
            thread::sleep(Duration::from_millis(5));
        }
    }
    assert_eq!(
        got,
        vec![
            MediaEvent::PeerControl {
                code: 2,
                json: Some(wire::VIDEO_UPGRADE_REQUEST_JSON.to_owned()),
            },
            MediaEvent::PeerControl { code: 10, json: None },
            MediaEvent::PeerControl {
                code: 11,
                json: Some(wire::VIDEO_UPGRADE_REJECT_JSON.to_owned()),
            },
            MediaEvent::PeerControl { code: 99, json: None },
            MediaEvent::PeerVideo { enabled: true },
        ]
    );

    while let Ok(ev) = rx.try_recv() {
        if let MediaEvent::ControlSent { code, attempt, ok } = ev {
            sends.push((code, attempt, ok));
        }
    }
    assert_eq!(sends, vec![(2,1,true),(2,2,true),(2,3,true),(10,1,true),(10,2,true),(10,3,true),(11,1,true),(11,2,true),(11,3,true)]);
    media.stop(4140).unwrap();
}

#[test]
fn rtcp_pli_retains_repeat_for_encoder_cooldown() {
    let relay = fake();
    let info = info(&relay, None);
    let media = UdpMedia::new(config());
    let (tx, _events) = mpsc::unbounded_channel();
    let call_id = 308u32;
    media.start(call_id, &info, CallRole::Caller, options(false, false), tx).unwrap();
    media.send_init(call_id).unwrap();
    let (init, client) = next(&relay, |p| p.len() > 31 && p[..2] == [1, 0x7e]);
    accept(&relay, &init, client, [7; 4]);
    next(&relay, |p| p.len() == 45);

    let key_rx = media.with(call_id, |s| Ok(s.video_key_req.subscribe())).unwrap();
    assert_eq!(*key_rx.borrow(), 0u64);

    let pli = wire::video_pli(0x22222222, 0x11111111, [7; 4]);
    assert_eq!(pli[0], 15);
    relay.send_to(&pli, client).unwrap();
    wait_until(|| *key_rx.borrow() == 1u64);
    wait_until(|| media.snapshot(call_id).unwrap().counters["video_rtcp_pli"] == 1);

    // Retain the second PLI too: only the encoder knows whether the new IDR was sent.
    relay.send_to(&pli, client).unwrap();
    wait_until(|| media.snapshot(call_id).unwrap().counters["video_rtcp_pli"] == 2);
    assert_eq!(*key_rx.borrow(), 2u64);

    media.stop(call_id).unwrap();
}


#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn lone_pli_after_idr_reaches_udp_within_one_second_without_reopening_slow_source() {
    use tokio::io::AsyncWriteExt;
    struct AbortTask(tokio::task::JoinHandle<()>);
    impl Drop for AbortTask { fn drop(&mut self) { self.0.abort(); } }
    let jpeg = std::process::Command::new(video::ffmpeg_bin())
        .args(["-hide_banner", "-loglevel", "error", "-f", "lavfi", "-i", "testsrc2=size=640x360:rate=15",
            "-frames:v", "1", "-threads", "1", "-f", "mjpeg", "pipe:1"])
        .output().expect("FFmpeg required");
    assert!(jpeg.status.success());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/camera", listener.local_addr().unwrap());
    let opens = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let opened = opens.clone();
    let _server = AbortTask(tokio::spawn(async move {
        loop {
            let (mut socket, _) = listener.accept().await.unwrap();
            opened.fetch_add(1, Ordering::Relaxed);
            // Model the reported RTSP reconnect delay with a local streaming source.
            tokio::time::sleep(Duration::from_millis(3500)).await;
            if socket.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: multipart/x-mixed-replace; boundary=frame\r\nConnection: close\r\n\r\n").await.is_err() { continue; }
            let header = format!("--frame\r\nContent-Type: image/jpeg\r\nContent-Length: {}\r\n\r\n", jpeg.stdout.len());
            loop {
                if socket.write_all(header.as_bytes()).await.is_err()
                    || socket.write_all(&jpeg.stdout).await.is_err()
                    || socket.write_all(b"\r\n").await.is_err() { break; }
                tokio::time::sleep(Duration::from_millis(66)).await;
            }
        }
    }));
    let relay = fake();
    let info = info(&relay, None);
    let mut cfg = config();
    cfg.dead_media = Duration::from_secs(30);
    let media = UdpMedia::new(cfg);
    let (events, _) = mpsc::unbounded_channel();
    let call = 309;
    media.start(call, &info, CallRole::Caller, options(false, false), events).unwrap();
    media.send_init(call).unwrap();
    let (init, client) = next(&relay, |p| p.len() > 31 && p[..2] == [1, 0x7e]);
    accept(&relay, &init, client, [7; 4]);
    next(&relay, |p| p.len() == 45);
    media.control(call, &MediaCommand { target: "video".into(), action: "start".into(),
        settings: json!({"camera_url":url}) }).unwrap();
    relay.set_nonblocking(true).unwrap();
    let mut crypto = Srtp::new(info.srtp_key.as_ref().unwrap()).unwrap();
    let mut video_rx = h264::Receiver::default();
    async fn keyframe(relay: &UdpSocket, crypto: &mut Srtp, video_rx: &mut h264::Receiver, deadline: Instant) {
        let mut bytes = [0u8; 4096];
        while Instant::now() < deadline {
            match relay.recv(&mut bytes) {
                Ok(n) if n > 5 && bytes[0] == 0x0d => {
                    let rtp = crypto.unprotect(&bytes[5..n]).unwrap();
                    let seq = u16::from_be_bytes(rtp[2..4].try_into().unwrap());
                    let ts = u32::from_be_bytes(rtp[4..8].try_into().unwrap());
                    if video_rx.push(seq, ts, rtp[1] & 128 != 0, wire::rtp_payload(&rtp).unwrap(), Instant::now())
                        .into_iter().any(|frame| frame.key) { return; }
                }
                Ok(_) => {}
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => tokio::time::sleep(Duration::from_millis(2)).await,
                Err(e) => panic!("UDP receive: {e}"),
            }
        }
        panic!("no complete IDR received over UDP before deadline");
    }
    keyframe(&relay, &mut crypto, &mut video_rx, Instant::now() + Duration::from_secs(15)).await;
    tokio::time::sleep(Duration::from_millis(100)).await;
    let pli = wire::video_pli(0x22222222, 0x11111111, [7; 4]);
    let requested = Instant::now();
    relay.send_to(&pli, client).unwrap(); // exactly one PLI, 100 ms after first IDR
    keyframe(&relay, &mut crypto, &mut video_rx, requested + Duration::from_secs(1)).await;
    assert!(requested.elapsed() <= Duration::from_secs(1));
    assert_eq!(opens.load(Ordering::Relaxed), 1, "PLI must not reopen capture");
    let counters = media.snapshot(call).unwrap().counters;
    assert_eq!(counters["video_encoder_restarts"], 0);
    assert_eq!(counters["video_pli_restarts"], 0);
    assert_eq!(counters["video_restarts"], 0);
    assert!(counters["pli_to_idr_ms"].is_number(), "missing pli_to_idr_ms: {counters}");
    let expected_dims = if cfg!(target_os = "macos") {
        (Some(1280u64), Some(720u64))
    } else {
        (Some(640u64), Some(360u64))
    };
    assert_eq!((counters["video_w"].as_u64(), counters["video_h"].as_u64()), expected_dims);

    // A lone request during the encoder's cooldown must remain pending too.
    tokio::time::sleep(Duration::from_millis(100)).await;
    let requested = Instant::now();
    relay.send_to(&pli, client).unwrap();
    keyframe(&relay, &mut crypto, &mut video_rx, requested + Duration::from_secs(1)).await;
    assert!(requested.elapsed() <= Duration::from_secs(1));
    assert_eq!(opens.load(Ordering::Relaxed), 1);
    let counters2 = media.snapshot(call).unwrap().counters;
    assert_eq!(counters2["video_encoder_restarts"], 0);
    assert_eq!(counters2["video_pli_restarts"], 0);
    assert_eq!(counters2["video_restarts"], 0);
    assert!(counters2["pli_to_idr_ms"].is_number(), "missing pli_to_idr_ms: {counters2}");
    media.stop(call).unwrap();
}

#[test]
fn video_pli_sent_on_upgrade_and_viewer_attach_before_first_video_packet() {
    let call_id = 310u32;
    let relay = fake();
    let info = info(&relay, None);
    let media = UdpMedia::new(config());
    let (tx, mut events) = mpsc::unbounded_channel();
    media.start(call_id, &info, CallRole::Callee, options(false, false), tx).unwrap();
    media.send_init(call_id).unwrap();
    let (init, client) = next(&relay, |p| p.len() > 31 && p[..2] == [1, 0x7e]);
    accept(&relay, &init, client, [7; 4]);
    next(&relay, |p| p.len() == 45);
    media.mark_answered(call_id);

    media
        .control(
            call_id,
            &MediaCommand {
                target: "upgrade".into(),
                action: "start".into(),
                settings: json!({}),
            },
        )
        .unwrap();

    let is_pli = |p: &[u8]| p[0] == 15 && p.windows(2).any(|w| w == [0x81, 206]);
    let (pli1, _) = next(&relay, is_pli);
    assert_eq!(pli1, wire::video_pli(0x11111111, 0x22222222, [7; 4]));
    wait_until(|| media.snapshot(call_id).unwrap().counters["video_pli_tx"] == 1);

    let mut saw_receive = false;
    wait_until(|| {
        while let Ok(ev) = events.try_recv() {
            if let MediaEvent::VideoReceive { packets, pli, .. } = ev {
                if packets == 0 && pli >= 1 {
                    saw_receive = true;
                }
            }
        }
        saw_receive
    });

    thread::sleep(Duration::from_millis(1550));
    relay.set_nonblocking(true).unwrap();
    let mut buf = [0u8; 4096];
    while let Ok((n, _)) = relay.recv_from(&mut buf) {
        let pkt = &buf[..n];
        assert!(!(pkt.first() == Some(&15) && pkt.windows(2).any(|w| w == [0x81, 201])), "unexpected RR before video packet");
        assert!(!is_pli(pkt), "unexpected extra PLI without new viewer/request");
    }
    relay.set_nonblocking(false).unwrap();

    let token = media.snapshot(call_id).unwrap().video_token.unwrap();
    let _viewer = media.subscribe_video(&token).unwrap();
    let (pli2, _) = next(&relay, is_pli);
    assert_eq!(pli2, wire::video_pli(0x11111111, 0x22222222, [7; 4]));
    wait_until(|| media.snapshot(call_id).unwrap().counters["video_pli_tx"] == 2);

    media.stop(call_id).unwrap();
}

#[test]
fn video_receive_recovers_after_camera_off_on_and_authenticated_ssrc_switch() {
    let call_id = 311u32;
    let relay = fake();
    let info = info(&relay, None);
    let media = UdpMedia::new(config());
    let (tx, _events) = mpsc::unbounded_channel();
    media.start(call_id, &info, CallRole::Callee, options(false, false), tx).unwrap();
    media.send_init(call_id).unwrap();
    let (init, client) = next(&relay, |p| p.len() > 31 && p[..2] == [1, 0x7e]);
    accept(&relay, &init, client, [7; 4]);
    next(&relay, |p| p.len() == 45);
    phone(&relay, client, &info, false);
    wait_until(|| media.snapshot(call_id).unwrap().counters["rtp_rx"] == 1);

    let token = media.snapshot(call_id).unwrap().video_token.unwrap();
    let _viewer = media.subscribe_video(&token).unwrap();

    let key_frame = video::synthetic_frames().remove(0);
    let send_keyframe = |seq: &mut u16, ts: u32, ssrc: u32, crypto: &mut Option<Srtp>| {
        let parts = wire::packetize_video_frame(&key_frame);
        for (i, part) in parts.iter().enumerate() {
            relay
                .send_to(
                    &video_packet(*seq, ts, part, i + 1 == parts.len(), ssrc, crypto),
                    client,
                )
                .unwrap();
            *seq = seq.wrapping_add(1);
        }
    };

    let mut crypto1 = info.srtp_key.as_deref().and_then(Srtp::new);
    let mut seq1 = 200u16;
    send_keyframe(&mut seq1, 9000, 0x22222222, &mut crypto1);
    wait_until(|| {
        media.snapshot(call_id).unwrap().peer_video.as_ref().unwrap()["frames"] == 1
            && media.video_snapshot(call_id).flatten().is_some()
    });

    let mut off = wire::camera(0x22222222, [7; 4], false);
    off[0] = 2;
    relay.send_to(&off, client).unwrap();
    wait_until(|| media.snapshot(call_id).unwrap().peer_video.as_ref().unwrap()["on"] == false);
    assert!(media.video_snapshot(call_id).flatten().is_none());

    let mut on = wire::camera(0x22222222, [7; 4], true);
    on[0] = 2;
    relay.send_to(&on, client).unwrap();
    wait_until(|| media.snapshot(call_id).unwrap().peer_video.as_ref().unwrap()["on"] == true);

    let mut crypto_restarted = info.srtp_key.as_deref().and_then(Srtp::new);
    let mut seq_restarted = 1u16;
    send_keyframe(&mut seq_restarted, 18000, 0x22222222, &mut crypto_restarted);
    wait_until(|| {
        media.snapshot(call_id).unwrap().peer_video.as_ref().unwrap()["frames"] == 2
            && media.video_snapshot(call_id).flatten().is_some()
    });

    // Advance rx seq past replay window, then queue rapid off+on via peer_video_state so Reset cannot be dropped.
    let mut rx_before = media.snapshot(call_id).unwrap().counters["video_rx"].as_u64().unwrap();
    relay
        .send_to(
            &video_packet(250, 27000, &[0x41, 1], true, 0x22222222, &mut crypto_restarted),
            client,
        )
        .unwrap();
    wait_until(|| media.snapshot(call_id).unwrap().counters["video_rx"].as_u64().unwrap() > rx_before);

    media.peer_video_state(call_id, false);
    media.peer_video_state(call_id, true);
    let mut crypto_rapid = info.srtp_key.as_deref().and_then(Srtp::new);
    let mut seq_rapid = 1u16;
    // Wait until the worker drains the queued off+on pair before sending seq=1 on the same SSRC.
    wait_until(|| media.video_snapshot(call_id).flatten().is_none());
    send_keyframe(&mut seq_rapid, 36000, 0x22222222, &mut crypto_rapid);
    wait_until(|| {
        media.snapshot(call_id).unwrap().peer_video.as_ref().unwrap()["frames"] == 3
            && media.video_snapshot(call_id).flatten().is_some()
    });

    // Roll SSRC1 SRTP across ROC 0 -> 1 and leave last >= 0x8000 so guess_roc(1) predicts roc=2 (AuthTag on new SSRC).
    for (seq, ts) in [
        (0x6000u16, 45000u32),
        (0x9000u16, 54000u32),
        (0x0100u16, 63000u32),
        (0x6000u16, 72000u32),
        (0x9000u16, 81000u32),
    ] {
        rx_before = media.snapshot(call_id).unwrap().counters["video_rx"].as_u64().unwrap();
        relay
            .send_to(
                &video_packet(seq, ts, &[0x41, 1], true, 0x22222222, &mut crypto_rapid),
                client,
            )
            .unwrap();
        wait_until(|| media.snapshot(call_id).unwrap().counters["video_rx"].as_u64().unwrap() > rx_before);
    }

    // Unauthenticated packet on a new SSRC must fail auth and never reset SRTP state.
    let mut fake_crypto = info.srtp_key.as_deref().and_then(Srtp::new);
    let mut tampered = video_packet(1, 90000, &[0x65, 1], true, 0x33333333, &mut fake_crypto);
    *tampered.last_mut().unwrap() ^= 1;
    relay.send_to(&tampered, client).unwrap();
    wait_until(|| media.snapshot(call_id).unwrap().counters["video_bad"] == 1);

    let frames_before = media.snapshot(call_id).unwrap().peer_video.as_ref().unwrap()["frames"].as_u64().unwrap();
    let mut crypto2 = info.srtp_key.as_deref().and_then(Srtp::new);
    let mut seq2 = 1u16;
    send_keyframe(&mut seq2, 90000, 0x33333333, &mut crypto2);
    wait_until(|| {
        media.snapshot(call_id).unwrap().peer_video.as_ref().unwrap()["frames"].as_u64().unwrap()
            == frames_before + 1
    });

    media.stop(call_id).unwrap();
}

#[test]
fn video_receive_recovers_multipacket_annexb_idr_after_packet_loss() {
    let call_id = 312u32;
    let relay = fake();
    let info = info(&relay, None);
    let media = UdpMedia::new(config());
    let (tx, _events) = mpsc::unbounded_channel();
    media.start(call_id, &info, CallRole::Callee, options(false, false), tx).unwrap();
    media.send_init(call_id).unwrap();
    let (init, client) = next(&relay, |p| p.len() > 31 && p[..2] == [1, 0x7e]);
    accept(&relay, &init, client, [7; 4]);
    next(&relay, |p| p.len() == 45);
    phone(&relay, client, &info, false);
    wait_until(|| media.snapshot(call_id).unwrap().counters["rtp_rx"] == 1);

    let token = media.snapshot(call_id).unwrap().video_token.unwrap();
    let _viewer = media.subscribe_video(&token).unwrap();

    let mut crypto = info.srtp_key.as_deref().and_then(Srtp::new);
    let synthetic = video::synthetic_frames().remove(0);
    let parts: Vec<_> = synthetic.chunks(400).collect();
    assert!(parts.len() >= 2);
    let mut seq = 1u16;
    for (i, part) in parts.iter().enumerate() {
        let flag = if i == 0 {
            0x80
        } else if i + 1 == parts.len() {
            0x40
        } else {
            0
        };
        let mut payload = vec![0x1c, flag];
        payload.extend_from_slice(part);
        relay
            .send_to(
                &video_packet(seq, 9000, &payload, i + 1 == parts.len(), 0x22222222, &mut crypto),
                client,
            )
            .unwrap();
        seq = seq.wrapping_add(1);
    }
    wait_until(|| {
        media.snapshot(call_id).unwrap().peer_video.as_ref().unwrap()["frames"] == 1
            && media.video_snapshot(call_id).flatten().is_some()
    });

    // Drop one packet before sending the next multi-packet Annex-B FU-A IDR.
    seq = seq.wrapping_add(1);
    for (i, part) in parts.iter().enumerate() {
        let flag = if i == 0 {
            0x80
        } else if i + 1 == parts.len() {
            0x40
        } else {
            0
        };
        let mut payload = vec![0x1c, flag];
        payload.extend_from_slice(part);
        relay
            .send_to(
                &video_packet(seq, 18000, &payload, i + 1 == parts.len(), 0x22222222, &mut crypto),
                client,
            )
            .unwrap();
        seq = seq.wrapping_add(1);
    }
    wait_until(|| {
        let pv = media.snapshot(call_id).unwrap().peer_video.unwrap();
        pv["frames"] == 2 && pv["key"] == 2 && pv["on"] == true
    });
    assert!(media.video_snapshot(call_id).flatten().is_some());

    media.stop(call_id).unwrap();
}

fn video_packet_pt(seq: u16, ts: u32, pt: u8, payload: &[u8], marker: bool, ssrc: u32, crypto: &mut Option<Srtp>) -> Vec<u8> {
    let mut rtp = wire::rtp(seq, ts, ssrc, payload, true, 0);
    rtp[1] = (pt & 127) | if marker { 128 } else { 0 };
    let mut packet = vec![14];
    packet.extend(if let Some(crypto) = crypto {
        crypto.protect(&rtp).unwrap()
    } else {
        rtp
    });
    packet
}

#[test]
fn video_hevc_pt_122_123_and_h264_pt_100_over_srtp_assemble_with_zero_bad() {
    // 1. HEVC trên PT 123 (AP + FU IDR) và PT 122 (delta) + bỏ qua ULPFEC 119 / EMPTY 101 với video_bad = 0.
    let relay = fake();
    let info_hevc = info(&relay, None);
    let media = UdpMedia::new(config());
    let (tx, _events) = mpsc::unbounded_channel();
    media.start(313, &info_hevc, CallRole::Callee, options(false, false), tx).unwrap();
    media.send_init(313).unwrap();
    let (init, client) = next(&relay, |p| p.len() > 31 && p[..2] == [1, 0x7e]);
    accept(&relay, &init, client, [7; 4]);
    next(&relay, |p| p.len() == 45);
    phone(&relay, client, &info_hevc, false);
    wait_until(|| media.snapshot(313).unwrap().counters["rtp_rx"] == 1);

    let mut crypto = info_hevc.srtp_key.as_deref().and_then(Srtp::new);
    // HEVC AP (PT=123, type=48): VPS(32) + SPS(33) + PPS(34)
    let ap = [
        0x60u8, 0x01,
        0, 3, 0x40, 0x01, 0x0c,
        0, 3, 0x42, 0x01, 0x01,
        0, 3, 0x44, 0x01, 0xc0,
    ];
    relay.send_to(&video_packet_pt(1, 9000, 123, &ap, false, 0x22222222, &mut crypto), client).unwrap();
    // HEVC FU (PT=123, type=49): IDR_W_RADL (type=19) chia 2 mảnh
    relay.send_to(&video_packet_pt(2, 9000, 123, &[0x62, 0x01, 0x80 | 19, 0xaa, 0xbb], false, 0x22222222, &mut crypto), client).unwrap();
    relay.send_to(&video_packet_pt(3, 9000, 123, &[0x62, 0x01, 0x40 | 19, 0xcc, 0xdd], true, 0x22222222, &mut crypto), client).unwrap();
    wait_until(|| {
        let st = media.snapshot(313).unwrap();
        st.counters["video_rx"] == 3 && st.peer_video.as_ref().is_some_and(|pv| pv["frames"] == 1 && pv["key"] == 1)
    });

    // HEVC delta single NAL trên PT 122 (TRAIL_R type=1)
    relay.send_to(&video_packet_pt(4, 12000, 122, &[0x02, 0x01, 0x55], true, 0x22222222, &mut crypto), client).unwrap();
    wait_until(|| media.snapshot(313).unwrap().peer_video.as_ref().is_some_and(|pv| pv["frames"] == 2));

    // ULPFEC (PT=119) và VIDEO_EMPTY (PT=101) xen giữa không gây video_bad, không kẹt HOLD và không sinh NACK giả
    relay.send_to(&video_packet_pt(5, 12000, 119, &[0x00, 0x01, 0x02], false, 0x22222222, &mut crypto), client).unwrap();
    relay.send_to(&video_packet_pt(6, 12000, 101, &[0x00], false, 0x22222222, &mut crypto), client).unwrap();
    relay.send_to(&video_packet_pt(7, 15000, 122, &[0x02, 0x01, 0x66], true, 0x22222222, &mut crypto), client).unwrap();
    wait_until(|| media.snapshot(313).unwrap().peer_video.as_ref().is_some_and(|pv| pv["frames"] == 3));
    let c313 = media.snapshot(313).unwrap().counters;
    assert_eq!(c313["video_nack_tx"], 0);
    assert_eq!(c313["video_bad"], 0);
    assert_eq!(c313["video_bad_pt"], 0);
    assert_eq!(c313["video_bad_nal"], 0);
    media.stop(313).unwrap();

    // 2. H.264 trên PT 100 qua SRTP
    let relay2 = fake();
    let info_h264 = info(&relay2, None);
    let media2 = UdpMedia::new(config());
    let (tx2, _events2) = mpsc::unbounded_channel();
    media2.start(314, &info_h264, CallRole::Callee, options(false, false), tx2).unwrap();
    media2.send_init(314).unwrap();
    let (init2, client2) = next(&relay2, |p| p.len() > 31 && p[..2] == [1, 0x7e]);
    accept(&relay2, &init2, client2, [8; 4]);
    next(&relay2, |p| p.len() == 45);
    phone(&relay2, client2, &info_h264, false);
    wait_until(|| media2.snapshot(314).unwrap().counters["rtp_rx"] == 1);

    let mut crypto2 = info_h264.srtp_key.as_deref().and_then(Srtp::new);
    relay2.send_to(&video_packet_pt(1, 9000, 100, &[0x78, 0, 2, 0x67, 1, 0, 2, 0x68, 2], false, 0x22222222, &mut crypto2), client2).unwrap();
    relay2.send_to(&video_packet_pt(2, 9000, 100, &[0x65, 0x88], true, 0x22222222, &mut crypto2), client2).unwrap();
    wait_until(|| media2.snapshot(314).unwrap().peer_video.as_ref().is_some_and(|pv| pv["frames"] == 1));
    assert_eq!(media2.snapshot(314).unwrap().counters["video_bad"], 0);
    media2.stop(314).unwrap();
}

#[test]
fn video_srtp_auto_plain_and_key_probe_recover_video_stream() {
    // 1. Nhánh video kích hoạt SrtpKeyProbe khi 3 gói video đầu dùng khoá ứng viên
    let relay = fake();
    let (media, _info, key, mut events, client) = srtp_key_probe_call(&relay, CallRole::Caller);
    let mut candidate = Some(Srtp::new(&key).unwrap());
    for seq in 1..=3u16 {
        let pkt = video_packet_pt(seq, u32::from(seq) * 3000, 123, &[0x40, 0x01, 0x0c], true, 0x22222222, &mut candidate);
        relay.send_to(&pkt, client).unwrap();
        wait_until(|| media.snapshot(4130).unwrap().counters["video_bad"] == u64::from(seq.min(2)));
    }
    let probe = next_srtp_probe_event(&mut events);
    assert_eq!(probe, Some(MediaEvent::SrtpKeyProbe {
        tried: vec!["alloc", "session_relay"],
        ok: "session_relay",
        packets: 3,
    }));
    relay.send_to(&video_packet_pt(4, 12000, 123, &[0x42, 0x01, 0x01], true, 0x22222222, &mut candidate), client).unwrap();
    wait_until(|| media.snapshot(4130).unwrap().counters["video_rx"] == 2);
    media.stop(4130).unwrap();

    // 2. Nhánh video kích hoạt SrtpAutoProbe hạ về plain sau 10 gói video plain hợp lệ
    let relay2 = fake();
    let mut info2 = info(&relay2, None);
    info2.srtp_auto_plain = true;
    info2.codec = r#"[{"name":"opus/16000/1","payload":112,"frmPtime":20}]"#.into();
    let media2 = UdpMedia::new(config());
    let (tx2, mut rx2) = mpsc::unbounded_channel();
    media2.start(4131, &info2, CallRole::Callee, options(false, false), tx2).unwrap();
    media2.send_init(4131).unwrap();
    let (init2, client2) = next(&relay2, |p| p.len() > 31 && p[..2] == [1, 0x7e]);
    accept(&relay2, &init2, client2, [7; 4]);
    next(&relay2, |p| p.len() == 45);

    let mut no_crypto = None;
    let plain_idr = [0x65u8, 0x88, 0x01, 0x02, 0x03, 0x04, 0x05, 0x06, 0x07, 0x08, 0x09, 0x0a];
    for seq in 1..=10u16 {
        let pkt = video_packet_pt(seq, u32::from(seq) * 3000, 98, &plain_idr, true, 0x22222222, &mut no_crypto);
        assert_eq!(
            Srtp::new(info2.srtp_key.as_ref().unwrap()).unwrap().diagnose_fail(&pkt[1..]),
            SrtpFailKind::AuthTag
        );
        relay2.send_to(&pkt, client2).unwrap();
        if seq < 10 {
            wait_until(|| media2.snapshot(4131).unwrap().counters["video_bad_srtp"] == u64::from(seq));
            assert_eq!(media2.snapshot(4131).unwrap().counters["video_rx"], 0);
            assert!(media2.snapshot(4131).unwrap().srtp_wired);
        }
    }
    wait_until(|| media2.snapshot(4131).unwrap().counters["video_rx"] == 1);
    assert!(!media2.snapshot(4131).unwrap().srtp_wired);
    let mut committed = false;
    let at = Instant::now();
    while at.elapsed() < Duration::from_secs(1) {
        if let Ok(MediaEvent::SrtpAuto { result: "plain", packets: 10 }) = rx2.try_recv() {
            committed = true;
            break;
        }
        thread::sleep(Duration::from_millis(5));
    }
    assert!(committed, "video plain stream must commit SrtpAuto");
    media2.stop(4131).unwrap();
}

#[test]
fn video_nack_tx_recovers_lost_packet_and_pli_cooldown_is_500ms() {
    let relay = fake();
    let info = info(&relay, None);
    let media = UdpMedia::new(config());
    let (tx, _events) = mpsc::unbounded_channel();
    media.start(315, &info, CallRole::Callee, options(false, false), tx).unwrap();
    media.send_init(315).unwrap();
    let (init, client) = next(&relay, |p| p.len() > 31 && p[..2] == [1, 0x7e]);
    accept(&relay, &init, client, [7; 4]);
    next(&relay, |p| p.len() == 45);
    phone(&relay, client, &info, false);
    wait_until(|| media.snapshot(315).unwrap().counters["rtp_rx"] == 1);

    let mut crypto = info.srtp_key.as_deref().and_then(Srtp::new);
    // Gửi seq=1 (STAP-A SPS+PPS), đợi PLI #1 trước rồi mới gây mất gói seq=2 để tách rạch ròi PLI và NACK.
    relay.send_to(&video_packet(1, 9000, &[0x78, 0, 2, 0x67, 1, 0, 2, 0x68, 2], false, 0x22222222, &mut crypto), client).unwrap();
    let is_pli = |p: &[u8]| p[0] == 15 && p.windows(2).any(|w| w == [0x81, 206]);
    let (pli1, _) = next(&relay, is_pli);
    assert_eq!(pli1, wire::video_pli(0x11111111, 0x22222222, [7; 4]));
    let t_pli1 = Instant::now();

    // Bỏ qua seq=2 (FU-A start), gửi seq=3 (FU-A end) -> phải sinh NACK cho seq=2.
    let pkt2 = video_packet(2, 9000, &[0x7c, 0x85, 3, 4], false, 0x22222222, &mut crypto);
    let pkt3 = video_packet(3, 9000, &[0x7c, 0x45, 5, 6], true, 0x22222222, &mut crypto);
    relay.send_to(&pkt3, client).unwrap();

    let (nack_pkt, _) = next(&relay, |p| p[0] == 15 && p.windows(2).any(|w| w == [0x81, 205]));
    assert_eq!(wire::video_nack_seqs(&nack_pkt[5..], 0x11111111, 0x22222222), vec![2u16]);
    wait_until(|| media.snapshot(315).unwrap().counters["video_nack_tx"].as_u64().unwrap_or(0) >= 1);

    // Chờ 120 ms (> 80 ms HOLD cũ, < 300 ms HOLD mới) rồi mới gửi lại seq=2 -> vẫn ghép đủ khung nhờ NACK.
    thread::sleep(Duration::from_millis(120));
    relay.send_to(&pkt2, client).unwrap();
    wait_until(|| {
        let st = media.snapshot(315).unwrap();
        st.peer_video.as_ref().is_some_and(|pv| pv["frames"] == 1)
            && st.counters["video_rtx_hit"].as_u64().unwrap_or(0) >= 1
    });
    assert_eq!(media.snapshot(315).unwrap().counters["video_bad"], 0);

    // Kiểm tra PLI cooldown mới = 500 ms (gửi PLI #2 ở mốc ~550 ms sau PLI #1, không phải 1500 ms).
    let remain = Duration::from_millis(550).saturating_sub(t_pli1.elapsed());
    if !remain.is_zero() {
        thread::sleep(remain);
    }
    let token = media.snapshot(315).unwrap().video_token.unwrap();
    let _viewer = media.subscribe_video(&token).unwrap();
    let (pli2, _) = next(&relay, is_pli);
    assert_eq!(pli2, wire::video_pli(0x11111111, 0x22222222, [7; 4]));
    let elapsed_ms = t_pli1.elapsed();
    assert!(elapsed_ms >= Duration::from_millis(500), "PLI elapsed {elapsed_ms:?} < 500 ms");
    assert!(elapsed_ms < Duration::from_millis(1400), "PLI elapsed {elapsed_ms:?} >= 1400 ms");

    media.stop(315).unwrap();
}

#[test]
fn opus_fec_recovers_single_loss_and_plc_conceals_double_loss() {
    let relay = fake();
    let info = info(&relay, None);
    let media = UdpMedia::new(config());
    let (tx, _events) = mpsc::unbounded_channel();
    media.start(316, &info, CallRole::Callee, options(false, false), tx).unwrap();
    media.send_init(316).unwrap();
    let (init, client) = next(&relay, |p| p.len() > 31 && p[..2] == [1, 0x7e]);
    accept(&relay, &init, client, [7; 4]);
    next(&relay, |p| p.len() == 45);

    let token = media.snapshot(316).unwrap().audio_token.unwrap();
    let mut out = media.subscribe_audio(&token).unwrap();

    let mut enc = opus::Encoder::new(16000, opus::Channels::Mono, opus::Application::Voip).unwrap();
    enc.set_bitrate(opus::Bitrate::Bits(24000)).unwrap();
    enc.set_vbr(true).unwrap();
    enc.set_inband_fec(true).unwrap();
    enc.set_packet_loss_perc(30).unwrap();

    let mut payloads = Vec::new();
    for seq in 1..=10u16 {
        let pcm: Vec<i16> = (0..320usize)
            .map(|i| {
                let t = (usize::from(seq - 1) * 320 + i) as f64 / 16000.0;
                let env = 0.6 + 0.4 * (t * 5.0 * std::f64::consts::TAU).sin();
                let wave = (t * 180.0 * std::f64::consts::TAU).sin()
                    + 0.5 * (t * 360.0 * std::f64::consts::TAU).sin()
                    + 0.25 * (t * 540.0 * std::f64::consts::TAU).sin();
                (wave * env * 7000.0).clamp(-32768.0, 32767.0) as i16
            })
            .collect();
        let mut buf = [0u8; 1275];
        let n = enc.encode(&pcm, &mut buf).unwrap();
        payloads.push(buf[..n].to_vec());
    }
    assert!(wire::opus_packet_has_fec(&payloads[5]), "Opus encoder with 30% loss must embed LBRR FEC");

    let mut crypto = Srtp::new(info.srtp_key.as_ref().unwrap()).unwrap();
    let send_seq = |seq: u16, crypto: &mut Srtp| {
        let rtp = wire::rtp(seq, u32::from(seq) * 320, 0x22222222, &payloads[usize::from(seq - 1)], true, 0);
        let mut pkt = vec![4];
        pkt.extend(crypto.protect(&rtp).unwrap());
        relay.send_to(&pkt, client).unwrap();
    };

    // 4 gói khởi động: seq 1..=4
    for seq in 1..=4u16 {
        send_seq(seq, &mut crypto);
    }
    wait_until(|| media.snapshot(316).unwrap().counters["rtp_rx"] == 4);
    for _ in 0..4 {
        let f = out.try_recv().unwrap();
        assert_eq!(f.len(), 640);
        assert!(f.iter().any(|&b| b != 0));
    }

    // Mất 1 gói (bỏ seq=5, gửi seq=6) -> giải mã bằng In-band FEC của gói 6
    send_seq(6, &mut crypto);
    wait_until(|| media.snapshot(316).unwrap().counters["audio_fec_frames"].as_u64().unwrap_or(0) >= 1);
    assert_eq!(media.snapshot(316).unwrap().counters["audio_plc_frames"], 0);
    let mut non_zero_fec = 0usize;
    while let Ok(f) = out.try_recv() {
        assert_eq!(f.len(), 640);
        if f.iter().any(|&b| b != 0) {
            non_zero_fec += 1;
        }
    }
    assert!(non_zero_fec >= 2, "expected FEC-recovered + seq6 frames, got {non_zero_fec}");

    // Gửi seq=7 bình thường
    send_seq(7, &mut crypto);
    wait_until(|| media.snapshot(316).unwrap().counters["rtp_rx"] == 6);
    while out.try_recv().is_ok() {}

    // Mất 2 gói liên tiếp (bỏ seq=8, seq=9; gửi seq=10) -> gói 8 phải dùng Opus PLC
    send_seq(10, &mut crypto);
    wait_until(|| media.snapshot(316).unwrap().counters["audio_plc_frames"].as_u64().unwrap_or(0) >= 1);
    let mut non_zero_plc = 0usize;
    while let Ok(f) = out.try_recv() {
        assert_eq!(f.len(), 640);
        if f.iter().any(|&b| b != 0) {
            non_zero_plc += 1;
        }
    }
    assert!(non_zero_plc >= 1, "PLC must synthesize non-zero waveform instead of silence");

    // Gửi RTCP RR báo fraction_lost = 64 (~25%) để cập nhật encoder loss rate
    let mut rr = vec![5u8];
    rr.extend([7; 4]);
    rr.extend([0x81, 201, 0, 7]);
    rr.extend(0x22222222u32.to_be_bytes());
    rr.extend(0x11111111u32.to_be_bytes());
    rr.push(64);
    rr.extend([0, 0, 3]);
    rr.extend(10u32.to_be_bytes());
    rr.extend(160u32.to_be_bytes());
    rr.extend([0; 8]);
    relay.send_to(&rr, client).unwrap();
    wait_until(|| media.snapshot(316).unwrap().counters["rtcp_rx"].as_u64().unwrap_or(0) >= 1);

    media.stop(316).unwrap();
}

#[test]
fn twcc_feedback_drives_bwe_and_suspends_video_on_severe_loss() {
    let relay = fake();
    let info = info(&relay, None);
    let mut cfg = config();
    cfg.dead_media = Duration::from_secs(30);
    let media = UdpMedia::new(cfg);
    let (tx, _events) = mpsc::unbounded_channel();
    let call_id = 317u32;
    media.start(call_id, &info, CallRole::Caller, options(false, false), tx).unwrap();
    media.send_init(call_id).unwrap();
    let (init, client) = next(&relay, |p| p.len() > 31 && p[..2] == [1, 0x7e]);
    accept(&relay, &init, client, [7; 4]);
    next(&relay, |p| p.len() == 45);

    let mut crypto = Srtp::new(info.srtp_key.as_ref().unwrap()).unwrap();
    let (audio_pkt, _) = next(&relay, |p| p[0] == 3);
    let audio_rtp = crypto.unprotect(&audio_pkt[5..]).unwrap();
    let tw_seq = twcc::sequence(&audio_rtp).expect("audio RTP must carry TWCC seq");

    // 1. Send RTCP RR with valid LSR to establish RTT measurement.
    let lsr = bwe::current_ntp_mid().wrapping_sub(6554);
    let mut rr = vec![5u8];
    rr.extend([7u8; 4]);
    rr.extend([0x81u8, 201u8, 0u8, 7u8]);
    rr.extend(0x22222222u32.to_be_bytes());
    rr.extend(0x11111111u32.to_be_bytes());
    rr.push(0u8);
    rr.extend([0u8, 0u8, 0u8]);
    rr.extend(10u32.to_be_bytes());
    rr.extend(0u32.to_be_bytes());
    rr.extend(lsr.to_be_bytes());
    rr.extend(0u32.to_be_bytes());
    relay.send_to(&rr, client).unwrap();
    wait_until(|| media.snapshot(call_id).unwrap().counters["rtt_ms"].is_number());

    // 2. Send clean TWCC feedback first and verify twcc_rx_fb increments.
    let mut rec_ok = twcc::Recorder::default();
    rec_ok.add(tw_seq, 1000);
    for fb in rec_ok.build(0x22222222, 0x11111111) {
        let mut pkt = vec![15u8];
        pkt.extend([7u8; 4]);
        pkt.extend(fb);
        relay.send_to(&pkt, client).unwrap();
    }
    wait_until(|| media.snapshot(call_id).unwrap().counters["twcc_rx_fb"].as_u64().unwrap_or(0) >= 1);

    // 3. Drive severe loss via periodic TWCC feedback (>80% loss) past the 3s suspend hold.
    let mut next_seq = tw_seq.wrapping_add(10);
    let start = Instant::now();
    loop {
        let mut rec_loss = twcc::Recorder::default();
        rec_loss.add(next_seq, 2000);
        rec_loss.add(next_seq.wrapping_add(10), 2040);
        next_seq = next_seq.wrapping_add(20);
        for fb in rec_loss.build(0x22222222, 0x11111111) {
            let mut pkt = vec![15u8];
            pkt.extend([7u8; 4]);
            pkt.extend(fb);
            relay.send_to(&pkt, client).unwrap();
        }
        let c = media.snapshot(call_id).unwrap().counters;
        if c["video_suspended"] == true {
            assert!(c["bwe_kbps"].as_u64().unwrap() < 80);
            assert!(c["twcc_rx_fb"].as_u64().unwrap() >= 2);
            break;
        }
        assert!(start.elapsed() < Duration::from_secs(6), "video did not suspend under severe TWCC loss: {c}");
        thread::sleep(Duration::from_millis(260));
    }

    // 4. While suspended, injected video frames are dropped while audio keeps transmitting.
    let audio_tx_before = media.snapshot(call_id).unwrap().counters["rtp_tx"].as_u64().unwrap();
    let (video_tx, active_gen) = media
        .with(call_id, |s| {
            s.video_generation.store(1, Ordering::Release);
            let active_gen = s.video_generation.load(Ordering::Acquire);
            s.video_active.store(true, Ordering::Release);
            Ok((s.video_tx.clone(), active_gen))
        })
        .unwrap();
    let key_frame = video::synthetic_frames().remove(0);
    video_tx
        .try_send(video::VideoFrame {
            bytes: key_frame,
            key: true,
            generation: active_gen,
        })
        .unwrap();
    thread::sleep(Duration::from_millis(80));
    let after = media.snapshot(call_id).unwrap().counters;
    assert_eq!(after["video_tx"], 0);
    assert_eq!(after["video_frames_tx"], 0);
    assert!(after["rtp_tx"].as_u64().unwrap() > audio_tx_before);

    media.stop(call_id).unwrap();
}

#[test]
fn twcc_transient_loss_with_rr_zero_and_nack_does_not_oscillate_bwe() {
    let relay = fake();
    let info = info(&relay, None);
    let mut cfg = config();
    cfg.dead_media = Duration::from_secs(30);
    let media = UdpMedia::new(cfg);
    let (tx, _events) = mpsc::unbounded_channel();
    let call_id = 4150u32;
    media.start(call_id, &info, CallRole::Caller, options(false, false), tx).unwrap();
    media.send_init(call_id).unwrap();
    let (init, client) = next(&relay, |p| p.len() > 31 && p[..2] == [1, 0x7e]);
    accept(&relay, &init, client, [7; 4]);
    next(&relay, |p| p.len() == 45);

    let mut crypto = Srtp::new(info.srtp_key.as_ref().unwrap()).unwrap();
    let (audio_pkt, _) = next(&relay, |p| p[0] == 3);
    let audio_rtp = crypto.unprotect(&audio_pkt[5..]).unwrap();
    let tw_seq = twcc::sequence(&audio_rtp).expect("audio RTP must carry TWCC seq");

    let push_rr = |pkt: &mut Vec<u8>| {
        let lsr = bwe::current_ntp_mid().wrapping_sub(3277u32);
        pkt.extend([0x81u8, 201u8, 0u8, 7u8]);
        pkt.extend(0x22222222u32.to_be_bytes());
        pkt.extend(0x11111111u32.to_be_bytes());
        pkt.push(0u8);
        pkt.extend([0u8, 0u8, 0u8]);
        pkt.extend(10u32.to_be_bytes());
        pkt.extend(500u32.to_be_bytes());
        pkt.extend(lsr.to_be_bytes());
        pkt.extend(0u32.to_be_bytes());
    };
    let push_nack = |pkt: &mut Vec<u8>, pid: u16| {
        pkt.extend([0x81u8, 205u8, 0u8, 3u8]);
        pkt.extend(0x22222222u32.to_be_bytes());
        pkt.extend(0x11111111u32.to_be_bytes());
        pkt.extend(pid.to_be_bytes());
        pkt.extend(0u16.to_be_bytes());
    };

    let mut next_seq = tw_seq.wrapping_add(1000u16);
    let mut quarter_ms = 4000i64;
    for step in 0u64..20u64 {
        let include_loss = step % 5u64 == 2u64;
        let missing_seq = next_seq.wrapping_add(3u16);
        let mut rec = twcc::Recorder::default();
        for j in 0u16..7u16 {
            let seq = next_seq.wrapping_add(j);
            quarter_ms += 28i64;
            if include_loss && j == 3u16 {
                continue;
            }
            rec.add(seq, quarter_ms);
        }
        next_seq = next_seq.wrapping_add(7u16);

        let fbs = rec.build(0x22222222u32, 0x11111111u32);
        assert_eq!(fbs.len(), 1usize);
        let mut pkt = vec![15u8];
        pkt.extend([7u8; 4]);
        if step == 0u64 || include_loss {
            push_rr(&mut pkt);
        }
        if include_loss {
            push_nack(&mut pkt, missing_seq);
        }
        pkt.extend(&fbs[0]);
        relay.send_to(&pkt, client).unwrap();
        thread::sleep(Duration::from_millis(50));
    }

    wait_until(|| {
        let c = media.snapshot(call_id).unwrap().counters;
        c["twcc_rx_fb"].as_u64().unwrap_or(0) >= 10
            && c["video_rtcp_nack"].as_u64().unwrap_or(0) >= 3
    });
    let c = media.snapshot(call_id).unwrap().counters;
    assert!(c["twcc_rx_fb"].as_u64().unwrap_or(0) >= 10);
    assert_eq!(c["video_rtcp_loss"], 0);
    assert!(c["video_rtcp_nack"].as_u64().unwrap_or(0) >= 3);
    assert!(c["bwe_kbps"].as_u64().unwrap_or(0) >= 1200);
    assert_eq!(c["video_suspended"], false);

    media.stop(call_id).unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn subscribe_video_raw_receives_annexb_frames_without_waking_mjpeg_decoder() {
    let relay = fake();
    let info = info(&relay, None);
    let media = UdpMedia::new(config());
    let (tx, _events) = mpsc::unbounded_channel();
    let call_id = 318u32;
    media.start(call_id, &info, CallRole::Callee, options(false, false), tx).unwrap();
    media.send_init(call_id).unwrap();
    let (init, client) = next(&relay, |p| p.len() > 31 && p[..2] == [1, 0x7e]);
    accept(&relay, &init, client, [7; 4]);
    next(&relay, |p| p.len() == 45);
    phone(&relay, client, &info, false);
    wait_until(|| media.snapshot(call_id).unwrap().counters["rtp_rx"] == 1);

    let token = media.snapshot(call_id).unwrap().video_token.unwrap();
    assert!(media.subscribe_video_raw("wrong-token").is_none());
    let mut raw_viewer = media.subscribe_video_raw(&token).unwrap();
    assert_eq!(media.snapshot(call_id).unwrap().video_viewers, 0usize);
    assert_eq!(media.video_decoder_stats(call_id), Some((0usize, 0usize)));

    let frames = video::synthetic_frames();
    let mut crypto = info.srtp_key.as_deref().and_then(Srtp::new);
    let mut seq = 1u16;
    for (idx, frame_bytes) in frames.iter().take(2).enumerate() {
        let ts = 9000u32 + (idx as u32) * 3000u32;
        let parts = wire::packetize_video_frame(frame_bytes);
        for (i, part) in parts.iter().enumerate() {
            relay
                .send_to(
                    &video_packet(seq, ts, part, i + 1 == parts.len(), 0x22222222, &mut crypto),
                    client,
                )
                .unwrap();
            seq = seq.wrapping_add(1);
        }
    }

    let first = tokio::time::timeout(Duration::from_secs(2), raw_viewer.recv())
        .await
        .expect("timed out waiting for first raw frame")
        .expect("raw viewer closed");
    assert_eq!(first.codec, 1u8);
    assert!(first.key);
    assert_eq!(first.timestamp_90k, 9000u32);
    assert!(!first.annexb.is_empty());

    let second = tokio::time::timeout(Duration::from_secs(2), raw_viewer.recv())
        .await
        .expect("timed out waiting for second raw frame")
        .expect("raw viewer closed");
    assert_eq!(second.codec, 1u8);
    assert!(!second.key);
    assert_eq!(second.timestamp_90k, 12000u32);
    assert!(!second.annexb.is_empty());

    // Late raw subscriber replays current GOP without waking MJPEG FFmpeg decoder.
    let mut late = media.subscribe_video_raw(&token).unwrap();
    let initial = late.take_initial();
    assert_eq!(initial.len(), 2usize);
    assert!(initial[0].key);
    assert!(!initial[1].key);
    assert_eq!(media.snapshot(call_id).unwrap().video_viewers, 0usize);
    assert_eq!(media.video_decoder_stats(call_id), Some((0usize, 0usize)));

    media.stop(call_id).unwrap();
    assert!(raw_viewer.is_closed());
    assert_eq!(raw_viewer.recv().await.err(), Some(RawViewerErr::Closed));
}

fn mobile_offer_json(relay: &UdpSocket, call_type: u8) -> serde_json::Value {
    let tok_offer = URL_SAFE_NO_PAD.encode([42u8; 115]);
    assert_eq!(tok_offer.len(), 154);
    let raw_key = "ExplicitMasterKey16Salt14Bytes";
    assert_eq!(raw_key.len(), 30);
    let addr = relay.local_addr().unwrap().to_string();
    json!({
        "act": "request",
        "callType": call_type,
        "session": tok_offer,
        "uidTo": 0x11111111u32,
        "uidFrom": 0x22222222u32,
        "rtpAddress": addr,
        "rtcpAddress": addr,
        "zrtc_config": json!({"srtpMode": 1, "srtpKey": raw_key}).to_string(),
        "extendData": json!({"callType": call_type, "platform": 1, "packetMode": 2, "srtpMode": 1}).to_string(),
        "codec": r##"[{"name":"opus/48000/2","payload":113,"frmPtime":20,"dynamicFptime":0},{"name":"opus/16000/1","payload":112,"frmPtime":20,"dynamicFptime":0}]"##,
    })
}

#[test]
fn mobile_offer_with_explicit_srtp_and_plain_opus_pt113_falls_back_both_directions_without_dead_media() {
    let relay = fake();
    let offer = mobile_offer_json(&relay, 0);
    let info = super::super::relay::incoming_mobile(&offer, &RelayInfo::default());
    assert!(info.is_mobile);
    assert!(info.srtp_fallback_plain);
    assert!(info.srtp_key.is_some());

    let media = UdpMedia::new(UdpConfig { dead_media: Duration::from_millis(800), ..config() });
    let (tx, mut rx) = mpsc::unbounded_channel();
    let call_id = 4140u32;
    media.start(call_id, &info, CallRole::Callee, options(false, false), tx).unwrap();
    media.send_init(call_id).unwrap();
    let (init, client) = next(&relay, |p| p.len() > 31 && p[..2] == [1, 0x7e]);
    accept(&relay, &init, client, [7u8; 4]);
    next(&relay, |p| p.len() == 45);

    let encoded = auto_probe_opus_payload();
    // Before mark_answered: 10 plain Opus packets must NOT trigger fallback.
    for seq in 1..=10u16 {
        let mut rtp = wire::rtp(seq, u32::from(seq) * 960, 0x22222222, &encoded, false, seq);
        assert_eq!(rtp[0], 0x90);
        assert_eq!(wire::rtp_header(&rtp), Some(20));
        rtp[1] = 113;
        let mut pkt = vec![4u8];
        pkt.extend(rtp);
        relay.send_to(&pkt, client).unwrap();
    }
    wait_until(|| media.snapshot(call_id).unwrap().counters["rtp_rx_srtp_fail"].as_u64().unwrap_or(0) == 10);
    assert_eq!(media.snapshot(call_id).unwrap().counters["rtp_rx"], 0);
    assert!(media.snapshot(call_id).unwrap().srtp_wired);
    while let Ok(ev) = rx.try_recv() {
        assert!(!matches!(ev, MediaEvent::SrtpFallback { .. }), "must not fall back before mark_answered");
    }

    media.mark_answered(call_id);
    let answered_at = Instant::now();

    // After mark_answered: counting starts fresh at 0 -> commits on packet 10 (seq 20).
    for seq in 11..=22u16 {
        let mut rtp = wire::rtp(seq, u32::from(seq) * 960, 0x22222222, &encoded, false, seq);
        rtp[1] = 113;
        let mut pkt = vec![4u8];
        pkt.extend(rtp);
        relay.send_to(&pkt, client).unwrap();
        if seq < 20 {
            wait_until(|| media.snapshot(call_id).unwrap().counters["rtp_rx_srtp_fail"].as_u64().unwrap_or(0) == u64::from(seq));
            assert_eq!(media.snapshot(call_id).unwrap().counters["rtp_rx"], 0);
            assert!(media.snapshot(call_id).unwrap().srtp_wired);
        }
    }

    wait_until(|| media.snapshot(call_id).unwrap().counters["rtp_rx"].as_u64().unwrap_or(0) >= 3);
    assert!(!media.snapshot(call_id).unwrap().srtp_wired);

    let key = info.srtp_key.as_ref().unwrap();
    let (out, _) = next(&relay, |p| {
        p[0] == 3 && Srtp::new(key).unwrap().unprotect(&p[5..]).is_none()
    });
    assert!(Srtp::new(key).unwrap().unprotect(&out[5..]).is_none());
    let pl = wire::rtp_payload(&out[5..]).expect("outgoing plain audio RTP payload");
    let mut decoder = opus::Decoder::new(16000, opus::Channels::Mono).unwrap();
    assert!(decoder.decode(pl, &mut [0i16; 1920], false).unwrap() > 0);

    let mut fallback_seen = false;
    while answered_at.elapsed() < Duration::from_millis(900) {
        while let Ok(ev) = rx.try_recv() {
            assert!(!matches!(ev, MediaEvent::MediaLost), "unexpected MediaLost after plain fallback");
            if ev == (MediaEvent::SrtpFallback { stream: "audio", pt: 113, packets: 10 }) {
                fallback_seen = true;
            }
        }
        thread::sleep(Duration::from_millis(20));
    }
    while let Ok(ev) = rx.try_recv() {
        assert!(!matches!(ev, MediaEvent::MediaLost), "unexpected MediaLost after plain fallback");
        if ev == (MediaEvent::SrtpFallback { stream: "audio", pt: 113, packets: 10 }) {
            fallback_seen = true;
        }
    }
    assert!(fallback_seen, "expected MediaEvent::SrtpFallback for audio PT=113");
    media.stop(call_id).unwrap();
}

#[test]
fn mobile_offer_with_real_srtp_stays_srtp_and_never_falls_back() {
    let relay = fake();
    let offer = mobile_offer_json(&relay, 0);
    let info = super::super::relay::incoming_mobile(&offer, &RelayInfo::default());
    assert!(info.srtp_key.is_some());
    assert!(info.srtp_fallback_plain);

    let media = UdpMedia::new(config());
    let (tx, mut rx) = mpsc::unbounded_channel();
    let call_id = 4141u32;
    media.start(call_id, &info, CallRole::Callee, options(false, false), tx).unwrap();
    media.send_init(call_id).unwrap();
    let (init, client) = next(&relay, |p| p.len() > 31 && p[..2] == [1, 0x7e]);
    accept(&relay, &init, client, [7u8; 4]);
    media.mark_answered(call_id);
    next(&relay, |p| p.len() == 45);

    let encoded = auto_probe_opus_payload();
    let key = info.srtp_key.as_ref().unwrap();
    let mut peer_srtp = Srtp::new(key).unwrap();
    for seq in 1..=3u16 {
        let mut rtp = wire::rtp(seq, u32::from(seq) * 960, 0x22222222, &encoded, false, seq);
        rtp[1] = 113;
        let mut pkt = vec![4u8];
        pkt.extend(peer_srtp.protect(&rtp).unwrap());
        relay.send_to(&pkt, client).unwrap();
    }

    wait_until(|| media.snapshot(call_id).unwrap().counters["rtp_rx"].as_u64().unwrap_or(0) > 0);
    assert!(media.snapshot(call_id).unwrap().srtp_wired);

    for seq in 4..=15u16 {
        let mut rtp = wire::rtp(seq, u32::from(seq) * 960, 0x22222222, &encoded, false, seq);
        rtp[1] = 113;
        let mut pkt = vec![4u8];
        pkt.extend(rtp);
        relay.send_to(&pkt, client).unwrap();
    }
    wait_until(|| media.snapshot(call_id).unwrap().counters["rtp_rx_srtp_fail"].as_u64().unwrap_or(0) >= 12);
    assert!(media.snapshot(call_id).unwrap().srtp_wired);

    while let Ok(ev) = rx.try_recv() {
        assert!(!matches!(ev, MediaEvent::SrtpFallback { .. }), "authenticated SRTP call must never emit SrtpFallback");
        assert!(!matches!(ev, MediaEvent::SrtpAuto { .. }));
    }

    let (out, _) = next(&relay, |p| p[0] == 3);
    assert!(Srtp::new(key).unwrap().unprotect(&out[5..]).is_some());
    media.stop(call_id).unwrap();
}

#[test]
fn mobile_video_and_audio_share_srtp_fallback_and_plain_mode() {
    let relay = fake();
    let offer = mobile_offer_json(&relay, 1);
    let info = super::super::relay::incoming_mobile(&offer, &RelayInfo::default());
    assert!(info.is_mobile);
    assert!(info.srtp_fallback_plain);
    assert!(info.srtp_key.is_some());

    let media = UdpMedia::new(config());
    let (tx, mut rx) = mpsc::unbounded_channel();
    let call_id = 4142u32;
    media.start(call_id, &info, CallRole::Callee, options(false, false), tx).unwrap();
    media.send_init(call_id).unwrap();
    let (init, client) = next(&relay, |p| p.len() > 31 && p[..2] == [1, 0x7e]);
    accept(&relay, &init, client, [7u8; 4]);
    next(&relay, |p| p.len() == 45);

    let mut no_crypto = None;
    let plain_idr = [0x65u8, 0x88, 0x01, 0x02, 0x03, 0x04, 0x05, 0x06, 0x07, 0x08, 0x09, 0x0a];
    // Before mark_answered: 10 plain video packets must NOT trigger fallback.
    for seq in 1..=10u16 {
        let pkt = video_packet_pt(seq, u32::from(seq) * 3000, 97, &plain_idr, true, 0x22222222, &mut no_crypto);
        relay.send_to(&pkt, client).unwrap();
    }
    wait_until(|| media.snapshot(call_id).unwrap().counters["video_bad_srtp"] == 10);
    assert_eq!(media.snapshot(call_id).unwrap().counters["video_rx"], 0);
    assert!(media.snapshot(call_id).unwrap().srtp_wired);
    while let Ok(ev) = rx.try_recv() {
        assert!(!matches!(ev, MediaEvent::SrtpFallback { .. }), "video must not fall back before mark_answered");
    }

    media.mark_answered(call_id);

    // After mark_answered: counting starts fresh at 0 -> commits on packet 10 (seq 20).
    for seq in 11..=20u16 {
        let pkt = video_packet_pt(seq, u32::from(seq) * 3000, 97, &plain_idr, true, 0x22222222, &mut no_crypto);
        relay.send_to(&pkt, client).unwrap();
        if seq < 20 {
            wait_until(|| media.snapshot(call_id).unwrap().counters["video_bad_srtp"] == u64::from(seq));
            assert_eq!(media.snapshot(call_id).unwrap().counters["video_rx"], 0);
            assert!(media.snapshot(call_id).unwrap().srtp_wired);
        }
    }
    wait_until(|| media.snapshot(call_id).unwrap().counters["video_rx"] == 1);
    assert!(!media.snapshot(call_id).unwrap().srtp_wired);

    let mut video_fallback_seen = false;
    let at = Instant::now();
    while at.elapsed() < Duration::from_secs(1) {
        if let Ok(MediaEvent::SrtpFallback { stream: "video", pt: 97, packets: 10 }) = rx.try_recv() {
            video_fallback_seen = true;
            break;
        }
        thread::sleep(Duration::from_millis(5));
    }
    assert!(video_fallback_seen, "video plain stream must emit SrtpFallback");

    let encoded = auto_probe_opus_payload();
    let mut rtp = wire::rtp(1, 960, 0x22222222, &encoded, false, 1);
    rtp[1] = 113;
    let mut audio_pkt = vec![4u8];
    audio_pkt.extend(rtp);
    relay.send_to(&audio_pkt, client).unwrap();
    wait_until(|| media.snapshot(call_id).unwrap().counters["rtp_rx"].as_u64().unwrap_or(0) > 0);

    let key = info.srtp_key.as_ref().unwrap();
    let (out, _) = next(&relay, |p| {
        p[0] == 3 && Srtp::new(key).unwrap().unprotect(&p[5..]).is_none()
    });
    assert!(Srtp::new(key).unwrap().unprotect(&out[5..]).is_none());
    let pl = wire::rtp_payload(&out[5..]).expect("outgoing plain audio RTP payload");
    let mut decoder = opus::Decoder::new(16000, opus::Channels::Mono).unwrap();
    assert!(decoder.decode(pl, &mut [0i16; 1920], false).unwrap() > 0);
    media.stop(call_id).unwrap();
}

#[test]
fn mobile_caller_accepts_audio_pt113() {
    assert!(accepts_audio_pt(CallRole::Caller, 113, true));
    assert!(!accepts_audio_pt(CallRole::Caller, 113, false));
}

#[test]
fn mobile_srtp_tag32_blocks_plain_fallback_and_keeps_srtp() {
    let relay = fake();
    let offer = mobile_offer_json(&relay, 0);
    let info = super::super::relay::incoming_mobile(&offer, &RelayInfo::default());
    let key = info.srtp_key.as_ref().unwrap();
    assert!(info.srtp_fallback_plain);

    let media = UdpMedia::new(config());
    let (tx, mut rx) = mpsc::unbounded_channel();
    let call_id = 4143u32;
    media.start(call_id, &info, CallRole::Callee, options(false, false), tx).unwrap();
    media.send_init(call_id).unwrap();
    let (init, client) = next(&relay, |p| p.len() > 31 && p[..2] == [1, 0x7e]);
    accept(&relay, &init, client, [7u8; 4]);
    media.mark_answered(call_id);
    next(&relay, |p| p.len() == 45);

    let mut peer_srtp32 = Srtp::with_tag_len(key, 4).unwrap();
    let rx80 = Srtp::new(key).unwrap();
    for seq in 1..=12u16 {
        let mut chosen_rtp = None;
        for b0 in 0u8..=255u8 {
            let mut plain_buf = [0x11u8; 24];
            plain_buf[0] = b0;
            let mut rtp = wire::rtp(seq, u32::from(seq) * 960, 0x22222222, &plain_buf, false, seq);
            rtp[1] = 113;
            let enc32 = peer_srtp32.clone().protect(&rtp).unwrap();
            if rx80.diagnose_fail(&enc32) == SrtpFailKind::AuthTag
                && rx80.matches_tag_len(&enc32, 4)
                && wire::rtp_payload(&enc32).is_some_and(|pl| {
                    opus::Decoder::new(16000, opus::Channels::Mono)
                        .ok()
                        .and_then(|mut dec| dec.decode(pl, &mut [0i16; 1920], false).ok())
                        .is_some_and(|n| n > 0)
                })
            {
                chosen_rtp = Some(rtp);
                break;
            }
        }
        let rtp = chosen_rtp.expect("expected 32-bit SRTP packet whose ciphertext passes opus decode probe");
        let enc32 = peer_srtp32.protect(&rtp).unwrap();
        let mut pkt = vec![4u8];
        pkt.extend(enc32);
        relay.send_to(&pkt, client).unwrap();
    }
    wait_until(|| media.snapshot(call_id).unwrap().counters["rtp_rx_srtp_fail"].as_u64().unwrap_or(0) >= 12);
    let snap = media.snapshot(call_id).unwrap();
    assert!(snap.srtp_wired);
    assert_eq!(snap.counters["rtp_rx"], 0);
    assert_eq!(snap.counters["srtp_fail_tag32"], true);

    let encoded = auto_probe_opus_payload();
    for seq in 13..=24u16 {
        let mut rtp = wire::rtp(seq, u32::from(seq) * 960, 0x22222222, &encoded, false, seq);
        rtp[1] = 113;
        let mut pkt = vec![4u8];
        pkt.extend(rtp);
        relay.send_to(&pkt, client).unwrap();
    }
    wait_until(|| media.snapshot(call_id).unwrap().counters["rtp_rx_srtp_fail"].as_u64().unwrap_or(0) >= 24);
    assert!(media.snapshot(call_id).unwrap().srtp_wired);
    assert_eq!(media.snapshot(call_id).unwrap().counters["rtp_rx"], 0);

    while let Ok(ev) = rx.try_recv() {
        assert!(!matches!(ev, MediaEvent::SrtpFallback { .. }), "tag32 SRTP must block SrtpFallback");
        assert!(!matches!(ev, MediaEvent::SrtpAuto { .. }));
    }

    let (out, _) = next(&relay, |p| p[0] == 3);
    assert!(Srtp::new(key).unwrap().unprotect(&out[5..]).is_some());
    media.stop(call_id).unwrap();
}

#[test]
fn mobile_plain_rtp_on_joined_backup_relay_falls_back_and_follows_when_primary_silent() {
    let mut probe = SrtpAutoProbe::new(true);
    for _ in 0..5 {
        assert!(!probe.observe_plain_relay(0, true, 0x22222222));
        assert!(!probe.observe_plain_relay(1, true, 0x22222222));
    }
    assert!(!probe.observe_plain_relay(0, false, 0x22222222));
    for n in 6..=9 {
        assert!(!probe.observe_plain_relay(1, true, 0x22222222), "committed early at {n}");
    }
    assert!(probe.observe_plain_relay(1, true, 0x22222222));

    let primary = fake();
    let backup = fake();
    let offer = mobile_offer_json(&primary, 0);
    let mut info = super::super::relay::incoming_mobile(&offer, &RelayInfo::default());
    info.backup_relays.push(RelayEndpoint {
        rtp_address: backup.local_addr().unwrap().to_string(),
        rtcp_address: backup.local_addr().unwrap().to_string(),
    });
    assert!(info.srtp_fallback_plain);

    let media = UdpMedia::new(UdpConfig { dead_media: Duration::from_millis(800), ..config() });
    let (tx, mut rx) = mpsc::unbounded_channel();
    let call_id = 4144u32;
    media.start(call_id, &info, CallRole::Callee, options(false, true), tx).unwrap();
    media.send_init(call_id).unwrap();
    let (ia, client) = next(&primary, |p| p.len() > 31 && p[..2] == [1, 0x7e]);
    let (ib, _) = next(&backup, |p| p.len() > 31 && p[..2] == [1, 0x7e]);
    accept(&primary, &ia, client, [1u8; 4]);
    accept(&backup, &ib, client, [2u8; 4]);
    next(&primary, |p| p.len() == 45);
    next(&backup, |p| p.len() == 45);
    media.mark_answered(call_id);
    let answered_at = Instant::now();

    let encoded = auto_probe_opus_payload();
    for seq in 1..=12u16 {
        let mut rtp = wire::rtp(seq, u32::from(seq) * 960, 0x22222222, &encoded, false, seq);
        rtp[1] = 113;
        let mut pkt = vec![4u8];
        pkt.extend(rtp);
        backup.send_to(&pkt, client).unwrap();
    }

    wait_until(|| media.snapshot(call_id).unwrap().counters["rtp_rx"].as_u64().unwrap_or(0) >= 3);
    let snap = media.snapshot(call_id).unwrap();
    assert_eq!(snap.counters["relay_selected"], 1);
    assert_eq!(snap.counters["relay_switched"], 1);
    assert!(!snap.srtp_wired);

    let key = info.srtp_key.as_ref().unwrap();
    let (out, _) = next(&backup, |p| {
        p[0] == 3 && Srtp::new(key).unwrap().unprotect(&p[5..]).is_none()
    });
    assert!(Srtp::new(key).unwrap().unprotect(&out[5..]).is_none());
    let pl = wire::rtp_payload(&out[5..]).expect("outgoing plain audio RTP payload on backup");
    let mut decoder = opus::Decoder::new(16000, opus::Channels::Mono).unwrap();
    assert!(decoder.decode(pl, &mut [0i16; 1920], false).unwrap() > 0);

    let mut fallback_seen = false;
    while answered_at.elapsed() < Duration::from_millis(900) {
        while let Ok(ev) = rx.try_recv() {
            assert!(!matches!(ev, MediaEvent::MediaLost), "unexpected MediaLost on backup plain fallback");
            if ev == (MediaEvent::SrtpFallback { stream: "audio", pt: 113, packets: 10 }) {
                fallback_seen = true;
            }
        }
        thread::sleep(Duration::from_millis(20));
    }
    while let Ok(ev) = rx.try_recv() {
        assert!(!matches!(ev, MediaEvent::MediaLost), "unexpected MediaLost on backup plain fallback");
        if ev == (MediaEvent::SrtpFallback { stream: "audio", pt: 113, packets: 10 }) {
            fallback_seen = true;
        }
    }
    assert!(fallback_seen, "expected MediaEvent::SrtpFallback when primary silent and backup carries plain RTP");
    media.stop(call_id).unwrap();
}

#[test]
fn mobile_pt113_rx_uses_48khz_clock_for_jitter_and_rx_stats() {
    assert_eq!(audio_pt_clock_hz(113, true), 48_000);
    assert_eq!(audio_pt_clock_hz(113, false), 16_000);
    assert_eq!(audio_pt_clock_hz(112, true), 16_000);
    assert_eq!(audio_pt_clock_hz(112, false), 16_000);

    let relay = fake();
    let mut info = info(&relay, None);
    info.srtp_key = None;
    info.is_mobile = true;

    let media = UdpMedia::new(config());
    let (tx, _rx) = mpsc::unbounded_channel();
    let call_id = 4145u32;
    media.start(call_id, &info, CallRole::Callee, options(false, false), tx).unwrap();
    media.send_init(call_id).unwrap();
    let (init, client) = next(&relay, |p| p.len() > 31 && p[..2] == [1, 0x7e]);
    accept(&relay, &init, client, [7u8; 4]);
    media.mark_answered(call_id);
    next(&relay, |p| p.len() == 45);

    let encoded = auto_probe_opus_payload();
    for seq in 1..=4u16 {
        if seq > 1 {
            thread::sleep(Duration::from_millis(65));
        }
        let mut rtp = wire::rtp(seq, u32::from(seq) * 960, 0x22222222, &encoded, false, seq);
        rtp[1] = 113;
        let mut pkt = vec![4u8];
        pkt.extend(rtp);
        relay.send_to(&pkt, client).unwrap();
    }

    wait_until(|| media.snapshot(call_id).unwrap().counters["rtp_rx"].as_u64().unwrap_or(0) >= 4);
    let target_ms = media.snapshot(call_id).unwrap().counters["jitter_target_ms"].as_u64().unwrap();
    assert!(target_ms >= 40, "expected PT 113 48kHz jitter target >= 40ms, got {target_ms}");
    media.stop(call_id).unwrap();
}

#[test]
fn mobile_srtp80_candidate_key_on_backup_relay_blocks_plain_fallback_when_primary_silent() {
    let primary = fake();
    let backup = fake();
    let offer = mobile_offer_json(&primary, 0);
    let mut info = super::super::relay::incoming_mobile(&offer, &RelayInfo::default());
    info.backup_relays.push(RelayEndpoint {
        rtp_address: backup.local_addr().unwrap().to_string(),
        rtcp_address: backup.local_addr().unwrap().to_string(),
    });
    assert!(info.srtp_fallback_plain);
    let primary_key = info.srtp_key.clone().unwrap();
    let candidate_key = info
        .srtp_key_candidates
        .iter()
        .find(|(_, k)| k != &primary_key)
        .unwrap()
        .1
        .clone();

    let media = UdpMedia::new(config());
    let (tx, mut rx) = mpsc::unbounded_channel();
    let call_id = 4146u32;
    media.start(call_id, &info, CallRole::Callee, options(false, true), tx).unwrap();
    media.send_init(call_id).unwrap();
    let (ia, client) = next(&primary, |p| p.len() > 31 && p[..2] == [1, 0x7e]);
    let (ib, _) = next(&backup, |p| p.len() > 31 && p[..2] == [1, 0x7e]);
    accept(&primary, &ia, client, [1u8; 4]);
    accept(&backup, &ib, client, [2u8; 4]);
    next(&primary, |p| p.len() == 45);
    next(&backup, |p| p.len() == 45);
    media.mark_answered(call_id);

    let mut peer_srtp80 = Srtp::new(&candidate_key).unwrap();
    let primary_rx80 = Srtp::new(&primary_key).unwrap();
    let candidate_rx80 = Srtp::new(&candidate_key).unwrap();
    for seq in 1..=12u16 {
        let mut chosen_rtp = None;
        for b0 in 0u8..=255u8 {
            let mut plain_buf = [0x11u8; 24];
            plain_buf[0] = b0;
            let mut rtp = wire::rtp(seq, u32::from(seq) * 960, 0x22222222, &plain_buf, false, seq);
            rtp[1] = 113;
            let enc80 = peer_srtp80.clone().protect(&rtp).unwrap();
            if primary_rx80.diagnose_fail(&enc80) == SrtpFailKind::AuthTag
                && !primary_rx80.matches_tag_len(&enc80, 4)
                && !candidate_rx80.matches_tag_len(&enc80, 4)
                && candidate_rx80.matches_tag_len(&enc80, 10)
                && wire::rtp_payload(&enc80).is_some_and(|pl| {
                    opus::Decoder::new(16000, opus::Channels::Mono)
                        .ok()
                        .and_then(|mut dec| dec.decode(pl, &mut [0i16; 1920], false).ok())
                        .is_some_and(|n| n > 0)
                })
            {
                chosen_rtp = Some(rtp);
                break;
            }
        }
        let rtp = chosen_rtp.expect("expected 80-bit candidate SRTP packet whose ciphertext passes opus decode probe");
        let enc80 = peer_srtp80.protect(&rtp).unwrap();
        let mut pkt = vec![4u8];
        pkt.extend(enc80);
        backup.send_to(&pkt, client).unwrap();
    }
    wait_until(|| media.snapshot(call_id).unwrap().counters["rtp_rx_srtp_fail"].as_u64().unwrap_or(0) >= 12);
    let snap = media.snapshot(call_id).unwrap();
    assert!(snap.srtp_wired);
    assert_eq!(snap.counters["rtp_rx"], 0);
    assert_eq!(snap.counters["relay_selected"], 0);

    let encoded = auto_probe_opus_payload();
    for seq in 13..=24u16 {
        let mut rtp = wire::rtp(seq, u32::from(seq) * 960, 0x22222222, &encoded, false, seq);
        rtp[1] = 113;
        let mut pkt = vec![4u8];
        pkt.extend(rtp);
        backup.send_to(&pkt, client).unwrap();
    }
    wait_until(|| media.snapshot(call_id).unwrap().counters["rtp_rx_srtp_fail"].as_u64().unwrap_or(0) >= 24);
    let snap = media.snapshot(call_id).unwrap();
    assert!(snap.srtp_wired);
    assert_eq!(snap.counters["rtp_rx"], 0);

    while let Ok(ev) = rx.try_recv() {
        assert!(!matches!(ev, MediaEvent::SrtpFallback { .. }), "candidate SRTP on backup must block SrtpFallback");
        assert!(!matches!(ev, MediaEvent::SrtpAuto { .. }));
    }

    let (out, _) = next(&primary, |p| p[0] == 3);
    assert!(Srtp::new(&primary_key).unwrap().unprotect(&out[5..]).is_some());
    media.stop(call_id).unwrap();
}

#[test]
fn mobile_video_srtp80_candidate_key_on_backup_relay_blocks_plain_fallback_when_primary_silent() {
    let primary = fake();
    let backup = fake();
    let offer = mobile_offer_json(&primary, 1);
    let mut info = super::super::relay::incoming_mobile(&offer, &RelayInfo::default());
    info.backup_relays.push(RelayEndpoint {
        rtp_address: backup.local_addr().unwrap().to_string(),
        rtcp_address: backup.local_addr().unwrap().to_string(),
    });
    assert!(info.srtp_fallback_plain);
    let primary_key = info.srtp_key.clone().unwrap();
    let candidate_key = info
        .srtp_key_candidates
        .iter()
        .find(|(_, k)| k != &primary_key)
        .unwrap()
        .1
        .clone();

    let media = UdpMedia::new(config());
    let (tx, mut rx) = mpsc::unbounded_channel();
    let call_id = 4147u32;
    media.start(call_id, &info, CallRole::Callee, options(false, true), tx).unwrap();
    media.send_init(call_id).unwrap();
    let (ia, client) = next(&primary, |p| p.len() > 31 && p[..2] == [1, 0x7e]);
    let (ib, _) = next(&backup, |p| p.len() > 31 && p[..2] == [1, 0x7e]);
    accept(&primary, &ia, client, [1u8; 4]);
    accept(&backup, &ib, client, [2u8; 4]);
    next(&primary, |p| p.len() == 45);
    next(&backup, |p| p.len() == 45);
    media.mark_answered(call_id);

    let mut peer_srtp80 = Some(Srtp::new(&candidate_key).unwrap());
    let primary_rx80 = Srtp::new(&primary_key).unwrap();
    let candidate_rx80 = Srtp::new(&candidate_key).unwrap();
    for seq in 1..=12u16 {
        let mut chosen_nal = None;
        for b0 in 0u8..=255u8 {
            let mut plain_nal = [0x11u8; 16];
            plain_nal[0] = b0;
            let mut trial = peer_srtp80.clone();
            let pkt = video_packet_pt(seq, u32::from(seq) * 3000, 97, &plain_nal, true, 0x22222222, &mut trial);
            let enc80 = &pkt[1..];
            if primary_rx80.diagnose_fail(enc80) == SrtpFailKind::AuthTag
                && !primary_rx80.matches_tag_len(enc80, 4)
                && !candidate_rx80.matches_tag_len(enc80, 4)
                && candidate_rx80.matches_tag_len(enc80, 10)
                && wire::rtp_payload(enc80)
                    .is_some_and(|pl| h264::looks_like_plain_video_payload(pl, Some(h264::Codec::H264)))
            {
                chosen_nal = Some(plain_nal);
                break;
            }
        }
        let plain_nal = chosen_nal.expect("expected 80-bit candidate video SRTP packet whose ciphertext passes H264 plain probe");
        let pkt = video_packet_pt(seq, u32::from(seq) * 3000, 97, &plain_nal, true, 0x22222222, &mut peer_srtp80);
        backup.send_to(&pkt, client).unwrap();
    }
    wait_until(|| media.snapshot(call_id).unwrap().counters["video_bad_srtp"].as_u64().unwrap_or(0) >= 12);
    let snap = media.snapshot(call_id).unwrap();
    assert!(snap.srtp_wired);
    assert_eq!(snap.counters["video_rx"], 0);

    let plain_idr = [0x65u8, 0x88, 0x01, 0x02, 0x03, 0x04, 0x05, 0x06, 0x07, 0x08, 0x09, 0x0a];
    let mut no_crypto = None;
    for seq in 13..=24u16 {
        let pkt = video_packet_pt(seq, u32::from(seq) * 3000, 97, &plain_idr, true, 0x22222222, &mut no_crypto);
        backup.send_to(&pkt, client).unwrap();
    }
    wait_until(|| media.snapshot(call_id).unwrap().counters["video_bad_srtp"].as_u64().unwrap_or(0) >= 24);
    let snap = media.snapshot(call_id).unwrap();
    assert!(snap.srtp_wired);
    assert_eq!(snap.counters["video_rx"], 0);

    while let Ok(ev) = rx.try_recv() {
        assert!(!matches!(ev, MediaEvent::SrtpFallback { .. }), "candidate video SRTP on backup must block SrtpFallback");
        assert!(!matches!(ev, MediaEvent::SrtpAuto { .. }));
    }

    media.stop(call_id).unwrap();
}

#[test]
fn pc_pt113_rx_keeps_16khz_clock_for_jitter_and_rtcp() {
    assert_eq!(audio_pt_clock_hz(113, false), 16_000);
    let mut rx_stats = wire::RxStats::new(16_000);
    rx_stats.set_clock_hz(audio_pt_clock_hz(113, false));
    for seq in 1..=10u16 {
        rx_stats.on_packet(seq, u32::from(seq) * 320, 0x22222222, f64::from(seq) * 20.0);
    }
    assert_eq!(rx_stats.block(200.0).unwrap().jitter, 0);

    let relay = fake();
    let mut info = info(&relay, None);
    info.srtp_key = None;
    info.is_mobile = false;

    let media = UdpMedia::new(config());
    let (tx, _rx) = mpsc::unbounded_channel();
    let call_id = 4148u32;
    media.start(call_id, &info, CallRole::Callee, options(false, false), tx).unwrap();
    media.send_init(call_id).unwrap();
    let (init, client) = next(&relay, |p| p.len() > 31 && p[..2] == [1, 0x7e]);
    accept(&relay, &init, client, [7u8; 4]);
    media.mark_answered(call_id);
    next(&relay, |p| p.len() == 45);

    let encoded = auto_probe_opus_payload();
    for seq in 1..=4u16 {
        if seq > 1 {
            thread::sleep(Duration::from_millis(90));
        }
        let mut rtp = wire::rtp(seq, u32::from(seq) * 1600, 0x22222222, &encoded, false, seq);
        rtp[1] = 113;
        let mut pkt = vec![4u8];
        pkt.extend(rtp);
        relay.send_to(&pkt, client).unwrap();
    }

    wait_until(|| media.snapshot(call_id).unwrap().counters["rtp_rx"].as_u64().unwrap_or(0) >= 4);
    assert_eq!(media.snapshot(call_id).unwrap().counters["jitter_target_ms"], 20);
    media.stop(call_id).unwrap();
}

#[tokio::test]
async fn self_video_preview_falls_back_to_self_pictures_when_cam_feed_is_none() {
    let relay = fake();
    let info = info(&relay, None);
    let media = UdpMedia::new(config());
    let (events, _rx) = mpsc::unbounded_channel();
    let call_id = 4149u32;
    media.start(call_id, &info, CallRole::Caller, options(false, false), events).unwrap();
    media.send_init(call_id).unwrap();
    let (init, client) = next(&relay, |p| p.len() > 31 && p[..2] == [1, 0x7e]);
    accept(&relay, &init, client, [7u8; 4]);

    media.control(
        call_id,
        &MediaCommand {
            target: "video".into(),
            action: "start".into(),
            settings: json!({
                "camera_url": "test",
                "video": {"width": 320, "height": 180, "fps": 15, "bitrate_kbps": 200}
            }),
        },
    ).unwrap();

    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    while media.snapshot(call_id).unwrap().counters["video_frames_tx"] == 0 {
        assert!(tokio::time::Instant::now() < deadline, "no outgoing video frame from test camera");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }

    // Demand-driven: before viewer/snapshot, self_pictures has not spawned a decoder.
    {
        let slot = media.session.lock().unwrap();
        let s = &slot.as_ref().unwrap().shared;
        assert!(s.cam_feed.lock().unwrap().is_none());
        assert_eq!(s.self_pictures.total_spawns.load(Ordering::Acquire), 0);
    }

    let mut viewer = media.subscribe_self_video(call_id).expect("expected self_video viewer via self_pictures fallback");
    let snap_deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    let jpeg = loop {
        if let Some(Some(bytes)) = media.self_video_snapshot(call_id) {
            break bytes;
        }
        assert!(tokio::time::Instant::now() < snap_deadline, "timed out waiting for self_video_snapshot");
        tokio::time::sleep(Duration::from_millis(20)).await;
    };
    assert!(jpeg.starts_with(&[0xff, 0xd8]));
    assert!(jpeg.ends_with(&[0xff, 0xd9]));
    if viewer.borrow().is_none() {
        let _ = tokio::time::timeout(Duration::from_secs(2), viewer.changed()).await;
    }
    assert!(viewer.borrow().as_ref().is_some_and(|p| p.jpeg.starts_with(&[0xff, 0xd8])));

    media.control(
        call_id,
        &MediaCommand {
            target: "video".into(),
            action: "stop".into(),
            settings: json!({}),
        },
    ).unwrap();
    assert!(media.self_video_snapshot(call_id).flatten().is_none());
    media.stop(call_id).unwrap();
    assert!(media.self_video_snapshot(call_id).is_none());
}

#[test]
fn mic_gap_samples_counts_only_actual_silence_frames_including_past_500ms() {
    let relay = fake();
    relay.set_read_timeout(Some(Duration::from_millis(500))).unwrap();
    let info = info(&relay, None);
    let mut cfg = config();
    cfg.voice_hold = Duration::from_millis(160);
    let media = UdpMedia::new(cfg);
    let (tx, _) = mpsc::unbounded_channel();
    media.start(46, &info, CallRole::Callee, options(false, false), tx).unwrap();
    media.send_init(46).unwrap();
    let (init, client) = next(&relay, |p| p.len() > 31 && p[..2] == [1, 0x7e]);
    accept(&relay, &init, client, [8; 4]);
    next(&relay, |p| p.len() == 45);

    assert_eq!(media.snapshot(46).unwrap().counters["mic_gap_samples"], 0);

    relay.set_nonblocking(true).unwrap();
    let mut buf = [0u8; 4096];
    while relay.recv_from(&mut buf).is_ok() {}
    relay.set_nonblocking(false).unwrap();
    relay.set_read_timeout(Some(Duration::from_millis(500))).unwrap();

    let tx_before = media.snapshot(46).unwrap().counters["rtp_tx"].as_u64().unwrap();
    let pcm: Vec<u8> = (0..320)
        .flat_map(|i| (((i as f64 * 0.2).sin() * 3000.0) as i16).to_le_bytes())
        .collect();
    media.send_pcm(46, &pcm).unwrap();
    let _ = next(&relay, |p| p[0] == 3 && p.len() > 45);
    wait_until(|| media.snapshot(46).unwrap().counters["rtp_tx"].as_u64().unwrap() > tx_before);
    let voice_snap = media.snapshot(46).unwrap().counters;
    let tx_voice = voice_snap["rtp_tx"].as_u64().unwrap();
    assert_eq!(voice_snap["mic_gap_samples"], 0);

    thread::sleep(Duration::from_millis(80));
    assert_eq!(media.snapshot(46).unwrap().counters["mic_gap_samples"], 0);

    thread::sleep(Duration::from_millis(800));
    let after_snap = media.snapshot(46).unwrap().counters;
    let tx_after = after_snap["rtp_tx"].as_u64().unwrap();
    let gap_after = after_snap["mic_gap_samples"].as_u64().unwrap();
    assert_eq!(gap_after, (tx_after - tx_voice) * audio::SAMPLES as u64);
    assert!(
        gap_after > 25 * audio::SAMPLES as u64,
        "expected >25 silence frames past 500ms, got {gap_after}"
    );
    media.stop(46).unwrap();
}
