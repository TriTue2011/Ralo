//! Relay wire format, written against the patched Python transport.
use std::collections::{HashMap, HashSet, VecDeque};
use std::net::{IpAddr, SocketAddr};
use std::time::{Duration, Instant};
#[cfg(test)] use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use super::CallRole;

pub fn address(raw: &str) -> Option<SocketAddr> {
    let addr: SocketAddr = raw.trim().parse().ok()?;
    (addr.port() != 0 && addr.scope_id_or_zero() == 0).then_some(addr)
}
trait Scope { fn scope_id_or_zero(&self) -> u32; }
impl Scope for SocketAddr {
    fn scope_id_or_zero(&self) -> u32 { match self { Self::V6(a) => a.scope_id(), _ => 0 } }
}

/// No DNS, reflexive-address promotion, private networks or mapped-address bypass.
pub fn public_address(addr: SocketAddr) -> bool {
    if addr.port() == 0 { return false; }
    match addr.ip() {
        IpAddr::V4(ip) => {
            let [a,b,c,_] = ip.octets();
            !ip.is_unspecified() && !ip.is_loopback() && !ip.is_private()
                && !ip.is_link_local() && !ip.is_multicast() && !ip.is_broadcast()
                && a != 0 && a < 224 && !(a == 100 && (64..=127).contains(&b))
                && !(a == 192 && b == 0) && !ip.is_documentation()
                && !(a==198 && (b==18||b==19||b==51&&c==100))
        }
        IpAddr::V6(ip) => {
            let s = ip.segments();
            // Only global unicast; exclude transition/mapped/documentation ranges.
            s[0] & 0xe000 == 0x2000 && s[0] != 0x2002
                && !(s[0] == 0x2001 && (s[1] <= 0x01ff || s[1] == 0x0db8))
        }
    }
}

pub fn token(raw: &str) -> bool {
    (100..=400).contains(&raw.len()) && raw.len() % 4 != 1
        && raw.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    // KHÔNG giải mã base64 nghiêm ngặt: token thật của Zalo (154 ký tự) thường có bit thừa ở ký tự cuối nên giải mã chặt từ chối hết,
    // làm mọi cuộc gọi hỏng ngay ở media_start (Python `is_token_string` cũng chỉ xét độ dài + bảng ký tự; token gửi đi là chuỗi ASCII nguyên văn).
}
pub fn init(ssrc: u32, command: u16, call: u32, peer: u32, token: &str) -> Vec<u8> {
    let mut p = vec![0;31]; p[0]=1;p[1]=0x7e;
    p[10..14].copy_from_slice(&ssrc.to_le_bytes());
    p[18..20].copy_from_slice(&command.to_le_bytes());p[20]=2;
    p[21..25].copy_from_slice(&call.to_le_bytes());p[25..29].copy_from_slice(&peer.to_le_bytes());
    p[29..31].copy_from_slice(&(token.len() as u16).to_le_bytes());p.extend(token.as_bytes());p
}
pub fn role_command(role: CallRole) -> u16 { if role == CallRole::Caller {11} else {12} }
pub fn refresh(ssrc: u32, session: [u8;4], token: &str) -> Vec<u8> {
    let mut p=vec![0;23];p[0]=1;p[1]=1;p[10..14].copy_from_slice(&ssrc.to_le_bytes());
    p[14..18].copy_from_slice(&session);p[18]=2;p[20]=1;
    p[21..23].copy_from_slice(&(token.len() as u16).to_le_bytes());p.extend(token.as_bytes());p
}
pub fn probe(seq:u16, millis:u32)->Vec<u8> {
    let tail=millis.to_string();let mut p=vec![0;26.max(23+tail.len())];p[0]=1;p[1]=1;
    p[6..8].copy_from_slice(&seq.to_le_bytes());p[10..14].copy_from_slice(&0x003e9765u32.to_le_bytes());
    p[14..18].copy_from_slice(&0x012f833cu32.to_le_bytes());p[18]=5;p[21]=tail.len() as u8;
    p[23..23+tail.len()].copy_from_slice(tail.as_bytes());p
}
pub fn ping(ssrc:u32, session:[u8;4], seq:u16, received:u32)->Vec<u8> {
    let mut p=vec![0;45];p[0]=1;p[1]=1;p[6..8].copy_from_slice(&seq.to_le_bytes());
    p[10..14].copy_from_slice(&ssrc.to_le_bytes());p[14..18].copy_from_slice(&session);
    p[18]=32;p[20]=10;p[21]=20;
    for (i,n) in [0u32,1,1,received,0].iter().enumerate(){p[22+i*4..26+i*4].copy_from_slice(&n.to_be_bytes());}p
}
pub fn end(ssrc:u32, session:[u8;4], call:u32)->Vec<u8> {
    let mut p=vec![0;25];p[0]=1;p[1]=1;p[10..14].copy_from_slice(&ssrc.to_le_bytes());
    p[14..18].copy_from_slice(&session);p[18]=3;p[21..25].copy_from_slice(&call.to_le_bytes());p
}
pub fn camera(ssrc:u32,session:[u8;4],on:bool)->Vec<u8> {
    let mut p=vec![0;29];p[..2].copy_from_slice(&[1,1]);p[10..14].copy_from_slice(&ssrc.to_le_bytes());
    p[14..18].copy_from_slice(&session);p[18]=32;p[20]=if on{7}else{8};p[21]=4;p
}
pub fn peer_camera(p:&[u8],own:u32,peer:Option<u32>)->Option<bool> {
    if p.len()!=29||p[..2]!=[2,1]||p[18..20]!=[32,0]||!matches!(p[20],7|8)||p[21..29]!=[4,0,0,0,0,0,0,0]{return None;}
    let id=u32::from_le_bytes(p[10..14].try_into().ok()?);
    (id!=0&&id!=own&&peer.is_none_or(|peer|peer==id)).then_some(p[20]==7)
}

pub const CTRL_VIDEO_UPGRADE_REQUEST: u32 = 2;
pub const CTRL_CAMERA_ON: u32 = 7;
pub const CTRL_CAMERA_OFF: u32 = 8;
pub const CTRL_VIDEO_UPGRADE_ACCEPT: u32 = 10;
pub const CTRL_VIDEO_UPGRADE_REJECT: u32 = 11;
pub const VIDEO_UPGRADE_REQUEST_JSON: &str = r##"{"reason":"HomeApp"}"##;
pub const VIDEO_UPGRADE_REJECT_JSON: &str = r##"{"reason":"RejectSwitchVideo"}"##;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CallControlKind {
    VideoUpgradeRequest,
    CameraOn,
    CameraOff,
    VideoUpgradeAccept,
    VideoUpgradeReject,
    Unknown(u32),
}

impl CallControlKind {
    pub fn from_code(code: u32) -> Self {
        match code {
            CTRL_VIDEO_UPGRADE_REQUEST => Self::VideoUpgradeRequest,
            CTRL_CAMERA_ON => Self::CameraOn,
            CTRL_CAMERA_OFF => Self::CameraOff,
            CTRL_VIDEO_UPGRADE_ACCEPT => Self::VideoUpgradeAccept,
            CTRL_VIDEO_UPGRADE_REJECT => Self::VideoUpgradeReject,
            other => Self::Unknown(other),
        }
    }

    pub fn code(self) -> u32 {
        match self {
            Self::VideoUpgradeRequest => CTRL_VIDEO_UPGRADE_REQUEST,
            Self::CameraOn => CTRL_CAMERA_ON,
            Self::CameraOff => CTRL_CAMERA_OFF,
            Self::VideoUpgradeAccept => CTRL_VIDEO_UPGRADE_ACCEPT,
            Self::VideoUpgradeReject => CTRL_VIDEO_UPGRADE_REJECT,
            Self::Unknown(c) => c,
        }
    }

