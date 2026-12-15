//! PCM16 mono 16 kHz / 20 ms, like Python audio_tx and call_audio.
use std::{process::Stdio, time::Duration};
use tokio::{io::{AsyncReadExt,AsyncWriteExt}, sync::mpsc};
use super::source::{self, Source};

pub const SAMPLES:usize=320;
pub const FRAME_BYTES:usize=640;
pub const MAX_FILE:usize=8*1024*1024;
pub const MAX_SECONDS:usize=300;
pub struct PcmFrame { pub samples:Vec<i16>, pub microphone:bool }
pub fn gain(pcm:&mut [i16], percent:f64) {
    for x in pcm {*x=(f64::from(*x)*percent/100.0).round_ties_even().clamp(-32768.0,32767.0) as i16;}
}
/// Python audio_gain.MicAgc: boost quiet microphones, release quickly on peaks.
pub struct MicAgc {gain:f64, envelope:f64, max:f64}
impl MicAgc {
    pub fn new(max_db:f64)->Self {Self {gain:1.0,envelope:0.0,max:10f64.powf(max_db/20.0)}}
    pub fn process(&mut self,pcm:&mut [i16]) {
        let peak=pcm.iter().map(|n|f64::from(*n).abs()).fold(0.0,f64::max);
        self.envelope=if peak>self.envelope{peak}else{self.envelope+0.1*(peak-self.envelope)};
        if self.envelope>=200.0 {let want=(7000.0/self.envelope).clamp(1.0,self.max);self.gain+=if want<self.gain{0.5}else{0.03}*(want-self.gain);}
        else{self.gain+=0.01*(1.0-self.gain);}
        if self.gain<=1.001&&peak<=24000.0{return;}
        for n in pcm {let v=f64::from(*n)*self.gain;let a=v.abs();let limited=if a<=24000.0{a}else{24000.0+8767.0*((a-24000.0)/8767.0).tanh()};*n=(v.signum()*limited).round_ties_even().clamp(-32768.0,32767.0) as i16;}
    }
}
pub fn decode_args()->Vec<&'static str> {
    vec!["-hide_banner","-loglevel","error","-nostdin","-threads","1","-filter_threads","1",
        "-protocol_whitelist","pipe","-i","pipe:0","-map","0:a:0","-vn","-t","301","-ac","1","-ar","16000","-f","s16le","pipe:1"]
}
/// No file/URL protocols inside uploaded files. Child is killed on cancellation.
pub async fn file_pcm(bytes:Vec<u8>)->Result<Vec<i16>,()> {
    file_pcm_with(super::video::ffmpeg_bin(),bytes,Duration::from_secs(60)).await
}
/// Hết giờ cũng phải kill + wait tiến trình (không chỉ để `kill_on_drop` lo): trước đây `?` ở nhánh timeout thoát sớm, bỏ qua kill/wait.
async fn file_pcm_with(binary:std::ffi::OsString,bytes:Vec<u8>,limit:Duration)->Result<Vec<i16>,()> {
    if bytes.is_empty()||bytes.len()>MAX_FILE{return Err(());}
    let mut child=tokio::process::Command::new(binary).args(decode_args())
        .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).kill_on_drop(true).spawn().map_err(|_|())?;
    let mut input=child.stdin.take().ok_or(())?;let mut output=child.stdout.take().ok_or(())?;
    let max=MAX_SECONDS*16000*2;
    let result=tokio::time::timeout(limit,async {
        let write=async move {input.write_all(&bytes).await.map_err(|_|())?;input.shutdown().await.map_err(|_|())?;drop(input);Ok::<_,()>(())};
        let read=async {let mut data=Vec::new();(&mut output).take((max+2) as u64).read_to_end(&mut data).await.map_err(|_|())?;Ok::<_,()>(data)};
        let (_,data)=tokio::try_join!(write,read)?;
        if data.is_empty()||data.len()>max||data.len()%2!=0{return Err(());}
        if !child.wait().await.map_err(|_|())?.success(){return Err(());}
        Ok(data.chunks_exact(2).map(|p|i16::from_le_bytes([p[0],p[1]])).collect::<Vec<i16>>())
    }).await.unwrap_or(Err(()));
    if result.is_err(){let _=child.kill().await;let _=child.wait().await;}result
}

