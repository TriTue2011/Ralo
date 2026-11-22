//! Camera encoding and shared latest JPEG with bounded FFmpeg workers.
use std::{process::Stdio,sync::{Arc,Mutex,atomic::{AtomicBool,AtomicU64,Ordering},mpsc},thread,time::{Duration,Instant}};
use tokio::io::{AsyncReadExt,AsyncWriteExt};
use tokio::sync::mpsc as tokio_mpsc;
use super::{h264,media::VideoPicture,source::{self,Source}};

pub const MAX_JPEG:usize=512*1024;
pub const FRESH:Duration=Duration::from_secs(3);
const MAX_GOP:usize=2*1024*1024;
const MAX_SOURCE_FRAME:usize=2*1024*1024;
const SOURCE_BUFFER_LIMIT:usize=4*1024*1024;

pub struct VideoFrame { pub bytes:Vec<u8>, pub key:bool, pub generation:u64 }

#[derive(Clone,Copy)]
pub struct Profile { width:u32, height:u32, fps:u32, bitrate:u32 }
impl Profile {
    pub fn from_settings(settings:&serde_json::Value)->Result<Self,()> {
        let video=&settings["video"];
        let field=|key:&str,default:u32,min:u32,max:u32|{
            let value=video[key].as_u64().unwrap_or(u64::from(default));
            u32::try_from(value).ok().filter(|n|(min..=max).contains(n)).ok_or(())
        };
        Ok(Self {width:field("width",640,160,1280)? & !1,height:field("height",360,120,720)? & !1,
            fps:field("fps",15,5,30)?,bitrate:field("bitrate_kbps",300,50,1500)?})
    }
    fn scaled(self,level:usize)->Self {
        let (size,rate,kbps)=[(1.0,1.0,1.0),(0.75,0.8,0.5),(0.5,0.55,0.25)][level];
        let even=|n:u32|(f64::from(n)*size/2.0).round_ties_even().max(1.0) as u32*2;
        Self {width:even(self.width),height:even(self.height),fps:(f64::from(self.fps)*rate).round_ties_even().max(5.0) as u32,
            bitrate:(f64::from(self.bitrate)*kbps).round_ties_even().max(40.0) as u32}
    }
}

#[derive(Clone,Copy,Default)]
pub struct Feedback {pub nack:u64,pub pli:u64,pub blocks:u64,pub loss:u8,pub jitter:u32}

#[derive(Default)]
struct Adapt {level:usize,recent:u8,changed:u64,last_bad:u64,up_wait:u64,last_up:Option<u64>}
impl Adapt {
    fn sample(&mut self,prev:Feedback,current:Feedback,seconds:u64)->Option<usize> {
        let bad=seconds>=10&&(current.blocks>prev.blocks&&(current.loss>=13||current.jitter>=3600)
            ||current.nack.saturating_sub(prev.nack)>=30||current.pli.saturating_sub(prev.pli)>=3);
        if bad {self.last_bad=seconds;}
        self.recent=(self.recent<<1|u8::from(bad))&7;
        if self.up_wait==0 {self.up_wait=15;}
        let age=seconds-self.changed;
        let quiet=seconds-self.last_bad;
        if self.level<2&&age>=6&&self.recent.count_ones()>=2 {
            if self.last_up.is_some_and(|at|seconds-at<20){self.up_wait=(self.up_wait*2).min(120);}
            self.level+=1;
        }else if self.level>0&&!bad&&quiet>=self.up_wait&&age>=self.up_wait {
            self.last_up=Some(seconds);
            self.level-=1;
        }else{
            if age>=60&&quiet>=60 {self.up_wait=15;}
            return None;
        }
        self.changed=seconds;
        self.recent=0;
        Some(self.level)
    }
}

