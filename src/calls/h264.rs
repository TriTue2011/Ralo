//! Bounded H.264 and HEVC access units from RFC 6184 and Zalo Annex-B packets.
use std::time::{Duration,Instant};

pub const MAX_FRAME:usize=1024*1024;
const MAX_NALS:usize=128;
// Bound memory (~1 MiB) without expiring normal HD bursts before HOLD.
const MAX_PENDING:usize=256;
const HOLD:Duration=Duration::from_millis(80);
#[derive(Clone)]
struct Packet {seq:u16,ts:u32,marker:bool,payload:Vec<u8>,at:Instant}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub enum Codec {H264,Hevc}
impl Codec {
    pub fn demuxer(self)->&'static str {match self {Self::H264=>"h264",Self::Hevc=>"hevc"}}
    fn detect(nal:&[u8])->Self {
        if nal.len()>=2&&nal[1]==1&&matches!(nal[0],0x40|0x42|0x44|0x46|0x26|0x28|0x02|0x4e){Self::Hevc}else{Self::H264}
    }
}
fn starts_access_unit(pl: &[u8], annex_b: bool, marker: bool, codec: Option<Codec>) -> bool {
    if marker && annex_b {
        return true;
    }
    if pl.len() >= 5
        && pl[0] & 0x80 == 0
        && (pl[0] & 31) == 28
        && pl[1] == 0x80
        && (pl[2..].starts_with(&[0, 0, 1]) || pl[2..].starts_with(&[0, 0, 0, 1]))
    {
        return true;
    }
    if annex_b {
        let off = if pl.starts_with(&[0, 0, 0, 1]) { 4 } else { 3 };
        let nal = &pl[off..];
        if !nal.is_empty() && nal[0] & 0x80 == 0 {
            return if Codec::detect(nal) == Codec::Hevc {
                matches!(nal[0] >> 1, 32 | 33 | 35)
            } else {
                matches!(nal[0] & 31, 7 | 9)
            };
        }
        return false;
    }
    if pl.is_empty() || pl[0] & 0x80 != 0 {
        return false;
    }
    let kind = pl[0] & 31;
    if kind == 24 && codec != Some(Codec::Hevc) && Codec::detect(pl) != Codec::Hevc {
        return true;
    }
    if kind == 28 {
        return false;
    }
    if codec.unwrap_or_else(|| Codec::detect(pl)) == Codec::Hevc {
        matches!(pl[0] >> 1, 32 | 33 | 35)
    } else {
        matches!(kind, 7 | 9)
    }
}

pub struct Frame {pub bytes:Vec<u8>,pub key:bool,pub codec:Codec}
pub struct Receiver {
    expected:Option<u16>,pending:Vec<Packet>,timestamp:Option<u32>,started:Instant,last:Option<u16>,
    nals:Vec<Vec<u8>>,fu:Option<Vec<u8>>,raw:bool,broken:bool,bytes:usize,
    sps:Option<Vec<u8>>,pps:Option<Vec<u8>>,vps:Option<Vec<u8>>,codec:Option<Codec>,pub need_key:bool,
    pub reordered:u64,pub late:u64,pub assembled:u64,pub frames:u64,pub keys:u64,pub dropped:u64,pub damaged:u64,pub bad:u64,pub lost:u32,pub highest:u32,pub size:usize,
    rate_at:Instant,rate:u32,frame_at:Instant,frame_rate:u32,
}
impl Default for Receiver {fn default()->Self {let now=Instant::now();Self {
    expected:None,pending:Vec::new(),timestamp:None,started:now,last:None,nals:Vec::new(),fu:None,raw:false,broken:false,bytes:0,
    sps:None,pps:None,vps:None,codec:None,need_key:true,reordered:0,late:0,assembled:0,frames:0,keys:0,dropped:0,damaged:0,bad:0,lost:0,highest:0,size:0,rate_at:now,rate:0,frame_at:now,frame_rate:0}}}