fn offer_mic(bytes:&[u8; FRAME_BYTES], frames:&mpsc::Sender<PcmFrame>) -> bool {
    if frames.capacity()+10<frames.max_capacity() { return true; }
    let pcm=bytes.chunks_exact(2).map(|p|i16::from_le_bytes([p[0],p[1]])).collect();
    frames.try_send(PcmFrame {samples:pcm,microphone:true}).is_ok() || !frames.is_closed()
}

pub async fn mic(source:Source, format:String, allow_loopback:bool, frames:mpsc::Sender<PcmFrame>) -> Result<(),()> {
    if matches!(source,Source::Test) {
        let mut tick=tokio::time::interval(Duration::from_millis(20));let mut offset=0u64;
        loop {tick.tick().await;let frame=(0..SAMPLES).map(|i|((offset+i as u64) as f64*440.0*std::f64::consts::TAU/16000.0).sin()*4000.0).map(|n|n as i16).collect();
            offset+=SAMPLES as u64;if frames.try_send(PcmFrame {samples:frame,microphone:true}).is_err()&&frames.is_closed(){return Ok(());}}
    }
    let source=match source {
        Source::Network(url) if format=="s16le16k"&&matches!(url.scheme(),"http"|"https") => {
            let mut response=source::http(url,allow_loopback).await?;
            let mut pending=[0;FRAME_BYTES];
            let mut collected=0;
            while let Some(mut chunk)=response.chunk().await.map_err(|_| ())? {
                while !chunk.is_empty() {
                    let take=chunk.len().min(FRAME_BYTES-collected);
                    pending[collected..collected+take].copy_from_slice(&chunk.split_to(take));
                    collected+=take;
                    if collected==FRAME_BYTES {
                        if !offer_mic(&pending,&frames) { return Ok(()); }
                        collected=0;
                    }
                }
            }
            return Ok(());
        }
        source => source,
    };
    let mut input=source::Input::prepare(source,allow_loopback).await?;
    let mut args=["-hide_banner","-loglevel","error","-nostdin","-threads","1","-max_alloc","16777216",
        "-analyzeduration","1000000","-probesize","200000"].into_iter().map(str::to_owned).collect::<Vec<_>>();
    args.append(&mut input.args);
    args.extend(["-map","0:a:0","-vn","-ac","1","-ar","16000","-f","s16le","pipe:1"].into_iter().map(str::to_owned));
    let mut child=input.spawn(args)?;
    let mut output=child.stdout.take().ok_or(())?;
    let feed=input.feed(child.stdin.take());
    let read=async {
        let mut buf=[0;FRAME_BYTES];
        loop {
            match tokio::time::timeout(Duration::from_secs(10),output.read_exact(&mut buf)).await.map_err(|_| ())? {
                Ok(_) if offer_mic(&buf,&frames) => (),
                Ok(_) => return Err(()),
                Err(e) if e.kind()==std::io::ErrorKind::UnexpectedEof => return Ok(()),
                Err(_) => return Err(()),
            }
        }
    };
    let result=tokio::try_join!(feed,read).map(|_| ());
    let _=child.kill().await;
    let _=child.wait().await;
    result
}