fn source_args(input:Vec<String>,profile:Profile)->Vec<String> {
    let Profile {width,height,fps,bitrate}=profile;
    let mut args=vec!["-hide_banner","-loglevel","error","-nostdin","-threads","1","-filter_threads","1","-max_alloc","16777216"].into_iter().map(str::to_owned).collect::<Vec<_>>();
    args.extend(input);
    args.extend(["-an","-vf"].into_iter().map(str::to_owned));args.push(format!("scale={width}:{height}:force_original_aspect_ratio=decrease,pad={width}:{height}:(ow-iw)/2:(oh-ih)/2,fps={fps},format=yuv420p"));
    args.extend(["-c:v","libx264","-profile:v","baseline","-level","3.1","-preset","veryfast","-tune","zerolatency","-b:v"].into_iter().map(str::to_owned));args.push(format!("{bitrate}k"));
    args.extend(["-maxrate"].into_iter().map(str::to_owned));args.push(format!("{bitrate}k"));args.extend(["-bufsize"].into_iter().map(str::to_owned));args.push(format!("{}k",bitrate.max(100)));
    args.extend(["-g".to_owned(),fps.to_string(),"-keyint_min".to_owned(),fps.to_string(),"-sc_threshold".to_owned(),"0".to_owned(),"-bf".to_owned(),"0".to_owned(),"-x264-params".to_owned(),"aud=1:repeat-headers=1".to_owned(),"-f".to_owned(),"h264".to_owned(),"pipe:1".to_owned()]);args
}

fn key_frame(bytes:&[u8])->bool {
    let mut i=0;while i+4<=bytes.len(){let n=if bytes[i..].starts_with(&[0,0,0,1]){4}else if bytes[i..].starts_with(&[0,0,1]){3}else{i+=1;continue;};if i+n<bytes.len()&&matches!(bytes[i+n]&0x1f,5|7){return true;}i+=n;}false
}
fn access_units(buffer:&mut Vec<u8>,flush:bool,generation:u64)->Vec<VideoFrame> {
    let mut starts=buffer.windows(4).enumerate().filter_map(|(i,window)|
        (window==[0,0,1,9]).then(||if i>0&&buffer[i-1]==0{i-1}else{i})).collect::<Vec<_>>();
    if flush {starts.push(buffer.len());}
    let frames=starts.windows(2).filter_map(|range| {
        let bytes=&buffer[range[0]..range[1]];
        (bytes.len()<=MAX_SOURCE_FRAME).then(||VideoFrame {key:key_frame(bytes),bytes:bytes.to_vec(),generation})
    }).collect();
    if let Some(&last)=starts.last(){buffer.drain(..last);}
    if buffer.len()>SOURCE_BUFFER_LIMIT {buffer.drain(..buffer.len()-4);}
    frames
}

pub async fn source(source:Source,profile:Profile,generation:u64,allow_loopback:bool,tx:tokio_mpsc::Sender<VideoFrame>,feedback:Arc<Mutex<Feedback>>)->Result<(),()> {
    if std::env::var("ZALO_PC_VIDEO_ADAPT").is_ok_and(|v|matches!(v.trim().to_ascii_lowercase().as_str(),"0"|"off"|"false"|"no")) {
        return encode(source,profile,generation,allow_loopback,&tx).await;
    }
    let start=tokio::time::Instant::now();
    let mut timer=tokio::time::interval_at(start+Duration::from_secs(2),Duration::from_secs(2));
    let mut adapt=Adapt::default();
    let mut previous=*feedback.lock().unwrap();
    loop {
        let encode=encode(source.replay()?,profile.scaled(adapt.level),generation,allow_loopback,&tx);
        tokio::pin!(encode);
        loop {
            tokio::select! {
                result=&mut encode=>return result,
                _=timer.tick()=>{
                    let current=*feedback.lock().unwrap();
                    let update=adapt.sample(previous,current,start.elapsed().as_secs());
                    previous=current;
                    if update.is_some(){break;}
                }
            }
        }
    }
}

