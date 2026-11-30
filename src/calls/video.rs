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

fn resolve_ffmpeg_bin(env_override:Option<std::ffi::OsString>,candidates:&[std::path::PathBuf])->std::ffi::OsString {
    if let Some(bin)=env_override.filter(|v|!v.is_empty()) {
        return bin;
    }
    for path in candidates {
        if path.is_file() {
            return path.as_os_str().to_os_string();
        }
    }
    std::ffi::OsString::from("ffmpeg")
}

pub(crate) fn ffmpeg_bin()->std::ffi::OsString {
    #[cfg(target_os = "macos")]
    let candidates={
        let mut list=Vec::new();
        if let Ok(exe)=std::env::current_exe() {
            if let Some(exe_dir)=exe.parent() {
                list.push(exe_dir.join("ffmpeg"));
                list.push(exe_dir.join("../Resources/ffmpeg"));
            }
        }
        list.push(std::path::PathBuf::from("/opt/homebrew/bin/ffmpeg"));
        list.push(std::path::PathBuf::from("/usr/local/bin/ffmpeg"));
        list.push(std::path::PathBuf::from("/opt/local/bin/ffmpeg"));
        list
    };
    #[cfg(not(target_os = "macos"))]
    let candidates:Vec<std::path::PathBuf>=Vec::new();
    resolve_ffmpeg_bin(std::env::var_os("FFMPEG_BIN"),&candidates)
}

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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VideoError { FfmpegMissing, Failed }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum VideoEncoder { Libx264, H264VideoToolbox }

static ENCODER_CACHE: std::sync::OnceLock<Mutex<Option<(std::ffi::OsString, VideoEncoder)>>> = std::sync::OnceLock::new();

fn parse_encoders_output(stdout: &str) -> (bool, bool) {
    let mut has_libx264 = false;
    let mut has_videotoolbox = false;
    for line in stdout.lines() {
        let mut parts = line.split_whitespace();
        let (Some(flags), Some(name)) = (parts.next(), parts.next()) else { continue; };
        if flags.len() == 6 && flags.starts_with('V') && flags.bytes().all(|b| b.is_ascii_uppercase() || b == b'.') {
            has_libx264 |= name == "libx264";
            has_videotoolbox |= name == "h264_videotoolbox";
        }
    }
    (has_libx264, has_videotoolbox)
}

fn select_video_encoder(is_macos: bool, has_libx264: bool, has_videotoolbox: bool) -> VideoEncoder {
    if is_macos {
        VideoEncoder::H264VideoToolbox
    } else if has_libx264 {
        VideoEncoder::Libx264
    } else if has_videotoolbox {
        VideoEncoder::H264VideoToolbox
    } else {
        VideoEncoder::Libx264
    }
}