// ITU G.711 A-law after a 2:1 box filter. The URL sink uses PCM for duplex R1.
fn alaw(sample:i16)->u8 {
    let mut pcm=i32::from(sample);let mask=if pcm>=0 {0xd5}else{pcm=-pcm-1;0x55};
    pcm=pcm.min(32767);let mut seg=0;let mut end=255;
    while pcm>end&&seg<7{seg+=1;end=(end<<1)|1;}
    let value=if seg==0{pcm>>4}else{(seg<<4)|((pcm>>(seg+3))&15)};
    (value as u8)^mask
}
/// Keep up to 100 ms of backlog, then consume exactly one frame per output tick.
pub fn output_frame(rx:&mut tokio::sync::broadcast::Receiver<Vec<u8>>)->Option<Vec<u8>> {
    use tokio::sync::broadcast::error::TryRecvError;
    for _ in 0..8 {if rx.len()<=5 {break;}let _=rx.try_recv();}
    for _ in 0..5 {match rx.try_recv() {
        Ok(frame)=>return Some(frame),
        Err(TryRecvError::Closed)=>return None,
        Err(TryRecvError::Empty)=>return Some(vec![0;FRAME_BYTES]),
        Err(TryRecvError::Lagged(_))=>continue,
    }}Some(vec![0;FRAME_BYTES])
}
/// Playout buffer with bounded jitter backlog and smooth packet-loss concealment / crossfade.
pub struct AudioPlayout {
    last_pcm: Vec<i16>,
    has_voice: bool,
    conceal_streak: u8,
    max_backlog: usize,
}
impl Default for AudioPlayout {
    fn default() -> Self { Self::new() }
}
impl AudioPlayout {
    pub fn new() -> Self {
        Self { last_pcm: vec![0; SAMPLES], has_voice: false, conceal_streak: 0, max_backlog: 10 }
    }
    pub fn next_frame(&mut self, rx: &mut tokio::sync::broadcast::Receiver<Vec<u8>>) -> Option<Vec<u8>> {
        use tokio::sync::broadcast::error::TryRecvError;
        for _ in 0..16 {
            if rx.len() <= self.max_backlog { break; }
            let _ = rx.try_recv();
        }
        for _ in 0..5 {
            match rx.try_recv() {
                Ok(mut frame) => {
                    if self.conceal_streak > 0 && frame.len() == FRAME_BYTES && self.last_pcm.len() == SAMPLES {
                        let fade = 80usize.min(SAMPLES);
                        let tail_att = 0.5_f64.powi(i32::from(self.conceal_streak));
                        let reverse = self.conceal_streak % 2 == 0;
                        for i in 0..fade {
                            let off = i * 2;
                            let s = i16::from_le_bytes([frame[off], frame[off + 1]]);
                            let prev_idx = if reverse { SAMPLES - 1 - i } else { i };
                            let prev = f64::from(self.last_pcm[prev_idx]) * tail_att;
                            let alpha = (i + 1) as f64 / fade as f64;
                            let blended = (prev * (1.0 - alpha) + f64::from(s) * alpha)
                                .round_ties_even()
                                .clamp(-32768.0, 32767.0) as i16;
                            frame[off..off + 2].copy_from_slice(&blended.to_le_bytes());
                        }
                    }
                    if frame.len() == FRAME_BYTES {
                        for (dst, pair) in self.last_pcm.iter_mut().zip(frame.chunks_exact(2)) {
                            *dst = i16::from_le_bytes([pair[0], pair[1]]);
                        }
                    }
                    self.has_voice = self.last_pcm.iter().any(|&s| s.unsigned_abs() > 16);
                    self.conceal_streak = 0;
                    return Some(frame);
                }
                Err(TryRecvError::Closed) => return None,
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Lagged(_)) => continue,
            }
        }
        if self.has_voice && self.conceal_streak < 5 && self.last_pcm.len() == SAMPLES {
            let att0 = 0.5_f64.powi(i32::from(self.conceal_streak));
            let att1 = att0 * 0.5;
            let reverse = self.conceal_streak % 2 == 0;
            let mut bytes = Vec::with_capacity(FRAME_BYTES);
            for i in 0..SAMPLES {
                let att = att0 + (att1 - att0) * (i as f64 / SAMPLES as f64);
                let idx = if reverse { SAMPLES - 1 - i } else { i };
                let sample = (f64::from(self.last_pcm[idx]) * att)
                    .round_ties_even()
                    .clamp(-32768.0, 32767.0) as i16;
                bytes.extend_from_slice(&sample.to_le_bytes());
            }
            self.conceal_streak += 1;
            return Some(bytes);
        }
        self.has_voice = false;
        self.last_pcm.fill(0);
        Some(vec![0; FRAME_BYTES])
    }
}
pub fn is_duplex(url:&str)->bool { url.contains("/api/r1_speaker/duplex/") }