async fn encode(source:Source,profile:Profile,generation:u64,allow_loopback:bool,tx:&tokio_mpsc::Sender<VideoFrame>)->Result<(),()> {
    let mut input=source::Input::prepare(source,allow_loopback).await?;
    let args=if input.test {vec!["-re".into(),"-f".into(),"lavfi".into(),"-i".into(),
        format!("testsrc2=size={}x{}:rate={}",profile.width,profile.height,profile.fps)]}else{std::mem::take(&mut input.args)};
    let mut child=input.spawn(source_args(args,profile))?;
    let mut output=child.stdout.take().ok_or(())?;
    let feed=input.feed(child.stdin.take());
    let read=async {
        let mut buffer=Vec::with_capacity(65536);
        let mut chunk=[0u8;65536];
        loop {
            let n=tokio::time::timeout(Duration::from_secs(10),output.read(&mut chunk)).await.map_err(|_| ())?.map_err(|_| ())?;
            buffer.extend_from_slice(&chunk[..n]);
            for frame in access_units(&mut buffer,n==0,generation) {tx.send(frame).await.map_err(|_| ())?;}
            if n==0 {return Ok(());}
        }
    };
    let result=tokio::try_join!(feed,read);
    let _=child.kill().await;
    let _=child.wait().await;
    result.map(|_| ())
}
pub struct Pictures {
    latest:Mutex<Option<VideoPicture>>,pub output:tokio::sync::watch::Sender<Option<VideoPicture>>,
    generation:AtomicU64,closed:AtomicBool,pub errors:AtomicU64,pub need_key:AtomicBool,
}
impl Pictures {
    pub fn new()->Arc<Self>{let (output,_)=tokio::sync::watch::channel(None);Arc::new(Self {latest:Mutex::new(None),output,generation:AtomicU64::new(0),closed:AtomicBool::new(false),errors:AtomicU64::new(0),need_key:AtomicBool::new(false)})}
    pub fn latest(&self)->Option<Vec<u8>>{if self.closed.load(Ordering::Acquire){return None;}self.latest.lock().unwrap().as_ref().filter(|p|p.at.elapsed()<=FRESH).map(|p|p.jpeg.as_ref().clone())}
    pub fn clear(&self){let mut latest=self.latest.lock().unwrap();self.generation.fetch_add(1,Ordering::AcqRel);*latest=None;self.output.send_replace(None);}
    pub fn close(&self){self.closed.store(true,Ordering::Release);self.clear();}
    pub fn subscribe(&self)->Option<tokio::sync::watch::Receiver<Option<VideoPicture>>>{
        if self.closed.load(Ordering::Acquire)||self.output.receiver_count()>=2{return None;}Some(self.output.subscribe())
    }
    fn publish(&self,jpeg:Vec<u8>,generation:u64){
        let mut latest=self.latest.lock().unwrap();if self.closed.load(Ordering::Acquire)||self.generation.load(Ordering::Acquire)!=generation{return;}
        let picture=VideoPicture {jpeg:Arc::new(jpeg),at:Instant::now()};*latest=Some(picture.clone());self.output.send_replace(Some(picture));
    }
}
struct Job {bytes:Vec<u8>,index:usize,generation:u64,codec:h264::Codec}
pub struct Decoder {tx:mpsc::SyncSender<Job>,stop:Arc<AtomicBool>,worker:Option<thread::JoinHandle<()>>,gop:Vec<u8>,frames:usize,last:Option<Instant>,pictures:Arc<Pictures>}
impl Decoder {
    pub fn new(pictures:Arc<Pictures>)->Result<Self,()> {
        let (tx,rx)=mpsc::sync_channel::<Job>(1);let stop=Arc::new(AtomicBool::new(false));let cancelled=stop.clone();let images=pictures.clone();
        let runtime=tokio::runtime::Builder::new_current_thread().enable_all().build().map_err(|_|())?;
        let worker=thread::Builder::new().name("zrs-video".into()).spawn(move||runtime.block_on(async move {
            while !cancelled.load(Ordering::Acquire) {
                match rx.try_recv() {
                    Ok(job)=>match decode(job.bytes,job.index,job.codec,&cancelled).await {Ok(jpeg)=>images.publish(jpeg,job.generation),Err(())=>{images.errors.fetch_add(1,Ordering::Relaxed);images.need_key.store(true,Ordering::Release);}},
                    Err(mpsc::TryRecvError::Disconnected)=>break,Err(mpsc::TryRecvError::Empty)=>tokio::time::sleep(Duration::from_millis(10)).await,
                }
            }
        })).map_err(|_|())?;
        Ok(Self {tx,stop,worker:Some(worker),gop:Vec::new(),frames:0,last:None,pictures})
    }
    pub fn reset(&mut self){self.gop.clear();self.frames=0;self.pictures.clear();}
    /// Replay at most 60 frames / 2 MiB to get the newest dependent P frame.
    /// One queued job and one child; at most five new jobs per second.
    pub fn frame(&mut self,frame:h264::Frame)->bool {
        if frame.key {self.gop.clear();self.frames=0;}
        if !frame.key&&self.frames==0{return false;}
        if self.frames>=60||self.gop.len()+frame.bytes.len()>MAX_GOP{self.gop.clear();self.frames=0;return false;}
        self.gop.extend(frame.bytes);self.frames+=1;
        if self.last.is_none_or(|at|at.elapsed()>=Duration::from_millis(200)) {
            let job=Job {bytes:self.gop.clone(),index:self.frames-1,generation:self.pictures.generation.load(Ordering::Acquire),codec:frame.codec};
            if self.tx.try_send(job).is_ok(){self.last=Some(Instant::now());}
        }true
    }
}
impl Drop for Decoder {fn drop(&mut self){self.stop.store(true,Ordering::Release);self.pictures.close();if let Some(worker)=self.worker.take(){let _=worker.join();}}}