impl Receiver {
    fn reset(&mut self){self.timestamp=None;self.nals.clear();self.fu=None;self.bytes=0;self.broken=false;self.raw=false;}
    pub fn invalidate(&mut self){self.bad+=1;self.dropped+=1;self.damaged+=1;self.need_key=true;self.reset();}
    pub fn restart(&mut self){self.need_key=true;self.reset();self.pending.clear();self.expected=None;self.last=None;self.codec=None;self.vps=None;self.sps=None;self.pps=None;}
    fn nal(&mut self,nal:Vec<u8>)->bool {
        if nal.is_empty()||nal[0]&0x80!=0||self.nals.len()>=MAX_NALS{return false;}
        let codec=self.codec.or_else(||self.nals.first().map(|n|Codec::detect(n))).unwrap_or_else(||Codec::detect(&nal));
        if match codec {Codec::H264=>!(1..=23).contains(&(nal[0]&31)),Codec::Hevc=>nal.len()<2||nal[1]&7==0||nal[0]>>1>=48} {return false;}
        self.nals.push(nal);true
    }
    pub fn push(&mut self,seq:u16,ts:u32,marker:bool,payload:&[u8],now:Instant)->Vec<Frame> {
        if now.duration_since(self.rate_at)>=Duration::from_secs(1){self.rate=0;self.rate_at=now;}
        self.rate+=1;
        if payload.is_empty()||payload.len()>4096||self.rate>4000 {self.invalidate();return Vec::new();}
        let expected=*self.expected.get_or_insert(seq);
        if seq.wrapping_sub(expected)>=0x8000||self.pending.iter().any(|p|p.seq==seq){self.late+=1;return Vec::new();}
        if seq!=expected{self.reordered+=1;}
        self.pending.push(Packet {seq,ts,marker,payload:payload.to_vec(),at:now});
        self.drain(now)
    }
    pub fn drain(&mut self,now:Instant)->Vec<Frame> {
        let mut frames=Vec::new();
        while let Some(expected)=self.expected {
            if let Some(i)=self.pending.iter().position(|p|p.seq==expected) {
                let p=self.pending.swap_remove(i);self.expected=Some(expected.wrapping_add(1));
                if let Some(frame)=self.consume(p,now){frames.push(frame);}
            }else if self.pending.len()>MAX_PENDING||self.pending.iter().any(|p|now.duration_since(p.at)>=HOLD) {
                let seq=self.pending.iter().min_by_key(|p|p.seq.wrapping_sub(expected)).unwrap().seq;
                self.lost=self.lost.saturating_add(u32::from(seq.wrapping_sub(expected)));self.expected=Some(seq);
            }else{break;}
        }
        if self.timestamp.is_some()&&now.duration_since(self.started)>Duration::from_millis(500){self.dropped+=1;self.damaged+=1;self.need_key=true;self.reset();}
        frames
    }
    fn cache_params(&mut self) -> bool {
        if self.nals.is_empty() {
            return false;
        }
        let codec = *self.codec.get_or_insert_with(|| Codec::detect(&self.nals[0]));
        let (sps, pps) = match codec {
            Codec::H264 => (7, 8),
            Codec::Hevc => (33, 34),
        };
        let mut vcl = false;
        for nal in &self.nals {
            let kind = match codec {
                Codec::H264 => nal[0] & 31,
                Codec::Hevc => nal[0] >> 1,
            };
            if kind == sps && nal.len() <= 65536 {
                self.sps = Some(nal.clone());
            }
            if kind == pps && nal.len() <= 65536 {
                self.pps = Some(nal.clone());
            }
            if codec == Codec::Hevc && kind == 32 && nal.len() <= 65536 {
                self.vps = Some(nal.clone());
            }
            vcl |= match codec {
                Codec::H264 => (1..=5).contains(&kind),
                Codec::Hevc => kind < 32,
            };
        }
        vcl
    }
    fn consume(&mut self,p:Packet,now:Instant)->Option<Frame> {
        let gap=self.last.is_some_and(|last|p.seq!=last.wrapping_add(1));
        let annex_b = p.payload.starts_with(&[0, 0, 1]) || p.payload.starts_with(&[0, 0, 0, 1]);
        if self.last.is_some_and(|last|last>p.seq&&last-p.seq>0x8000){self.highest=self.highest.wrapping_add(0x10000);}
        self.highest=(self.highest&0xffff0000)|u32::from(p.seq);self.last=Some(p.seq);
        if gap {self.need_key=true;if self.timestamp==Some(p.ts){self.broken=true;self.fu=None;}}
        if self.timestamp!=Some(p.ts) {
            if self.timestamp.is_some() {
                let had_vcl = if !self.broken && self.fu.is_none() { self.cache_params() } else { true };
                if self.broken || self.fu.is_some() || had_vcl {
                    self.dropped += 1;
                    self.damaged += 1;
                    self.need_key = true;
                }
            }
            self.reset();self.timestamp=Some(p.ts);self.started=now;
            self.broken = gap && !starts_access_unit(&p.payload, annex_b, p.marker, self.codec);
        }
        self.bytes=self.bytes.saturating_add(p.payload.len()+4);
        if self.bytes>MAX_FRAME {self.broken=true;self.fu=None;self.nals.clear();}
        if !self.broken {
            let pl=&p.payload;let kind=pl[0]&31;
            let valid=if annex_b {
                self.fu.is_none()&&self.annexb(pl)
            }else if (1..=23).contains(&kind)||self.codec==Some(Codec::Hevc)&&kind!=28||Codec::detect(pl)==Codec::Hevc {
                self.fu.is_none()&&self.nal(pl.clone())
            }else if kind==24&&pl[0]&0x80==0&&self.fu.is_none() {
                let mut at=1;let mut valid=true;
                while at<pl.len() {if at+2>pl.len(){valid=false;break;}let n=u16::from_be_bytes([pl[at],pl[at+1]]) as usize;at+=2;
                    if n==0||at+n>pl.len()||!self.nal(pl[at..at+n].to_vec()){valid=false;break;}at+=n;}
                valid&&at>1
            }else if kind==28&&pl.len()>2&&pl[0]&0x80==0&&pl[1]&0x20==0&&pl[1]&0xc0!=0xc0 {
                let start=pl[1]&0x80!=0;let end=pl[1]&0x40!=0;let typ=pl[1]&31;let raw=typ==0;
                let mut valid=true;
                if start {if self.fu.is_some(){valid=false;}else{self.raw=raw;self.fu=Some(if raw{Vec::new()}else{vec![(pl[0]&0xe0)|typ]});}}
                if self.raw!=raw||(!raw&&!(1..=23).contains(&typ)){valid=false;}
                if let Some(fu)=self.fu.as_mut(){if !raw&&fu[0]!=((pl[0]&0xe0)|typ){valid=false;}if valid{fu.extend_from_slice(&pl[2..]);}}
                else{valid=false;}
                if end&&valid {let fu=self.fu.take().unwrap();valid=if raw{self.annexb(&fu)}else{self.nal(fu)};}
                valid
            }else{false};
            if !valid {self.bad+=1;self.broken=true;self.fu=None;}
        }
        if !p.marker{return None;}
        if now.duration_since(self.frame_at)>=Duration::from_secs(1){self.frame_at=now;self.frame_rate=0;}
        self.frame_rate+=1;if self.frame_rate>60{self.invalidate();return None;}
        if self.broken||self.fu.is_some(){self.dropped+=1;self.damaged+=1;self.need_key=true;self.reset();return None;}
        if !self.cache_params() {self.reset();return None;}
        let codec=self.codec.unwrap();
        let nal_type=|nal:&[u8]|match codec{Codec::H264=>nal[0]&31,Codec::Hevc=>nal[0]>>1};
        let (sps,pps)=match codec{Codec::H264=>(7,8),Codec::Hevc=>(33,34)};
        let key=self.nals.iter().any(|nal|match codec {
            Codec::H264=>nal_type(nal)==5,
            Codec::Hevc=>(16..=21).contains(&nal_type(nal)),
        });
        self.assembled+=1;
        if self.need_key&&!key||key&&(self.sps.is_none()||self.pps.is_none()||codec==Codec::Hevc&&self.vps.is_none()) {self.dropped+=1;self.need_key=true;self.reset();return None;}
        let mut bytes=Vec::new();
        if key {for param in [&self.vps,&self.sps,&self.pps].into_iter().flatten(){bytes.extend([0,0,0,1]);bytes.extend(param);}}
        for nal in &self.nals {if key&&(matches!(nal_type(nal),n if n==sps||n==pps)||codec==Codec::Hevc&&nal_type(nal)==32){continue;}bytes.extend([0,0,0,1]);bytes.extend(nal);}
        if bytes.len()>MAX_FRAME {self.invalidate();return None;}
        self.frames+=1;self.keys+=u64::from(key);self.size=bytes.len();if key{self.need_key=false;}
        self.reset();Some(Frame {bytes,key,codec})
    }
    fn annexb(&mut self,bytes:&[u8])->bool {
        let mut starts=Vec::new();let mut i=0;
        while i+3<=bytes.len() {if bytes[i..].starts_with(&[0,0,0,1]){starts.push((i,i+4));i+=4;}else if bytes[i..].starts_with(&[0,0,1]){starts.push((i,i+3));i+=3;}else{i+=1;}
            if starts.len()>MAX_NALS{return false;}}
        if starts.is_empty()||starts[0].0!=0{return false;}
        for k in 0..starts.len(){let end=starts.get(k+1).map_or(bytes.len(),|p|p.0);if !self.nal(bytes[starts[k].1..end].to_vec()){return false;}}
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn params(rx:&mut Receiver,seq:u16,ts:u32,now:Instant){assert!(rx.push(seq,ts,false,&[0x78,0,2,0x67,1,0,2,0x68,2],now).is_empty());}
    #[test]
    fn pending_memory_is_bounded_when_a_fragment_never_arrives() {
        let now=Instant::now();let mut rx=Receiver::default();params(&mut rx,1,1,now);
        rx.push(2,1,false,&[0x7c,0x85,1],now);
        for seq in 4..400 {rx.push(seq,1,false,&[0x7c,0x05,1],now);assert!(rx.pending.len()<=MAX_PENDING);}
        assert_eq!(rx.lost,1);
        assert!(rx.drain(now+Duration::from_secs(1)).is_empty());
        assert!(rx.need_key);assert!(rx.damaged>0);
    }
    #[test]
    fn delayed_fragment_survives_a_large_burst_before_hold_expires() {
        let now=Instant::now();let mut rx=Receiver::default();params(&mut rx,1,1,now);
        rx.push(2,1,false,&[0x7c,0x85,1],now);
        for seq in 4..40 {assert!(rx.push(seq,1,seq==39,&[0x7c,if seq==39 {0x45}else{0x05},seq as u8],now).is_empty());}
        let frames=rx.push(3,1,false,&[0x7c,0x05,3],now+Duration::from_millis(30));
        assert_eq!(frames.len(),1);assert!(frames[0].key);assert_eq!(rx.lost,0);
    }
    #[test]
    fn gap_before_new_timestamp_cannot_emit_partial_idr() {
        let now=Instant::now();let mut rx=Receiver::default();params(&mut rx,1,1,now);
        rx.push(2,1,true,&[0x65,1],now);
        // Packet 3 (first slice of the next IDR) is missing; packet 4 is its last slice.
        rx.push(4,2,true,&[0x65,2],now);
        assert!(rx.drain(now+HOLD).is_empty());assert!(rx.need_key);assert_eq!(rx.lost,1);assert_eq!(rx.damaged,1);
        assert_eq!(rx.push(5,3,true,&[0x65,3],now+HOLD).len(),1);
    }
    #[test]
    fn marked_annexb_idr_after_gap_recovers_with_cached_parameters() {
        let now=Instant::now();let mut receiver=Receiver::default();
        let parameters=[0,0,0,1,0x67,1,0,0,0,1,0x68,2];
        assert!(receiver.push(1,1,true,&parameters,now).is_empty());
        assert!(receiver.push(3,2,true,&[0,0,0,1,0x65,3],now).is_empty());
        let frames=receiver.drain(now+HOLD);
        assert_eq!(frames.len(),1);assert!(frames[0].key);
        assert_eq!(frames[0].bytes,[0,0,0,1,0x67,1,0,0,0,1,0x68,2,0,0,0,1,0x65,3]);
        assert_eq!(receiver.lost,1);assert!(!receiver.need_key);
    }
    #[test]
    fn stap_fu_reorder_wrap_and_timestamp_access_units(){
        let now=Instant::now();let mut rx=Receiver::default();params(&mut rx,65534,9000,now);
        assert!(rx.push(65535,9000,false,&[0x7c,0x85,3,4],now).is_empty());
        assert!(rx.push(1,9000,true,&[0x7c,0x45,7],now).is_empty());
        let frames=rx.push(0,9000,false,&[0x7c,0x05,5,6],now);assert_eq!(frames.len(),1);assert!(frames[0].key);
        assert_eq!(frames[0].bytes,[0,0,0,1,0x67,1,0,0,0,1,0x68,2,0,0,0,1,0x65,3,4,5,6,7]);
        assert!(rx.push(1,9000,true,&[0x65,7],now).is_empty());
        assert_eq!(rx.push(2,12000,true,&[0x41,8],now).len(),1);
        assert!(rx.push(3,15000,false,&[0x41,9],now).is_empty());assert!(rx.push(4,18000,true,&[0x41,10],now).is_empty());assert!(rx.need_key);
    }
    #[test]
    fn missing_malformed_incomplete_and_size_limits_require_fresh_key(){
        let now=Instant::now();let mut rx=Receiver::default();params(&mut rx,1,1,now);rx.push(2,1,true,&[0x65,1],now);
        rx.push(3,2,false,&[0x7c,0x81,1],now);rx.push(5,2,true,&[0x7c,0x41,3],now);
        assert!(rx.drain(now+HOLD).is_empty());assert!(rx.need_key);assert_eq!(rx.lost,1);
        assert!(rx.push(6,3,true,&[0x41,1],now+HOLD).is_empty());assert_eq!(rx.push(7,4,true,&[0x65,2],now+HOLD).len(),1);
        for (i,pl) in [vec![0x78,0,2,0x67],vec![0x78,0,0],vec![0x7c,0xc5,1],vec![0x7c,0x85,1],vec![0xe5,1]].iter().enumerate(){assert!(rx.push(8+i as u16,5+i as u32,true,pl,now+HOLD).is_empty());}
        assert!(rx.bad>=4);let big=vec![1;4097];assert!(rx.push(13,10,true,&big,now+HOLD).is_empty());
        for seq in 14..400 {let mut pl=vec![1;4000];pl[0]=0x41;rx.push(seq,11,false,&pl,now+HOLD);}
        assert!(rx.bytes<=MAX_FRAME+4096*400);assert!(rx.nals.is_empty());assert!(rx.fu.is_none());
    }
    #[test]
    fn python_zalo_fragments_and_raw_annexb(){
        let now=Instant::now();let mut rx=Receiver::default();
        let au=[0,0,0,1,0x67,1,0,0,0,1,0x68,2,0,0,0,1,0x65,3];
        let mut start=vec![0x1c,0x80];start.extend(&au[..8]);let mut end=vec![0x1c,0x40];end.extend(&au[8..]);
        assert!(rx.push(1,1,false,&start,now).is_empty());assert_eq!(rx.push(2,1,true,&end,now)[0].bytes,au);
        assert_eq!(rx.push(3,2,true,&au,now).len(),1);
    }
    #[test]
    fn hevc_stream_starting_with_aud_is_detected_as_hevc_not_dropped(){
        let now=Instant::now();let mut rx=Receiver::default();
        let au=[
            0,0,0,1,0x46,0x01,0x10,
            0,0,0,1,0x40,0x01,0x0c,
            0,0,0,1,0x42,0x01,0x01,
            0,0,0,1,0x44,0x01,0xc0,
            0,0,0,1,0x26,0x01,0xaf,
        ];
        let frames=rx.push(1,9000,true,&au,now);
        assert_eq!(frames.len(),1);
        assert_eq!(frames[0].codec,Codec::Hevc);
        assert!(frames[0].key);
        assert!(!rx.need_key);
        assert_eq!(rx.dropped,0);
    }

    #[test]
    fn multipacket_zalo_annexb_idr_recovers_after_packet_gap() {
        let now = Instant::now();
        let mut rx = Receiver::default();
        assert!(rx.push(1, 1, true, &[0x41, 1], now).is_empty());

        let au = [0, 0, 0, 1, 0x67, 1, 0, 0, 0, 1, 0x68, 2, 0, 0, 0, 1, 0x65, 3];
        let mut start = vec![0x1c, 0x80];
        start.extend_from_slice(&au[..10]);
        let mut end = vec![0x1c, 0x40];
        end.extend_from_slice(&au[10..]);

        // Skip seq 2 so seq 3 observes a packet gap on the new timestamp.
        assert!(rx.push(3, 2, false, &start, now).is_empty());
        assert!(rx.push(4, 2, true, &end, now).is_empty());
        let frames = rx.drain(now + HOLD);
        assert_eq!(frames.len(), 1);
        assert!(frames[0].key);
        assert_eq!(frames[0].bytes, au);
        assert_eq!(rx.lost, 1);
        assert!(!rx.need_key);
    }

    #[test]
    fn non_marked_parameter_sets_survive_timestamp_change_for_next_idr() {
        let now = Instant::now();
        let mut rx = Receiver::default();
        let params_annexb = [0, 0, 0, 1, 0x67, 1, 0, 0, 0, 1, 0x68, 2];
        assert!(rx.push(1, 1, false, &params_annexb, now).is_empty());

        let frames = rx.push(2, 2, true, &[0x65, 3], now);
        assert_eq!(frames.len(), 1);
        assert!(frames[0].key);
        assert_eq!(frames[0].bytes, [0, 0, 0, 1, 0x67, 1, 0, 0, 0, 1, 0x68, 2, 0, 0, 0, 1, 0x65, 3]);
        assert_eq!(rx.dropped, 0);
        assert_eq!(rx.damaged, 0);
        assert!(!rx.need_key);
    }

    #[test]
    fn rfc6184_stap_a_idr_recovers_after_packet_gap() {
        let now = Instant::now();
        let mut rx = Receiver::default();
        assert!(rx.push(1, 1, true, &[0x41, 1], now).is_empty());

        // Skip seq 2, then send STAP-A (SPS+PPS) + IDR on ts=2.
        assert!(rx.push(3, 2, false, &[0x78, 0, 2, 0x67, 1, 0, 2, 0x68, 2], now).is_empty());
        assert!(rx.push(4, 2, true, &[0x65, 3], now).is_empty());
        let frames = rx.drain(now + HOLD);
        assert_eq!(frames.len(), 1);
        assert!(frames[0].key);
        assert_eq!(frames[0].bytes, [0, 0, 0, 1, 0x67, 1, 0, 0, 0, 1, 0x68, 2, 0, 0, 0, 1, 0x65, 3]);
        assert_eq!(rx.lost, 1);
        assert!(!rx.need_key);
    }
}