pub async fn speaker(url:String,allow_loopback:bool,rx:tokio::sync::broadcast::Receiver<Vec<u8>>,prepare:impl FnMut(&mut [u8])+Send+'static)->Result<(),()> {
    let url=Source::parse_http(&url,allow_loopback)?;
    let duplex=is_duplex(url.path());
    // HTTP may return headers before consuming the upload. Retain the sink task
    // until its body is dropped; cancelling the task also closes that body.
    let (lifetime, cancel)=tokio::sync::oneshot::channel::<()>();
    let (finished, completion)=tokio::sync::oneshot::channel::<()>();
    let mut tick=tokio::time::interval(Duration::from_millis(20));
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let playout=AudioPlayout::new();
    let stream=futures_util::stream::unfold((rx,tick,finished,cancel,prepare,playout),move |(mut rx,mut tick,finished,mut cancel,mut prepare,mut playout)|async move {
        tick.tick().await;
        if !matches!(cancel.try_recv(),Err(tokio::sync::oneshot::error::TryRecvError::Empty)){return None;}
        let mut frame=playout.next_frame(&mut rx)?;
        prepare(&mut frame);
        if !duplex {frame=frame.chunks_exact(4).map(|p|{let a=i32::from(i16::from_le_bytes([p[0],p[1]]));let b=i32::from(i16::from_le_bytes([p[2],p[3]]));alaw(((a+b)/2) as i16)}).collect();}
        Some((Ok::<_,std::io::Error>(frame),(rx,tick,finished,cancel,prepare,playout)))
    });
    let response=source::http_post(url,allow_loopback,"application/octet-stream",reqwest::Body::wrap_stream(stream)).await?;
    let _=completion.await;drop(response);drop(lifetime);Ok(())
}