pub fn decode_args(index:usize,codec:h264::Codec)->Vec<String> {
    ["-hide_banner","-loglevel","error","-nostdin","-threads","1","-filter_threads","1","-max_alloc","16777216",
        "-protocol_whitelist","pipe","-max_pixels","2073600","-f",codec.demuxer(),"-i","pipe:0","-an","-vf"].into_iter().map(str::to_owned)
        .chain([format!("select=eq(n\\,{index}),scale=640:360:force_original_aspect_ratio=decrease,format=yuvj420p")])
        .chain(["-frames:v","1","-q:v","7","-c:v","mjpeg","-threads","1","-f","image2pipe","pipe:1"].into_iter().map(str::to_owned)).collect()
}
async fn decode(bytes:Vec<u8>,index:usize,codec:h264::Codec,stop:&AtomicBool)->Result<Vec<u8>,()> {
    if bytes.is_empty()||bytes.len()>MAX_GOP||index>=60{return Err(());}
    let binary=std::env::var_os("FFMPEG_BIN").unwrap_or_else(||"ffmpeg".into());
    let mut child=tokio::process::Command::new(binary).args(decode_args(index,codec)).stdin(Stdio::piped()).stdout(Stdio::piped())
        .stderr(Stdio::null()).kill_on_drop(true).spawn().map_err(|_|())?;
    let mut input=child.stdin.take().ok_or(())?;let mut output=child.stdout.take().ok_or(())?;
    let operation=async {
        let write=async move{input.write_all(&bytes).await.map_err(|_|())?;input.shutdown().await.map_err(|_|())?;drop(input);Ok::<_,()>(())};
        let read=async{let mut data=Vec::new();(&mut output).take((MAX_JPEG+1) as u64).read_to_end(&mut data).await.map_err(|_|())?;Ok::<_,()>(data)};
        let (_,data)=tokio::try_join!(write,read)?;
        if data.len()>MAX_JPEG||!data.starts_with(&[0xff,0xd8])||!data.ends_with(&[0xff,0xd9]){return Err(());}
        if !child.wait().await.map_err(|_|())?.success(){return Err(());}Ok(data)
    };
    let cancel=async{while !stop.load(Ordering::Acquire){tokio::time::sleep(Duration::from_millis(10)).await;}};
    let result=tokio::select! {result=tokio::time::timeout(Duration::from_secs(2),operation)=>result.unwrap_or(Err(())),_=cancel=>Err(())};
    if result.is_err(){let _=child.kill().await;let _=child.wait().await;}result
}