fn probe_encoders(binary: &std::ffi::OsStr) -> Result<(bool, bool), std::io::Error> {
    let output = std::process::Command::new(binary)
        .args(["-hide_banner", "-loglevel", "error", "-encoders"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .output()?;
    Ok(parse_encoders_output(&String::from_utf8_lossy(&output.stdout)))
}

fn detect_video_encoder_cached(binary: &std::ffi::OsStr, is_macos: bool) -> Result<VideoEncoder, VideoError> {
    if is_macos {
        return Ok(VideoEncoder::H264VideoToolbox);
    }
    let cache = ENCODER_CACHE.get_or_init(|| Mutex::new(None));
    {
        let cached = cache.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((path, enc)) = cached.as_ref() {
            if path.as_os_str() == binary {
                return Ok(*enc);
            }
        }
    }
    match probe_encoders(binary) {
        Ok((has_x264, has_vt)) => {
            let enc = select_video_encoder(false, has_x264, has_vt);
            let mut cached = cache.lock().unwrap_or_else(|e| e.into_inner());
            *cached = Some((binary.to_os_string(), enc));
            Ok(enc)
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Err(VideoError::FfmpegMissing),
        Err(_) => Ok(VideoEncoder::Libx264),
    }
}

fn source_args_for(input:Vec<String>,profile:Profile,encoder:VideoEncoder)->Vec<String> {
    let Profile {width,height,fps,bitrate}=profile;
    let mut args=vec!["-hide_banner","-loglevel","error","-nostdin","-threads","1","-filter_threads","1","-max_alloc","16777216"].into_iter().map(str::to_owned).collect::<Vec<_>>();
    args.extend(input);
    args.extend(["-an","-vf"].into_iter().map(str::to_owned));args.push(format!("scale={width}:{height}:force_original_aspect_ratio=decrease,pad={width}:{height}:(ow-iw)/2:(oh-ih)/2,fps={fps},format=yuv420p"));
    match encoder {
        VideoEncoder::Libx264 => {
            args.extend(["-c:v","libx264","-profile:v","baseline","-level","3.1","-preset","veryfast","-tune","zerolatency","-b:v"].into_iter().map(str::to_owned));args.push(format!("{bitrate}k"));
            args.extend(["-maxrate"].into_iter().map(str::to_owned));args.push(format!("{bitrate}k"));args.extend(["-bufsize"].into_iter().map(str::to_owned));args.push(format!("{}k",bitrate.max(100)));
            args.extend(["-g".to_owned(),fps.to_string(),"-keyint_min".to_owned(),fps.to_string(),"-sc_threshold".to_owned(),"0".to_owned(),"-bf".to_owned(),"0".to_owned(),"-x264-params".to_owned(),"aud=1:repeat-headers=1".to_owned(),"-f".to_owned(),"h264".to_owned(),"pipe:1".to_owned()]);
        }
        VideoEncoder::H264VideoToolbox => {
            args.extend(["-c:v","h264_videotoolbox","-realtime","1","-allow_sw","1","-profile:v","baseline","-level","3.1","-b:v"].into_iter().map(str::to_owned));args.push(format!("{bitrate}k"));
            args.extend(["-maxrate"].into_iter().map(str::to_owned));args.push(format!("{bitrate}k"));args.extend(["-bufsize"].into_iter().map(str::to_owned));args.push(format!("{}k",bitrate.max(100)));
            args.extend(["-g".to_owned(),fps.to_string(),"-bf".to_owned(),"0".to_owned(),"-bsf:v".to_owned(),"h264_metadata=aud=insert".to_owned(),"-f".to_owned(),"h264".to_owned(),"pipe:1".to_owned()]);
        }
    }
    args
}

#[allow(dead_code)]
fn source_args(input:Vec<String>,profile:Profile)->Vec<String> {
    source_args_for(input,profile,VideoEncoder::Libx264)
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

pub async fn source(source:Source,profile:Profile,generation:u64,allow_loopback:bool,tx:tokio_mpsc::Sender<VideoFrame>,feedback:Arc<Mutex<Feedback>>)->Result<(),VideoError> {
    if std::env::var("ZALO_PC_VIDEO_ADAPT").is_ok_and(|v|matches!(v.trim().to_ascii_lowercase().as_str(),"0"|"off"|"false"|"no")) {
        return encode(source,profile,generation,allow_loopback,&tx).await;
    }
    let start=tokio::time::Instant::now();
    let mut timer=tokio::time::interval_at(start+Duration::from_secs(2),Duration::from_secs(2));
    let mut adapt=Adapt::default();
    let mut previous=*feedback.lock().unwrap();
    loop {
        let replayed=source.replay().map_err(|_|VideoError::Failed)?;
        let encode=encode(replayed,profile.scaled(adapt.level),generation,allow_loopback,&tx);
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

async fn encode(source:Source,profile:Profile,generation:u64,allow_loopback:bool,tx:&tokio_mpsc::Sender<VideoFrame>)->Result<(),VideoError> {
    let mut input=source::Input::prepare(source,allow_loopback).await.map_err(|_|VideoError::Failed)?;
    let args=if input.test {vec!["-re".into(),"-f".into(),"lavfi".into(),"-i".into(),
        format!("testsrc2=size={}x{}:rate={}",profile.width,profile.height,profile.fps)]}else{std::mem::take(&mut input.args)};
    let binary=ffmpeg_bin();
    let encoder=tokio::task::spawn_blocking(move ||detect_video_encoder_cached(&binary,cfg!(target_os="macos")))
        .await.map_err(|_|VideoError::Failed)??;
    let mut child=input.spawn_io(source_args_for(args,profile,encoder)).map_err(|err|{
        if err.kind()==std::io::ErrorKind::NotFound {VideoError::FfmpegMissing} else {VideoError::Failed}
    })?;
    let mut output=child.stdout.take().ok_or(VideoError::Failed)?;
    let feed=async {input.feed(child.stdin.take()).await.map_err(|_|VideoError::Failed)};
    let read=async {
        let mut buffer=Vec::with_capacity(65536);
        let mut chunk=[0u8;65536];
        loop {
            let n=tokio::time::timeout(Duration::from_secs(10),output.read(&mut chunk)).await.map_err(|_|VideoError::Failed)?.map_err(|_|VideoError::Failed)?;
            buffer.extend_from_slice(&chunk[..n]);
            for frame in access_units(&mut buffer,n==0,generation) {tx.send(frame).await.map_err(|_|VideoError::Failed)?;}
            if n==0 {return Ok::<(),VideoError>(());}
        }
    };
    let result=tokio::try_join!(feed,read);
    let _=child.kill().await;
    let _=child.wait().await;
    result.map(|_| ())
}
pub struct Pictures {
    latest:Mutex<Option<VideoPicture>>,pub output:tokio::sync::watch::Sender<Option<VideoPicture>>,
    generation:AtomicU64,closed:AtomicBool,pub errors:AtomicU64,pub need_key:AtomicBool,pub ffmpeg_missing:AtomicBool,
    #[cfg(test)]
    active_runners:std::sync::atomic::AtomicUsize,
}
impl Pictures {
    pub fn new()->Arc<Self>{let (output,_)=tokio::sync::watch::channel(None);Arc::new(Self {latest:Mutex::new(None),output,generation:AtomicU64::new(0),closed:AtomicBool::new(false),errors:AtomicU64::new(0),need_key:AtomicBool::new(false),ffmpeg_missing:AtomicBool::new(false),#[cfg(test)] active_runners:std::sync::atomic::AtomicUsize::new(0)})}
    pub fn latest(&self)->Option<Vec<u8>>{if self.closed.load(Ordering::Acquire){return None;}self.latest.lock().unwrap().as_ref().filter(|p|p.at.elapsed()<=FRESH).map(|p|p.jpeg.as_ref().clone())}
    pub fn clear(&self){let mut latest=self.latest.lock().unwrap();self.generation.fetch_add(1,Ordering::AcqRel);*latest=None;self.output.send_replace(None);}
    pub fn close(&self){self.closed.store(true,Ordering::Release);self.clear();}
    pub fn subscribe(&self)->Option<tokio::sync::watch::Receiver<Option<VideoPicture>>>{
        if self.closed.load(Ordering::Acquire)||self.output.receiver_count()>=2{return None;}Some(self.output.subscribe())
    }
    fn publish_if_empty(&self,jpeg:Vec<u8>,generation:u64){
        let empty=self.latest.lock().unwrap().is_none();if empty{self.publish(jpeg,generation);}
    }
    fn publish(&self,jpeg:Vec<u8>,generation:u64){
        let mut latest=self.latest.lock().unwrap();if self.closed.load(Ordering::Acquire)||self.generation.load(Ordering::Acquire)!=generation{return;}
        let picture=VideoPicture {jpeg:Arc::new(jpeg),at:Instant::now()};*latest=Some(picture.clone());self.output.send_replace(Some(picture));
    }
}
/// Bộ giải mã LIÊN TỤC: một tiến trình ffmpeg sống suốt cuộc gọi, nhận từng khung H.264/HEVC qua ống và nhả JPEG khi giải mã xong
/// (trước đây mỗi ảnh gọi một ffmpeg phát lại cả GOP, trần 5 ảnh/giây). Khung nào không kịp (hàng đợi đầy) ⇒ bỏ, đòi khung khoá mới.
struct Msg {bytes:Vec<u8>,key:bool,generation:u64,codec:h264::Codec}
const QUEUE:usize=8;
const MIN_PICTURE_GAP:Duration=Duration::from_millis(40);
pub struct Decoder {tx:mpsc::SyncSender<Msg>,stop:Arc<AtomicBool>,worker:Option<thread::JoinHandle<()>>,started:bool,pictures:Arc<Pictures>}
struct Running {
    child:tokio::process::Child,stdin:tokio::process::ChildStdin,codec:h264::Codec,generation:u64,reader:tokio::task::JoinHandle<()>,
    #[cfg(test)]
    pictures:Arc<Pictures>,
}
impl Running {
    async fn stop(self){
        let Running{mut child,stdin,reader,#[cfg(test)] pictures,..}=self;
        drop(stdin);reader.abort();let _=child.kill().await;let _=child.wait().await;
        #[cfg(test)]
        pictures.active_runners.fetch_sub(1,Ordering::AcqRel);
    }
}
/// Tách các JPEG liền nhau (SOI FFD8 … EOI FFD9) khỏi bộ đệm; phần dở dang để lại.
fn split_jpegs(buffer:&mut Vec<u8>)->Vec<Vec<u8>> {
    let mut out=Vec::new();let mut start=0;
    while let Some(soi)=buffer[start..].windows(2).position(|w|w==[0xff,0xd8]).map(|n|start+n) {
        let Some(eoi)=buffer[soi+2..].windows(2).position(|w|w==[0xff,0xd9]).map(|n|soi+2+n+2) else {start=soi;break;};
        out.push(buffer[soi..eoi].to_vec());start=eoi;
        if start>=buffer.len(){break;}
    }
    if start>=buffer.len(){buffer.clear();}else{buffer.drain(..start);}
    out
}
fn spawn_decoder(codec:h264::Codec,generation:u64,pictures:Arc<Pictures>)->Result<Running,()> {
    let binary=ffmpeg_bin();
    let mut child=tokio::process::Command::new(binary).args(stream_args(codec)).stdin(Stdio::piped()).stdout(Stdio::piped())
        .stderr(Stdio::null()).kill_on_drop(true).spawn().map_err(|err|{
            if err.kind()==std::io::ErrorKind::NotFound {
                pictures.ffmpeg_missing.store(true,Ordering::Release);
            }
        })?;
    let stdin=child.stdin.take().ok_or(())?;let mut output=child.stdout.take().ok_or(())?;
    #[cfg(test)]
    let reader_pictures=pictures.clone();
    #[cfg(not(test))]
    let reader_pictures=pictures;
    let reader=tokio::spawn(async move {
        let mut buffer=Vec::with_capacity(65536);let mut chunk=[0u8;32768];let mut last:Option<Instant>=None;
        loop {
            let n=match output.read(&mut chunk).await {Ok(0)|Err(_)=>break,Ok(n)=>n};
            buffer.extend_from_slice(&chunk[..n]);
            for jpeg in split_jpegs(&mut buffer) {
                if jpeg.len()>MAX_JPEG {reader_pictures.errors.fetch_add(1,Ordering::Relaxed);continue;}
                if last.is_some_and(|at|at.elapsed()<MIN_PICTURE_GAP){continue;}   // trần ~25 ảnh/giây: không bơm ảnh dư cho trình duyệt
                last=Some(Instant::now());reader_pictures.publish(jpeg,generation);
            }
            if buffer.len()>MAX_JPEG*2 {buffer.clear();reader_pictures.errors.fetch_add(1,Ordering::Relaxed);}
        }
        reader_pictures.need_key.store(true,Ordering::Release);   // ffmpeg thoát/đứt ống ⇒ lần sau phải bắt đầu lại từ khung khoá
    });
    #[cfg(test)]
    pictures.active_runners.fetch_add(1,Ordering::AcqRel);
    Ok(Running {child,stdin,codec,generation,reader,#[cfg(test)] pictures})
}
impl Decoder {
    pub fn new(pictures:Arc<Pictures>)->Result<Self,()> {
        let (tx,rx)=mpsc::sync_channel::<Msg>(QUEUE);let stop=Arc::new(AtomicBool::new(false));let cancelled=stop.clone();let shared=pictures.clone();
        let runtime=tokio::runtime::Builder::new_current_thread().enable_all().build().map_err(|_|())?;
        let worker=thread::Builder::new().name("zrs-video".into()).spawn(move||runtime.block_on(async move {
            let mut running:Option<Running>=None;
            let mut oneshot:Option<(u64,Arc<AtomicBool>,tokio::task::JoinHandle<()>)>=None;
            while !cancelled.load(Ordering::Acquire) {
                let cur_gen=shared.generation.load(Ordering::Acquire);
                if running.as_ref().is_some_and(|r|r.generation!=cur_gen||r.reader.is_finished()) {
                    if let Some(old)=running.take(){old.stop().await;}
                }
                if oneshot.as_ref().is_some_and(|(g,_,h)|*g!=cur_gen||h.is_finished()) {
                    if let Some((_,flag,handle))=oneshot.take() {
                        flag.store(true,Ordering::Release);
                        let _=handle.await;
                    }
                }
                match rx.try_recv() {
                    Ok(msg)=>{
                        if msg.generation!=cur_gen {continue;}
                        if running.as_ref().is_some_and(|r|r.codec!=msg.codec||r.generation!=msg.generation||r.reader.is_finished()) {
                            if let Some(old)=running.take(){old.stop().await;}
                        }
                        if running.is_none() {
                            if !msg.key {shared.need_key.store(true,Ordering::Release);continue;}
                            if shared.latest.lock().unwrap().is_none() {   // Hình đầu tiên: giải mã riêng khung khoá này ngay, không chờ tiến trình liên tục dò luồng; ảnh của luồng (mới hơn) luôn thắng.
                                if let Some((_,flag,handle))=oneshot.take() {
                                    flag.store(true,Ordering::Release);
                                    let _=handle.await;
                                }
                                let one_stop=Arc::new(AtomicBool::new(false));
                                let one_stop_task=one_stop.clone();
                                let (bytes,codec,generation,pictures,stop)=(msg.bytes.clone(),msg.codec,msg.generation,shared.clone(),cancelled.clone());
                                let handle=tokio::spawn(async move {
                                    match decode_with_cancel(bytes,0,codec,&stop,&one_stop_task).await {
                                        Ok(jpeg)=>pictures.publish_if_empty(jpeg,generation),
                                        Err(VideoError::FfmpegMissing)=>pictures.ffmpeg_missing.store(true,Ordering::Release),
                                        Err(VideoError::Failed)=>{}
                                    }
                                });
                                oneshot=Some((generation,one_stop,handle));
                            }
                            match spawn_decoder(msg.codec,msg.generation,shared.clone()) {Ok(r)=>running=Some(r),Err(())=>{shared.errors.fetch_add(1,Ordering::Relaxed);shared.need_key.store(true,Ordering::Release);continue;}}
                        }
                        let r=running.as_mut().unwrap();
                        let wrote=tokio::time::timeout(Duration::from_millis(500),r.stdin.write_all(&msg.bytes)).await;
                        if !matches!(wrote,Ok(Ok(()))) {
                            shared.errors.fetch_add(1,Ordering::Relaxed);shared.need_key.store(true,Ordering::Release);
                            if let Some(old)=running.take(){old.stop().await;}
                        }
                    }
                    Err(mpsc::TryRecvError::Disconnected)=>break,
                    Err(mpsc::TryRecvError::Empty)=>tokio::time::sleep(Duration::from_millis(4)).await,
                }
            }
            if let Some((_,flag,handle))=oneshot.take() {
                flag.store(true,Ordering::Release);
                let _=handle.await;
            }
            if let Some(old)=running.take(){old.stop().await;}
        })).map_err(|_|())?;
        Ok(Self {tx,stop,worker:Some(worker),started:false,pictures})
    }
    pub fn reset(&mut self){self.started=false;self.pictures.clear();}
    /// Nhận một khung; false = cần khung khoá mới (chưa bắt đầu, khung quá lớn, hoặc hàng đợi đầy nên đã bỏ khung ⇒ tham chiếu hỏng).
    pub fn frame(&mut self,frame:h264::Frame)->bool {
        if frame.key {self.started=true;}
        if !self.started||frame.bytes.len()>MAX_GOP {self.started=false;return false;}
        let msg=Msg {bytes:frame.bytes,key:frame.key,generation:self.pictures.generation.load(Ordering::Acquire),codec:frame.codec};
        if self.tx.try_send(msg).is_err() {self.started=false;return false;}
        true
    }
}
impl Drop for Decoder {fn drop(&mut self){self.stop.store(true,Ordering::Release);self.pictures.close();if let Some(worker)=self.worker.take(){let _=worker.join();}}}

/// Giải mã MỘT khung khoá thành JPEG ngay (ffmpeg một lần): hiện hình đầu tiên tức thì trong lúc tiến trình liên tục còn đang dò luồng (~1 giây).
pub fn decode_args(index:usize,codec:h264::Codec)->Vec<String> {
    ["-hide_banner","-loglevel","error","-nostdin","-threads","1","-filter_threads","1","-max_alloc","16777216",
        "-protocol_whitelist","pipe","-max_pixels","2073600","-f",codec.demuxer(),"-i","pipe:0","-an","-vf"].into_iter().map(str::to_owned)
        .chain([format!("select=eq(n\\,{index}),scale=640:360:force_original_aspect_ratio=decrease,format=yuvj420p")])
        .chain(["-frames:v","1","-q:v","7","-c:v","mjpeg","-threads","1","-f","image2pipe","pipe:1"].into_iter().map(str::to_owned)).collect()
}
async fn decode(bytes:Vec<u8>,index:usize,codec:h264::Codec,stop:&AtomicBool)->Result<Vec<u8>,()> {
    decode_with_cancel(bytes,index,codec,stop,stop).await.map_err(|_|())
}
async fn decode_with_cancel(bytes:Vec<u8>,index:usize,codec:h264::Codec,stop:&AtomicBool,local_stop:&AtomicBool)->Result<Vec<u8>,VideoError> {
    if bytes.is_empty()||bytes.len()>MAX_GOP||index>=60{return Err(VideoError::Failed);}
    let binary=ffmpeg_bin();
    let mut child=tokio::process::Command::new(binary).args(decode_args(index,codec)).stdin(Stdio::piped()).stdout(Stdio::piped())
        .stderr(Stdio::null()).kill_on_drop(true).spawn().map_err(|err|{
            if err.kind()==std::io::ErrorKind::NotFound {VideoError::FfmpegMissing} else {VideoError::Failed}
        })?;
    let mut input=child.stdin.take().ok_or(VideoError::Failed)?;let mut output=child.stdout.take().ok_or(VideoError::Failed)?;
    let operation=async {
        let write=async move{input.write_all(&bytes).await.map_err(|_|VideoError::Failed)?;input.shutdown().await.map_err(|_|VideoError::Failed)?;drop(input);Ok::<_,VideoError>(())};
        let read=async{let mut data=Vec::new();(&mut output).take((MAX_JPEG+1) as u64).read_to_end(&mut data).await.map_err(|_|VideoError::Failed)?;Ok::<_,VideoError>(data)};
        let (_,data)=tokio::try_join!(write,read)?;
        if data.len()>MAX_JPEG||!data.starts_with(&[0xff,0xd8])||!data.ends_with(&[0xff,0xd9]){return Err(VideoError::Failed);}
        if !child.wait().await.map_err(|_|VideoError::Failed)?.success(){return Err(VideoError::Failed);}Ok(data)
    };
    let cancel=async{while !stop.load(Ordering::Acquire)&&!local_stop.load(Ordering::Acquire){tokio::time::sleep(Duration::from_millis(10)).await;}};
    let result=tokio::select! {result=tokio::time::timeout(Duration::from_secs(2),operation)=>result.unwrap_or(Err(VideoError::Failed)),_=cancel=>Err(VideoError::Failed)};
    if result.is_err(){let _=child.kill().await;let _=child.wait().await;}result
}

/// ffmpeg đọc luồng Annex-B từ stdin (chỉ `pipe`), ra JPEG 640×360 liên tiếp; không đệm, giải mã một luồng.
pub fn stream_args(codec:h264::Codec)->Vec<String> {
    ["-hide_banner","-loglevel","error","-nostdin","-threads","1","-filter_threads","1","-max_alloc","16777216",
        "-fflags","nobuffer+discardcorrupt","-flags","low_delay","-probesize","4096","-analyzeduration","1",
        "-protocol_whitelist","pipe","-max_pixels","2073600","-f",codec.demuxer(),"-i","pipe:0","-an","-vf",
        "scale=640:360:force_original_aspect_ratio=decrease,format=yuvj420p",
        "-q:v","7","-c:v","mjpeg","-threads","1","-flush_packets","1","-f","image2pipe","pipe:1"].into_iter().map(str::to_owned).collect()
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
    /// Đợi tới khi ảnh mới nhất thỏa điều kiện (giải mã chạy ở luồng riêng).
    fn wait_picture(pictures:&Pictures,mut ok:impl FnMut(&[u8])->bool)->Vec<u8> {
        let start=Instant::now();
        loop {
            if let Some(p)=pictures.latest(){if ok(&p){return p;}}
            assert!(start.elapsed()<Duration::from_secs(8),"không có ảnh giải mã sau 8 giây");
            thread::sleep(Duration::from_millis(20));
        }
    }
    #[test]
    fn persistent_decoder_streams_i_p_frames_to_different_jpegs_with_one_process() {
        let frames=synthetic_frames();let pictures=Pictures::new();let mut decoder=Decoder::new(pictures.clone()).unwrap();
        assert!(!decoder.frame(h264::Frame {key:false,bytes:frames[1].clone(),codec:h264::Codec::H264}),"khung P khi chưa có khung khoá ⇒ đòi khoá");
        assert!(decoder.frame(h264::Frame {key:true,bytes:frames[0].clone(),codec:h264::Codec::H264}));
        let first=wait_picture(&pictures,|p|p.starts_with(&[0xff,0xd8])&&p.ends_with(&[0xff,0xd9]));   // hình đầu tiên đến ngay từ lần giải mã riêng
        assert!(first.len()<MAX_JPEG);
        // Luồng liên tục: lặp GOP 4 khung đủ lâu để ffmpeg dò xong (probe 4 KB) ⇒ ảnh khác ảnh đầu, mọi ảnh là JPEG hợp lệ.
        for _ in 0..12 {for (i,f) in frames.iter().enumerate(){assert!(decoder.frame(h264::Frame {key:i==0,bytes:f.clone(),codec:h264::Codec::H264}));thread::sleep(Duration::from_millis(30));}}
        let last=wait_picture(&pictures,|p|p!=first.as_slice());
        assert_ne!(first,last);assert!(last.starts_with(&[0xff,0xd8])&&last.ends_with(&[0xff,0xd9]));
        assert!(stream_args(h264::Codec::H264).windows(2).any(|p|p==["-protocol_whitelist","pipe"]));
        let a=pictures.subscribe().unwrap();let b=pictures.subscribe().unwrap();assert!(pictures.subscribe().is_none());drop((a,b));
    }
    #[tokio::test]
    async fn one_shot_key_frame_decode_gives_a_jpeg_and_is_pipe_only() {
        let bytes=synthetic();let stop=AtomicBool::new(false);
        let first=decode(bytes.clone(),0,h264::Codec::H264,&stop).await.unwrap();let last=decode(bytes,3,h264::Codec::H264,&stop).await.unwrap();assert_ne!(first,last);
        assert!(decode(b"#EXTM3U\nhttp://127.0.0.1/never".to_vec(),0,h264::Codec::H264,&stop).await.is_err());
        assert!(decode_args(0,h264::Codec::H264).windows(2).any(|p|p==["-protocol_whitelist","pipe"]));
    }
    #[test]
    fn hevc_annexb_fragments_decode_to_jpeg() {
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
        let pictures=Pictures::new();let mut decoder=Decoder::new(pictures.clone()).unwrap();
        assert!(decoder.frame(frame));
        let image=wait_picture(&pictures,|_|true);
        assert!(image.starts_with(&[0xff,0xd8]));
    }
    #[test]
    fn split_jpegs_separates_concatenated_images_and_keeps_the_partial_tail() {
        let mut buf=vec![0xff,0xd8,1,2,0xff,0xd9, 0xff,0xd8,3,0xff,0xd9, 0xff,0xd8,9];
        let got=split_jpegs(&mut buf);
        assert_eq!(got,vec![vec![0xff,0xd8,1,2,0xff,0xd9],vec![0xff,0xd8,3,0xff,0xd9]]);
        assert_eq!(buf,vec![0xff,0xd8,9],"phần dở dang giữ lại chờ đủ");
        buf.extend_from_slice(&[4,0xff,0xd9]);assert_eq!(split_jpegs(&mut buf),vec![vec![0xff,0xd8,9,4,0xff,0xd9]]);assert!(buf.is_empty());
    }
    #[test]
    fn queue_overflow_drops_frames_and_demands_a_new_key_frame() {
        let pictures=Pictures::new();let mut decoder=Decoder::new(pictures.clone()).unwrap();
        // Khung rác: ffmpeg không giải mã được nhưng đường ống không được kẹt; nhồi nhanh vượt hàng đợi ⇒ có lúc frame() trả false.
        assert!(decoder.frame(h264::Frame {key:true,bytes:vec![1;1000],codec:h264::Codec::H264}));
        let mut refused=false;
        for _ in 0..2000 {if !decoder.frame(h264::Frame {key:false,bytes:vec![1;1000],codec:h264::Codec::H264}){refused=true;break;}}
        assert!(refused||pictures.need_key.load(Ordering::Acquire)||pictures.errors.load(Ordering::Relaxed)>0,"không có tín hiệu quá tải/hỏng");
        assert!(!decoder.frame(h264::Frame {key:false,bytes:vec![1],codec:h264::Codec::H264}),"sau khi bỏ khung phải đòi khung khoá");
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
        assert!(!decoder.frame(h264::Frame {key:false,bytes:vec![1;MAX_GOP+1],codec:h264::Codec::H264}),"khung quá lớn bị từ chối");
        assert!(!decoder.frame(h264::Frame {key:false,bytes:vec![1],codec:h264::Codec::H264}),"và sau đó phải đợi khung khoá");
        let start=Instant::now();drop(decoder);assert!(start.elapsed()<Duration::from_secs(1));assert!(pictures.latest().is_none());
    }
    #[test]
    fn decoder_reset_stops_idle_persistent_ffmpeg_and_reaps_on_drop(){
        let frames=synthetic_frames();
        let pictures=Pictures::new();
        let mut decoder=Decoder::new(pictures.clone()).unwrap();
        assert!(decoder.frame(h264::Frame {key:true,bytes:frames[0].clone(),codec:h264::Codec::H264}));
        let start=Instant::now();
        while pictures.active_runners.load(Ordering::Acquire)!=1 {
            assert!(start.elapsed()<Duration::from_secs(5),"persistent ffmpeg did not start");
            thread::sleep(Duration::from_millis(10));
        }
        decoder.reset();
        let stop_start=Instant::now();
        while pictures.active_runners.load(Ordering::Acquire)!=0 {
            assert!(stop_start.elapsed()<Duration::from_secs(2),"reset did not stop idle persistent ffmpeg");
            thread::sleep(Duration::from_millis(10));
        }
        let drop_start=Instant::now();
        drop(decoder);
        assert!(drop_start.elapsed()<Duration::from_secs(1));
        assert!(pictures.latest().is_none());
    }
    #[test]
    fn resolve_ffmpeg_bin_prefers_env_then_existing_candidate_then_default() {
        let nonce=std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_nanos();
        let existing=std::env::temp_dir().join(format!("ralo-test-ffmpeg-{}-{nonce}",std::process::id()));
        let missing=std::env::temp_dir().join(format!("ralo-test-ffmpeg-missing-{}-{nonce}",std::process::id()));
        std::fs::write(&existing,b"stub").unwrap();
        let candidates=[missing,existing.clone()];
        let env_chosen=resolve_ffmpeg_bin(Some(std::ffi::OsString::from("/custom/ffmpeg")),&candidates);
        let cand_chosen=resolve_ffmpeg_bin(Some(std::ffi::OsString::new()),&candidates);
        let none_chosen=resolve_ffmpeg_bin(None,&candidates[..1]);
        let _=std::fs::remove_file(&existing);
        assert_eq!(env_chosen,std::ffi::OsString::from("/custom/ffmpeg"));
        assert_eq!(cand_chosen,existing.as_os_str().to_os_string());
        assert_eq!(none_chosen,std::ffi::OsString::from("ffmpeg"));
    }

    #[test]
    fn source_args_for_libx264_and_videotoolbox_branches() {
        let profile=Profile {width:640,height:360,fps:15,bitrate:80};
        let input=vec!["-re".to_owned(),"-i".to_owned(),"pipe:0".to_owned()];
        let x264=source_args_for(input.clone(),profile,VideoEncoder::Libx264);
        assert!(x264.windows(2).any(|w|w==["-c:v","libx264"]));
        assert!(x264.windows(2).any(|w|w==["-preset","veryfast"]));
        assert!(x264.windows(2).any(|w|w==["-tune","zerolatency"]));
        assert!(x264.windows(2).any(|w|w==["-keyint_min","15"]));
        assert!(x264.windows(2).any(|w|w==["-sc_threshold","0"]));
        assert!(x264.windows(2).any(|w|w==["-x264-params","aud=1:repeat-headers=1"]));
        assert!(x264.windows(2).any(|w|w==["-bufsize","100k"]));
        assert!(!x264.iter().any(|a|a=="h264_videotoolbox"));

        let vt=source_args_for(input,profile,VideoEncoder::H264VideoToolbox);
        assert!(vt.windows(2).any(|w|w==["-c:v","h264_videotoolbox"]));
        assert!(vt.windows(2).any(|w|w==["-realtime","1"]));
        assert!(vt.windows(2).any(|w|w==["-allow_sw","1"]));
        assert!(vt.windows(2).any(|w|w==["-profile:v","baseline"]));
        assert!(vt.windows(2).any(|w|w==["-level","3.1"]));
        assert!(vt.windows(2).any(|w|w==["-b:v","80k"]));
        assert!(vt.windows(2).any(|w|w==["-maxrate","80k"]));
        assert!(vt.windows(2).any(|w|w==["-bufsize","100k"]));
        assert!(vt.windows(2).any(|w|w==["-g","15"]));
        assert!(vt.windows(2).any(|w|w==["-bf","0"]));
        assert!(vt.windows(2).any(|w|w==["-bsf:v","h264_metadata=aud=insert"]));
        assert_eq!(&vt[vt.len()-3..],["-f","h264","pipe:1"]);
        assert!(!vt.iter().any(|a|a=="libx264"||a=="-x264-params"||a=="-preset"||a=="-tune"));
    }

    #[test]
    fn parse_and_select_video_encoder_covers_macos_and_linux() {
        let sample=concat!(
            "Encoders:\n",
            " V..... = Video\n",
            " ------\n",
            " A..... aac                  AAC (Advanced Audio Coding)\n",
            " V..    libx264              short-flags-ignored\n",
            " V..... libx264              libx264 H.264 / AVC\n",
            " V....D h264_videotoolbox    VideoToolbox H.264 Encoder\n",
        );
        assert_eq!(parse_encoders_output(sample),(true,true));
        assert_eq!(parse_encoders_output("Encoders:\n A..... libx264 fake\n V....D h264_videotoolbox vt\n"),(false,true));
        assert_eq!(parse_encoders_output("Encoders:\n V..... vp9 VP9\n"),(false,false));

        assert_eq!(select_video_encoder(true,true,false),VideoEncoder::H264VideoToolbox);
        assert_eq!(select_video_encoder(true,false,false),VideoEncoder::H264VideoToolbox);
        assert_eq!(select_video_encoder(false,true,true),VideoEncoder::Libx264);
        assert_eq!(select_video_encoder(false,false,true),VideoEncoder::H264VideoToolbox);
        assert_eq!(select_video_encoder(false,false,false),VideoEncoder::Libx264);
    }

    #[test]
    fn probe_and_cache_video_encoder_detects_missing_and_caches_script() {
        let nonce=std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_nanos();
        let missing=std::env::temp_dir().join(format!("ralo-test-missing-ffmpeg-{}-{nonce}",std::process::id()));
        assert_eq!(detect_video_encoder_cached(missing.as_os_str(),false),Err(VideoError::FfmpegMissing));
        assert_eq!(detect_video_encoder_cached(missing.as_os_str(),false),Err(VideoError::FfmpegMissing));
        assert_eq!(detect_video_encoder_cached(missing.as_os_str(),true),Ok(VideoEncoder::H264VideoToolbox));

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            struct Cleanup(Vec<std::path::PathBuf>);
            impl Drop for Cleanup {
                fn drop(&mut self) {
                    for p in &self.0 {let _=std::fs::remove_file(p);}
                }
            }
            let script=std::env::temp_dir().join(format!("ralo-test-probe-ffmpeg-{}-{nonce}.sh",std::process::id()));
            let counter=std::env::temp_dir().join(format!("ralo-test-probe-count-{}-{nonce}",std::process::id()));
            let _cleanup=Cleanup(vec![script.clone(),counter.clone()]);
            let body=format!(
                "#!/bin/sh\nprintf 'hit\\n' >> '{}'\nprintf ' V....D h264_videotoolbox VideoToolbox\\n'\n",
                counter.display()
            );
            std::fs::write(&script,body).unwrap();
            std::fs::set_permissions(&script,std::fs::Permissions::from_mode(0o755)).unwrap();

            assert_eq!(detect_video_encoder_cached(script.as_os_str(),false),Ok(VideoEncoder::H264VideoToolbox));
            assert_eq!(detect_video_encoder_cached(script.as_os_str(),false),Ok(VideoEncoder::H264VideoToolbox));
            let hits=std::fs::read_to_string(&counter).unwrap();
            assert_eq!(hits.lines().count(),1);
        }
    }
}
