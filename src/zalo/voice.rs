//! AAC-LC 16 kHz mono ADTS; ffmpeg nhận mảng đối số, không qua shell.
use std::{ffi::OsStr,io::{Read,Write},process::{Command,Stdio},sync::{Arc,atomic::{AtomicBool,Ordering}},time::{Duration,Instant}};
const MAX_OUTPUT:usize=4*1024*1024;
const MAX_SECONDS:u64=300;

pub fn canonical_aac(data:&[u8])->Result<(),&'static str>{
    let mut at=0;let mut samples=0u64;
    while at<data.len(){
        let h=data.get(at..at+7).ok_or("aac_adts_khong_hop_le")?;
        if h[0]!=255||h[1]&0xf6!=0xf0||h[2]>>6!=1||(h[2]>>2)&15!=8||((h[2]&1)<<2)|(h[3]>>6)!=1{return Err("aac_can_LC_16kHz_mono_ADTS");}
        let length=(((h[3]&3) as usize)<<11)|((h[4] as usize)<<3)|(h[5] as usize>>5);
        let header=if h[1]&1==1{7}else{9};
        if length<=header||at+length>data.len(){return Err("aac_adts_khong_hop_le");}
        samples+=1024*(u64::from(h[6]&3)+1);if samples>MAX_SECONDS*16000{return Err("tin_thoai_qua_dai (>300s)");}
        at+=length;
    }
    if samples==0{return Err("file_ghi_am_rong");}Ok(())
}
pub fn args()->Vec<&'static str>{vec!["-hide_banner","-loglevel","error","-nostdin","-threads","1","-filter_threads","1",
    "-protocol_whitelist","pipe","-i","pipe:0","-map","0:a:0","-vn","-t","301","-ac","1","-ar","16000","-c:a","aac","-profile:a","aac_low","-b:a","64k","-f","adts","pipe:1"]}

pub async fn ensure_aac(data:Vec<u8>,valid:Arc<AtomicBool>)->Result<(Vec<u8>,bool),&'static str>{
    match canonical_aac(&data){
        Ok(())=>{if data.len()>MAX_OUTPUT{return Err("aac_qua_lon");}return Ok((data,false));},
        Err("tin_thoai_qua_dai (>300s)")=>return Err("tin_thoai_qua_dai (>300s)"),_=>(),
    }
    let binary=crate::calls::video::ffmpeg_bin();   // cùng cách tìm với cuộc gọi: FFMPEG_BIN, rồi ffmpeg đóng gói cạnh .app (macOS), rồi PATH
    tokio::task::spawn_blocking(move ||convert(&binary,data,Duration::from_secs(60),&valid).map(|bytes|(bytes,true))).await.map_err(|_|"loi_tien_trinh_chuyen_aac")?
}