    pub fn trace_act(self) -> String {
        match self {
            Self::VideoUpgradeRequest => "request".to_owned(),
            Self::CameraOn => "camera_on".to_owned(),
            Self::CameraOff => "camera_off".to_owned(),
            Self::VideoUpgradeAccept => "accept".to_owned(),
            Self::VideoUpgradeReject => "reject".to_owned(),
            Self::Unknown(c) => format!("unknown_{c}"),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CallControl421 {
    pub peer_uid: u32,
    pub call_id: u32,
    pub flag: u32,
    pub json: String,
    pub code: u32,
}

impl CallControl421 {
    pub fn video_upgrade_request(peer_uid: u32, call_id: u32) -> Self {
        Self {
            peer_uid,
            call_id,
            flag: 0,
            json: VIDEO_UPGRADE_REQUEST_JSON.to_owned(),
            code: CTRL_VIDEO_UPGRADE_REQUEST,
        }
    }

    pub fn video_upgrade_accept(peer_uid: u32, call_id: u32) -> Self {
        Self {
            peer_uid,
            call_id,
            flag: 1,
            json: String::new(),
            code: CTRL_VIDEO_UPGRADE_ACCEPT,
        }
    }

    pub fn video_upgrade_reject(peer_uid: u32, call_id: u32) -> Self {
        Self {
            peer_uid,
            call_id,
            flag: 0,
            json: VIDEO_UPGRADE_REJECT_JSON.to_owned(),
            code: CTRL_VIDEO_UPGRADE_REJECT,
        }
    }

    pub fn camera(peer_uid: u32, call_id: u32, on: bool) -> Self {
        Self {
            peer_uid,
            call_id,
            flag: u32::from(on),
            json: String::new(),
            code: if on { CTRL_CAMERA_ON } else { CTRL_CAMERA_OFF },
        }
    }

    pub fn kind(&self) -> CallControlKind {
        CallControlKind::from_code(self.code)
    }
}

fn clamp_utf8(s: &str, max_bytes: usize) -> &str {
    if s.len() <= max_bytes {
        return s;
    }
    let mut end = max_bytes;
    while end > 0 && !s.is_char_boundary(end) {
        end -= 1;
    }
    &s[..end]
}

/// Encode command 421 control payload:
/// `peerUid u32 LE | callId u32 LE | flag u32 LE | lenJSON u16 LE | JSON | code u32 LE`.
pub fn encode_control_421(msg: &CallControl421) -> Vec<u8> {
    let json_bytes = clamp_utf8(&msg.json, u16::MAX as usize).as_bytes();
    let mut out = Vec::with_capacity(18usize + json_bytes.len());
    out.extend_from_slice(&msg.peer_uid.to_le_bytes());
    out.extend_from_slice(&msg.call_id.to_le_bytes());
    out.extend_from_slice(&msg.flag.to_le_bytes());
    out.extend_from_slice(&(json_bytes.len() as u16).to_le_bytes());
    out.extend_from_slice(json_bytes);
    out.extend_from_slice(&msg.code.to_le_bytes());
    out
}

/// Decode command 421 control payload without panicking on unknown codes or truncated input.
pub fn decode_control_421(buf: &[u8]) -> Option<CallControl421> {
    if buf.len() < 18 {
        return None;
    }
    let peer_uid = u32::from_le_bytes(buf[0..4].try_into().ok()?);
    let call_id = u32::from_le_bytes(buf[4..8].try_into().ok()?);
    let flag = u32::from_le_bytes(buf[8..12].try_into().ok()?);
    let json_len = u16::from_le_bytes([buf[12], buf[13]]) as usize;
    if 18usize.checked_add(json_len) != Some(buf.len()) {
        return None;
    }
    let json_end = 14usize + json_len;
    let json = std::str::from_utf8(&buf[14..json_end]).ok()?.to_owned();
    let code = u32::from_le_bytes(buf[json_end..json_end + 4].try_into().ok()?);
    Some(CallControl421 { peer_uid, call_id, flag, json, code })
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RelayControl {
    pub sender: u32,
    pub code: u32,
    pub json: Option<String>,
}

impl RelayControl {
    pub fn kind(&self) -> CallControlKind {
        CallControlKind::from_code(self.code)
    }
}

/// Encode relay forward kind 32 control packet (empty JSON matches `camera()` 29-byte shape).
pub fn relay_control(ssrc: u32, session: [u8; 4], code: u8, json: Option<&str>) -> Vec<u8> {
    let Some(text) = json.filter(|s| !s.is_empty()) else {
        let mut p = vec![0u8; 29];
        p[..2].copy_from_slice(&[1, 1]);
        p[10..14].copy_from_slice(&ssrc.to_le_bytes());
        p[14..18].copy_from_slice(&session);
        p[18] = 32;
        p[20] = code;
        p[21] = 4;
        return p;
    };
    let bytes = clamp_utf8(text, 1024usize).as_bytes();
    let mut p = vec![0u8; 25usize + bytes.len()];
    p[..2].copy_from_slice(&[1, 1]);
    p[10..14].copy_from_slice(&ssrc.to_le_bytes());
    p[14..18].copy_from_slice(&session);
    p[18] = 32;
    p[20] = code;
    p[21..25].copy_from_slice(&(bytes.len() as u32).to_le_bytes());
    p[25..].copy_from_slice(bytes);
    p
}

/// Carry the captured 421 payload over the existing relay forward channel.
pub fn relay_control_421(ssrc: u32, peer: u32, call: u32, session: [u8; 4], code: u8, json: Option<&str>) -> Vec<u8> {
    let payload = encode_control_421(&CallControl421 {
        peer_uid: peer, call_id: call, flag: u32::from(code == CTRL_VIDEO_UPGRADE_ACCEPT as u8),
        json: json.unwrap_or("").to_owned(), code: u32::from(code),
    });
    let mut packet = vec![0u8; 25];
    packet[..2].copy_from_slice(&[1, 1]);
    packet[10..14].copy_from_slice(&ssrc.to_le_bytes());
    packet[14..18].copy_from_slice(&session);
    packet[18] = 32;
    packet[20] = code;
    packet[21..25].copy_from_slice(&(payload.len() as u32).to_le_bytes());
    packet.extend(payload);
    packet
}

fn valid_control_json(text: &str) -> bool {
    serde_json::from_str::<serde_json::Value>(text).is_ok_and(|value| value.is_object())
}

/// Parse incoming relay forward kind 32 control packet (`[2, 1, ..., 32, 0, code, ...]`).
pub fn parse_relay_control(p: &[u8], own: u32, peer: Option<u32>) -> Option<RelayControl> {
    if p.len() <= 25 || p[..2] != [2, 1] || p[18..20] != [32, 0] {
        return None;
    }
    let sender = u32::from_le_bytes(p[10..14].try_into().ok()?);
    if sender == 0 || sender == own || !peer.is_none_or(|peer| peer == sender) {
        return None;
    }
    let code = u32::from(p[20]);
    if p.len() == 29 && p[21..29] == [4, 0, 0, 0, 0, 0, 0, 0] {
        return Some(RelayControl { sender, code, json: None });
    }
    let len32 = u32::from_le_bytes(p[21..25].try_into().ok()?) as usize;
    if 25usize.checked_add(len32) == Some(p.len()) {
        if let Some(c421) = decode_control_421(&p[25..]) {
            if !c421.json.is_empty() && !valid_control_json(&c421.json) { return None; }
            return Some(RelayControl {
                sender,
                code: c421.code,
                json: (!c421.json.is_empty()).then_some(c421.json),
            });
        }
        if let Ok(s) = std::str::from_utf8(&p[25..]) {
            if !valid_control_json(s) { return None; }
            return Some(RelayControl {
                sender,
                code,
                json: (!s.is_empty()).then(|| s.to_owned()),
            });
        }
        return None;
    }
    let len16 = u16::from_le_bytes([p[21], p[22]]) as usize;
    if len16 > 0 && 23usize.checked_add(len16) == Some(p.len()) {
        if let Ok(s) = std::str::from_utf8(&p[23..]) {
            if !valid_control_json(s) { return None; }
            return Some(RelayControl {
                sender,
                code,
                json: Some(s.to_owned()),
            });
        }
    }
    if let Some(c421) = decode_control_421(&p[21..]) {
        if !c421.json.is_empty() && !valid_control_json(&c421.json) { return None; }
        return Some(RelayControl {
            sender,
            code: c421.code,
            json: (!c421.json.is_empty()).then_some(c421.json),
        });
    }
    None
}
pub fn video_pli(own:u32,peer:u32,session:[u8;4])->Vec<u8> {
    let mut p=vec![15];p.extend(session);p.extend([0x80,201,0,1]);p.extend(own.to_be_bytes());
    p.extend([0x81,206,0,2]);p.extend(own.to_be_bytes());p.extend(peer.to_be_bytes());p
}
/// Build an RTCP Generic NACK (RFC 4585 PT=205, FMT=1) compound packet for up to 50 lost sequence numbers.
pub fn video_nack(own: u32, peer: u32, session: [u8; 4], seqs: &[u16]) -> Option<Vec<u8>> {
    let mut current: Option<(u16, u16)> = None;
    let mut fcis: Vec<(u16, u16)> = Vec::new();
    for seq in seqs.iter().copied().take(50) {
        match &mut current {
            None => current = Some((seq, 0u16)),
            Some((pid, blp)) => {
                let diff = seq.wrapping_sub(*pid);
                if diff == 0 {
                    continue;
                } else if (1u16..=16u16).contains(&diff) {
                    *blp |= 1u16 << (diff - 1u16);
                } else {
                    fcis.push((*pid, *blp));
                    current = Some((seq, 0u16));
                }
            }
        }
    }
    if let Some(entry) = current {
        fcis.push(entry);
    }
    if fcis.is_empty() {
        return None;
    }
    let mut p = vec![15];
    p.extend(session);
    p.extend([0x80, 201, 0, 1]);
    p.extend(own.to_be_bytes());
    p.extend([0x81, 205]);
    p.extend(((2usize + fcis.len()) as u16).to_be_bytes());
    p.extend(own.to_be_bytes());
    p.extend(peer.to_be_bytes());
    for (pid, blp) in fcis {
        p.extend(pid.to_be_bytes());
        p.extend(blp.to_be_bytes());
    }
    Some(p)
}
pub fn video_rr(own:u32,peer:u32,session:[u8;4],highest:u32,lost:u32)->Vec<u8> {
    let mut p=vec![15];p.extend(session);p.extend([0x81,201,0,7]);p.extend(own.to_be_bytes());p.extend(peer.to_be_bytes());
    p.extend(lost.min(0x7fffff).to_be_bytes());p.extend(highest.to_be_bytes());p.extend([0;12]);
    p.extend([0x81,202,0,2]);p.extend(own.to_be_bytes());p.extend([1,0,0,0]);p
}
pub fn peer_end(p:&[u8], own:u32, call:u32)->bool {
    p.len()==25 && p[..2]==[2,1] && p[18..20]==[3,0]
        && p[10..14]!=own.to_le_bytes() && p[21..25]==call.to_le_bytes()
}
pub fn reply(p:&[u8], own:u32, call:u32, command:u16)->Option<[u8;4]> {
    if p.len()<36 || p[..2]!=[2,0x7e] || p[10..14]!=own.to_le_bytes()
        || p[18..20]!=command.to_le_bytes() || p[21..25]!=[0;4]
        || p[25..29]!=call.to_le_bytes(){return None;}
    let n=u16::from_le_bytes(p[33..35].try_into().ok()?) as usize;
    let raw=std::str::from_utf8(p.get(35..35+n)?).ok()?;
    let (ip,port)=raw.split_once('|')?;ip.parse::<IpAddr>().ok()?;
    if port.parse::<u16>().ok()?==0{return None;}
    Some(p[29..33].try_into().ok()?)
}
pub fn rtp(seq:u16, timestamp:u32, ssrc:u32, payload:&[u8], plain:bool, tw:u16)->Vec<u8> {
    let mut p=vec![if plain{0x80}else{0x90},112];p.extend(seq.to_be_bytes());
    p.extend(timestamp.to_be_bytes());p.extend(ssrc.to_be_bytes());
    if !plain {p.extend([0xbe,0xde,0,1,0x51,(tw>>8) as u8,tw as u8,0]);}
    p.extend(payload);p
}
pub const VIDEO_MAX_CHUNK:usize=1068;
pub const VIDEO_PT_KEY:u8=98;
pub const VIDEO_PT_DELTA:u8=97;
pub fn packetize_video_frame(annexb:&[u8])->Vec<Vec<u8>> {
    if annexb.len()<=VIDEO_MAX_CHUNK {return vec![annexb.to_vec()];}
    annexb.chunks(VIDEO_MAX_CHUNK).enumerate().map(|(index,chunk)| {
        let flag=if index==0{0x80}else if index+1==annexb.len().div_ceil(VIDEO_MAX_CHUNK){0x40}else{0};
        let mut payload=vec![0x1c,flag];payload.extend_from_slice(chunk);payload
    }).collect()
}
pub fn video_rtp(seq:u16,timestamp:u32,ssrc:u32,payload:&[u8],marker:bool,key:bool,tw:u16)->Vec<u8> {
    let mut packet=rtp(seq,timestamp,ssrc,payload,false,tw);
    packet[1]=(if marker{0x80}else{0})|if key{VIDEO_PT_KEY}else{VIDEO_PT_DELTA};packet
}
pub fn rtp_header(p:&[u8])->Option<usize> {
    if p.len()<12 || p[0]>>6!=2 || (192..=223).contains(&p[1]) {return None;}
    let mut n=12+4*(p[0]&15) as usize;
    if p[0]&16!=0 {let ext=p.get(n..n+4)?;n+=4+4*u16::from_be_bytes([ext[2],ext[3]]) as usize;}
    (n<=p.len()).then_some(n)
}
pub fn rtp_payload(p:&[u8])->Option<&[u8]> {
    let header=rtp_header(p)?;let mut end=p.len();
    if p[0]&32!=0 {let pad=usize::from(*p.last()?);if pad==0||pad>=end-header{return None;}end-=pad;}
    (end>header).then_some(&p[header..end])
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ReportBlock {
    pub ssrc: u32,
    pub fraction: u8,
    pub cum_lost: i32,
    pub ext_high: u32,
    pub jitter: u32,
    pub lsr: u32,
    pub dlsr: u32,
}

/// RFC 3550 RX stats (loss, jitter, LSR/DLSR), ported from Python udp_transport.RxStats.
pub struct RxStats {
    clock_hz: u32,
    pub ssrc: u32,
    pub started: bool,
    pub base_seq: u32,
    pub max_seq: u16,
    pub cycles: u64,
    pub received: u64,
    expected_prior: u64,
    received_prior: u64,
    pub jitter: f64,
    transit: Option<f64>,
    pub lsr: u32,
    lsr_at: Option<f64>,
    seen: VecDeque<u64>,
    seen_set: HashSet<u64>,
}

impl RxStats {
    pub fn new(clock_hz: u32) -> Self {
        Self {
            clock_hz,
            ssrc: 0,
            started: false,
            base_seq: 0,
            max_seq: 0,
            cycles: 0,
            received: 0,
            expected_prior: 0,
            received_prior: 0,
            jitter: 0.0,
            transit: None,
            lsr: 0,
            lsr_at: None,
            seen: VecDeque::with_capacity(512),
            seen_set: HashSet::with_capacity(512),
        }
    }

    pub fn clock_hz(&self) -> u32 {
        self.clock_hz
    }

    pub fn set_clock_hz(&mut self, clock_hz: u32) {
        let hz = clock_hz.max(1);
        if self.clock_hz != hz {
            self.clock_hz = hz;
            self.transit = None;
            self.jitter = 0.0;
        }
    }

    pub fn on_packet(&mut self, seq: u16, ts: u32, ssrc: u32, now_ms: f64) {
        if !self.started {
            self.started = true;
            self.ssrc = ssrc;
            self.base_seq = u32::from(seq);
            self.max_seq = seq;
        } else {
            let d = seq.wrapping_sub(self.max_seq);
            if d != 0 && d < 0x8000 {
                if seq < self.max_seq {
                    self.cycles += 0x1_0000;
                }
                self.max_seq = seq;
            }
        }
        let ext = self.cycles + u64::from(seq);
        if self.seen_set.contains(&ext) {
            return;
        }
        if self.seen.len() == 512 {
            if let Some(old) = self.seen.pop_front() {
                self.seen_set.remove(&old);
            }
        }
        self.seen.push_back(ext);
        self.seen_set.insert(ext);
        self.received += 1;
        let transit = now_ms * f64::from(self.clock_hz) / 1000.0 - f64::from(ts);
        if let Some(prev) = self.transit {
            self.jitter += ((transit - prev).abs() - self.jitter) / 16.0;
        }
        self.transit = Some(transit);
    }

    pub fn on_sr_middle_ntp(&mut self, mid: u32, now_ms: f64) {
        self.lsr = mid;
        self.lsr_at = Some(now_ms);
    }

    pub fn block(&mut self, now_ms: f64) -> Option<ReportBlock> {
        if !self.started {
            return None;
        }
        let ext_high = self.cycles + u64::from(self.max_seq);
        let expected = ext_high + 1 - u64::from(self.base_seq);
        let lost = expected as i64 - self.received as i64;
        let exp_int = expected.saturating_sub(self.expected_prior);
        let rec_int = self.received.saturating_sub(self.received_prior);
        self.expected_prior = expected;
        self.received_prior = self.received;
        let lost_int = exp_int as i64 - rec_int as i64;
        let frac = if exp_int == 0 || lost_int <= 0 {
            0u8
        } else {
            ((lost_int as u64 * 256) / exp_int).min(255) as u8
        };
        let cum_lost = lost.clamp(-0x80_0000, 0x7f_ffff) as i32;
        let dlsr = self.lsr_at.map_or(0, |at| {
            let delta = (now_ms - at).max(0.0) * 65536.0 / 1000.0;
            (delta as u64) as u32
        });
        Some(ReportBlock {
            ssrc: self.ssrc,
            fraction: frac,
            cum_lost,
            ext_high: ext_high as u32,
            jitter: self.jitter.round().max(0.0) as u32,
            lsr: self.lsr,
            dlsr,
        })
    }
}

fn seq_diff(a: u16, b: u16) -> i32 {
    let d = a.wrapping_sub(b);
    if d >= 0x8000 { i32::from(d) - 0x1_0000 } else { i32::from(d) }
}

/// Minimal in-order RTP jitter buffer, ported from Python udp_transport.JitterBuffer.
pub struct JitterBuffer<T> {
    max_size: usize,
    buf: HashMap<u16, T>,
    expected: Option<u16>,
    pub dropped_late: u32,
    pub reordered: u32,
}

impl<T> JitterBuffer<T> {
    pub fn new(max_size: usize) -> Self {
        Self {
            max_size: max_size.max(1),
            buf: HashMap::new(),
            expected: None,
            dropped_late: 0,
            reordered: 0,
        }
    }

    pub fn push(&mut self, seq: u16, item: T) -> Vec<T> {
        let exp = *self.expected.get_or_insert(seq);
        if seq_diff(seq, exp) < 0 {
            self.dropped_late = self.dropped_late.saturating_add(1);
            return Vec::new();
        }
        if self.buf.contains_key(&seq) {
            return Vec::new();
        }
        if seq != exp {
            self.reordered = self.reordered.saturating_add(1);
        }
        self.buf.insert(seq, item);
        let mut ready = Vec::new();
        while let Some(cur) = self.expected {
            let Some(frame) = self.buf.remove(&cur) else { break; };
            ready.push(frame);
            self.expected = Some(cur.wrapping_add(1));
        }
        while self.buf.len() > self.max_size {
            let base = self.expected.unwrap_or(0);
            let Some(lowest) = self.buf.keys().copied().min_by_key(|&s| seq_diff(s, base)) else { break; };
            if let Some(frame) = self.buf.remove(&lowest) {
                ready.push(frame);
            }
            self.expected = Some(lowest.wrapping_add(1));
            while let Some(cur) = self.expected {
                let Some(frame) = self.buf.remove(&cur) else { break; };
                ready.push(frame);
                self.expected = Some(cur.wrapping_add(1));
            }
        }
        ready
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum JitterAction {
    Decode(Vec<u8>),
    DecodeFec(Vec<u8>),
    Plc,
}

/// Adaptive audio jitter buffer using WebRTC-style quantile delay estimation and Opus FEC/PLC recovery.
pub struct AdaptiveJitterBuffer {
    clock_hz: u32,
    min_delay_ms: u32,
    max_delay_ms: u32,
    max_packets: usize,
    forget_factor: f64,
    quantile: f64,
    buckets: [f64; 16],
    add_count: u64,
    prev_arrival: Option<(Instant, u32)>,
    expected: Option<u16>,
    buf: HashMap<u16, (Vec<u8>, Instant)>,
    gap_since: Option<Instant>,
    pub target_delay_ms: u32,
    pub dropped_late: u32,
    pub reordered: u32,
}

impl AdaptiveJitterBuffer {
    pub fn new(clock_hz: u32, min_delay_ms: u32, max_delay_ms: u32) -> Self {
        let min_ms = min_delay_ms.max(20);
        let max_ms = max_delay_ms.max(min_ms);
        let mut buckets = [0.0f64; 16];
        buckets[0] = 1.0;
        Self {
            clock_hz: clock_hz.max(1),
            min_delay_ms: min_ms,
            max_delay_ms: max_ms,
            max_packets: ((max_ms as usize) / 20).max(8),
            forget_factor: 0.983,
            quantile: 0.95,
            buckets,
            add_count: 0,
            prev_arrival: None,
            expected: None,
            buf: HashMap::new(),
            gap_since: None,
            target_delay_ms: min_ms,
            dropped_late: 0,
            reordered: 0,
        }
    }

    pub fn clock_hz(&self) -> u32 {
        self.clock_hz
    }

    pub fn set_clock_hz(&mut self, clock_hz: u32) {
        let hz = clock_hz.max(1);
        if self.clock_hz != hz {
            self.clock_hz = hz;
            self.prev_arrival = None;
        }
    }

    pub fn seed_first(&mut self, seq: u16, ts: u32, now: Instant) {
        if self.expected.is_none() {
            self.expected = Some(seq.wrapping_add(1));
            self.prev_arrival = Some((now, ts));
        }
    }

    pub fn is_empty(&self) -> bool {
        self.buf.is_empty()
    }

    fn observe_arrival(&mut self, ts: u32, now: Instant) {
        let Some((prev_at, prev_ts)) = self.prev_arrival else {
            self.prev_arrival = Some((now, ts));
            return;
        };
        let ts_diff = ts.wrapping_sub(prev_ts) as i32;
        if (1..=(self.clock_hz as i32)).contains(&ts_diff) {
            let dt_ms = now.saturating_duration_since(prev_at).as_secs_f64() * 1000.0;
            let expected_ms = f64::from(ts_diff) * 1000.0 / f64::from(self.clock_hz.max(1));
            let rel_delay_ms = (dt_ms - expected_ms).max(0.0);
            let idx = ((rel_delay_ms / 20.0).ceil() as usize).min(self.buckets.len() - 1);
            self.add_count = self.add_count.saturating_add(1);
            let forget = self.forget_factor.min(1.0 - (2.0 / (self.add_count as f64 + 1.0)));
            for b in &mut self.buckets {
                *b *= forget;
            }
            self.buckets[idx] += 1.0 - forget;
            let sum: f64 = self.buckets.iter().sum();
            if sum > 0.0 {
                for b in &mut self.buckets {
                    *b /= sum;
                }
            }
            let mut cdf = 0.0f64;
            for (i, &b) in self.buckets.iter().enumerate() {
                cdf += b;
                if cdf >= self.quantile {
                    self.target_delay_ms =
                        ((i as u32) * 20).clamp(self.min_delay_ms, self.max_delay_ms);
                    break;
                }
            }
            self.prev_arrival = Some((now, ts));
        } else if ts_diff > 0 {
            self.prev_arrival = Some((now, ts));
        }
    }

    pub fn push(&mut self, seq: u16, ts: u32, payload: Vec<u8>, now: Instant) -> Vec<JitterAction> {
        let exp = *self.expected.get_or_insert(seq);
        let diff = seq_diff(seq, exp);
        if diff < 0 {
            self.dropped_late = self.dropped_late.saturating_add(1);
            return self.drain(now);
        }
        if self.buf.contains_key(&seq) {
            return self.drain(now);
        }
        if diff > (self.max_packets as i32) * 4 {
            // Quá xa cửa sổ đệm (đổi luồng / nhảy seq lớn): xả đệm cũ và đồng bộ lại từ gói mới.
            self.buf.clear();
            self.expected = Some(seq.wrapping_add(1));
            self.gap_since = None;
            self.observe_arrival(ts, now);
            return vec![JitterAction::Decode(payload)];
        }
        if seq != exp {
            self.reordered = self.reordered.saturating_add(1);
        }
        self.observe_arrival(ts, now);
        self.buf.insert(seq, (payload, now));
        self.gap_since = self.buf.values().map(|(_, at)| *at).min();
        self.drain(now)
    }

    pub fn poll(&mut self, now: Instant) -> Vec<JitterAction> {
        self.drain(now)
    }

    fn drain(&mut self, now: Instant) -> Vec<JitterAction> {
        let mut actions = Vec::new();
        let mut concealed_in_burst = 0usize;
        while let Some(cur) = self.expected {
            if let Some((pl, _)) = self.buf.remove(&cur) {
                actions.push(JitterAction::Decode(pl));
                self.expected = Some(cur.wrapping_add(1));
                self.gap_since = self.buf.values().map(|(_, at)| *at).min();
                continue;
            }
            if self.buf.is_empty() {
                self.gap_since = None;
                break;
            }
            let wait_expired = self.gap_since.is_some_and(|s| {
                now.saturating_duration_since(s) >= Duration::from_millis(u64::from(self.target_delay_ms))
            });
            let overflow = self.buf.len() > self.max_packets;
            if !wait_expired && !overflow {
                break;
            }
            // Chặn bùng nổ PLC khi khoảng trống seq lớn: sau tối đa 8 khung ẩn liên tiếp nhảy thẳng tới gói nhỏ nhất đang đợi.
            if concealed_in_burst >= 8 {
                if let Some(lowest) = self.buf.keys().copied().min_by_key(|&s| seq_diff(s, cur)) {
                    self.expected = Some(lowest);
                    self.gap_since = self.buf.values().map(|(_, at)| *at).min();
                    continue;
                }
                break;
            }
            let next_seq = cur.wrapping_add(1);
            if let Some((next_pl, _)) = self
                .buf
                .get(&next_seq)
                .filter(|(next_pl, _)| opus_packet_has_fec(next_pl))
            {
                actions.push(JitterAction::DecodeFec(next_pl.clone()));
            } else {
                actions.push(JitterAction::Plc);
            }
            concealed_in_burst += 1;
            self.expected = Some(next_seq);
            self.gap_since = self.buf.values().map(|(_, at)| *at).min();
        }
        actions
    }
}

pub fn rtcp(ssrc:u32, timestamp:u32, packets:u32, octets:u32, session:[u8;4], now:f64, bye:bool)->Vec<u8> {
    rtcp_with_report(ssrc, timestamp, packets, octets, session, now, bye, None, None, 0, 0, 0)
}

#[allow(clippy::too_many_arguments)]
pub fn rtcp_with_report(
    ssrc: u32,
    timestamp: u32,
    packets: u32,
    octets: u32,
    session: [u8; 4],
    now: f64,
    bye: bool,
    block: Option<ReportBlock>,
    peer_ssrc: Option<u32>,
    highest_seq: u16,
    last_sr_mid: u32,
    dlsr: u32,
) -> Vec<u8> {
    let rc: u8 = if block.is_some() || peer_ssrc.is_some() { 1 } else { 0 };
    let len_words: u16 = if rc == 1 { 12 } else { 6 };
    let ntp_sec = (now as u64 + 2_208_988_800) as u32;
    let ntp_frac = (now.fract() * 4_294_967_296.0) as u32;
    let mut p = vec![5];
    p.extend(session);
    p.extend([0x80 | rc, 200]);
    p.extend(len_words.to_be_bytes());
    p.extend(ssrc.to_be_bytes());
    p.extend(ntp_sec.to_be_bytes());
    p.extend(ntp_frac.to_be_bytes());
    p.extend(timestamp.to_be_bytes());
    p.extend(packets.to_be_bytes());
    p.extend(octets.to_be_bytes());
    if let Some(b) = block {
        p.extend(b.ssrc.to_be_bytes());
        p.push(b.fraction);
        p.extend(&b.cum_lost.to_be_bytes()[1..4]);
        p.extend(b.ext_high.to_be_bytes());
        p.extend(b.jitter.to_be_bytes());
        p.extend(b.lsr.to_be_bytes());
        p.extend(b.dlsr.to_be_bytes());
    } else if let Some(peer) = peer_ssrc {
        let mid_now = ((ntp_sec & 0xFFFF) << 16) | (ntp_frac >> 16);
        let (lsr, dl) = if last_sr_mid != 0 {
            (last_sr_mid, dlsr.max(65))
        } else {
            (mid_now.wrapping_sub(1638), 1638)
        };
        p.extend(peer.to_be_bytes());
        p.extend(0u32.to_be_bytes());
        p.extend(u32::from(highest_seq).to_be_bytes());
        p.extend(10u32.to_be_bytes());
        p.extend(lsr.to_be_bytes());
        p.extend(dl.to_be_bytes());
    }
    p.extend([0x81, 202, 0, 2]);
    p.extend(ssrc.to_be_bytes());
    p.extend([1, 0, 0, 0]);
    if bye {
        p.extend([0x81, 203, 0, 1]);
        p.extend(ssrc.to_be_bytes());
    }
    p
}

pub fn parse_sr_middle_ntp(mut p: &[u8]) -> Option<u32> {
    while p.len() >= 4 {
        if p[0] >> 6 != 2 { return None; }
        let n = (usize::from(u16::from_be_bytes([p[2], p[3]])) + 1) * 4;
        if n == 0 || n > p.len() { return None; }
        if p[1] == 200 && n >= 16 {
            let sec = u32::from_be_bytes(p[8..12].try_into().ok()?);
            let frac = u32::from_be_bytes(p[12..16].try_into().ok()?);
            return Some(((sec & 0xFFFF) << 16) | (frac >> 16));
        }
        p = &p[n..];
    }
    None
}

/// Validate the entire compound before treating any SSRC as peer evidence.
pub fn parse_rtcp(mut p:&[u8], own:u32)->Option<(u32,bool)> {
    let mut peer=None;let mut bye=false;
    while !p.is_empty() {
        if p.len()<4 || p[0]>>6!=2 || !(200..=207).contains(&p[1]) {return None;}
        let n=(u16::from_be_bytes([p[2],p[3]]) as usize+1)*4;
        if n<4 || n>p.len(){return None;}
        let count=(p[0]&31) as usize;
        if matches!(p[1],202|203) && count==0 {p=&p[n..];continue;}
        if n<8 {return None;}
        let id=u32::from_be_bytes(p[4..8].try_into().ok()?);
        if (p[1]==200 && n<28+24*count)||(p[1]==201 && n<8+24*count)
            ||(p[1]==203 && n<4+4*count){return None;}
        if id!=own { if peer.is_some_and(|prev| prev != id) { return None; } peer=Some(id); bye|=p[1]==203; }p=&p[n..];
    }
    peer.map(|id|(id,bye))
}

/// Called after compound RTCP validation. Accept feedback only for our video SSRC.
pub fn video_key_requested(mut packets: &[u8], peer: u32, own: u32) -> bool {
    while packets.len() >= 8 {
        let size = (usize::from(u16::from_be_bytes([packets[2], packets[3]])) + 1) * 4;
        let Some(packet) = packets.get(..size) else { return false; };
        if packet.len() >= 12 && packet[1] == 206 && packet[4..8] == peer.to_be_bytes() {
            let body = if packet[0] & 32 != 0 {
                let padding = usize::from(*packet.last().unwrap());
                packet.get(..packet.len().saturating_sub(padding)).unwrap_or_default()
            } else { packet };
            let target = own.to_be_bytes();
            if packet[0] & 31 == 1 && body.len() == 12 && body[8..12] == target { return true; }
            if packet[0] & 31 == 4 && body.get(12..).is_some_and(|fci|
                fci.len() % 8 == 0 && fci.chunks_exact(8).any(|entry| entry[..4] == target)) { return true; }
        }
        packets = &packets[size..];
    }
    false
}

/// Extract requested RTP sequence numbers from RTCP Generic NACK (PT=205, FMT=1) in a compound RTCP packet.
pub fn video_nack_seqs(mut packets: &[u8], peer: u32, own: u32) -> Vec<u16> {
    let mut seqs = Vec::new();
    while packets.len() >= 4 {
        let len = (usize::from(u16::from_be_bytes([packets[2], packets[3]])) + 1) * 4;
        let Some(packet) = packets.get(..len) else { break; };
        if packet[1] == 205
            && (packet[0] & 31) == 1
            && len >= 12
            && packet[4..8] == peer.to_be_bytes()
            && packet[8..12] == own.to_be_bytes()
        {
            let body = if (packet[0] & 32) != 0 {
                let pad = usize::from(*packet.last().unwrap());
                if pad == 0 || pad > len - 12 {
                    packets = &packets[len..];
                    continue;
                }
                &packet[..len - pad]
            } else {
                packet
            };
            for chunk in body[12..].chunks_exact(4) {
                let pid = u16::from_be_bytes([chunk[0], chunk[1]]);
                let blp = u16::from_be_bytes([chunk[2], chunk[3]]);
                if !seqs.contains(&pid) && seqs.len() < 64usize {
                    seqs.push(pid);
                }
                for bit in 0u16..16u16 {
                    if (blp & (1u16 << bit)) != 0 {
                        let seq = pid.wrapping_add(bit + 1u16);
                        if !seqs.contains(&seq) && seqs.len() < 64usize {
                            seqs.push(seq);
                        }
                    }
                }
            }
        }
        packets = &packets[len..];
    }
    seqs
}

pub fn note_video_feedback(mut packets:&[u8],peer:u32,own:u32,feedback:&mut super::video::Feedback) {
    while packets.len()>=4 {
        let len=(usize::from(u16::from_be_bytes([packets[2],packets[3]]))+1)*4;
        let Some(packet)=packets.get(..len) else{return;};
        if len>=8 && packet[4..8]==peer.to_be_bytes() {
            let count=usize::from(packet[0]&31);
            match packet[1] {
                205 if count==1&&len>=12&&packet[8..12]==own.to_be_bytes()=>feedback.nack+=1,
                206 if count==1&&len>=12&&packet[8..12]==own.to_be_bytes()=>feedback.pli+=1,
                200|201=>{
                    let base=if packet[1]==200 {28}else{8};
                    for i in 0..count {
                        let from=base+i*24;
                        let Some(block)=packet.get(from..from+24) else{break;};
                        if block[..4]==own.to_be_bytes() {
                            feedback.blocks+=1;
                            feedback.loss=block[4];
                            feedback.jitter=u32::from_be_bytes(block[12..16].try_into().unwrap());
                        }
                    }
                },
                _=>(),
            }
        }
        packets=&packets[len..];
    }
}

/// Extract RTCP report block `fraction_lost` (0..=255) addressed to `own` from SR/RR compound packets.
pub fn parse_rtcp_fraction_lost(mut packets: &[u8], own: u32) -> Option<u8> {
    while packets.len() >= 4 {
        if (packets[0] >> 6) != 2 {
            break;
        }
        let len = (usize::from(u16::from_be_bytes([packets[2], packets[3]])) + 1) * 4;
        let Some(packet) = packets.get(..len) else {
            break;
        };
        let base = match packet[1] {
            200 => 28usize,
            201 => 8usize,
            _ => {
                packets = &packets[len..];
                continue;
            }
        };
        let count = usize::from(packet[0] & 31);
        for i in 0..count {
            let Some(block) = packet.get(base + i * 24..base + (i + 1) * 24) else {
                break;
            };
            if block[0..4] == own.to_be_bytes() {
                return Some(block[4]);
            }
        }
        packets = &packets[len..];
    }
    None
}

/// Convert RTCP `fraction_lost` (0..=255) into Opus expected packet loss percentage clamped to `[0, 40]`.
pub fn loss_fraction_to_opus_perc(fraction: u8) -> i32 {
    ((i32::from(fraction) * 100 + 127) / 255).clamp(0, 40)
}

/// Detect whether an Opus RTP payload contains in-band SILK LBRR (FEC) data per RFC 6716 §3.1 and §4.2.7.2.
pub fn opus_packet_has_fec(payload: &[u8]) -> bool {
    if payload.len() < 2 || (payload[0] & 0x80) != 0 {
        return false;
    }
    let config = payload[0] >> 3;
    let silk_frames: u8 = if config >= 12 {
        1
    } else {
        match config & 3 {
            0 | 1 => 1,
            2 => 2,
            _ => 3,
        }
    };
    let stereo = (payload[0] & 0x04) != 0;
    let code = payload[0] & 0x03;
    let first_frame_byte = match code {
        0 => payload[1],
        1 => {
            if payload.len() < 3 {
                return false;
            }
            payload[1]
        }
        2 => {
            if payload.len() < 3 || payload[1] == 0 {
                return false;
            }
            if payload[1] < 252 {
                payload[2]
            } else if payload.len() >= 4 {
                payload[3]
            } else {
                return false;
            }
        }
        _ => {
            if payload.len() < 3 {
                return false;
            }
            let count_byte = payload[1];
            let count = usize::from(count_byte & 0x3f);
            if count == 0 {
                return false;
            }
            let mut pos = 2usize;
            if (count_byte & 0x40) != 0 {
                loop {
                    let Some(&pad) = payload.get(pos) else {
                        return false;
                    };
                    pos += 1;
                    if pad < 255 {
                        break;
                    }
                }
            }
            if (count_byte & 0x80) != 0 {
                let mut first_len_zero = false;
                for i in 0..(count - 1) {
                    let Some(&l0) = payload.get(pos) else {
                        return false;
                    };
                    pos += 1;
                    if i == 0 && l0 == 0 {
                        first_len_zero = true;
                    }
                    if l0 >= 252 {
                        if payload.get(pos).is_none() {
                            return false;
                        }
                        pos += 1;
                    }
                }
                if first_len_zero {
                    return false;
                }
            }
            let Some(&b0) = payload.get(pos) else {
                return false;
            };
            b0
        }
    };
    let ch0_bit = 1u8 << (7u8 - silk_frames);
    if (first_frame_byte & ch0_bit) != 0 {
        return true;
    }
    if stereo {
        let ch1_shift = 7u8 - (2u8 * silk_frames + 1u8);
        if (first_frame_byte & (1u8 << ch1_shift)) != 0 {
            return true;
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    fn hex(p:&[u8])->String{p.iter().map(|b|format!("{b:02x}")).collect()}
    #[test]
    fn python_camera_and_video_rtcp_vectors() {
        let v:serde_json::Value=serde_json::from_str(include_str!("../../tests/contract/m5-vectors.json")).unwrap();
        for (name,p) in [("camera_on",camera(0x11111111,[0xaa,0xbb,0xcc,0xdd],true)),("camera_off",camera(0x11111111,[0xaa,0xbb,0xcc,0xdd],false)),
            ("pli",video_pli(0x11111111,0x22222222,[0xaa,0xbb,0xcc,0xdd])),("rr",video_rr(0x11111111,0x22222222,[0xaa,0xbb,0xcc,0xdd],7,0))] {
            assert_eq!(hex(&p),v[name].as_str().unwrap(),"{name}");
        }
        let mut p=camera(0x22222222,[7;4],true);p[0]=2;assert_eq!(peer_camera(&p,0x11111111,Some(0x22222222)),Some(true));
        for n in 0..p.len(){assert!(peer_camera(&p[..n],0x11111111,None).is_none());}
        assert!(peer_camera(&p,0x22222222,None).is_none());p[21]=5;assert!(peer_camera(&p,0x11111111,None).is_none());
    }
    #[test]
    fn python_packet_vectors_and_parsers() {
        let v:serde_json::Value=serde_json::from_str(include_str!("../../tests/contract/m4b-vectors.json")).unwrap();
        let t=v["token"].as_str().unwrap();let s=0x11111111;let r=[0xaa,0xbb,0xcc,0xdd];let c=0x04030201;
        for (name,p) in [("caller",init(s,11,c,0x22222222,t)),("callee",init(s,12,c,0x22222222,t)),
            ("join",init(s,13,c,0x22222222,t)),("refresh",refresh(s,r,t)),("ping",ping(s,r,7,42)),
            ("probe",probe(7,123)),("end",end(s,r,c)),("rtp",rtp(65535,320,s,b"\xf8\xff\xfe",false,0)),
            ("rtcp",rtcp(s,320,3,9,r,1700000000.25,false)),("bye",rtcp(s,320,3,9,r,1700000000.25,true))] {
            assert_eq!(hex(&p),v[name].as_str().unwrap(),"{name}");
        }
        let mut p=end(0x22222222,r,c);p[0]=2;assert!(peer_end(&p,s,c));
        assert!(!peer_end(&p,0x22222222,c));assert!(!peer_end(&p,s,c+1));
        for n in 0..p.len(){assert!(!peer_end(&p[..n],s,c));}
    }
    #[test]
    fn patched_python_video_packetization_vectors_match_byte_for_byte() {
        let vectors:serde_json::Value=serde_json::from_str(include_str!("../../tests/contract/m11-video-vectors.json")).unwrap();
        for name in ["short","long"] {
            let input=vectors["inputs"][name].as_str().unwrap();
            let bytes=(0..input.len()).step_by(2).map(|i|u8::from_str_radix(&input[i..i+2],16).unwrap()).collect::<Vec<_>>();
            let rust:Vec<String>=packetize_video_frame(&bytes)
                .into_iter().map(|p|p.iter().map(|b|format!("{b:02x}")).collect()).collect();
            let python:Vec<&str>=vectors["outputs"][name].as_array().unwrap().iter().map(|p|p.as_str().unwrap()).collect();
            assert_eq!(rust,python);
        }
        let packet=video_rtp(7,9000,0x11111111,&[1,2,3],true,true,19);
        assert_eq!(packet[0],0x90);assert_eq!(packet[1],0xe2);assert_eq!(&packet[2..4],[0,7]);
        assert_eq!(&packet[4..8],&9000u32.to_be_bytes());assert_eq!(&packet[8..12],&0x11111111u32.to_be_bytes());
    }
    #[test]
    fn pli_fir_target_and_compound_feedback_are_checked() {
        let own=0x11111111;let peer=0x22222222;
        let pli=video_pli(peer,own,[0;4]);
        assert!(video_key_requested(&pli[5..],peer,own));
        assert!(!video_key_requested(&pli[5..],peer,own+1));
        let mut fir=vec![0x84,206,0,4];fir.extend(peer.to_be_bytes());fir.extend([0;4]);fir.extend(own.to_be_bytes());fir.extend([1,0,0,0]);
        assert!(video_key_requested(&fir,peer,own));
        fir[12]^=1;assert!(!video_key_requested(&fir,peer,own));
        let mut rr=video_rr(peer,own,[0;4],42,0)[5..].to_vec();
        rr[12]=13;rr[20..24].copy_from_slice(&3600u32.to_be_bytes());
        rr.extend(&pli[13..]);
        let mut feedback=super::super::video::Feedback::default();
        note_video_feedback(&rr,peer,own,&mut feedback);
        assert_eq!((feedback.blocks,feedback.loss,feedback.jitter,feedback.pli),(1,13,3600,1));
    }
    #[test]
    fn address_and_token_policy() {
        assert!(address("[2001:4860:4860::8888]:4200").is_some());
        for s in ["2001:db8::1:4200","host.invalid:4200","1.2.3.4:0","[fe80::1%3]:4200"]{assert!(address(s).is_none());}
        for s in ["127.0.0.1:1","10.0.0.1:1","169.254.169.254:80","224.0.0.1:1","100.64.0.1:1","0.0.0.0:1","[::1]:1","[::ffff:127.0.0.1]:1","[fe80::1]:1","[fc00::1]:1","[ff02::1]:1"] {
            assert!(!public_address(s.parse().unwrap()),"{s}");
        }
        assert!(public_address("8.8.8.8:4200".parse().unwrap()));
        assert!(token(&URL_SAFE_NO_PAD.encode([42;115])));
        // Token thật: 154 ký tự, ký tự cuối có bit thừa khác 0 (không «chuẩn») — phải được chấp nhận như bản Python.
        let mut real="A".repeat(153);real.push('B');assert_eq!(real.len(),154);assert!(URL_SAFE_NO_PAD.decode(&real).is_err(),"giả định của test: giải mã chặt từ chối");assert!(token(&real));
        assert!(!token(&"A".repeat(101)),"độ dài ≡ 1 (mod 4) vẫn bị loại");assert!(!token(&format!("{}+",&"A".repeat(120))),"ký tự ngoài bảng base64url vẫn bị loại");assert!(!token(&"x".repeat(101)));assert!(!token("short"));
    }

    #[test]
    fn rtcp_sr_with_receiver_report_rx_stats_lsr_dlsr_and_xr_sdes4_parsing() {
        let mut rx = RxStats::new(16000);
        rx.on_packet(100, 1600, 0x22222222, 1000.0);
        rx.on_packet(102, 2240, 0x22222222, 1040.0);
        rx.on_packet(102, 2240, 0x22222222, 1045.0);
        rx.on_packet(103, 2560, 0x22222222, 1065.0);
        rx.on_sr_middle_ntp(0x12345678, 1050.0);
        let blk = rx.block(1150.0).unwrap();
        assert_eq!((blk.ssrc, blk.ext_high, blk.cum_lost, blk.fraction, blk.lsr), (0x22222222, 103, 1, 64, 0x12345678));
        assert_eq!(blk.dlsr, (0.1 * 65536.0) as u32);
        assert!(blk.jitter > 0);

        let pkt = rtcp_with_report(0x11111111, 640, 4, 48, [0xaa, 0xbb, 0xcc, 0xdd], 1700000000.25, false, Some(blk), Some(0x22222222), 103, 0, 0);
        assert_eq!(pkt.len(), 69);
        assert_eq!(&pkt[5..9], &[0x81, 200, 0, 12]);
        assert_eq!(&pkt[33..37], &0x22222222u32.to_be_bytes());
        assert_eq!(pkt[37], 64);
        assert_eq!(&pkt[38..41], &[0, 0, 1]);
        assert_eq!(&pkt[49..53], &0x12345678u32.to_be_bytes());
        assert_eq!(parse_sr_middle_ntp(&pkt[5..]), Some(((0xe8fe6f80u32 & 0xFFFF) << 16) | (0x40000000u32 >> 16)));

        let fallback_rr = rtcp_with_report(0x11111111, 320, 1, 10, [1; 4], 1700000000.25, false, None, Some(0x22222222), 77, 0, 0);
        assert_eq!(fallback_rr.len(), 69);
        assert_eq!(fallback_rr[5], 0x81);
        assert_eq!(&fallback_rr[53..57], &1638u32.to_be_bytes());

        // Compound containing RR + 4-byte empty SDES + RTCP XR (PT 207)
        let mut compound = vec![0x80, 201, 0, 1];
        compound.extend(0x22222222u32.to_be_bytes());
        compound.extend([0x80, 202, 0, 0]);
        compound.extend([0x80, 207, 0, 1]);
        compound.extend(0x22222222u32.to_be_bytes());
        assert_eq!(parse_rtcp(&compound, 0x11111111), Some((0x22222222, false)));
    }

    #[test]
    fn jitter_buffer_reorders_drops_late_wraps_and_releases_on_overflow() {
        let mut jb = JitterBuffer::new(8);
        assert_eq!(jb.push(1, "a"), vec!["a"]);
        assert!(jb.push(3, "c").is_empty());
        assert_eq!(jb.push(2, "b"), vec!["b", "c"]);
        assert!(jb.push(1, "late").is_empty());
        assert!(jb.push(3, "dup").is_empty());
        // Theo bản Python gốc: gói 3 đã giải phóng nên bản trùng đến sau cũng tính là trễ.
        assert_eq!((jb.dropped_late, jb.reordered), (2, 1));

        // Wraparound 65535 -> 0 -> 1
        let mut wrap = JitterBuffer::new(4);
        assert_eq!(wrap.push(65535, 1), vec![1]);
        assert!(wrap.push(1, 3).is_empty());
        assert_eq!(wrap.push(0, 2), vec![2, 3]);

        // Overflow max_size=8 drains lowest buffered seq and contiguous chain
        let mut ov = JitterBuffer::new(8);
        assert_eq!(ov.push(3, 3u16), vec![3]);
        let mut out = Vec::new();
        for s in 5..14u16 {
            out = ov.push(s, s);
        }
        assert_eq!(out, (5..14).collect::<Vec<u16>>());
    }

    #[test]
    fn parse_rtcp_rejects_conflicting_ssrc_bye_and_skips_padded_sc0_sdes_and_bye() {
        let own = 0x11111111;
        let peer = 0x22222222;
        let other: u32 = 0x33333333;

        let mut conflict = rtcp(peer, 320, 1, 10, [0; 4], 1700000000.25, false)[5..].to_vec();
        conflict.extend([0x81, 203, 0, 1]);
        conflict.extend(other.to_be_bytes());
        assert_eq!(parse_rtcp(&conflict, own), None);

        let mut padded = vec![0x80, 201, 0, 1];
        padded.extend(peer.to_be_bytes());
        padded.extend([0xa0, 202, 0, 1, 0, 0, 0, 4]);
        padded.extend([0xa0, 203, 0, 1, 0, 0, 0, 4]);
        assert_eq!(parse_rtcp(&padded, own), Some((peer, false)));
    }

    #[test]
    fn note_video_feedback_continues_past_four_byte_empty_sdes() {
        let own = 0x11111111;
        let peer = 0x22222222;
        let mut compound = vec![0x80, 202, 0, 0];
        let pli = video_pli(peer, own, [0; 4]);
        compound.extend_from_slice(&pli[13..]);
        let mut nack = vec![0x81, 205, 0, 2];
        nack.extend(peer.to_be_bytes());
        nack.extend(own.to_be_bytes());
        compound.extend(nack);
        let mut feedback = super::super::video::Feedback::default();
        note_video_feedback(&compound, peer, own, &mut feedback);
        assert_eq!((feedback.pli, feedback.nack), (1, 1));
    }

    #[test]
    fn packetize_200kb_keyframe_preserves_mtu_fua_flags_order_and_reassembly() {
        let mut frame = vec![
            0, 0, 0, 1, 0x67, 0x4d, 0x00, 0x28,
            0, 0, 0, 1, 0x68, 0xee, 0x3c, 0x80,
            0, 0, 0, 1, 0x65,
        ];
        let target_len = 200usize * 1024usize;
        frame.extend((0..(target_len - frame.len())).map(|i| 0x10u8 + (i % 200) as u8));
        assert_eq!(frame.len(), 204_800usize);

        let packets = packetize_video_frame(&frame);
        assert_eq!(packets.len(), 204_800usize.div_ceil(VIDEO_MAX_CHUNK));
        assert_eq!(packets.len(), 192usize);

        let now = std::time::Instant::now();
        let mut rx = super::super::h264::Receiver::default();
        let mut reassembled = Vec::with_capacity(frame.len());
        let mut emitted = Vec::new();

        for (i, pkt) in packets.iter().enumerate() {
            assert!(pkt.len() > 2 && pkt.len() <= VIDEO_MAX_CHUNK + 2);
            assert_eq!(pkt[0], 0x1c);
            let expected_flag = if i == 0 {
                0x80
            } else if i + 1 == packets.len() {
                0x40
            } else {
                0x00
            };
            assert_eq!(pkt[1], expected_flag);

            let marker = i + 1 == packets.len();
            let seq = 100u16.wrapping_add(i as u16);
            let rtp = video_rtp(seq, 9000u32, 0x11111111u32, pkt, marker, true, i as u16);
            assert!(rtp.len() + 5usize + 10usize <= 1200usize);

            reassembled.extend_from_slice(&pkt[2..]);
            let payload = rtp_payload(&rtp).expect("valid rtp payload");
            emitted.extend(rx.push(seq, 9000u32, marker, payload, now));
        }

        assert_eq!(reassembled, frame);
        assert_eq!(emitted.len(), 1);
        assert_eq!(emitted[0].codec, super::super::h264::Codec::H264);
        assert!(emitted[0].key);
        assert_eq!(emitted[0].bytes, frame);
    }

    #[test]
    fn video_nack_seqs_parses_pid_blp_wraparound_compound_padding_ssrc_and_cap() {
        let own = 0x11111111u32;
        let peer = 0x22222222u32;
        let make_nack = |sender: u32, media: u32, fcis: &[(u16, u16)]| {
            let words = (2usize + fcis.len()) as u16;
            let mut pkt = vec![0x81, 205];
            pkt.extend(words.to_be_bytes());
            pkt.extend(sender.to_be_bytes());
            pkt.extend(media.to_be_bytes());
            for &(pid, blp) in fcis {
                pkt.extend(pid.to_be_bytes());
                pkt.extend(blp.to_be_bytes());
            }
            pkt
        };

        assert_eq!(video_nack_seqs(&make_nack(peer, own, &[(100u16, 0u16)]), peer, own), vec![100u16]);
        assert_eq!(
            video_nack_seqs(&make_nack(peer, own, &[(100u16, 0x0005u16)]), peer, own),
            vec![100u16, 101u16, 103u16]
        );
        assert_eq!(
            video_nack_seqs(&make_nack(peer, own, &[(65535u16, 0x0003u16)]), peer, own),
            vec![65535u16, 0u16, 1u16]
        );

        let mut compound = vec![0x80, 201, 0, 1];
        compound.extend(peer.to_be_bytes());
        compound.extend(make_nack(peer, own, &[(500u16, 0x0002u16)]));
        compound.extend([0x81, 202, 0, 2]);
        compound.extend(peer.to_be_bytes());
        compound.extend([1, 0, 0, 0]);
        assert_eq!(video_nack_seqs(&compound, peer, own), vec![500u16, 502u16]);

        let mut valid_pad = vec![0xa1, 205, 0, 4];
        valid_pad.extend(peer.to_be_bytes());
        valid_pad.extend(own.to_be_bytes());
        valid_pad.extend(50u16.to_be_bytes());
        valid_pad.extend(1u16.to_be_bytes());
        valid_pad.extend([0, 0, 0, 4]);
        assert_eq!(video_nack_seqs(&valid_pad, peer, own), vec![50u16, 51u16]);

        let mut zero_pad = vec![0xa1, 205, 0, 3];
        zero_pad.extend(peer.to_be_bytes());
        zero_pad.extend(own.to_be_bytes());
        zero_pad.extend([0, 50, 0, 0]);
        assert!(video_nack_seqs(&zero_pad, peer, own).is_empty());

        let mut huge_pad = vec![0xa1, 205, 0, 3];
        huge_pad.extend(peer.to_be_bytes());
        huge_pad.extend(own.to_be_bytes());
        huge_pad.extend([0, 50, 0, 5]);
        assert!(video_nack_seqs(&huge_pad, peer, own).is_empty());

        let nack = make_nack(peer, own, &[(42u16, 0u16)]);
        assert!(video_nack_seqs(&nack, peer ^ 1, own).is_empty());
        assert!(video_nack_seqs(&nack, peer, own ^ 1).is_empty());

        let many = make_nack(
            peer,
            own,
            &[
                (0u16, 0xffffu16),
                (17u16, 0xffffu16),
                (34u16, 0xffffu16),
                (51u16, 0xffffu16),
                (68u16, 0xffffu16),
            ],
        );
        let capped = video_nack_seqs(&many, peer, own);
        assert_eq!(capped.len(), 64usize);
        assert_eq!(capped, (0u16..64u16).collect::<Vec<u16>>());
    }

    #[test]
    fn control_421_encode_decode_layouts_unknown_and_truncation() {
        let req = CallControl421::video_upgrade_request(0x22222222, 0x04030201);
        assert_eq!(req.kind(), CallControlKind::VideoUpgradeRequest);
        assert_eq!(req.kind().trace_act(), "request");
        let req_bytes = encode_control_421(&req);
        assert_eq!(req_bytes.len(), 18 + VIDEO_UPGRADE_REQUEST_JSON.len());
        assert_eq!(&req_bytes[0..4], &0x22222222u32.to_le_bytes());
        assert_eq!(&req_bytes[4..8], &0x04030201u32.to_le_bytes());
        assert_eq!(&req_bytes[8..12], &0u32.to_le_bytes());
        assert_eq!(&req_bytes[12..14], &(VIDEO_UPGRADE_REQUEST_JSON.len() as u16).to_le_bytes());
        assert_eq!(&req_bytes[14..14 + VIDEO_UPGRADE_REQUEST_JSON.len()], VIDEO_UPGRADE_REQUEST_JSON.as_bytes());
        assert_eq!(&req_bytes[14 + VIDEO_UPGRADE_REQUEST_JSON.len()..], &2u32.to_le_bytes());
        assert_eq!(decode_control_421(&req_bytes), Some(req.clone()));
        for n in 0..req_bytes.len() {
            assert_eq!(decode_control_421(&req_bytes[..n]), None, "trunc {n}");
        }

        let acc = CallControl421::video_upgrade_accept(11, 22);
        assert_eq!(acc.kind(), CallControlKind::VideoUpgradeAccept);
        assert_eq!(acc.kind().trace_act(), "accept");
        let acc_bytes = encode_control_421(&acc);
        assert_eq!(acc_bytes.len(), 18);
        assert_eq!(decode_control_421(&acc_bytes), Some(acc));

        let rej = CallControl421::video_upgrade_reject(11, 22);
        assert_eq!(rej.kind(), CallControlKind::VideoUpgradeReject);
        assert_eq!(rej.kind().trace_act(), "reject");
        assert_eq!(decode_control_421(&encode_control_421(&rej)), Some(rej));

        let cam_on = CallControl421::camera(11, 22, true);
        let cam_off = CallControl421::camera(11, 22, false);
        assert_eq!(cam_on.kind(), CallControlKind::CameraOn);
        assert_eq!(cam_on.kind().trace_act(), "camera_on");
        assert_eq!(cam_off.kind(), CallControlKind::CameraOff);
        assert_eq!(cam_off.kind().trace_act(), "camera_off");
        assert_eq!(decode_control_421(&encode_control_421(&cam_on)), Some(cam_on));
        assert_eq!(decode_control_421(&encode_control_421(&cam_off)), Some(cam_off));

        let unknown = CallControl421 {
            peer_uid: 1,
            call_id: 2,
            flag: 3,
            json: String::new(),
            code: 99,
        };
        let decoded_unk = decode_control_421(&encode_control_421(&unknown)).unwrap();
        assert_eq!(decoded_unk.kind(), CallControlKind::Unknown(99));
        assert_eq!(decoded_unk.kind().code(), 99);
        assert_eq!(decoded_unk.kind().trace_act(), "unknown_99");

        // UTF-8 clamping near u16::MAX boundary must not split multibyte char.
        let huge = "á".repeat(40000); // 80,000 bytes
        let big_msg = CallControl421 {
            peer_uid: 1,
            call_id: 2,
            flag: 0,
            json: huge,
            code: 2,
        };
        let encoded_big = encode_control_421(&big_msg);
        let decoded_big = decode_control_421(&encoded_big).unwrap();
        assert!(decoded_big.json.len() <= u16::MAX as usize);
    }

    #[test]
    fn relay_control_roundtrip_ping_collision_and_truncation() {
        let own = 0x11111111u32;
        let peer = 0x22222222u32;
        let session = [0xaa, 0xbb, 0xcc, 0xdd];

        // Empty JSON matches camera() byte-for-byte for 7/8.
        assert_eq!(relay_control(own, session, 7, None), camera(own, session, true));
        assert_eq!(relay_control(own, session, 8, Some("")), camera(own, session, false));

        let mut req_pkt = relay_control(peer, session, 2, Some(VIDEO_UPGRADE_REQUEST_JSON));
        req_pkt[0] = 2;
        assert_eq!(
            parse_relay_control(&req_pkt, own, Some(peer)),
            Some(RelayControl {
                sender: peer,
                code: 2,
                json: Some(VIDEO_UPGRADE_REQUEST_JSON.to_owned()),
            })
        );
        for n in 0..req_pkt.len() {
            assert_eq!(parse_relay_control(&req_pkt[..n], own, Some(peer)), None);
        }
        // u32 JSON length truncated by two bytes must not be reinterpreted as u16 JSON.
        let mut truncated = req_pkt.clone();
        truncated.truncate(truncated.len() - 2);
        assert_eq!(parse_relay_control(&truncated, own, Some(peer)), None);
        let mut invalid_json = relay_control(peer, session, 2, Some("not JSON"));
        invalid_json[0] = 2;
        assert_eq!(parse_relay_control(&invalid_json, own, Some(peer)), None);
        assert_eq!(parse_relay_control(&req_pkt, peer, None), None);
        assert_eq!(parse_relay_control(&req_pkt, own, Some(0x33333333)), None);

        let mut acc_pkt = relay_control(peer, session, 10, None);
        acc_pkt[0] = 2;
        assert_eq!(
            parse_relay_control(&acc_pkt, own, Some(peer)),
            Some(RelayControl { sender: peer, code: 10, json: None })
        );

        let mut rej_pkt = relay_control(peer, session, 11, Some(VIDEO_UPGRADE_REJECT_JSON));
        rej_pkt[0] = 2;
        assert_eq!(
            parse_relay_control(&rej_pkt, own, Some(peer)),
            Some(RelayControl {
                sender: peer,
                code: 11,
                json: Some(VIDEO_UPGRADE_REJECT_JSON.to_owned()),
            })
        );

        // Forwarded 45-byte ping (code=10, len32=20, binary body) must NOT parse as control accept.
        let mut ping_fwd = ping(peer, session, 7, 42);
        ping_fwd[0] = 2;
        assert_eq!(ping_fwd.len(), 45);
        assert_eq!(parse_relay_control(&ping_fwd, own, Some(peer)), None);

        // 20-byte JSON with code=10 starting with '{' DOES parse as control accept.
        let json20 = r#"{"reason":"accept0"}"#;
        assert_eq!(json20.len(), 20);
        let mut json20_pkt = relay_control(peer, session, 10, Some(json20));
        json20_pkt[0] = 2;
        assert_eq!(
            parse_relay_control(&json20_pkt, own, Some(peer)),
            Some(RelayControl {
                sender: peer,
                code: 10,
                json: Some(json20.to_owned()),
            })
        );

        // Embedded CallControl421 after u32 length
        let c421 = encode_control_421(&CallControl421::video_upgrade_request(own, 999));
        let mut emb = vec![0u8; 25 + c421.len()];
        emb[..2].copy_from_slice(&[2, 1]);
        emb[10..14].copy_from_slice(&peer.to_le_bytes());
        emb[14..18].copy_from_slice(&session);
        emb[18] = 32;
        emb[20] = 0;
        emb[21..25].copy_from_slice(&(c421.len() as u32).to_le_bytes());
        emb[25..].copy_from_slice(&c421);
        assert_eq!(
            parse_relay_control(&emb, own, Some(peer)),
            Some(RelayControl {
                sender: peer,
                code: 2,
                json: Some(VIDEO_UPGRADE_REQUEST_JSON.to_owned()),
            })
        );

        // u16 length-prefixed payload
        let raw_u16 = VIDEO_UPGRADE_REJECT_JSON.as_bytes();
        let mut u16_pkt = vec![0u8; 23 + raw_u16.len()];
        u16_pkt[..2].copy_from_slice(&[2, 1]);
        u16_pkt[10..14].copy_from_slice(&peer.to_le_bytes());
        u16_pkt[14..18].copy_from_slice(&session);
        u16_pkt[18] = 32;
        u16_pkt[20] = 11;
        u16_pkt[21..23].copy_from_slice(&(raw_u16.len() as u16).to_le_bytes());
        u16_pkt[23..].copy_from_slice(raw_u16);
        assert_eq!(
            parse_relay_control(&u16_pkt, own, Some(peer)),
            Some(RelayControl {
                sender: peer,
                code: 11,
                json: Some(VIDEO_UPGRADE_REJECT_JSON.to_owned()),
            })
        );

        // Raw CallControl421 directly at p[21..]
        let mut raw_421 = vec![0u8; 21 + c421.len()];
        raw_421[..2].copy_from_slice(&[2, 1]);
        raw_421[10..14].copy_from_slice(&peer.to_le_bytes());
        raw_421[14..18].copy_from_slice(&session);
        raw_421[18] = 32;
        raw_421[20] = 0;
        raw_421[21..].copy_from_slice(&c421);
        assert_eq!(
            parse_relay_control(&raw_421, own, Some(peer)),
            Some(RelayControl {
                sender: peer,
                code: 2,
                json: Some(VIDEO_UPGRADE_REQUEST_JSON.to_owned()),
            })
        );
    }

    #[test]
    fn video_nack_builds_rfc4585_rtpfb_roundtrips_wraparound_and_caps_50() {
        let own = 0x11111111u32;
        let peer = 0x22222222u32;
        let session = [0xaa, 0xbb, 0xcc, 0xdd];

        assert!(video_nack(own, peer, session, &[]).is_none());

        let pkt = video_nack(own, peer, session, &[65535, 65535, 0, 1, 2, 16, 17, 17])
            .expect("non-empty nack");
        assert_eq!(pkt[0], 15);
        assert_eq!(&pkt[1..5], &session);
        assert_eq!(&pkt[5..9], &[0x80, 201, 0, 1]);
        assert_eq!(&pkt[9..13], &own.to_be_bytes());
        assert_eq!(&pkt[13..15], &[0x81, 205]);
        assert_eq!(u16::from_be_bytes([pkt[15], pkt[16]]), 4);
        assert_eq!(&pkt[17..21], &own.to_be_bytes());
        assert_eq!(&pkt[21..25], &peer.to_be_bytes());
        assert_eq!(&pkt[25..29], &[0xff, 0xff, 0x00, 0x07]);
        assert_eq!(&pkt[29..33], &[0x00, 0x10, 0x00, 0x01]);
        assert_eq!(
            video_nack_seqs(&pkt[5..], own, peer),
            vec![65535u16, 0u16, 1u16, 2u16, 16u16, 17u16]
        );
        assert_eq!(parse_rtcp(&pkt[5..], peer), Some((own, false)));

        let mut fb = super::super::video::Feedback::default();
        note_video_feedback(&pkt[5..], own, peer, &mut fb);
        assert_eq!(fb.nack, 1);

        let over_cap: Vec<u16> = (0u16..60u16).map(|i| i * 20u16).collect();
        let capped_pkt = video_nack(own, peer, session, &over_cap).expect("capped nack");
        let parsed = video_nack_seqs(&capped_pkt[5..], own, peer);
        assert_eq!(parsed.len(), 50);
        assert_eq!(parsed, (0u16..50u16).map(|i| i * 20u16).collect::<Vec<u16>>());
    }

    #[test]
    fn parse_rtcp_fraction_lost_and_opus_perc_clamp() {
        let own = 0x11111111u32;
        let peer = 0x22222222u32;
        let other = 0x33333333u32;

        let mut compound = vec![0x80, 201, 0, 1];
        compound.extend(peer.to_be_bytes());
        compound.extend([0x82, 201, 0, 13]);
        compound.extend(peer.to_be_bytes());
        compound.extend(other.to_be_bytes());
        compound.push(200);
        compound.extend([0; 19]);
        compound.extend(own.to_be_bytes());
        compound.push(64);
        compound.extend([0; 19]);

        assert_eq!(parse_rtcp_fraction_lost(&compound, own), Some(64));
        assert_eq!(parse_rtcp_fraction_lost(&compound, other), Some(200));
        assert_eq!(parse_rtcp_fraction_lost(&compound, own ^ 1), None);
        assert_eq!(parse_rtcp_fraction_lost(&compound[..12], own), None);

        let blk = ReportBlock {
            ssrc: own,
            fraction: 102,
            cum_lost: 3,
            ext_high: 500,
            jitter: 12,
            lsr: 0,
            dlsr: 0,
        };
        let sr = rtcp_with_report(
            peer,
            320,
            10,
            400,
            [0; 4],
            1700000000.25,
            false,
            Some(blk),
            None,
            500,
            0,
            0,
        );
        assert_eq!(parse_rtcp_fraction_lost(&sr[5..], own), Some(102));

        assert_eq!(loss_fraction_to_opus_perc(0), 0);
        assert_eq!(loss_fraction_to_opus_perc(1), 0);
        assert_eq!(loss_fraction_to_opus_perc(2), 1);
        assert_eq!(loss_fraction_to_opus_perc(64), 25);
        assert_eq!(loss_fraction_to_opus_perc(102), 40);
        assert_eq!(loss_fraction_to_opus_perc(255), 40);
    }

    #[test]
    fn opus_packet_has_fec_detects_silk_lbrr_and_rejects_celt_silence() {
        assert!(!opus_packet_has_fec(&[]));
        assert!(!opus_packet_has_fec(&[0x08]));
        assert!(!opus_packet_has_fec(&[0x80, 0xff]));
        assert!(!opus_packet_has_fec(&[0xf8, 0xff, 0xff]));

        // SILK 20ms mono (config 1, code 0): LBRR is bit 6 (0x40)
        assert!(opus_packet_has_fec(&[0x08, 0x40]));
        assert!(!opus_packet_has_fec(&[0x08, 0x80]));

        // SILK 40ms mono (config 2, code 0): LBRR is bit 5 (0x20)
        assert!(opus_packet_has_fec(&[0x10, 0x20]));
        assert!(!opus_packet_has_fec(&[0x10, 0x40]));

        // SILK 60ms stereo (config 3, stereo=1, code 0): ch0 LBRR=0x10, ch1 LBRR=0x01
        assert!(opus_packet_has_fec(&[0x1c, 0x10]));
        assert!(opus_packet_has_fec(&[0x1c, 0x01]));
        assert!(!opus_packet_has_fec(&[0x1c, 0xee]));

        // Hybrid 20ms mono (config 13, code 0): LBRR=0x40
        assert!(opus_packet_has_fec(&[0x68, 0x40]));

        // Code 1 (2 equal frames)
        assert!(opus_packet_has_fec(&[0x09, 0x40, 0x00]));
        assert!(!opus_packet_has_fec(&[0x09, 0x40]));

        // Code 2 (2 different-size frames)
        assert!(opus_packet_has_fec(&[0x0a, 2, 0x40, 0x00, 0x00]));
        assert!(!opus_packet_has_fec(&[0x0a, 0, 0x40]));
        assert!(opus_packet_has_fec(&[0x0a, 252, 1, 0x40]));
        assert!(!opus_packet_has_fec(&[0x0a, 252, 1]));

        // Code 3 (padding + VBR)
        assert!(opus_packet_has_fec(&[0x0b, 0x42, 255, 1, 0x40, 0x00]));
        assert!(opus_packet_has_fec(&[0x0b, 0x82, 5, 0x40, 0x00]));
        assert!(opus_packet_has_fec(&[0x0b, 0x82, 252, 1, 0x40]));
        assert!(!opus_packet_has_fec(&[0x0b, 0x00, 0x40]));
    }

    #[test]
    fn adaptive_jitter_buffer_adjusts_target_delay_for_jitter_recovers_fec_plc_and_drops_late() {
        let mut jb = AdaptiveJitterBuffer::new(48000, 20, 200);
        let t0 = Instant::now();
        jb.seed_first(10, 960, t0);
        assert!(jb.is_empty());
        assert_eq!(jb.target_delay_ms, 20);

        for i in 1u16..=5u16 {
            let now = t0 + Duration::from_millis(u64::from(i) * 20);
            let ts = 960u32 + u32::from(i) * 960u32;
            let pl = vec![0x08, 0x00, i as u8];
            assert_eq!(jb.push(10 + i, ts, pl.clone(), now), vec![JitterAction::Decode(pl)]);
        }
        assert_eq!(jb.target_delay_ms, 20);

        // Spike arrival by +80ms relative delay on packet 16 -> raises 95th percentile target_delay_ms.
        let t_spike = t0 + Duration::from_millis(5 * 20 + 100);
        let pl16 = vec![0x08, 0x00, 16];
        assert_eq!(jb.push(16, 960 * 7, pl16.clone(), t_spike), vec![JitterAction::Decode(pl16)]);
        assert!(jb.target_delay_ms >= 80, "target_delay_ms={}", jb.target_delay_ms);

        // Drop packet 17, push packet 18 with SILK LBRR FEC.
        let t_gap = t_spike + Duration::from_millis(40);
        let pl18_fec = vec![0x08, 0x40, 18];
        assert!(jb.push(18, 960 * 9, pl18_fec.clone(), t_gap).is_empty());
        assert!(!jb.is_empty());
        assert_eq!(jb.reordered, 1);
        assert!(jb.poll(t_gap + Duration::from_millis(10)).is_empty());

        let wait = Duration::from_millis(u64::from(jb.target_delay_ms));
        assert_eq!(
            jb.poll(t_gap + wait),
            vec![JitterAction::DecodeFec(pl18_fec.clone()), JitterAction::Decode(pl18_fec)]
        );
        assert!(jb.is_empty());

        // Late packet 17 arrives after recovery -> dropped_late increments.
        assert!(jb.push(17, 960 * 8, vec![0x08, 0x00, 17], t_gap + wait + Duration::from_millis(5)).is_empty());
        assert_eq!(jb.dropped_late, 1);

        // Drop packet 19, push packet 20 without FEC -> PLC recovery.
        let t_plc = t_gap + wait + Duration::from_millis(20);
        let pl20 = vec![0x08, 0x00, 20];
        assert!(jb.push(20, 960 * 11, pl20.clone(), t_plc).is_empty());
        let wait_plc = Duration::from_millis(u64::from(jb.target_delay_ms));
        assert_eq!(
            jb.poll(t_plc + wait_plc),
            vec![JitterAction::Plc, JitterAction::Decode(pl20)]
        );

        // Steady arrivals after the spike must decay target_delay_ms back down to min_delay_ms (20 ms).
        let elevated_target = jb.target_delay_ms;
        assert!(elevated_target >= 80);
        let t_calm = t_plc + wait_plc;
        for k in 1u16..=150u16 {
            let now = t_calm + Duration::from_millis(u64::from(k) * 20);
            let seq = 20u16.wrapping_add(k);
            let ts = 960u32 * (11u32 + u32::from(k));
            let pl = vec![0x08, 0x00, k as u8];
            assert_eq!(jb.push(seq, ts, pl.clone(), now), vec![JitterAction::Decode(pl)]);
        }
        assert!(jb.target_delay_ms < elevated_target, "target_delay_ms={}", jb.target_delay_ms);
        assert_eq!(jb.target_delay_ms, 20);
    }

    #[test]
    fn rx_stats_and_jitter_buffer_set_clock_hz_tracks_48khz_step_960() {
        let mut stats48 = RxStats::new(16_000);
        stats48.set_clock_hz(48_000);
        assert_eq!(stats48.clock_hz(), 48_000);
        let mut stats16 = RxStats::new(16_000);
        for seq in 1..=10u16 {
            let ts = u32::from(seq) * 960;
            let now_ms = f64::from(seq) * 20.0;
            stats48.on_packet(seq, ts, 0x2222_2222, now_ms);
            stats16.on_packet(seq, ts, 0x2222_2222, now_ms);
        }
        assert_eq!(stats48.block(200.0).unwrap().jitter, 0);
        assert!(stats16.block(200.0).unwrap().jitter > 250);

        let t0 = Instant::now();
        let mut jb48 = AdaptiveJitterBuffer::new(16_000, 20, 200);
        jb48.set_clock_hz(48_000);
        assert_eq!(jb48.clock_hz(), 48_000);
        jb48.seed_first(1, 960, t0);
        let _ = jb48.push(2, 1920, vec![0x08, 0x00, 2], t0 + Duration::from_millis(60));
        assert!(jb48.target_delay_ms >= 40);

        let mut jb16 = AdaptiveJitterBuffer::new(16_000, 20, 200);
        jb16.seed_first(1, 960, t0);
        let _ = jb16.push(2, 1920, vec![0x08, 0x00, 2], t0 + Duration::from_millis(60));
        assert_eq!(jb16.target_delay_ms, 20);

        stats48.set_clock_hz(16_000);
        assert_eq!(stats48.clock_hz(), 16_000);
        assert_eq!(stats48.jitter, 0.0);
        stats48.on_packet(11, 11 * 320, 0x2222_2222, 220.0);
        stats48.on_packet(12, 12 * 320, 0x2222_2222, 240.0);
        assert_eq!(stats48.block(240.0).unwrap().jitter, 0);
    }
}
