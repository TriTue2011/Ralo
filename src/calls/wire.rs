//! Relay wire format, written against the patched Python transport.
use std::net::{IpAddr, SocketAddr};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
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
        && URL_SAFE_NO_PAD.decode(raw).is_ok()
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
pub fn video_pli(own:u32,peer:u32,session:[u8;4])->Vec<u8> {
    let mut p=vec![15];p.extend(session);p.extend([0x80,201,0,1]);p.extend(own.to_be_bytes());
    p.extend([0x81,206,0,2]);p.extend(own.to_be_bytes());p.extend(peer.to_be_bytes());p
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
pub fn rtcp(ssrc:u32, timestamp:u32, packets:u32, octets:u32, session:[u8;4], now:f64, bye:bool)->Vec<u8> {
    let mut p=vec![5];p.extend(session);p.extend([0x80,200,0,6]);p.extend(ssrc.to_be_bytes());
    p.extend(((now as u64+2208988800) as u32).to_be_bytes());p.extend(((now.fract()*4294967296.0) as u32).to_be_bytes());
    p.extend(timestamp.to_be_bytes());p.extend(packets.to_be_bytes());p.extend(octets.to_be_bytes());
    p.extend([0x81,202,0,2]);p.extend(ssrc.to_be_bytes());p.extend([1,0,0,0]);
    if bye {p.extend([0x81,203,0,1]);p.extend(ssrc.to_be_bytes());}p
}
/// Validate the entire compound before treating any SSRC as peer evidence.
pub fn parse_rtcp(mut p:&[u8], own:u32)->Option<(u32,bool)> {
    let mut peer=None;let mut bye=false;
    while !p.is_empty() {
        if p.len()<8 || p[0]>>6!=2 || !(200..=206).contains(&p[1]) {return None;}
        let n=(u16::from_be_bytes([p[2],p[3]]) as usize+1)*4;
        if n<8 || n>p.len(){return None;}
        let id=u32::from_be_bytes(p[4..8].try_into().ok()?);
        let count=(p[0]&31) as usize;
        if (p[1]==200 && n<28+24*count)||(p[1]==201 && n<8+24*count)
            ||(p[1]==203 && n<4+4*count){return None;}
        if id!=own {peer=Some(id);bye|=p[1]==203;}p=&p[n..];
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

pub fn note_video_feedback(mut packets:&[u8],peer:u32,own:u32,feedback:&mut super::video::Feedback) {
    while packets.len()>=8 {
        let len=(usize::from(u16::from_be_bytes([packets[2],packets[3]]))+1)*4;
        let Some(packet)=packets.get(..len) else{return;};
        if len<8{return;}
        if packet[4..8]==peer.to_be_bytes() {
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
        assert!(token(&URL_SAFE_NO_PAD.encode([42;115])));assert!(!token(&"x".repeat(101)));assert!(!token("short"));
    }
}