fn convert(binary:&OsStr,data:Vec<u8>,timeout:Duration,valid:&AtomicBool)->Result<Vec<u8>,&'static str>{
    let mut child=Command::new(binary).args(args()).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null())
        .spawn().map_err(|e|if e.kind()==std::io::ErrorKind::NotFound{"khong_tim_thay_ffmpeg"}else{"khong_chay_duoc_ffmpeg"})?;
    let mut stdin=child.stdin.take().unwrap();let stdout=child.stdout.take().unwrap();
    let writer=std::thread::spawn(move ||stdin.write_all(&data));
    let reader=std::thread::spawn(move ||{let mut bytes=Vec::new();stdout.take((MAX_OUTPUT+1) as u64).read_to_end(&mut bytes).map(|_|bytes)});
    let started=Instant::now();let result=loop {
        if !valid.load(Ordering::Acquire){break Err("chua_dang_nhap");}
        if started.elapsed()>=timeout{break Err("ffmpeg_het_thoi_gian (>60s)");}
        match child.try_wait(){Ok(Some(status))=>break if status.success(){Ok(())}else{Err("ffmpeg_chuyen_aac_that_bai")},Ok(None)=>std::thread::sleep(Duration::from_millis(10)),Err(_)=>break Err("loi_cho_ffmpeg")}
    };
    // Thu hồi tiến trình trên cả timeout, hủy phiên và lỗi I/O.
    if result.is_err(){let _=child.kill();}let _=child.wait();
    let written=writer.join().map_err(|_|"loi_ghi_ffmpeg")?;
    let bytes=reader.join().map_err(|_|"loi_doc_ffmpeg")?.map_err(|_|"loi_doc_ffmpeg")?;
    if bytes.len() > MAX_OUTPUT { return Err("aac_qua_lon"); }
    result?;
    if let Err(err) = written && err.kind() != std::io::ErrorKind::BrokenPipe {
        return Err("loi_ghi_ffmpeg");
    }
    canonical_aac(&bytes)?;
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn fixed_arguments_pipe_only_limits_and_missing_binary(){
        let args=args();assert!(args.windows(2).any(|v|v==["-protocol_whitelist","pipe"]));assert!(args.windows(2).any(|v|v==["-t","301"]));
        assert_eq!(convert(OsStr::new("./khong-co-ffmpeg-m3"),b"fake".to_vec(),Duration::from_secs(1),&AtomicBool::new(true)).unwrap_err(),"khong_tim_thay_ffmpeg");
        for data in [b"".as_slice(),b"\xff\xf1\x60\x40",b"not-aac"]{assert!(canonical_aac(data).is_err());}
    }
    #[tokio::test]
    async fn synthetic_ffmpeg_aac_sample_and_duration_limit(){
        use base64::Engine;
        let bytes=base64::engine::general_purpose::STANDARD.decode(include_str!("../../tests/contract/voice-aac.b64").trim()).unwrap();
        canonical_aac(&bytes).unwrap();let (same,converted)=ensure_aac(bytes.clone(),Arc::new(AtomicBool::new(true))).await.unwrap();assert_eq!(same,bytes);assert!(!converted);
        let long=bytes.repeat(1000);assert_eq!(canonical_aac(&long).unwrap_err(),"tin_thoai_qua_dai (>300s)");
    }
    #[test]
    fn real_ffmpeg_conversion_or_explicit_missing_error(){
        // WAV PCM16 stereo 44.1 kHz, 200 ms im lặng tổng hợp.
        let size=44100u32/5*4;let mut wav=b"RIFF".to_vec();wav.extend((36+size).to_le_bytes());wav.extend(b"WAVEfmt ");wav.extend(16u32.to_le_bytes());wav.extend(1u16.to_le_bytes());wav.extend(2u16.to_le_bytes());wav.extend(44100u32.to_le_bytes());wav.extend((44100u32*4).to_le_bytes());wav.extend(4u16.to_le_bytes());wav.extend(16u16.to_le_bytes());wav.extend(b"data");wav.extend(size.to_le_bytes());wav.resize(44+size as usize,0);
        match convert(OsStr::new("ffmpeg"),wav,Duration::from_secs(10),&AtomicBool::new(true)){
            Ok(bytes)=>{
                canonical_aac(&bytes).unwrap();println!("FFMPEG_REAL_CONVERSION_OK=1");
                let listener=std::net::TcpListener::bind("127.0.0.1:0").unwrap();listener.set_nonblocking(true).unwrap();
                let playlist=format!("#EXTM3U\n#EXT-X-VERSION:3\n#EXT-X-TARGETDURATION:1\n#EXT-X-MEDIA-SEQUENCE:0\n#EXTINF:1,\nhttp://{}/fake.ts\n#EXT-X-ENDLIST\n",listener.local_addr().unwrap());
                assert!(convert(OsStr::new("ffmpeg"),playlist.into_bytes(),Duration::from_secs(3),&AtomicBool::new(true)).is_err());
                assert_eq!(listener.accept().unwrap_err().kind(),std::io::ErrorKind::WouldBlock);println!("FFMPEG_NETWORK_BLOCKED_OK=1");
            },
            Err("khong_tim_thay_ffmpeg")=>{assert_ne!(std::env::var("FFMPEG_REQUIRED").ok().as_deref(),Some("1"));println!("FFMPEG_MISSING_ERROR_OK=1");},
            Err(error)=>panic!("{error}"),
        }
    }
}
