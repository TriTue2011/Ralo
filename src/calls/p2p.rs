//! Candidate bind negotiated by the incoming answer. Relay stays available.
use std::{net::{Ipv4Addr, SocketAddr, SocketAddrV4}, time::{Duration, Instant}};
use serde_json::{Value, json};

const MAX_CANDIDATES: usize = 10;

pub fn hosts() -> Vec<Ipv4Addr> {
    if std::env::var("ZALO_PC_P2P").is_ok_and(|v| !matches!(v.trim(), "" | "1")) { return Vec::new(); }
    let mut hosts:Vec<Ipv4Addr>=std::env::var("ZALO_PC_P2P_HOSTS").unwrap_or_default().split(',').take(MAX_CANDIDATES)
        .filter_map(|ip| ip.trim().parse().ok()).filter(|ip: &Ipv4Addr| ip.is_private() || super::wire::public_address(SocketAddr::from((*ip, 1))))
        .collect();
    if hosts.is_empty()&&std::env::var("ZALO_PC_P2P").as_deref()==Ok("1") {
        // UDP connect asks the kernel for the route; it sends no packet.
        if let Ok(socket)=std::net::UdpSocket::bind((Ipv4Addr::UNSPECIFIED,0)) {
            if socket.connect("192.0.2.1:9").is_ok() {
                if let Ok(SocketAddr::V4(addr))=socket.local_addr() {
                    if addr.ip().is_private()||super::wire::public_address(addr.into()) {hosts.push(*addr.ip());}
                }
            }
        }
    }
    hosts
}

pub struct Candidate {
    pub addr: SocketAddrV4,
    index: u32,
    last_bind: Option<u16>,
    pub confirmed: bool,
}

pub fn candidates(offer: &Value, local: &[Ipv4Addr], allow_loopback: bool) -> Vec<Candidate> {
    if local.is_empty() { return Vec::new(); }
    let layers = super::relay::layers(offer);
    let Some(offers) = layers.iter().filter(|v| v["sP2P"] == 1).find_map(|v| v["p2p"].as_array()) else { return Vec::new(); };
    let mut out = Vec::<Candidate>::new();
    for (index, candidate) in offers.iter().take(MAX_CANDIDATES).enumerate() {
        let Some(ip) = candidate["ip"].as_str().and_then(|ip| ip.parse::<Ipv4Addr>().ok()) else { continue; };
        let Some(port) = super::relay::u32_id(&candidate["port"]).and_then(|n| u16::try_from(n).ok()) else { continue; };
        let addr = SocketAddrV4::new(ip, port);
        let lan = ip.is_private() && local.iter().any(|host| host.octets()[..3] == ip.octets()[..3]);
        if (lan || super::wire::public_address(addr.into()) || allow_loopback && ip.is_loopback())
            && !out.iter().any(|c| c.addr == addr) {
            out.push(Candidate { addr, index: index as u32, last_bind: None, confirmed: false });
        }
    }
    out
}

pub fn advertise(extend: &mut Value, hosts: &[Ipv4Addr], port: u16) {
    extend["p2p"] = json!(hosts.iter().map(|ip| json!({"ip":ip.to_string(),"port":port,"type":0})).collect::<Vec<_>>());
    extend["sP2P"] = json!(1);
    // P0-3: parser 2026 khong doc numServers/select2side — khong quang cao hai key du nay nua.
    extend["supportCallBusy"] = json!(0);
}

fn header(role: u8, call: u32, kind: u8) -> Vec<u8> {
    let mut p = vec![0x7f, 0, role];
    p.extend(call.to_le_bytes());
    p.extend([kind, 0]);
    p
}

fn bind(call: u32, seq: u16, index: u32) -> Vec<u8> {
    let mut packet = header(1, call, 1);
    packet.extend(seq.to_le_bytes());
    packet.extend(index.to_be_bytes());
    packet
}

