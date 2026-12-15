//! Bounded H.264 and HEVC access units from RFC 6184 and Zalo Annex-B packets.
use std::time::{Duration,Instant};

pub const MAX_FRAME:usize=1024*1024;
const MAX_NALS:usize=128;
// Bound memory (~1 MiB) without expiring normal HD bursts before HOLD.
const MAX_PENDING:usize=256;
// APK evidence (libzrtc.so):
// - VCMJitterBuffer::SetNackSettings(50, 250, 1000) @ 0x6ed0c8
// - ViEReceiver::SetNackStatus(true, 50) @ 0x5c8324
// - NACK timer 10 ms @ 0x6e1bf4
// - JITTER_VIDEO_NACK_MAX_DELAY_MS = 1000 @ 0x3581c0
pub const NACK_MAX_LIST: usize = 50;
pub const NACK_MAX_PACKET_AGE: u16 = 250;
pub const NACK_MAX_AGE: Duration = Duration::from_millis(1000);
const NACK_RETRY_GAP: Duration = Duration::from_millis(40);
const NACK_MAX_RETRIES: u8 = 5;
const HOLD: Duration = Duration::from_millis(300);
#[derive(Clone)]
struct Packet {seq:u16,ts:u32,marker:bool,payload:Vec<u8>,at:Instant}
struct NackEntry {
    seq: u16,
    first_seen: Instant,
    last_sent: Option<Instant>,
    retries: u8,
}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub enum Codec {H264,Hevc}
impl Codec {
    pub fn demuxer(self)->&'static str {match self {Self::H264=>"h264",Self::Hevc=>"hevc"}}
    fn detect(nal: &[u8]) -> Self {
        if nal.len() >= 2
            && (nal[0] & 0x80) == 0
            && (nal[1] & 0x07) != 0
            && nal[1] == 1
            && matches!(
                nal[0],
                0x00 | 0x02 | 0x26 | 0x28 | 0x2a | 0x40 | 0x42 | 0x44 | 0x46 | 0x4e | 0x50
            )
        {
            Self::Hevc
        } else {
            Self::H264
        }
    }
}
fn is_hevc_ap_or_fu(pl: &[u8]) -> bool {
    (pl.len() >= 5 && pl[0] == 0x60 && (pl[1] & 0x07) != 0 && (pl[1] & 0xf8) == 0)
        || (pl.len() > 3
            && pl[0] == 0x62
            && (pl[1] & 0x07) != 0
            && (pl[1] & 0xf8) == 0
            && (pl[2] & 0xc0) != 0xc0
            && (pl[2] & 0x3f) < 48)
}
fn is_zalo_raw_fu(pl: &[u8]) -> bool {
    pl.len() > 2
        && pl[0] == 0x1c
        && (pl[1] & 0x20) == 0
        && (pl[1] & 0xc0) != 0xc0
        && (pl[1] & 31) == 0
}
pub fn looks_like_plain_video_payload(pl: &[u8], codec_hint: Option<Codec>) -> bool {
    if pl.is_empty() {
        return false;
    }
    if let Some(rest) = pl
        .strip_prefix(&[0, 0, 0, 1])
        .or_else(|| pl.strip_prefix(&[0, 0, 1]))
    {
        return !rest.is_empty() && (rest[0] & 0x80) == 0;
    }
    if is_zalo_raw_fu(pl) {
        return true;
    }
    // Đầu NAL đúng dạng HEVC AP(48)/FU(49) (0x60/0x62, layer 0, TID ≠ 0) thì kiểm theo luật HEVC,
    // kể cả khi thân lỗi — không rơi sang nhánh H.264 (0x62 sẽ thành «NAL H.264 loại 2» giả).
    let hevc_header = pl.len() >= 2 && (pl[0] == 0x60 || pl[0] == 0x62) && (pl[1] & 0xf8) == 0 && (pl[1] & 0x07) != 0;
    if codec_hint == Some(Codec::Hevc) || hevc_header || is_hevc_ap_or_fu(pl) {
        if pl.len() < 2 || (pl[0] & 0x80) != 0 || (pl[1] & 0x07) == 0 {
            return false;
        }
        let htype = (pl[0] >> 1) & 0x3f;
        if htype < 48 {
            return true;
        }
        if htype == 48 {
            let mut at = 2;
            while at < pl.len() {
                if at + 2 > pl.len() {
                    return false;
                }
                let n = u16::from_be_bytes([pl[at], pl[at + 1]]) as usize;
                at += 2;
                if n < 2
                    || at + n > pl.len()
                    || (pl[at] & 0x80) != 0
                    || (pl[at + 1] & 0x07) == 0
                    || (pl[at] >> 1) >= 48
                {
                    return false;
                }
                at += n;
            }
            return at == pl.len() && at > 2;
        }
        if htype == 49 {
            return pl.len() > 3 && (pl[2] & 0xc0) != 0xc0 && (pl[2] & 0x3f) < 48;
        }
        false
    } else {
        if (pl[0] & 0x80) != 0 {
            return false;
        }
        let kind = pl[0] & 31;
        if (1..=23).contains(&kind) {
            return true;
        }
        if kind == 24 {
            let mut at = 1;
            while at < pl.len() {
                if at + 2 > pl.len() {
                    return false;
                }
                let n = u16::from_be_bytes([pl[at], pl[at + 1]]) as usize;
                at += 2;
                if n < 1
                    || at + n > pl.len()
                    || (pl[at] & 0x80) != 0
                    || !(1..=23).contains(&(pl[at] & 31))
                {
                    return false;
                }
                at += n;
            }
            return at == pl.len() && at > 1;
        }
        if kind == 28 {
            return pl.len() > 2
                && (pl[1] & 0x20) == 0
                && (pl[1] & 0xc0) != 0xc0
                && (1..=23).contains(&(pl[1] & 31));
        }
        false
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
    if codec == Some(Codec::Hevc)
        || (codec.is_none() && (Codec::detect(pl) == Codec::Hevc || is_hevc_ap_or_fu(pl)))
    {
        return pl.len() >= 2
            && (pl[1] & 0x07) != 0
            && {
                let htype = (pl[0] >> 1) & 0x3f;
                matches!(htype, 32 | 33 | 35 | 48)
                    || (htype == 49
                        && pl.len() > 3
                        && (pl[2] & 0x80) != 0
                        && (pl[2] & 0x40) == 0
                        && matches!(pl[2] & 0x3f, 32 | 33 | 35))
            };
    }
    let kind = pl[0] & 31;
    if kind == 24 {
        return true;
    }
    if kind == 28 {
        return false;
    }
    matches!(kind, 7 | 9)
}

pub struct Frame {pub bytes:Vec<u8>,pub key:bool,pub codec:Codec}
pub struct Receiver {
    expected:Option<u16>,pending:Vec<Packet>,nack_entries:Vec<NackEntry>,timestamp:Option<u32>,started:Instant,last:Option<u16>,
    nals:Vec<Vec<u8>>,fu:Option<Vec<u8>>,raw:bool,broken:bool,bytes:usize,
    sps:Option<Vec<u8>>,pps:Option<Vec<u8>>,vps:Option<Vec<u8>>,codec:Option<Codec>,pub need_key:bool,
    pub reordered:u64,pub late:u64,pub assembled:u64,pub frames:u64,pub keys:u64,pub dropped:u64,pub damaged:u64,pub bad:u64,pub rtx_hit:u64,pub lost:u32,pub highest:u32,pub size:usize,
    rate_at:Instant,rate:u32,frame_at:Instant,frame_rate:u32,
}
impl Default for Receiver {fn default()->Self {let now=Instant::now();Self {
    expected:None,pending:Vec::new(),nack_entries:Vec::new(),timestamp:None,started:now,last:None,nals:Vec::new(),fu:None,raw:false,broken:false,bytes:0,
    sps:None,pps:None,vps:None,codec:None,need_key:true,reordered:0,late:0,assembled:0,frames:0,keys:0,dropped:0,damaged:0,bad:0,rtx_hit:0,lost:0,highest:0,size:0,rate_at:now,rate:0,frame_at:now,frame_rate:0}}}
impl Receiver {
    fn reset(&mut self){self.timestamp=None;self.nals.clear();self.fu=None;self.bytes=0;self.broken=false;self.raw=false;}
    pub fn hint_codec(&mut self, codec: Codec) {
        if self.codec.is_none() {
            self.codec = Some(codec);
        }
    }
    pub fn invalidate(&mut self){self.bad+=1;self.dropped+=1;self.damaged+=1;self.need_key=true;self.reset();}
    pub fn restart(&mut self){self.need_key=true;self.reset();self.pending.clear();self.nack_entries.clear();self.expected=None;self.last=None;self.codec=None;self.vps=None;self.sps=None;self.pps=None;}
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
        if let Some(pos) = self.nack_entries.iter().position(|e| e.seq == seq) {
            let entry = self.nack_entries.swap_remove(pos);
            if entry.last_sent.is_some() {
                self.rtx_hit = self.rtx_hit.saturating_add(1);
            }
        }
        if seq != expected {
            self.reordered += 1;
            let gap = seq.wrapping_sub(expected);
            if gap <= NACK_MAX_PACKET_AGE {
                for off in 0u16..gap {
                    let miss = expected.wrapping_add(off);
                    if !self.pending.iter().any(|p| p.seq == miss)
                        && !self.nack_entries.iter().any(|e| e.seq == miss)
                        && self.nack_entries.len() < NACK_MAX_LIST
                    {
                        self.nack_entries.push(NackEntry {
                            seq: miss,
                            first_seen: now,
                            last_sent: None,
                            retries: 0,
                        });
                    }
                }
            } else {
                self.nack_entries.clear();
            }
        }
        self.pending.push(Packet {seq,ts,marker,payload:payload.to_vec(),at:now});
        self.drain(now)
    }
    pub fn skip_seq(&mut self, seq: u16, now: Instant) -> Vec<Frame> {
        let expected = *self.expected.get_or_insert(seq);
        if seq.wrapping_sub(expected) >= 0x8000 || self.pending.iter().any(|p| p.seq == seq) {
            return Vec::new();
        }
        if let Some(pos) = self.nack_entries.iter().position(|e| e.seq == seq) {
            self.nack_entries.swap_remove(pos);
        }
        self.pending.push(Packet { seq, ts: 0, marker: false, payload: Vec::new(), at: now });
        self.drain(now)
    }
    pub fn collect_nacks(&mut self, now: Instant) -> Vec<u16> {
        if self.expected.is_none() || self.nack_entries.is_empty() {
            return Vec::new();
        }
        let base = self.expected.unwrap();
        let max_seq = self
            .pending
            .iter()
            .map(|p| p.seq)
            .max_by_key(|&s| s.wrapping_sub(base))
            .unwrap_or(base);
        let pending = &self.pending;
        self.nack_entries.retain(|e| {
            e.seq.wrapping_sub(base) < 0x8000
                && now.saturating_duration_since(e.first_seen) <= NACK_MAX_AGE
                && max_seq.wrapping_sub(e.seq) <= NACK_MAX_PACKET_AGE
                && !pending.iter().any(|p| p.seq == e.seq)
        });
        self.nack_entries
            .sort_by_key(|e| e.seq.wrapping_sub(base));
        let mut out = Vec::new();
        for entry in &mut self.nack_entries {
            if out.len() >= NACK_MAX_LIST {
                break;
            }
            if entry.retries < NACK_MAX_RETRIES
                && entry
                    .last_sent
                    .is_none_or(|at| now.saturating_duration_since(at) >= NACK_RETRY_GAP)
            {
                entry.last_sent = Some(now);
                entry.retries += 1;
                out.push(entry.seq);
            }
        }
        out
    }
    pub fn drain(&mut self,now:Instant)->Vec<Frame> {
        let mut frames=Vec::new();
        while let Some(expected)=self.expected {
            if let Some(i)=self.pending.iter().position(|p|p.seq==expected) {
                let p=self.pending.swap_remove(i);self.expected=Some(expected.wrapping_add(1));
                self.nack_entries.retain(|e| {
                    self.expected
                        .is_some_and(|exp| e.seq.wrapping_sub(exp) < 0x8000)
                });
                if let Some(frame)=self.consume(p,now){frames.push(frame);}
            }else if self.pending.len()>MAX_PENDING||self.pending.iter().any(|p|now.duration_since(p.at)>=HOLD) {
                let seq=self.pending.iter().min_by_key(|p|p.seq.wrapping_sub(expected)).unwrap().seq;
                self.lost=self.lost.saturating_add(u32::from(seq.wrapping_sub(expected)));self.expected=Some(seq);
                self.nack_entries.retain(|e| {
                    self.expected
                        .is_some_and(|exp| e.seq.wrapping_sub(exp) < 0x8000)
                });
            }else{break;}
        }
        if self.timestamp.is_some()&&now.duration_since(self.started)>Duration::from_millis(800){self.dropped+=1;self.damaged+=1;self.need_key=true;self.reset();}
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
        if p.payload.is_empty() {
            if self.last.is_some_and(|last| last > p.seq && last - p.seq > 0x8000) {
                self.highest = self.highest.wrapping_add(0x10000);
            }
            self.highest = (self.highest & 0xffff0000) | u32::from(p.seq);
            self.last = Some(p.seq);
            return None;
        }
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
            let pl = &p.payload;
            let valid = if annex_b {
                self.fu.is_none() && self.annexb(pl)
            } else if is_zalo_raw_fu(pl) {
                let start = (pl[1] & 0x80) != 0;
                let end = (pl[1] & 0x40) != 0;
                let mut valid = true;
                if start {
                    if self.fu.is_some() {
                        valid = false;
                    } else {
                        self.raw = true;
                        self.fu = Some(Vec::new());
                    }
                }
                if !self.raw {
                    valid = false;
                }
                if let Some(fu) = self.fu.as_mut() {
                    if valid {
                        fu.extend_from_slice(&pl[2..]);
                    }
                } else {
                    valid = false;
                }
                if end && valid {
                    let fu = self.fu.take().unwrap();
                    valid = self.annexb(&fu);
                }
                valid
            } else if self.codec == Some(Codec::Hevc)
                || (self.codec.is_none()
                    && (Codec::detect(pl) == Codec::Hevc || is_hevc_ap_or_fu(pl)))
            {
                if pl.len() < 2 || (pl[0] & 0x80) != 0 || (pl[1] & 0x07) == 0 {
                    false
                } else {
                    let htype = (pl[0] >> 1) & 0x3f;
                    if htype < 48 {
                        self.codec.get_or_insert(Codec::Hevc);
                        self.fu.is_none() && self.nal(pl.clone())
                    } else if htype == 48 {
                        if self.fu.is_some() {
                            false
                        } else {
                            let mut at = 2;
                            let mut valid = true;
                            while at < pl.len() {
                                if at + 2 > pl.len() {
                                    valid = false;
                                    break;
                                }
                                let n = u16::from_be_bytes([pl[at], pl[at + 1]]) as usize;
                                at += 2;
                                if n < 2 || at + n > pl.len() {
                                    valid = false;
                                    break;
                                }
                                self.codec.get_or_insert(Codec::Hevc);
                                if !self.nal(pl[at..at + n].to_vec()) {
                                    valid = false;
                                    break;
                                }
                                at += n;
                            }
                            valid && at > 2
                        }
                    } else if htype == 49 {
                        if pl.len() <= 3 || (pl[2] & 0xc0) == 0xc0 {
                            false
                        } else {
                            let start = (pl[2] & 0x80) != 0;
                            let end = (pl[2] & 0x40) != 0;
                            let fu_type = pl[2] & 0x3f;
                            if fu_type >= 48 {
                                false
                            } else {
                                let hdr = [(pl[0] & 0x81) | (fu_type << 1), pl[1]];
                                let mut valid = true;
                                if start {
                                    if self.fu.is_some() {
                                        valid = false;
                                    } else {
                                        self.raw = false;
                                        self.codec.get_or_insert(Codec::Hevc);
                                        self.fu = Some(hdr.to_vec());
                                    }
                                }
                                if self.raw {
                                    valid = false;
                                }
                                if let Some(fu) = self.fu.as_mut() {
                                    if fu.len() < 2 || fu[0] != hdr[0] || fu[1] != hdr[1] {
                                        valid = false;
                                    }
                                    if valid {
                                        fu.extend_from_slice(&pl[3..]);
                                    }
                                } else {
                                    valid = false;
                                }
                                if end && valid {
                                    let fu = self.fu.take().unwrap();
                                    valid = self.nal(fu);
                                }
                                valid
                            }
                        }
                    } else {
                        false
                    }
                }
            } else if (pl[0] & 0x80) != 0 {
                false
            } else {
                let kind = pl[0] & 31;
                if (1..=23).contains(&kind) {
                    self.fu.is_none() && self.nal(pl.clone())
                } else if kind == 24 && self.fu.is_none() {
                    let mut at = 1;
                    let mut valid = true;
                    while at < pl.len() {
                        if at + 2 > pl.len() {
                            valid = false;
                            break;
                        }
                        let n = u16::from_be_bytes([pl[at], pl[at + 1]]) as usize;
                        at += 2;
                        if n == 0 || at + n > pl.len() || !self.nal(pl[at..at + n].to_vec()) {
                            valid = false;
                            break;
                        }
                        at += n;
                    }
                    valid && at > 1
                } else if kind == 28
                    && pl.len() > 2
                    && (pl[1] & 0x20) == 0
                    && (pl[1] & 0xc0) != 0xc0
                {
                    let start = (pl[1] & 0x80) != 0;
                    let end = (pl[1] & 0x40) != 0;
                    let typ = pl[1] & 31;
                    let mut valid = true;
                    if start {
                        if self.fu.is_some() {
                            valid = false;
                        } else {
                            self.raw = false;
                            self.fu = Some(vec![(pl[0] & 0xe0) | typ]);
                        }
                    }
                    if self.raw || !(1..=23).contains(&typ) {
                        valid = false;
                    }
                    if let Some(fu) = self.fu.as_mut() {
                        if fu.is_empty() || fu[0] != ((pl[0] & 0xe0) | typ) {
                            valid = false;
                        }
                        if valid {
                            fu.extend_from_slice(&pl[2..]);
                        }
                    } else {
                        valid = false;
                    }
                    if end && valid {
                        let fu = self.fu.take().unwrap();
                        valid = self.nal(fu);
                    }
                    valid
                } else {
                    false
                }
            };
            if !valid {
                self.bad += 1;
                self.broken = true;
                self.fu = None;
            }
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

    #[test]
    fn hevc_ap_and_fu_rfc7798_assemble_keyframe_and_delta_without_bad_count() {
        let now = Instant::now();
        let mut rx = Receiver::default();

        // HEVC AP (type 48): VPS (32) + SPS (33) + PPS (34).
        let ap = [
            0x60, 0x01,
            0x00, 0x03, 0x40, 0x01, 0x0c,
            0x00, 0x03, 0x42, 0x01, 0x01,
            0x00, 0x03, 0x44, 0x01, 0xc0,
        ];
        // HEVC FU (type 49): IDR_W_RADL (19) across S / mid / E fragments.
        let idr_s = [0x62, 0x01, 0x80 | 19, 0xaa, 0xbb];
        let idr_m = [0x62, 0x01, 19, 0xcc];
        let idr_e = [0x62, 0x01, 0x40 | 19, 0xdd];

        assert!(looks_like_plain_video_payload(&ap, None));
        assert!(looks_like_plain_video_payload(&ap, Some(Codec::Hevc)));
        assert!(looks_like_plain_video_payload(&idr_s, None));
        assert!(looks_like_plain_video_payload(&[0x26, 0x01, 0xaf], Some(Codec::Hevc)));
        assert!(looks_like_plain_video_payload(&[0x78, 0, 2, 0x67, 1, 0, 2, 0x68, 2], None));
        assert!(looks_like_plain_video_payload(&[0x7c, 0x85, 1], None));
        assert!(looks_like_plain_video_payload(&[0x65, 1], None));
        assert!(!looks_like_plain_video_payload(&[], None));
        assert!(!looks_like_plain_video_payload(&[0x80, 0x01, 0x02], Some(Codec::Hevc)));
        assert!(!looks_like_plain_video_payload(&[0x60, 0x01, 0x00, 0x05, 0x40, 0x01], None));
        assert!(!looks_like_plain_video_payload(&[0x62, 0x01, 0xc0 | 19, 0x01], None));
        assert!(!looks_like_plain_video_payload(&[0x78, 0, 2, 0x67], None));
        assert!(!looks_like_plain_video_payload(&[0x7c, 0xc5, 1], None));

        assert!(rx.push(1, 1, false, &ap, now).is_empty());
        assert!(rx.push(2, 1, false, &idr_s, now).is_empty());
        assert!(rx.push(3, 1, false, &idr_m, now).is_empty());
        let frames = rx.push(4, 1, true, &idr_e, now);
        assert_eq!(frames.len(), 1);
        assert_eq!(frames[0].codec, Codec::Hevc);
        assert!(frames[0].key);
        assert_eq!(
            frames[0].bytes,
            [
                0, 0, 0, 1, 0x40, 0x01, 0x0c,
                0, 0, 0, 1, 0x42, 0x01, 0x01,
                0, 0, 0, 1, 0x44, 0x01, 0xc0,
                0, 0, 0, 1, 0x26, 0x01, 0xaa, 0xbb, 0xcc, 0xdd,
            ]
        );
        assert_eq!(rx.bad, 0);
        assert!(!rx.need_key);

        // HEVC FU with fu_type = 32 (VPS): bit 0x20 in pl[2] must be allowed.
        let vps_fu_s = [0x62, 0x01, 0x80 | 32, 0x0e];
        let vps_fu_e = [0x62, 0x01, 0x40 | 32, 0x0f];
        assert!(looks_like_plain_video_payload(&vps_fu_s, None));
        assert!(rx.push(5, 2, false, &vps_fu_s, now).is_empty());
        assert!(rx.push(6, 2, false, &vps_fu_e, now).is_empty());

        // Delta FU (TRAIL_R type 1).
        let delta_s = [0x62, 0x01, 0x80 | 1, 0x11];
        let delta_e = [0x62, 0x01, 0x40 | 1, 0x22];
        assert!(rx.push(7, 3, false, &delta_s, now).is_empty());
        let delta_frames = rx.push(8, 3, true, &delta_e, now);
        assert_eq!(delta_frames.len(), 1);
        assert_eq!(delta_frames[0].codec, Codec::Hevc);
        assert!(!delta_frames[0].key);
        assert_eq!(delta_frames[0].bytes, [0, 0, 0, 1, 0x02, 0x01, 0x11, 0x22]);
        assert_eq!(rx.bad, 0);
    }

    #[test]
    fn nack_recovers_missing_packet_after_80ms_and_tracks_limits() {
        let now = Instant::now();
        let mut rx = Receiver::default();
        params(&mut rx, 1, 1, now);
        assert!(rx.push(2, 1, false, &[0x7c, 0x85, 1], now).is_empty());
        // Drop seq=3; seq=4 arrives out of order.
        assert!(rx.push(4, 1, true, &[0x7c, 0x45, 3], now).is_empty());

        assert_eq!(rx.collect_nacks(now + Duration::from_millis(10)), vec![3]);
        assert!(rx.collect_nacks(now + Duration::from_millis(20)).is_empty());

        // seq=3 arrives at now+150ms (> 80 ms, < HOLD 300 ms).
        let frames = rx.push(3, 1, false, &[0x7c, 0x05, 2], now + Duration::from_millis(150));
        assert_eq!(frames.len(), 1);
        assert!(frames[0].key);
        assert_eq!(rx.lost, 0);
        assert_eq!(rx.rtx_hit, 1);

        // Verify NACK_MAX_LIST (50) cap and NACK_MAX_AGE (1000 ms) expiry.
        let mut rx2 = Receiver::default();
        assert!(rx2.push(1, 1, true, &[0x65, 1], now).is_empty());
        assert!(rx2.push(70, 2, true, &[0x65, 2], now).is_empty());
        let nacks = rx2.collect_nacks(now + Duration::from_millis(10));
        assert_eq!(nacks.len(), NACK_MAX_LIST);
        assert_eq!(nacks[0], 2);
        assert_eq!(nacks[NACK_MAX_LIST - 1], 51);
        assert!(rx2.collect_nacks(now + NACK_MAX_AGE + Duration::from_millis(1)).is_empty());
    }
}
