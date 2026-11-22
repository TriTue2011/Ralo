use super::*;
use base64::{Engine,engine::general_purpose::URL_SAFE_NO_PAD};

fn config()->UdpConfig {UdpConfig {allow_loopback:true,ping_interval:Duration::from_millis(25),probe_delay:Duration::from_millis(5),..Default::default()}}
fn fake()->UdpSocket {let s=UdpSocket::bind("127.0.0.1:0").unwrap();s.set_read_timeout(Some(Duration::from_millis(500))).unwrap();s}
fn info(a:&UdpSocket,b:Option<&UdpSocket>)->RelayInfo {RelayInfo {rtp_address:a.local_addr().unwrap().to_string(),rtcp_address:a.local_addr().unwrap().to_string(),
    session_id:URL_SAFE_NO_PAD.encode([42;115]),token:URL_SAFE_NO_PAD.encode([42;115]),local_session:Some(0x11111111),peer_session:Some(0x22222222),codec:"opus".into(),
    srtp_key:Some(URL_SAFE_NO_PAD.encode([42;115]).as_bytes()[..30].to_vec()),
    backup_relays:b.map(|b|vec![RelayEndpoint {rtp_address:b.local_addr().unwrap().to_string(),rtcp_address:b.local_addr().unwrap().to_string()}]).unwrap_or_default()}}
fn next(s:&UdpSocket,predicate:impl Fn(&[u8])->bool)->(Vec<u8>,SocketAddr) {
    let start=Instant::now();let mut buf=[0;4096];loop {match s.recv_from(&mut buf){Ok((n,a)) if predicate(&buf[..n])=>return (buf[..n].to_vec(),a),Ok(_)=>(),Err(e)=>panic!("fake relay timeout: {e}")};assert!(start.elapsed()<Duration::from_secs(2));}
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
fn dual_family_advertisement_retains_primary_socket_and_still_checks_all_ips() {
    let a=fake();let mut info=info(&a,None);info.backup_relays.push(RelayEndpoint {rtp_address:"[2001:4860:4860::8888]:14200".into(),rtcp_address:"[2001:4860:4860::8888]:14201".into()});
    let media=UdpMedia::new(config());let (tx,_)=mpsc::unbounded_channel();media.start(27,&info,CallRole::Callee,options(true,true),tx).unwrap();media.send_init(27).unwrap();
    let (init,client)=next(&a,|p|p.len()>31&&p[1]==0x7e);assert!(client.is_ipv4());accept(&a,&init,client,[1;4]);next(&a,|p|p.len()==45);media.stop(27).unwrap();
    info.backup_relays[0].rtp_address="[fc00::1]:14200".into();let (tx,_)=mpsc::unbounded_channel();assert_eq!(media.start(27,&info,CallRole::Caller,options(true,true),tx),Err(MediaError::Start));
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
    let (recovery,_)=next(&relay,is_pli);assert_eq!(recovery,pli);assert!(first_pli.elapsed()>=Duration::from_millis(1450));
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