#[cfg(test)]
pub fn synthetic()->Vec<u8> {
    // Generated in the isolated builder from lavfi; no image or network input.
    let output=std::process::Command::new("ffmpeg").args(["-hide_banner","-loglevel","error","-threads","1","-filter_threads","1","-f","lavfi","-i","testsrc2=size=64x48:rate=5",
        "-frames:v","4","-c:v","libx264","-threads","1","-preset","ultrafast","-tune","zerolatency","-x264-params","keyint=4:scenecut=0:aud=1","-f","h264","pipe:1"]).output().unwrap();
    assert!(output.status.success(),"synthetic encoder failed");assert!(output.stdout.len()<65536);output.stdout
}
#[cfg(test)]
pub fn synthetic_frames()->Vec<Vec<u8>> {
    let bytes=synthetic();let mut starts=Vec::new();let mut i=0;
    while i+4<bytes.len(){let n=if bytes[i..].starts_with(&[0,0,0,1]){4}else if bytes[i..].starts_with(&[0,0,1]){3}else{i+=1;continue;};
        if bytes[i+n]&31==9{starts.push(i);}i+=n;}
    let frames=starts.iter().enumerate().map(|(k,&at)|bytes[at..starts.get(k+1).copied().unwrap_or(bytes.len())].to_vec()).collect::<Vec<_>>();assert_eq!(frames.len(),4);frames
}
#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn real_synthetic_i_p_frames_decode_to_different_jpegs_pipe_only(){
        let bytes=synthetic();let stop=AtomicBool::new(false);
        let first=decode(bytes.clone(),0,h264::Codec::H264,&stop).await.unwrap();let last=decode(bytes,3,h264::Codec::H264,&stop).await.unwrap();assert_ne!(first,last);
        assert!(first.len()<MAX_JPEG);assert!(decode(b"#EXTM3U\nhttp://127.0.0.1/never".to_vec(),0,h264::Codec::H264,&stop).await.is_err());
        assert!(decode_args(0,h264::Codec::H264).windows(2).any(|p|p==["-protocol_whitelist","pipe"]));
        let pictures=Pictures::new();pictures.publish(first,0);assert!(pictures.latest().is_some());let a=pictures.subscribe().unwrap();let b=pictures.subscribe().unwrap();assert!(pictures.subscribe().is_none());drop((a,b));pictures.close();assert!(pictures.latest().is_none());assert!(pictures.subscribe().is_none());
    }
    #[tokio::test]
    async fn hevc_annexb_fragments_decode_to_jpeg() {
        let output=std::process::Command::new("ffmpeg").args(["-hide_banner","-loglevel","error","-f","lavfi","-i","testsrc2=size=64x48:rate=5",
            "-frames:v","1","-c:v","libx265","-threads","1","-x265-params","pools=none:frame-threads=1:log-level=error","-f","hevc","pipe:1"])
            .output().unwrap();
        assert!(output.status.success());
        let mut receiver=h264::Receiver::default();
        let packets=super::super::wire::packetize_video_frame(&output.stdout);
        assert!(packets.len()>1);
        let now=Instant::now();
        let mut frames=Vec::new();
        for (i,packet) in packets.iter().enumerate() {
            frames.extend(receiver.push(i as u16,9000,i+1==packets.len(),packet,now));
        }
        let [frame]:[h264::Frame;1]=frames.try_into().ok().unwrap();
        assert_eq!(frame.codec,h264::Codec::Hevc);
        assert!(frame.key);
        let image=decode(frame.bytes,0,frame.codec,&AtomicBool::new(false)).await.unwrap();
        assert!(image.starts_with(&[0xff,0xd8]));
    }
    #[test]
    fn encoder_adaptation_ignores_startup_then_recovers_after_quiet() {
        let mut adapt=Adapt::default();
        let mut previous=Feedback::default();
        for at in [6,8,10,12] {
            let current=Feedback {nack:previous.nack+30,..previous};
            assert_eq!(adapt.sample(previous,current,at),(at==12).then_some(1));
            previous=current;
        }
        assert_eq!(adapt.sample(previous,previous,26),None);
        assert_eq!(adapt.sample(previous,previous,28),Some(0));
    }
    #[test]
    fn adaptation_matches_independent_python_downgrade_backoff_vectors() {
        let vectors:serde_json::Value=serde_json::from_str(include_str!("../../tests/contract/m11-pcm-adapt-vectors.json")).unwrap();
        let mut adapt=Adapt::default();
        let mut previous=Feedback::default();
        for vector in vectors["adapt"].as_array().unwrap() {
            let current=Feedback {nack:previous.nack+vector["nack"].as_u64().unwrap(),..previous};
            assert_eq!(adapt.sample(previous,current,vector["seconds"].as_u64().unwrap()),vector["change"].as_u64().map(|n|n as usize));
            previous=current;
        }
    }
    #[test]
    fn decoder_cancel_reaps_worker_and_gop_is_bounded(){
        let pictures=Pictures::new();let mut decoder=Decoder::new(pictures.clone()).unwrap();
        assert!(decoder.frame(h264::Frame {key:true,bytes:vec![1;h264::MAX_FRAME],codec:h264::Codec::H264}));
        assert!(decoder.frame(h264::Frame {key:false,bytes:vec![1;h264::MAX_FRAME],codec:h264::Codec::H264}));
        assert!(!decoder.frame(h264::Frame {key:false,bytes:vec![1],codec:h264::Codec::H264}));
        let start=Instant::now();drop(decoder);assert!(start.elapsed()<Duration::from_secs(1));assert!(pictures.latest().is_none());
    }
}