fn answer(call: u32, echo: &[u8], addr: SocketAddrV4) -> Vec<u8> {
    let mut packet = header(1, call, 3);
    let addr = format!("{}|{}", addr.ip(), addr.port());
    packet.extend(echo);
    packet.extend((addr.len() as u32).to_le_bytes());
    packet.extend(addr.as_bytes());
    packet
}

pub fn media(call: u32, rtp: &[u8]) -> Vec<u8> {
    let mut packet = header(1, call, 6);
    packet.extend(rtp);
    packet
}

#[derive(Default)]
pub struct Bind {
    pub candidates: Vec<Candidate>,
    start: Option<Instant>,
    last: Option<Instant>,
    seq: u16,
    pub selected: Option<(SocketAddr, Instant)>,
}

impl Bind {
    pub fn tick(&mut self, call: u32, now: Instant, socket: &std::net::UdpSocket) {
        if self.candidates.is_empty() { return; }
        if self.selected.is_some_and(|(_, last)| now.duration_since(last) > Duration::from_secs(3)) { self.selected = None; }
        if self.selected.is_some() { return; }
        let age = now.duration_since(*self.start.get_or_insert(now));
        let interval = Duration::from_millis(if age < Duration::from_secs(1) { 100 } else { 400 });
        if age > Duration::from_secs(15) || self.last.is_some_and(|last| now.duration_since(last) < interval) { return; }
        self.last = Some(now);
        for candidate in &mut self.candidates {
            if socket.send_to(&bind(call,self.seq,candidate.index),candidate.addr).is_ok() { candidate.last_bind = Some(self.seq); }
        }
        self.seq = self.seq.wrapping_add(1);
    }

    pub fn receive<'a>(&mut self, call: u32, addr: SocketAddr, bytes: &'a [u8], socket: &std::net::UdpSocket) -> Option<&'a [u8]> {
        if self.start.is_none() || bytes.len() < 9 || bytes[..3] != [0x7f,0,0] || bytes[3..7] != call.to_le_bytes() || bytes[8] != 0 { return None; }
        let candidate = self.candidates.iter_mut().find(|c| SocketAddr::from(c.addr) == addr)?;
        match bytes[7] {
            2 if bytes.len() >= 15 && candidate.last_bind == Some(u16::from_le_bytes([bytes[9],bytes[10]]))
                && bytes[11..15] == candidate.index.to_be_bytes() => {
                if socket.send_to(&answer(call,&bytes[9..15],candidate.addr),addr).is_ok() { candidate.confirmed = true; }
            }
            4 if candidate.confirmed && bytes.len() <= 64 && bytes.get(9) == Some(&1) => {
                let mut pong = bytes.to_vec();
                pong[2] = 1;
                pong[9] = 2;
                let _ = socket.send_to(&pong,addr);
            }
            6 if candidate.confirmed => return Some(&bytes[9..]),
            _ => (),
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn python_packet_vectors_and_lan_scope() {
        let hex = |p:&[u8]| p.iter().map(|b|format!("{b:02x}")).collect::<String>();
        let v:Value = serde_json::from_str(include_str!("../../tests/contract/m11-p2p-vectors.json")).unwrap();
        let request=bind(0x04030201,0x1234,0x5678);
        assert_eq!(hex(&request),v["bind"].as_str().unwrap());
        assert_eq!(hex(&answer(0x04030201,&request[9..],"192.0.2.9:12345".parse().unwrap())),v["answer"].as_str().unwrap());
        assert_eq!(hex(&media(0x04030201,&[0x80,112,0,1])),v["media"].as_str().unwrap());
        let offer=json!({"sP2P":1,"p2p":[{"ip":"192.168.1.9","port":12000},{"ip":"192.168.2.9","port":12000},{"ip":"169.254.169.254","port":12000}]});
        let c=candidates(&offer,&["192.168.1.1".parse().unwrap()],false);
        assert_eq!(c.len(),1);
        assert_eq!(c[0].addr,"192.168.1.9:12000".parse().unwrap());
    }
}