pub fn wav_header()->Vec<u8> {
    let mut p=b"RIFF".to_vec();p.extend(u32::MAX.to_le_bytes());p.extend(b"WAVEfmt ");p.extend(16u32.to_le_bytes());
    p.extend(1u16.to_le_bytes());p.extend(1u16.to_le_bytes());p.extend(16000u32.to_le_bytes());p.extend(32000u32.to_le_bytes());
    p.extend(2u16.to_le_bytes());p.extend(16u16.to_le_bytes());p.extend(b"data");p.extend(u32::MAX.to_le_bytes());p
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncBufReadExt,BufReader};

    #[tokio::test]
    async fn rtsp_tcp_source_decodes_synthetic_interleaved_pcmu() {
        let listener=tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr=listener.local_addr().unwrap();
        let server=tokio::spawn(async move {
            let (socket,_)=listener.accept().await.unwrap();
            let (reader,mut writer)=socket.into_split();
            let mut reader=BufReader::new(reader);
            loop {
                let mut line=String::new();
                if reader.read_line(&mut line).await.unwrap()==0 {return;}
                let method=line.split_whitespace().next().unwrap().to_owned();
                let mut cseq=String::new();
                loop {
                    line.clear();reader.read_line(&mut line).await.unwrap();
                    if line=="\r\n" {break;}
                    if let Some(seq)=line.strip_prefix("CSeq:"){cseq=seq.trim().into();}
                }
                let sdp="v=0\r\no=- 0 0 IN IP4 127.0.0.1\r\ns=Synthetic\r\nc=IN IP4 127.0.0.1\r\nt=0 0\r\nm=audio 0 RTP/AVP 0\r\na=rtpmap:0 PCMU/8000/1\r\na=control:trackID=0\r\n";
                let extra=match method.as_str() {
                    "DESCRIBE"=>format!("Content-Type: application/sdp\r\nContent-Length: {}\r\n",sdp.len()),
                    "SETUP"=>"Transport: RTP/AVP/TCP;unicast;interleaved=0-1\r\nSession: synthetic\r\n".into(),
                    _=>"Public: OPTIONS, DESCRIBE, SETUP, PLAY\r\nSession: synthetic\r\n".into(),
                };
                writer.write_all(format!("RTSP/1.0 200 OK\r\nCSeq: {cseq}\r\n{extra}\r\n{}",if method=="DESCRIBE" {sdp}else{""}).as_bytes()).await.unwrap();
                if method=="PLAY" {
                    for seq in 0..150u16 {
                        let mut rtp=vec![0x80,0];rtp.extend(seq.to_be_bytes());rtp.extend((u32::from(seq)*160).to_be_bytes());rtp.extend(0x22222222u32.to_be_bytes());
                        rtp.extend((0..160).map(|i|if i%16<8{0x80}else{0x00}));
                        let mut packet=vec![b'$',0];packet.extend((rtp.len() as u16).to_be_bytes());packet.extend(rtp);
                        if writer.write_all(&packet).await.is_err(){return;}
                        tokio::time::sleep(Duration::from_millis(20)).await;
                    }
                    return;
                }
            }
        });
        let (tx,mut rx)=mpsc::channel(100);
        let source=Source::parse(&format!("rtsp://{addr}/synthetic"),None,true).unwrap();
        let task=tokio::spawn(mic(source,"auto".into(),true,tx));
        let frame=tokio::time::timeout(Duration::from_secs(6),rx.recv()).await.unwrap().unwrap();
        assert_eq!(frame.samples.len(),320);
        assert!(frame.samples.iter().any(|v|v.unsigned_abs()>1000));
        task.abort();let _=task.await;server.abort();let _=server.await;
    }

    #[tokio::test]
    async fn rtmp_source_decodes_synthetic_flv_over_pinned_tcp() {
        let output=std::process::Command::new("ffmpeg").args(["-hide_banner","-loglevel","error","-f","lavfi","-i","sine=frequency=440:sample_rate=16000","-t","2","-c:a","aac","-f","flv","pipe:1"]).output().unwrap();
        assert!(output.status.success());
        let mut tags=Vec::new();let mut pos=13;
        while pos+11<=output.stdout.len() {
            let tag=&output.stdout[pos..];
            let len=(usize::from(tag[1])<<16)|(usize::from(tag[2])<<8)|usize::from(tag[3]);
            tags.push((tag[0],(u32::from(tag[7])<<24)|(u32::from(tag[4])<<16)|(u32::from(tag[5])<<8)|u32::from(tag[6]),tag[11..11+len].to_vec()));
            pos+=11+len+4;
        }
        fn string(value:&str)->Vec<u8>{let mut p=vec![2];p.extend((value.len() as u16).to_be_bytes());p.extend(value.as_bytes());p}
        fn number(value:f64)->Vec<u8>{let mut p=vec![0];p.extend(value.to_be_bytes());p}
        fn object(code:&str)->Vec<u8>{let mut p=vec![3];for (key,value) in [("level","status"),("code",code)] {p.extend((key.len() as u16).to_be_bytes());p.extend(key.as_bytes());p.extend(string(value));}p.extend([0,0,9]);p}
        async fn message(writer:&mut tokio::net::tcp::OwnedWriteHalf,kind:u8,ts:u32,stream:u32,data:&[u8])->std::io::Result<()> {
            let mut packet=vec![4];packet.extend(&ts.to_be_bytes()[1..]);packet.extend(&(data.len() as u32).to_be_bytes()[1..]);packet.push(kind);packet.extend(stream.to_le_bytes());
            for (i,chunk) in data.chunks(128).enumerate(){if i>0{packet.push(0xc4);}packet.extend(chunk);}
            writer.write_all(&packet).await
        }
        let listener=tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();let addr=listener.local_addr().unwrap();
        let server=tokio::spawn(async move {
            let (mut socket,_)=listener.accept().await.unwrap();let mut c1=vec![0;1537];socket.read_exact(&mut c1).await.unwrap();
            let mut handshake=vec![0;1537];handshake[0]=3;handshake.extend(&c1[1..]);socket.write_all(&handshake).await.unwrap();
            let mut c2=vec![0;1536];socket.read_exact(&mut c2).await.unwrap();
            let (mut reader,mut writer)=socket.into_split();
            let drain=async {let mut buf=[0;4096];while reader.read(&mut buf).await.is_ok_and(|n|n>0){}};
            let send=async {
                let mut connected=string("_result");connected.extend(number(1.0));connected.push(5);connected.extend(object("NetConnection.Connect.Success"));
                message(&mut writer,20,0,0,&connected).await?;
                let mut created=string("_result");created.extend(number(2.0));created.push(5);created.extend(number(1.0));message(&mut writer,20,0,0,&created).await?;
                let mut playing=string("onStatus");playing.extend(number(0.0));playing.push(5);playing.extend(object("NetStream.Play.Start"));message(&mut writer,20,0,1,&playing).await?;
                for (kind,ts,data) in tags {message(&mut writer,kind,ts,1,&data).await?;tokio::time::sleep(Duration::from_millis(10)).await;}
                Ok::<_,std::io::Error>(())
            };
            tokio::select!{_=drain=>(),_=send=>()};
        });
        let (tx,mut rx)=mpsc::channel(100);
        let source=Source::parse(&format!("rtmp://{addr}/app/synthetic"),None,true).unwrap();
        let task=tokio::spawn(mic(source,"auto".into(),true,tx));
        tokio::time::timeout(Duration::from_secs(6),async {
            for _ in 0..20 {
                let frame=rx.recv().await.expect("RTMP source closed before decoding the synthetic tone");
                assert_eq!(frame.samples.len(),320);
                if frame.samples.iter().any(|v|v.unsigned_abs()>200){return;}
            }
            panic!("RTMP source decoded only silence");
        }).await.unwrap();
        task.abort();let _=task.await;server.abort();let _=server.await;
    }
    #[test]
    fn output_ticks_preserve_bursts_and_independent_taps_then_close(){
        let (tx,mut out)=tokio::sync::broadcast::channel(5);let mut tap=tx.subscribe();
        for n in 1..=3 {tx.send(vec![n;FRAME_BYTES]).unwrap();}
        for n in 1..=3 {assert_eq!(output_frame(&mut out),Some(vec![n;FRAME_BYTES]));assert_eq!(output_frame(&mut tap),Some(vec![n;FRAME_BYTES]));}
        assert_eq!(output_frame(&mut out),Some(vec![0;FRAME_BYTES]));
        for n in 1..=20 {tx.send(vec![n;FRAME_BYTES]).unwrap();}
        for n in 16..=20 {assert_eq!(output_frame(&mut out),Some(vec![n;FRAME_BYTES]));}
        drop(tx);assert!(output_frame(&mut out).is_none());
    }
    #[test]
    fn audio_playout_conceals_empty_buffer_without_hard_zero_cliff_and_fades_smoothly() {
        let pcm_frame = |phase_offset: usize, amp: f64| -> Vec<u8> {
            let mut bytes = Vec::with_capacity(FRAME_BYTES);
            for i in 0..SAMPLES {
                let sample = (((phase_offset + i) as f64) * 440.0 * std::f64::consts::TAU / 16000.0).sin() * amp;
                bytes.extend_from_slice(&(sample as i16).to_le_bytes());
            }
            bytes
        };
        let peak_amp = |bytes: &[u8]| -> u16 {
            bytes
                .chunks_exact(2)
                .map(|p| i16::from_le_bytes([p[0], p[1]]).unsigned_abs())
                .max()
                .unwrap_or(0)
        };

        let (tx, mut rx) = tokio::sync::broadcast::channel(8);
        let mut playout = AudioPlayout::new();

        let first = pcm_frame(0, 20000.0);
        let first_peak = peak_amp(&first);
        tx.send(first.clone()).unwrap();
        assert_eq!(playout.next_frame(&mut rx), Some(first));

        let concealed1 = playout.next_frame(&mut rx).unwrap();
        assert_eq!(concealed1.len(), FRAME_BYTES);
        assert!(concealed1.iter().any(|&b| b != 0));
        let mut prev_peak = peak_amp(&concealed1);
        assert!(prev_peak < first_peak, "expected {prev_peak} < {first_peak}");

        for step in 2..=5 {
            let concealed = playout.next_frame(&mut rx).unwrap();
            assert_eq!(concealed.len(), FRAME_BYTES);
            let peak = peak_amp(&concealed);
            assert!(peak > 0, "step {step} should still be non-zero");
            assert!(peak < prev_peak, "step {step}: expected {peak} < {prev_peak}");
            prev_peak = peak;
        }

        assert_eq!(playout.next_frame(&mut rx), Some(vec![0; FRAME_BYTES]));

        let next = pcm_frame(SAMPLES, 20000.0);
        tx.send(next.clone()).unwrap();
        let resumed = playout.next_frame(&mut rx).unwrap();
        assert_eq!(resumed.len(), FRAME_BYTES);
        assert_ne!(resumed[..160], next[..160]);
        assert_eq!(resumed[160..], next[160..]);

        drop(tx);
        assert!(playout.next_frame(&mut rx).is_none());
    }
    #[test]
    fn gains_clip_and_round_like_python_and_arguments_are_pipe_only(){
        let mut p=[-32768,32767,1,3,-1,-3];gain(&mut p,150.0);assert_eq!(p,[-32768,32767,2,4,-2,-4]);
        gain(&mut p,0.0);assert_eq!(p,[0;6]);assert_eq!(wav_header().len(),44);
        assert!(decode_args().windows(2).any(|a|a==["-protocol_whitelist","pipe"]));
    }
    #[test]
    fn microphone_agc_matches_independent_python_frames(){
        let v:serde_json::Value=serde_json::from_str(include_str!("../../tests/contract/m4b-vectors.json")).unwrap();let mut agc=MicAgc::new(18.0);
        for step in v["agc"].as_array().unwrap(){let mut frame=[step["input"].as_i64().unwrap() as i16;320];agc.process(&mut frame);assert_eq!(i64::from(frame[0]),step["output"].as_i64().unwrap());}
    }
    #[tokio::test]
    async fn corrupt_files_and_embedded_urls_never_open_network(){
        assert!(file_pcm(Vec::new()).await.is_err());assert!(file_pcm(b"not an audio container".to_vec()).await.is_err());
        let listener=std::net::TcpListener::bind("127.0.0.1:0").unwrap();listener.set_nonblocking(true).unwrap();
        let playlist=format!("#EXTM3U\n#EXT-X-VERSION:3\n#EXT-X-TARGETDURATION:1\n#EXTINF:1,\nhttp://{}/fake.ts\n#EXT-X-ENDLIST\n",listener.local_addr().unwrap());
        assert!(file_pcm(playlist.into_bytes()).await.is_err());assert_eq!(listener.accept().unwrap_err().kind(),std::io::ErrorKind::WouldBlock);
    }
    #[tokio::test]
    async fn speaker_blocks_metadata_and_loopback_without_connecting_and_streams_when_allowed(){
        use std::sync::{Arc,Mutex};
        use axum::{Router,routing::post,extract::Request};
        use futures_util::StreamExt;
        let listener=std::net::TcpListener::bind("127.0.0.1:0").unwrap();listener.set_nonblocking(true).unwrap();
        let (tx,rx)=tokio::sync::broadcast::channel::<Vec<u8>>(4);
        assert!(speaker(format!("http://{}/internal",listener.local_addr().unwrap()),false,tx.subscribe(),|_|{}).await.is_err());
        assert_eq!(listener.accept().unwrap_err().kind(),std::io::ErrorKind::WouldBlock);
        assert!(speaker("http://169.254.169.254/latest/meta-data".into(),false,tx.subscribe(),|_|{}).await.is_err());
        assert!(speaker("http://169.254.169.254/latest/meta-data".into(),true,tx.subscribe(),|_|{}).await.is_err());

        let received=Arc::new(Mutex::new(Vec::new()));let sink=received.clone();
        let server=crate::test_support::FakeZalo::spawn(Router::new().route("/speaker",post(move|request:Request|{
            let sink=sink.clone();
            async move {
                let mut stream=request.into_body().into_data_stream();
                // luồng có thể cắt một khung thành nhiều mẩu: cộng dồn tới đủ một khung
                while let Some(Ok(bytes))=stream.next().await {
                    let mut got=sink.lock().unwrap();got.extend_from_slice(&bytes);if got.len()>=FRAME_BYTES/4 {break;}
                }
                "ok"
            }
        }))).await;
        let _=tx.send(vec![7;FRAME_BYTES]);
        let task=tokio::spawn(speaker(format!("http://{}/speaker",server.addr),true,rx,|_|{}));
        tokio::time::timeout(Duration::from_secs(3),async {
            while received.lock().unwrap().len()<FRAME_BYTES/4{tokio::time::sleep(Duration::from_millis(10)).await;}
        }).await.unwrap();
        // đường loa thường (không duplex): 640 byte PCM16 stereo → 160 byte A-law mỗi khung
        let got=received.lock().unwrap().clone();assert!(got.len()>=FRAME_BYTES/4,"{}",got.len());
        assert!(got[..FRAME_BYTES/4].iter().all(|b|*b==got[0]),"khung A-law của một mẫu hằng phải đồng nhất");
        task.abort();let _=task.await;
    }

    // ---- Tài nguyên (B-cuocgoi): hết giờ phải kill + wait tiến trình ffmpeg (không để zombie/mồ côi) ----
    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn file_pcm_timeout_kills_and_reaps_the_child_process() {
        use std::os::unix::fs::PermissionsExt;
        let nonce=std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_nanos();
        let dir=std::env::temp_dir();
        let script=dir.join(format!("ralo-test-pcm-hang-{}-{nonce}.sh",std::process::id()));
        let pidfile=dir.join(format!("ralo-test-pcm-hang-{}-{nonce}.pid",std::process::id()));
        std::fs::write(&script,format!("#!/bin/sh\necho $$ > '{}'\nexec sleep 30\n",pidfile.display())).unwrap();
        std::fs::set_permissions(&script,std::fs::Permissions::from_mode(0o755)).unwrap();
        let started=std::time::Instant::now();
        let result=file_pcm_with(script.as_os_str().to_os_string(),vec![1;64],Duration::from_millis(4000)).await;
        let pid=std::fs::read_to_string(&pidfile).unwrap_or_default().trim().to_owned();
        let _=std::fs::remove_file(&script);let _=std::fs::remove_file(&pidfile);
        assert_eq!(result,Err(()));
        assert!(started.elapsed()<Duration::from_secs(10),"hết giờ phải trả lỗi ngay, không chờ sleep 30");
        assert!(!pid.is_empty(),"script chưa kịp ghi pid");
        assert!(!std::path::Path::new(&format!("/proc/{pid}")).exists(),"tiến trình con phải bị kill và wait (không còn cả zombie)");
    }
}
