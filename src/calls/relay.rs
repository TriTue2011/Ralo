//! Relay/allocation parsing only. No socket or DNS is opened in M4a.
use std::net::{IpAddr, SocketAddr};
use base64::{Engine,engine::general_purpose::{STANDARD,URL_SAFE_NO_PAD}};
use serde_json::{Value,json};
use super::{RelayEndpoint,RelayInfo};

const MAX_BACKUP_RELAYS: usize = 15;

fn is_ipv4_mapped(addr: SocketAddr) -> bool {
    matches!(addr.ip(), IpAddr::V6(v6) if v6.to_ipv4_mapped().is_some())
}

fn addr_allowed(addr: SocketAddr, allow_loopback: bool) -> bool {
    if is_ipv4_mapped(addr) { return false; }
    if super::wire::public_address(addr) { return true; }
    #[cfg(test)]
    if allow_loopback && addr.ip().is_loopback() && addr.port() != 0 { return true; }
    let _ = allow_loopback;
    false
}

fn endpoint_allowed(ep: &RelayEndpoint, allow_loopback: bool) -> bool {
    let Some(rtp) = super::wire::address(&ep.rtp_address) else { return false; };
    let Some(rtcp) = super::wire::address(&ep.rtcp_address) else { return false; };
    rtp.is_ipv4() == rtcp.is_ipv4() && addr_allowed(rtp, allow_loopback) && addr_allowed(rtcp, allow_loopback)
}

fn sanitize_backups(backups: &mut Vec<RelayEndpoint>, primary_rtp: &str) {
    let allow_loopback = cfg!(test) && super::wire::address(primary_rtp).is_some_and(|a| a.ip().is_loopback());
    let mut cleaned = Vec::new();
    for ep in backups.drain(..) {
        if ep.rtp_address == primary_rtp { continue; }
        if !endpoint_allowed(&ep, allow_loopback) { continue; }
        if cleaned.iter().any(|existing: &RelayEndpoint| existing.rtp_address == ep.rtp_address) { continue; }
        cleaned.push(ep);
        if cleaned.len() >= MAX_BACKUP_RELAYS { break; }
    }
    *backups = cleaned;
}

pub fn object(value:&Value)->Option<Value> {
    if value.is_object(){Some(value.clone())}else{value.as_str().and_then(|s|serde_json::from_str::<Value>(s).ok()).filter(Value::is_object)}
}
pub fn layers(root:&Value)->Vec<Value> {
    let mut out=vec![root.clone()];
    // Walk only known signaling containers; both objects and JSON strings occur
    // on the wire (e.g. params.zrtcConfig.callSetting). Bound depth and work.
    let mut cursor = 0;
    let mut depths = vec![0usize];
    while cursor < out.len() && cursor < 64 {
        let depth = depths[cursor];
        if depth < 6 {
            for holder in ["params","data","zrtc_config","zrtcConfig","extendData","callSetting"] {
                if out.len() >= 64 { break; }
                if let Some(value) = object(&out[cursor][holder]) {
                    out.push(value);
                    depths.push(depth + 1);
                }
            }
        }
        cursor += 1;
    }
    out
}
pub fn text(value:&Value)->String {crate::zalo::cursor::text(value)}
fn get(layers:&[Value],keys:&[&str])->Value {
    layers.iter().flat_map(|v|keys.iter().filter_map(|key|v.get(*key))).find(|v|!v.is_null()&&v.as_str()!=Some("")).cloned().unwrap_or(Value::Null)
}
pub fn u32_id(value:&Value)->Option<u32> {
    value.as_u64().or_else(||value.as_str()?.parse().ok()).filter(|n|*n>0&&*n<=u32::MAX as u64).map(|n|n as u32)
}
fn address(value:&Value)->Option<String> {
    let raw=value.as_str()?;
    // Relay addresses are data for M4b, never an HTTP URL. Validate shape now.
    raw.parse::<std::net::SocketAddr>().ok().filter(|a|a.port()!=0).map(|a|a.to_string())
}
fn endpoint(rtp:&Value,rtcp:&Value)->Option<RelayEndpoint> {
    Some(RelayEndpoint {rtp_address:address(rtp)?,rtcp_address:address(rtcp)?})
}
fn relay_list(value:&Value)->Vec<RelayEndpoint> {
    let mut out=Vec::new();
    let items=if let Some(items)=value.as_array(){items.clone()}
        else if value.is_object(){vec![value.clone()]}
        else if let Some(raw)=value.as_str(){
            if let Ok(parsed)=serde_json::from_str::<Value>(raw){return relay_list(&parsed);}
            raw.split([',',';']).map(|s|json!(s.trim())).collect()
        }else{Vec::new()};
    let mut singles=Vec::new();
    for item in items.iter().take(64) {
        if let Some(obj)=object(item) {
            let side=|keys:&[&str]|keys.iter().filter_map(|key|obj.get(*key)).find_map(address);
            let rtp=side(&["rtpaddr","rtpAddress","rtp","rtpIP"]);
            let rtcp=side(&["rtcpaddr","rtcpAddress","rtcp","rtcpIP"]);
            if let Some(pair)=rtp.zip(rtcp) {out.push(RelayEndpoint {rtp_address:pair.0,rtcp_address:pair.1});}
            else if let (Some(ip),Some(port),Some(cip),Some(cport))=(obj["rtp_ip"].as_str(),obj["rtp_port"].as_u64(),obj["rtcp_ip"].as_str(),obj["rtcp_port"].as_u64()) {
                if let Some(relay)=endpoint(&json!(format!("{ip}:{port}")),&json!(format!("{cip}:{cport}"))){out.push(relay);}
            }
            if let Some(relay)=endpoint(&obj["rtpIPv6"],&obj["rtcpIPv6"]){
                let valid_v6 = super::wire::address(&relay.rtp_address).is_some_and(|a| !is_ipv4_mapped(a))
                    && super::wire::address(&relay.rtcp_address).is_some_and(|a| !is_ipv4_mapped(a));
                if valid_v6 {out.push(relay);}
            }
        }else if let Some(addr)=address(item){singles.push(addr);}
    }
    for pair in singles.chunks_exact(2){out.push(RelayEndpoint {rtp_address:pair[0].clone(),rtcp_address:pair[1].clone()});}
    out
}
fn decode(raw:&str)->Option<Vec<u8>> {
    URL_SAFE_NO_PAD.decode(raw.trim_end_matches('=')).or_else(|_|STANDARD.decode(raw)).ok()
}
/// Python uses the first 30 ASCII characters verbatim, NOT decoded token bytes.
pub fn key_from_session(session:&str)->Option<Vec<u8>> {
    if session.is_ascii()&&session.len()>=30 {Some(session.as_bytes()[..30].to_vec())}else{None}
}
fn decode_key_material(raw:&str)->Option<Vec<u8>> {
    decode(raw).filter(|v|v.len()==30).or_else(|| if raw.len()==30 {Some(raw.as_bytes().to_vec())} else {None})
}
fn find_explicit_key(value:&Value, depth:usize)->Option<Vec<u8>> {
    if depth>6 {return None;}
    match value {
        Value::String(s)=>{
            let trimmed=s.trim();
            if trimmed.starts_with('{')||trimmed.starts_with('[') {
                serde_json::from_str::<Value>(trimmed).ok().and_then(|parsed|find_explicit_key(&parsed,depth+1))
            }else{None}
        }
        Value::Array(items)=>items.iter().take(32).find_map(|item|find_explicit_key(item,depth+1)),
        Value::Object(map)=>{
            for k in ["srtpKey","srtp_key","masterKey","encKey"] {
                if let Some(key)=map.get(k).and_then(Value::as_str).and_then(decode_key_material) {return Some(key);}
            }
            for holder in ["enc","srtp","encryption"] {
                if let Some(sub)=map.get(holder).and_then(object) {
                    for k in ["key","srtpKey","srtp_key"] {
                        if let Some(key)=sub.get(k).and_then(Value::as_str).and_then(decode_key_material) {return Some(key);}
                    }
                }
            }
            for v in map.values() {
                let recurse=match v {
                    Value::Object(_)|Value::Array(_)=>true,
                    Value::String(s)=>{let t=s.trim();t.starts_with('{')||t.starts_with('[')}
                    _=>false,
                };
                if recurse {
                    if let Some(key)=find_explicit_key(v,depth+1) {return Some(key);}
                }
            }
            None
        }
        _=>None,
    }
}
fn explicit_key(ls:&[Value])->Option<Vec<u8>> {
    ls.iter().find_map(|v|find_explicit_key(v,0))
}
pub fn has_explicit_key(ls:&[Value])->bool {explicit_key(ls).is_some()}
pub fn srtp_mode(ls:&[Value])->Option<i64> {
    let val=get(ls,&["srtpMode"]);
    val.as_i64().or_else(||val.as_str().and_then(|s|s.trim().parse::<i64>().ok()))
}
pub fn has_srtp_mode(ls:&[Value])->bool {
    let val=get(ls,&["srtpMode"]);
    !val.is_null() && val.as_str()!=Some("")
}

pub fn srtp_mode_source(value: &Value) -> String {
    if !has_srtp_mode(&layers(value)) { return "-".into(); }
    let mut pending = vec![(value.clone(), String::new())];
    let mut cursor = 0;
    while cursor < pending.len() && cursor < 64 {
        let layer = pending[cursor].0.clone();
        let prefix = pending[cursor].1.clone();
        let raw = &layer["srtpMode"];
        if !raw.is_null() && raw.as_str()!=Some("") {
            return if prefix.is_empty() { "srtpMode".into() } else { format!("{prefix}.srtpMode") };
        }
        for holder in ["params", "data", "zrtc_config", "zrtcConfig", "extendData", "callSetting"] {
            if pending.len() >= 64 { break; }
            if let Some(child) = object(&layer[holder]) {
                let path = if prefix.is_empty() { holder.to_owned() } else { format!("{prefix}.{holder}") };
                pending.push((child, path));
            }
        }
        cursor += 1;
    }
    "-".into()
}

/// Up to 60 safe object-key paths at depth four. Values are never returned.
pub fn offer_shape(value: &Value) -> String {
    fn push_path(path: String, out: &mut Vec<String>) {
        if out.len() < 60 && !out.iter().any(|seen| seen == &path) { out.push(path); }
    }
    fn visit(value: &Value, prefix: &str, depth: usize, out: &mut Vec<String>) {
        if depth >= 4 || out.len() >= 60 { return; }
        match value {
            Value::Object(map) => for (key, child) in map.iter().take(60) {
                if out.len() >= 60 { break; }
                if key.is_empty() || key.len() > 96 || !key.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-')) { continue; }
                let key = super::trace::safe_offer_key(key);
                let path = if prefix.is_empty() { key.to_owned() } else { format!("{prefix}.{key}") };
                push_path(path.clone(), out);
                visit(child, &path, depth + 1, out);
            },
            Value::Array(items) => for child in items.iter().take(32) {
                if out.len() >= 60 { break; }
                let path = format!("{prefix}[]");
                push_path(path.clone(), out);
                visit(child, &path, depth, out);
            },
            Value::String(raw) => {
                let trimmed = raw.trim();
                if trimmed.starts_with('{') || trimmed.starts_with('[') {
                    if let Ok(parsed) = serde_json::from_str::<Value>(trimmed) { visit(&parsed, prefix, depth, out); }
                }
            }
            _ => {}
        }
    }
    let mut paths = Vec::new();
    visit(value, "", 0, &mut paths);
    let mut joined = String::new();
    for path in paths.into_iter().filter(|p| p.len() <= 128).take(60) {
        let extra = path.len() + (if joined.is_empty() { 0 } else { 1 });
        if joined.len() + extra > 1400 { break; }
        if !joined.is_empty() { joined.push(','); }
        joined.push_str(&path);
    }
    if joined.is_empty() { "-".into() } else { joined }
}

pub fn incoming_key_src(relay: &RelayInfo) -> &'static str {
    relay.srtp_key.as_ref().and_then(|key| {
        relay.srtp_key_candidates.iter().find(|(_, candidate)| candidate == key)
    }).map_or("none", |(source, _)| *source)
}

pub fn allocation(value:&Value)->Option<RelayInfo> {
    let ls=layers(value);let mut relays=relay_list(&get(&ls,&["servers","serverAddr"]));
    let rtp_val=get(&ls,&["rtpAddress","rtpIP","rtpServer"]);
    let rtcp_val=get(&ls,&["rtcpAddress","rtcpIP","rtcpServer"]);
    let rtcp_missing=rtcp_val.is_null()||rtcp_val.as_str().is_some_and(|s|s.trim().is_empty());
    let direct=match (address(&rtp_val),rtcp_missing) {
        (Some(rtp),true)=>Some(RelayEndpoint {rtp_address:rtp.clone(),rtcp_address:rtp}),
        (Some(rtp),false)=>address(&rtcp_val).map(|rtcp|RelayEndpoint {rtp_address:rtp,rtcp_address:rtcp}),
        (None,_)=>{
            let bare_ip=rtp_val.as_str().and_then(|s|s.trim().parse::<IpAddr>().ok());
            bare_ip.and_then(|ip|relays.iter().find(|ep|super::wire::address(&ep.rtp_address).is_some_and(|a|a.ip()==ip)).cloned())
        }
    };
    let primary=direct.or_else(||if relays.is_empty(){None}else{Some(relays.remove(0))})?;
    relays.retain(|r|r!=&primary);
    sanitize_backups(&mut relays,&primary.rtp_address);
    let session=text(&get(&ls,&["sessId","session"]));let token=text(&get(&ls,&["token"]));
    let key=explicit_key(&ls);
    Some(RelayInfo {rtp_address:primary.rtp_address,rtcp_address:primary.rtcp_address,
        token:if token.is_empty(){session.clone()}else{token},session_id:session,srtp_key:key,srtp_key_candidates:Vec::new(),srtp_auto_plain:false,srtp_fallback_plain:false,is_mobile:false,backup_relays:relays,
        local_session:u32_id(&get(&ls,&["fromId"])),peer_session:u32_id(&get(&ls,&["toId"])),codec:text(&get(&ls,&["codec"]))})
}
/// Phân giải `(srtpMode, source_path)` cho chế độ ĐT: ưu tiên
/// `extendData.srtpMode` trước, rồi tới `zrtc_config.srtpMode` (`zrtcConfig.srtpMode`)
/// và sau đó mới tới các layer khác (`any_hit`). Khi chọn `srtpMode=1` kèm
/// khóa, `incoming_mobile` vẫn bật `srtp_fallback_plain` sau khi answer để các
/// peer gửi RTP thường vẫn hoạt động an toàn.
/// Lưu ý: nhánh ưu tiên chính xác bên trong `libzrtc.so` (`zrtc::SrtpTransport` /
/// `ZRtcConfig`) khi `extendData.srtpMode` và `zrtc_config.srtpMode` xung đột vẫn
/// là `chưa xác định` vì `tham-khao/apk-26-11-02/` (`libzrtc.so`) không có trong
/// worktree này và chưa thực hiện phép đo trên Android.
pub fn mobile_srtp_mode_with_source(value: &Value) -> (Option<i64>, String) {
    let mut pending = vec![(value.clone(), String::new(), 0usize, false, false)];
    let mut cursor = 0usize;
    let mut extend_hit: Option<(i64, String)> = None;
    let mut zrtc_hit: Option<(i64, String)> = None;
    let mut any_hit: Option<(i64, String)> = None;
    while cursor < pending.len() && cursor < 64 {
        let (layer, prefix, depth, in_extend, in_zrtc) = pending[cursor].clone();
        let raw = &layer["srtpMode"];
        if !raw.is_null() && raw.as_str() != Some("") {
            let parsed = raw
                .as_i64()
                .or_else(|| raw.as_str().and_then(|s| s.trim().parse::<i64>().ok()));
            if let Some(m) = parsed {
                let path = if prefix.is_empty() {
                    "srtpMode".into()
                } else {
                    format!("{prefix}.srtpMode")
                };
                if in_extend && extend_hit.is_none() {
                    extend_hit = Some((m, path.clone()));
                }
                if in_zrtc && zrtc_hit.is_none() {
                    zrtc_hit = Some((m, path.clone()));
                }
                if any_hit.is_none() {
                    any_hit = Some((m, path));
                }
            }
        }
        if depth < 6 {
            for holder in ["params", "data", "zrtc_config", "zrtcConfig", "extendData", "callSetting"] {
                if pending.len() >= 64 {
                    break;
                }
                if let Some(child) = object(&layer[holder]) {
                    let path = if prefix.is_empty() {
                        holder.to_owned()
                    } else {
                        format!("{prefix}.{holder}")
                    };
                    let child_extend = in_extend || holder == "extendData";
                    let child_zrtc = in_zrtc || matches!(holder, "zrtc_config" | "zrtcConfig");
                    pending.push((child, path, depth + 1, child_extend, child_zrtc));
                }
            }
        }
        cursor += 1;
    }
    if let Some((m, path)) = extend_hit {
        return (Some(m), path);
    }
    if let Some((m, path)) = zrtc_hit {
        return (Some(m), path);
    }
    if let Some((m, path)) = any_hit {
        return (Some(m), path);
    }
    (None, "-".into())
}

fn populate_incoming_srtp(
    relay: &mut RelayInfo,
    ls: &[Value],
    session: &str,
    allocated: &RelayInfo,
    mode: Option<i64>,
) {
    relay.srtp_key_candidates.clear();
    relay.srtp_key = None;
    if mode != Some(0) {
        let allocation_key = allocated.srtp_key.as_ref().filter(|key| key.len() == 30).cloned();
        let event_key = explicit_key(ls);
        let caller_session_key = key_from_session(session);
        let allocation_session_key = key_from_session(&allocated.session_id);
        relay.srtp_key = event_key.clone().or_else(|| allocation_key.clone())
            .or_else(|| if mode.is_none() {
                allocation_session_key.clone().or_else(|| caller_session_key.clone())
            } else {
                caller_session_key.clone().or_else(|| allocation_session_key.clone())
            });
        for (source, key) in [
            ("explicit", event_key), ("alloc", allocation_key),
            ("session_relay", caller_session_key), ("session_alloc", allocation_session_key),
        ] {
            if let Some(key) = key {
                if !relay.srtp_key_candidates.iter().any(|(_, candidate)| candidate == &key) {
                    relay.srtp_key_candidates.push((source, key));
                }
            }
        }
    }
    relay.srtp_auto_plain = !has_srtp_mode(ls) && relay.srtp_key.is_some();
}

fn incoming_core(value: &Value, ls: &[Value], allocated: &RelayInfo, mode: Option<i64>) -> RelayInfo {
    let session = text(&get(ls, &["session", "sessId"]));
    let from_event = allocation(value);
    let has_event = from_event.is_some();
    let mut relay = from_event.unwrap_or_else(|| allocated.clone());
    if has_event {
        if !session.is_empty() { relay.session_id = session.clone(); relay.token = session.clone(); }
        relay.local_session = u32_id(&get(ls, &["uidTo"])).or(allocated.local_session);
        relay.peer_session = u32_id(&get(ls, &["uidFrom"])).or(allocated.peer_session);
        for layer in ls {
            if let Some(results) = layer["serverResult"].as_array() {
                for result in results.iter().take(32) {
                    if !result["rtt"].is_number() { continue; }
                    if let Some(addr) = address(&result["rtp"]) {
                        if addr.parse::<SocketAddr>().is_ok_and(|a| a.is_ipv6()) { continue; }
                        let ep = RelayEndpoint { rtp_address: addr.clone(), rtcp_address: addr };
                        if ep.rtp_address != relay.rtp_address && !relay.backup_relays.contains(&ep) {
                            relay.backup_relays.push(ep);
                        }
                    }
                }
            }
        }
        if !allocated.rtp_address.is_empty() && !allocated.rtcp_address.is_empty() {
            let alloc_primary = RelayEndpoint { rtp_address: allocated.rtp_address.clone(), rtcp_address: allocated.rtcp_address.clone() };
            if alloc_primary.rtp_address != relay.rtp_address && !relay.backup_relays.contains(&alloc_primary) {
                relay.backup_relays.push(alloc_primary);
            }
        }
        for ep in &allocated.backup_relays {
            if ep.rtp_address != relay.rtp_address && !relay.backup_relays.contains(ep) {
                relay.backup_relays.push(ep.clone());
            }
        }
    }
    // Missing mode is not an explicit plain-RTP offer. Preserve the Python
    // allocation-session key fallback, independently of the selected relay.
    populate_incoming_srtp(&mut relay, ls, &session, allocated, mode);
    relay.is_mobile = false;
    relay.srtp_fallback_plain = false;
    sanitize_backups(&mut relay.backup_relays, &relay.rtp_address);
    relay
}

/// Event relay wins. Each backup retains the event's session/role, never an allocation token.
pub fn incoming(value:&Value,allocated:&RelayInfo)->RelayInfo {
    let ls = layers(value);
    let mode = srtp_mode(&ls);
    incoming_core(value, &ls, allocated, mode)
}

/// Biến thể cho chế độ ĐT: ưu tiên `extendData.srtpMode` trước
/// `zrtc_config.srtpMode` và các layer khác; khi `srtpMode=1` được chọn kèm
/// khóa SRTP, bật `srtp_fallback_plain` để sau khi answer vẫn hạ về RTP thường
/// an toàn nếu đối tác gửi RTP thường. Lưu ý: nhánh xung đột chính xác bên
/// trong `libzrtc.so` (`zrtc::SrtpTransport` / `ZRtcConfig`) vẫn là
/// `chưa xác định` vì `tham-khao/apk-26-11-02/` (`libzrtc.so`) không có trong
/// worktree này và chưa thực hiện phép đo trên Android.
pub fn incoming_mobile(value: &Value, allocated: &RelayInfo) -> RelayInfo {
    let ls = layers(value);
    let (mode, _) = mobile_srtp_mode_with_source(value);
    let mut relay = incoming_core(value, &ls, allocated, mode);
    relay.is_mobile = true;
    relay.srtp_fallback_plain = relay.srtp_key.is_some();
    relay
}
pub fn resolve_11301_addresses(allocation:&Value,selected:&RelayEndpoint)->RelayEndpoint {
    let ls=layers(allocation);
    let rtp_raw=get(&ls,&["rtpIP","rtpAddress"]);
    let rtcp_raw=get(&ls,&["rtcpIP","rtcpAddress"]);
    let Some(rtp_str)=rtp_raw.as_str().map(str::trim).filter(|s|!s.is_empty())else{return selected.clone();};
    let Some(rtcp_str)=rtcp_raw.as_str().map(str::trim).filter(|s|!s.is_empty())else{return selected.clone();};
    let parse_side=|raw:&str,fallback_addr:&str|->Option<String> {
        if let Ok(addr)=raw.parse::<SocketAddr>(){return (addr.port()!=0).then(||addr.to_string());}
        let ip=raw.parse::<IpAddr>().ok()?;
        let fallback=super::wire::address(fallback_addr)?;
        Some(SocketAddr::new(ip,fallback.port()).to_string())
    };
    let Some(rtp_address)=parse_side(rtp_str,&selected.rtp_address)else{return selected.clone();};
    let Some(rtcp_address)=parse_side(rtcp_str,&selected.rtcp_address)else{return selected.clone();};
    RelayEndpoint {rtp_address,rtcp_address}
}
/// Công tắc A/B cho payload answer đến. Mặc định cả hai đều tắt (giữ hành vi cũ).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ExtendOptions {
    /// Bỏ key `platform` khỏi extendData (parser mặc định 0). Chỉ bật khi thử A/B có kiểm soát.
    pub omit_platform: bool,
    /// Đặt `gccMode`/`gccAudio`/`gccSVLR` về 0 trên profile riêng khi log cho thấy congestion path bất tương thích.
    pub gcc_off: bool,
}

impl ExtendOptions {
    pub fn from_env() -> Self {
        Self {
            omit_platform: std::env::var("ZALO_PC_INCOMING_NO_PLATFORM").as_deref() == Ok("1"),
            gcc_off: std::env::var("ZALO_PC_INCOMING_GCC_OFF").as_deref() == Ok("1"),
        }
    }
}

/// Hash cục bộ rút gọn của session (8 ký tự hex đầu của SHA-256) để ghi vết mà không lộ session.
pub fn session_hash8(session: &str) -> String {
    if session.is_empty() { return "-".into(); }
    crate::auth::digest(session).chars().take(8).collect()
}

/// Tuple codec worker hỗ trợ: Opus/16kHz/mono/PT112/20ms.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CodecTuple {
    pub payload: u32,
    pub frm_ptime: u32,
    pub dynamic_fptime: u32,
}

pub const SUPPORTED_CODEC_JSON: &str = "[{\"dynamicFptime\":0,\"frmPtime\":20,\"name\":\"opus/16000/1\",\"payload\":112}]";

/// Đọc một entry codec dạng `{"name":"opus/16000/1","payload":112,"frmPtime":20,"dynamicFptime":0}`.
/// Chỉ nhận đúng tuple worker hỗ trợ; mọi thứ khác trả `None`.
pub fn parse_codec_tuple(entry: &Value) -> Option<CodecTuple> {
    let name = entry.get("name")?.as_str()?;
    let mut parts = name.split('/');
    if parts.next() != Some("opus") || parts.next() != Some("16000") || parts.next() != Some("1") || parts.next().is_some() {
        return None;
    }
    let payload = entry.get("payload")?.as_u64()?;
    if payload != 112 { return None; }
    let frm_ptime = entry.get("frmPtime")?.as_u64()?;
    if frm_ptime != 20 { return None; }
    let dynamic_fptime = match entry.get("dynamicFptime") {
        None => 0u32,
        Some(v) => u32::try_from(v.as_u64()?).ok()?,
    };
    Some(CodecTuple { payload: 112, frm_ptime: 20, dynamic_fptime })
}

fn parse_supported_tuples(raw: &str) -> Result<Vec<CodecTuple>, &'static str> {
    let parsed: Value = serde_json::from_str(raw).map_err(|_| "unsupported_codec")?;
    let entries = parsed.as_array().ok_or("unsupported_codec")?;
    let tuples: Vec<CodecTuple> = entries.iter().filter_map(parse_codec_tuple).collect();
    if tuples.is_empty() {
        Err("unsupported_codec")
    } else {
        Ok(tuples)
    }
}

fn format_codec_tuple(tuple: CodecTuple) -> String {
    format!(
        "[{{\"dynamicFptime\":{},\"frmPtime\":{},\"name\":\"opus/16000/1\",\"payload\":{}}}]",
        tuple.dynamic_fptime, tuple.frm_ptime, tuple.payload
    )
}

/// Chọn codec trả lời từ codec offered (và tùy chọn thu hẹp bởi codec trong yêu cầu trả lời):
/// giữ entry offered khớp tuple worker hỗ trợ (Opus/16kHz/mono/PT112/20ms).
/// Nếu peer chưa offer tuple hợp lệ, JSON hỏng, không phải mảng, hoặc giao tập rỗng
/// thì trả `Err("unsupported_codec")` — không tự chèn codec ngoài offer.
pub fn negotiate_codec_with(offered: &str, requested: Option<&str>) -> Result<String, &'static str> {
    let offered_tuples = parse_supported_tuples(offered)?;
    let chosen = if let Some(req) = requested {
        let req_tuples = parse_supported_tuples(req)?;
        offered_tuples
            .into_iter()
            .find(|t| req_tuples.contains(t))
            .ok_or("unsupported_codec")?
    } else {
        offered_tuples[0]
    };
    Ok(format_codec_tuple(chosen))
}

/// Chọn codec trả lời từ codec offered: giữ entry offered khớp tuple worker hỗ trợ
/// (Opus/16kHz/mono/PT112/20ms). Nếu JSON hỏng, không phải mảng, hoặc giao tập rỗng
/// thì trả `Err("unsupported_codec")` — không tự chèn codec ngoài offer.
pub fn negotiate_codec(offered: &str) -> Result<String, &'static str> {
    negotiate_codec_with(offered, None)
}

/// Thương lượng `srtpMode` cho answer: offer 0 thì luôn 0 (worker và answer cùng 0);
/// offer 1 (hoặc vắng) thì 1 chỉ khi có khóa local, còn không thì 0.
pub fn negotiate_srtp_mode(offer: &Value, has_key: bool) -> i64 {
    if srtp_mode(&layers(offer)) == Some(0) { return 0; }
    i64::from(has_key)
}

/// Dựng `extendData` theo giao thức app ĐT (`platform=1`, `packetMode=2`, `srtpMode` khớp khóa worker).
pub fn mobile_extend_with(relay: &RelayInfo, video: bool, early: bool, offer: &Value, opts: &ExtendOptions) -> String {
    let mut ext = json!({
        "callType": if video { 1 } else { 0 },
        "fecTP": 0,
        "fromNoti": 0,
        "gccAudio": if opts.gcc_off { 0 } else { 1 },
        "gccMode": if opts.gcc_off { 0 } else { 1 },
        "gccSVLR": if opts.gcc_off { 0 } else { 1 },
        "maxFT": 60,
        "newZrtc": 1,
        "p2p": [],
        "packetMode": 2,
        "platform": 1,
        "rtcpMux": 1,
        "sP2P": 0,
        "select2side": 1,
        "serverAddr": [{"rtcp": relay.rtcp_address, "rtp": relay.rtp_address}],
        "spTcp": 0,
        "srtcp": 0,
        "srtpMode": i64::from(relay.srtp_key.is_some()),
        "supportCallBusy": if early { 0 } else { 1 },
        "tpType": 0,
        "useRelay": 1,
        "ver": 1
    });
    if video {
        ext["supportHevcDecode"] = json!(0);
        ext["negoVidQual"] = json!(1);
        ext["video"] = json!({"codec": [{"name": "h264", "payload": 97}]});
    }
    if !relay.rtp_address.is_empty() {
        ext["rtpServerAddr"] = json!(relay.rtp_address);
    }
    if video {
        for layer in layers(offer) {
            if let Some(flag) = layer.get("negoVidQual") {
                ext["negoVidQual"] = flag.clone();
            }
        }
    }
    serde_json::to_string(&ext).unwrap()
}

pub fn native_extend_with(relay:&RelayInfo,video:bool,early:bool,offer:&Value,opts:&ExtendOptions)->String {
    let mut ext=json!({"callType":if video{1}else{0},"fecTP":0,"gccAudio":if opts.gcc_off{0}else{1},"gccMode":if opts.gcc_off{0}else{1},"gccSVLR":if opts.gcc_off{0}else{1},"maxFT":60,
        "newZrtc":1,"p2p":[],"packetMode":2,"sP2P":0,
        "serverAddr":[{"rtcp":relay.rtcp_address,"rtp":relay.rtp_address}],
        "spTcp":0,"srtcp":0,"srtpMode":negotiate_srtp_mode(offer,relay.srtp_key.is_some()),"supportCallBusy":1,"supportHevcDecode":0,"tpType":0,"video":{"codec":[{"name":"h264","payload":97}]}});
    if !opts.omit_platform { ext["platform"]=json!(2); }
    for layer in layers(offer) {if let Some(flag)=layer.get("negoVidQual"){ext["negoVidQual"]=flag.clone();}}
    if early {ext["supportCallBusy"]=json!(0);}
    serde_json::to_string(&ext).unwrap()
}

pub fn native_extend(relay:&RelayInfo,video:bool,early:bool,offer:&Value)->String {
    native_extend_with(relay,video,early,offer,&ExtendOptions::default())
}

pub fn extend_with(relay:&RelayInfo,profile:&str,video:bool,early:bool,offer:&Value,advertise_key:bool,opts:&ExtendOptions)->String {
    let mut value:Value=serde_json::from_str(&native_extend_with(relay,video,early,offer,opts)).unwrap();
    if profile=="zca" {
        for key in ["gccAudio","gccMode","gccSVLR","spTcp","supportCallBusy"] {value[key]=json!(0);}
        value["maxFT"]=json!(120);value["packetMode"]=json!(1);value.as_object_mut().unwrap().remove("p2p");
    }else if profile=="pc" {
        for key in ["newZrtc","gccAudio","gccMode","gccSVLR","spTcp","supportCallBusy"] {value[key]=json!(0);}
        value["platform"]=json!(3);value["p2p"]=json!("");value["extraInfo"]=json!({"type":0,"id":0});
        value["select2side"]=json!(0);value["serverResult"]=json!([]);
        // P0-7: serverAddr la mang object [{rtp, rtcp}] cho moi relay (chinh + backup), khong IPv6/tpType.
        let mut servers=vec![json!({"rtp":relay.rtp_address,"rtcp":relay.rtcp_address})];
        servers.extend(relay.backup_relays.iter().map(|r|json!({"rtp":r.rtp_address,"rtcp":r.rtcp_address})));
        value["numServers"]=json!(servers.len());value["serverAddr"]=json!(servers);value["video"]=if video{json!({"codec":[{"name":"h264","payload":97}]})}else{json!({"codec":""})};
        value.as_object_mut().unwrap().remove("tpType");
    }
    if advertise_key {if let Some(key)=&relay.srtp_key {value["srtpKey"]=json!(STANDARD.encode(key));}}
    // P0-4: khong them "\n" sau extendData (ke ca ban early).
    value.to_string()
}

pub fn extend(relay:&RelayInfo,profile:&str,video:bool,early:bool,offer:&Value,advertise_key:bool)->String {
    extend_with(relay,profile,video,early,offer,advertise_key,&ExtendOptions::default())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn incoming_crypto_missing_mode_preserves_allocation_key_fallback() {
        let alloc = allocation(&json!({"rtpAddress":"8.8.8.8:4200",
            "sessId":"allocation-session-0123456789abcdef"})).unwrap();
        let base = json!({"rtpAddress":"9.9.9.9:4200",
            "session":"caller-session-0123456789abcdef"});
        let secured = incoming(&base, &alloc);
        assert!(secured.srtp_auto_plain);
        assert_eq!(secured.srtp_key, key_from_session(&alloc.session_id));
        assert_ne!(secured.srtp_key, key_from_session(&secured.session_id));
        for early in [false, true] {
            let ext: Value = serde_json::from_str(&native_extend(&secured, false, early, &base)).unwrap();
            assert_eq!(ext["srtpMode"], 1);
        }
        for mode in [0, 1] {
            let mut offer = base.clone();
            offer["params"] = json!({"zrtcConfig": json!({"callSetting":
                json!({"srtpMode":mode.to_string()}).to_string()}).to_string()});
            let relay = incoming(&offer, &alloc);
            assert_eq!(relay.srtp_key.is_some(), mode == 1);
            assert!(!relay.srtp_auto_plain);
            let ext: Value = serde_json::from_str(&native_extend(&relay, false, true, &offer)).unwrap();
            assert_eq!(ext["srtpMode"], mode);
        }
    }

    #[test]
    fn incoming_without_allocation_keeps_event_session_key_and_probe() {
        let offer = json!({"rtpAddress":"9.9.9.9:4200",
            "session":"anonymous-event-session-0123456789abcdef"});
        let relay = incoming(&offer, &RelayInfo::default());
        assert_eq!(relay.srtp_key, key_from_session(&relay.session_id));
        assert!(relay.srtp_auto_plain);
        assert_eq!(incoming_key_src(&relay), "session_relay");
    }

    #[test]
    fn incoming_srtp_candidates_keep_caller_session_without_event_endpoint_and_deduplicate() {
        let alloc = allocation(&json!({"rtpAddress":"8.8.8.8:4200",
            "sessId":"allocation-session-0123456789abcdef", "srtpKey":"A".repeat(30)})).unwrap();
        let mut offer = json!({"srtpMode":1, "session":"caller-session-0123456789abcdef",
            "srtpKey":"B".repeat(30)});
        let relay = incoming(&offer, &alloc);
        assert_eq!(relay.rtp_address, alloc.rtp_address);
        assert_eq!(relay.srtp_key, Some(vec![b'B'; 30]));
        assert_eq!(incoming_key_src(&relay), "explicit");
        assert_eq!(relay.srtp_key_candidates, vec![
            ("explicit", vec![b'B'; 30]), ("alloc", vec![b'A'; 30]),
            ("session_relay", key_from_session(offer["session"].as_str().unwrap()).unwrap()),
            ("session_alloc", key_from_session(&alloc.session_id).unwrap()),
        ]);
        offer["srtpKey"] = json!("A".repeat(30));
        let relay = incoming(&offer, &alloc);
        assert_eq!(relay.srtp_key_candidates.len(), 3);
        assert_eq!(incoming_key_src(&relay), "explicit");
        let no_explicit_offer = json!({"srtpMode":1, "session":"caller-session-0123456789abcdef"});
        let fallback = incoming(&no_explicit_offer, &alloc);
        assert_eq!(fallback.srtp_key, alloc.srtp_key);
        assert_eq!(incoming_key_src(&fallback), "alloc");
        assert_eq!(fallback.srtp_key_candidates, vec![
            ("alloc", vec![b'A'; 30]),
            ("session_relay", key_from_session(no_explicit_offer["session"].as_str().unwrap()).unwrap()),
            ("session_alloc", key_from_session(&alloc.session_id).unwrap()),
        ]);
        offer["srtpMode"] = json!(0);
        assert!(incoming(&offer, &alloc).srtp_key_candidates.is_empty());
    }

    #[test]
    fn offer_shape_masks_dynamic_object_keys_including_encoded_objects() {
        let offer = json!({"params":{"0901234567":{"session-secret-0123456789":1},
            "data":r#"{"SensitiveCallerName":{"codec":112}}"#}});
        let shape = offer_shape(&offer);
        for secret in ["0901234567", "session-secret-0123456789", "SensitiveCallerName"] {
            assert!(!shape.contains(secret), "{shape}");
        }
        assert!(shape.contains("params._._"));
        assert!(shape.contains("params.data._.codec"));
    }

    #[test]
    fn incoming_offer_shape_and_srtp_decision_source_use_real_anonymized_shape() {
        let offer = json!({"act":"request","callId":77,"session":"anonymous-event-session-0123456789abcdef",
            "params":json!({"extendData":json!({"callSetting":{"srtpMode":"1"},
                "codec":"[{\"name\":\"opus/16000/1\",\"payload\":112}]",
                "serverResult":[{"rtp":"8.8.8.8:4200","rtt":12}]})}).to_string()});
        assert_eq!(srtp_mode_source(&offer), "params.extendData.callSetting.srtpMode");
        let shape = offer_shape(&offer);
        assert!(shape.split(',').count() <= 60);
        assert!(shape.contains("params.extendData.callSetting.srtpMode"));
        assert!(!shape.contains("anonymous-session") && !shape.contains("8.8.8.8"));
        let alloc = allocation(&json!({"rtpAddress":"8.8.4.4:4200","sessId":"allocation-session-0123456789abcdef"})).unwrap();
        let chosen = incoming(&offer, &alloc);
        assert_eq!(incoming_key_src(&chosen), "session_relay");
        assert!(!chosen.srtp_auto_plain);

        let malformed_mode = json!({"rtpAddress":"9.9.9.9:4200","srtpMode":"invalid"});
        assert!(!incoming(&malformed_mode, &alloc).srtp_auto_plain);
        assert_eq!(srtp_mode_source(&malformed_mode), "srtpMode");
    }

    #[test]
    fn nested_allocation_event_session_ids_keys_and_backup_relays_are_preserved() {
        let token=URL_SAFE_NO_PAD.encode([42u8;115]);
        let data=json!({"data":{"params":{"servers":[{"rtpaddr":"127.0.0.1:4200","rtcpaddr":"127.0.0.1:4201"},{"rtpaddr":"127.0.0.1:4300","rtcpaddr":"127.0.0.1:4301"}],"sessId":token,"fromId":"22","toId":23}}});
        let alloc=allocation(&data).unwrap();assert_eq!(alloc.local_session,Some(22));assert_eq!(alloc.peer_session,Some(23));assert!(alloc.srtp_key.is_none());assert_eq!(key_from_session(&token),Some(token.as_bytes()[..30].to_vec()));assert_eq!(alloc.backup_relays.len(),1);
        let offer=json!({"session":URL_SAFE_NO_PAD.encode([13u8;115]),"uidTo":7,"uidFrom":8,"rtpAddress":"127.0.0.1:4400","rtcpAddress":"127.0.0.1:4401",
            "params":json!({"extendData":json!({"srtpMode":0,"negoVidQual":1,"serverResult":[{"rtp":"127.0.0.1:4500","rtt":999,"recv":1},{"rtp":"127.0.0.1:4500","rtt":5}]}).to_string()}).to_string()});
        let event=incoming(&offer,&alloc);assert_eq!(event.rtp_address,"127.0.0.1:4400");assert_eq!((event.local_session,event.peer_session),(Some(7),Some(8)));assert!(event.srtp_key.is_none());assert_eq!(event.backup_relays.len(),3);
        assert!(event.backup_relays.contains(&RelayEndpoint {rtp_address:"127.0.0.1:4500".into(),rtcp_address:"127.0.0.1:4500".into()}));
        assert!(event.backup_relays.contains(&RelayEndpoint {rtp_address:"127.0.0.1:4200".into(),rtcp_address:"127.0.0.1:4201".into()}));
        assert!(event.backup_relays.contains(&RelayEndpoint {rtp_address:"127.0.0.1:4300".into(),rtcp_address:"127.0.0.1:4301".into()}));
        let ext:Value=serde_json::from_str(&native_extend(&event,false,true,&offer)).unwrap();assert_eq!(ext["negoVidQual"],1);assert_eq!(ext["supportCallBusy"],0);
        let debug=format!("{event:?}");for secret in [event.session_id.as_str(),event.rtp_address.as_str(),"4500"]{assert!(!debug.contains(secret));}
        assert!(allocation(&json!({"rtpAddress":"https://evil.invalid/","rtcpAddress":"127.0.0.1:4200"})).is_none());
    }

    #[test]
    fn incoming_filters_non_public_caps_15_merges_allocated_and_handles_missing_rtcp() {
        let tok_alloc=URL_SAFE_NO_PAD.encode([21u8;115]);
        let tok_offer=URL_SAFE_NO_PAD.encode([33u8;115]);
        let alloc_json=json!({
            "sessId":tok_alloc,"fromId":10,"toId":20,
            "servers":[
                {"rtpaddr":"8.8.8.8:4200","rtcpaddr":"8.8.8.8:4201","rtpIPv6":"[::ffff:8.8.8.8]:4200","rtcpIPv6":"[::ffff:8.8.8.8]:4201"},
                {"rtpaddr":"8.8.4.4:4200","rtcpaddr":"8.8.4.4:4201"}
            ]
        });
        let alloc=allocation(&alloc_json).unwrap();
        assert_eq!(alloc.rtp_address,"8.8.8.8:4200");
        assert_eq!(alloc.backup_relays.len(),1);

        // Missing rtcpAddress defaults safely to rtpAddress
        let missing_rtcp=allocation(&json!({"rtpAddress":"9.9.9.9:4200","sessId":tok_offer})).unwrap();
        assert_eq!(missing_rtcp.rtcp_address,"9.9.9.9:4200");

        // Offer missing rtpAddress/servers falls back to allocated WITHOUT overwriting allocated.session_id
        let no_addr_offer=json!({"session":tok_offer,"uidTo":99,"uidFrom":100});
        let fallback=incoming(&no_addr_offer,&alloc);
        assert_eq!(fallback.rtp_address,"8.8.8.8:4200");
        assert_eq!(fallback.session_id,tok_alloc);

        // Offer with 14 public + private/mapped backups + allocated relays -> filtered public & capped <= 15
        let mut results=vec![
            json!({"rtp":"10.0.0.1:4200","rtt":5}),
            json!({"rtp":"192.168.1.5:4200","rtt":5}),
            json!({"rtp":"[::ffff:1.1.1.1]:4200","rtt":5}),
        ];
        for i in 1..=16u8 {
            results.push(json!({"rtp":format!("1.2.3.{i}:4200"),"rtt":10}));
        }
        let offer=json!({"session":tok_offer,"uidTo":7,"uidFrom":8,"rtpAddress":"9.9.9.9:4200","extendData":{"serverResult":results}});
        let merged=incoming(&offer,&alloc);
        assert_eq!(merged.rtp_address,"9.9.9.9:4200");
        assert_eq!(merged.rtcp_address,"9.9.9.9:4200");
        assert_eq!(merged.session_id,tok_offer);
        assert!(merged.backup_relays.len()<=15);
        assert!(merged.backup_relays.iter().all(|ep| !ep.rtp_address.starts_with("10.") && !ep.rtp_address.starts_with("192.168.") && !ep.rtp_address.contains("ffff")));

        // Fewer serverResult items -> allocated relays are visibly merged in backup_relays
        let small_offer=json!({"session":tok_offer,"uidTo":7,"uidFrom":8,"rtpAddress":"9.9.9.9:4200","extendData":{"serverResult":[{"rtp":"1.1.1.1:4200","rtt":5}]}});
        let small_merged=incoming(&small_offer,&alloc);
        assert!(small_merged.backup_relays.contains(&RelayEndpoint {rtp_address:"8.8.8.8:4200".into(),rtcp_address:"8.8.8.8:4201".into()}));
        assert!(small_merged.backup_relays.contains(&RelayEndpoint {rtp_address:"8.8.4.4:4200".into(),rtcp_address:"8.8.4.4:4201".into()}));

        // resolve_11301_addresses supports both bare IP and IP:port, falling back to selected
        let sel=RelayEndpoint {rtp_address:"8.8.8.8:4200".into(),rtcp_address:"8.8.8.8:4201".into()};
        assert_eq!(resolve_11301_addresses(&json!({}),&sel),sel);
        assert_eq!(resolve_11301_addresses(&json!({"rtpIP":"1.1.1.1","rtcpIP":"1.1.1.1"}),&sel),
            RelayEndpoint {rtp_address:"1.1.1.1:4200".into(),rtcp_address:"1.1.1.1:4201".into()});
    }

    fn p0_relay(_video: bool) -> RelayInfo {
        RelayInfo {
            rtp_address: "8.8.8.8:4200".into(),
            rtcp_address: "8.8.8.8:4201".into(),
            session_id: "synthetic-session".into(),
            srtp_key: Some(vec![7u8; 30]),
            srtp_key_candidates: Vec::new(),
            srtp_auto_plain: false,
            srtp_fallback_plain: false,
            is_mobile: false,
            backup_relays: vec![
                RelayEndpoint { rtp_address: "8.8.4.4:4200".into(), rtcp_address: "8.8.4.4:4201".into() },
                RelayEndpoint { rtp_address: "1.1.1.1:4200".into(), rtcp_address: "1.1.1.1:4201".into() },
            ],
            local_session: Some(11),
            peer_session: Some(12),
            token: "synthetic-token".into(),
            codec: String::new(),
        }
    }

    #[test]
    fn p0_answer_advertises_udp_only_without_fake_ipv6_or_trailing_newline() {
        // P0-2/P0-3/P0-4: spTcp=0, khong key IPv6 gia, serverAddr la object, khong "\n",
        // khong key du numServers/select2side/gccEarlyCall, giu platform:2 + packetMode=2.
        let relay = p0_relay(false);
        for early in [false, true] {
            let raw = native_extend(&relay, false, early, &json!({}));
            assert!(!raw.ends_with('\n'), "early={early} raw={raw}");
            let ext: Value = serde_json::from_str(&raw).unwrap();
            assert_eq!(ext["spTcp"], 0, "early={early}");
            assert_eq!(ext["tpType"], 0, "early={early}");
            assert_eq!(ext["platform"], 2, "early={early}");
            assert_eq!(ext["packetMode"], 2, "early={early}");
            let servers = ext["serverAddr"].as_array().unwrap();
            assert_eq!(servers.len(), 1, "early={early}");
            assert_eq!(servers[0]["rtp"], "8.8.8.8:4200");
            assert_eq!(servers[0]["rtcp"], "8.8.8.8:4201");
            assert!(servers[0].get("rtpIPv6").is_none(), "early={early}");
            assert!(servers[0].get("rtcpIPv6").is_none(), "early={early}");
            for key in ["numServers", "select2side", "gccEarlyCall"] {
                assert!(ext.get(key).is_none(), "early={early} key={key} phai vang mat");
            }
        }
    }

    #[test]
    fn p0_srtp_mode_zero_offer_beats_present_key_and_one_without_key_is_zero() {
        // P0-4: offer 0 thi answer cung 0 du relay co khoa; offer 1 ma khong co khoa thi 0.
        let relay = p0_relay(false);
        let zero: Value = serde_json::from_str(&native_extend(&relay, false, false, &json!({"srtpMode": 0}))).unwrap();
        assert_eq!(zero["srtpMode"], 0);
        let mut no_key = p0_relay(false);
        no_key.srtp_key = None;
        let one_no_key: Value = serde_json::from_str(&native_extend(&no_key, false, false, &json!({"srtpMode": 1}))).unwrap();
        assert_eq!(one_no_key["srtpMode"], 0);
        let one_key: Value = serde_json::from_str(&native_extend(&relay, false, false, &json!({"srtpMode": 1}))).unwrap();
        assert_eq!(one_key["srtpMode"], 1);
    }

    #[test]
    fn p0_extend_options_omit_platform_and_gcc_off_are_opt_in_only() {
        // P0-3/P0-4: mac dinh giu platform:2 + gcc bat; chi A/B khi bat cong tac.
        let relay = p0_relay(false);
        let base: Value = serde_json::from_str(&native_extend(&relay, false, false, &json!({}))).unwrap();
        assert_eq!(base["platform"], 2);
        assert_eq!(base["gccMode"], 1);
        assert_eq!(base["gccAudio"], 1);
        assert_eq!(base["gccSVLR"], 1);
        let ab: Value = serde_json::from_str(&native_extend_with(&relay, false, false, &json!({}), &ExtendOptions { omit_platform: true, gcc_off: true })).unwrap();
        assert!(ab.get("platform").is_none(), "ban A/B phai khong co key platform");
        assert_eq!(ab["gccMode"], 0);
        assert_eq!(ab["gccAudio"], 0);
        assert_eq!(ab["gccSVLR"], 0);
        assert_eq!(ab["spTcp"], 0);
    }

    #[test]
    fn p0_negotiate_codec_keeps_supported_offered_tuple_and_rejects_unsupported() {
        // M10 + P0-4: chi nhan tuple offered ma worker ho tro (Opus/16k/mono/PT112/20ms);
        // giao tap rong / JSON hong / khong phai mang phai tra Err("unsupported_codec").
        let offered = r#"[{"dynamicFptime":1,"frmPtime":20,"name":"opus/16000/1","payload":112}]"#;
        let kept: Value = serde_json::from_str(&negotiate_codec(offered).unwrap()).unwrap();
        let entry = kept.as_array().unwrap().first().unwrap();
        assert_eq!(entry["name"], "opus/16000/1");
        assert_eq!(entry["payload"], 112);
        assert_eq!(entry["frmPtime"], 20);
        assert_eq!(entry["dynamicFptime"], 1);

        let multi = r#"[{"name":"pcma/8000/1","payload":8},{"dynamicFptime":0,"frmPtime":20,"name":"opus/16000/1","payload":112}]"#;
        let selected: Value = serde_json::from_str(&negotiate_codec(multi).unwrap()).unwrap();
        let selected_entry = selected.as_array().unwrap().first().unwrap();
        assert_eq!(selected_entry["name"], "opus/16000/1");
        assert_eq!(selected_entry["payload"], 112);
        assert_eq!(selected_entry["frmPtime"], 20);
        assert_eq!(selected_entry["dynamicFptime"], 0);

        for bad in [
            r#"[{"name":"pcma/8000/1","payload":8}]"#,
            r#"[{"dynamicFptime":0,"frmPtime":20,"name":"opus/48000/2","payload":112}]"#,
            r#"[{"dynamicFptime":0,"frmPtime":20,"name":"opus/16000/1","payload":113}]"#,
            r#"[{"dynamicFptime":0,"frmPtime":40,"name":"opus/16000/1","payload":112}]"#,
            r#"[{"dynamicFptime":0,"name":"opus/16000/1","payload":112}]"#,
            r#"[{"dynamicFptime":0,"frmPtime":20,"name":"opus/16000/1"}]"#,
            r#"[{"dynamicFptime":0,"frmPtime":20,"name":"opus/16000/1/extra","payload":112}]"#,
            r#"[{"dynamicFptime":4294967296,"frmPtime":20,"name":"opus/16000/1","payload":112}]"#,
            r#"[{"dynamicFptime":"x","frmPtime":20,"name":"opus/16000/1","payload":112}]"#,
            r#"[{"dynamicFptime":null,"frmPtime":20,"name":"opus/16000/1","payload":112}]"#,
            r#"[{"dynamicFptime":-1,"frmPtime":20,"name":"opus/16000/1","payload":112}]"#,
            "",
            "[]",
            "{broken",
            "{}",
            "null",
            "[123]",
        ] {
            assert_eq!(negotiate_codec(bad), Err("unsupported_codec"), "offered={bad}");
        }
    }

    #[test]
    fn p0_session_hash8_is_short_hex_and_never_contains_the_session() {
        assert_eq!(session_hash8(""), "-");
        let hash = session_hash8("synthetic-session");
        assert_eq!(hash.len(), 8);
        assert!(hash.bytes().all(|b| b.is_ascii_hexdigit()));
        assert_ne!(hash, session_hash8("synthetic-session-khac"));
        assert_eq!(hash, session_hash8("synthetic-session"));
    }

    #[test]
    fn p0_extend_pc_profile_server_addr_is_object_array_without_ipv6_or_tptype() {
        // P0-7: serverAddr la mang object [{rtp, rtcp}] cho moi relay (chinh + backup).
        let relay = p0_relay(false);
        let raw = extend(&relay, "pc", false, false, &json!({}), false);
        assert!(!raw.ends_with('\n'));
        let ext: Value = serde_json::from_str(&raw).unwrap();
        let servers = ext["serverAddr"].as_array().unwrap();
        assert_eq!(servers.len(), 3);
        assert_eq!(servers[0]["rtp"], "8.8.8.8:4200");
        assert_eq!(servers[0]["rtcp"], "8.8.8.8:4201");
        assert_eq!(servers[1]["rtp"], "8.8.4.4:4200");
        assert_eq!(servers[1]["rtcp"], "8.8.4.4:4201");
        assert_eq!(servers[2]["rtp"], "1.1.1.1:4200");
        assert_eq!(servers[2]["rtcp"], "1.1.1.1:4201");
        for server in servers {
            assert!(server.is_object());
            assert!(server.get("rtpIPv6").is_none());
            assert!(server.get("rtcpIPv6").is_none());
        }
        assert!(ext.get("tpType").is_none());
        assert_eq!(ext["platform"], 3);
    }

    #[test]
    fn incoming_accepts_string_srtp_mode_zero_call_setting_session_and_nested_data_params_extend() {
        let tok_alloc=URL_SAFE_NO_PAD.encode([21u8;115]);
        let tok_offer=URL_SAFE_NO_PAD.encode([33u8;115]);
        let tok_call_setting=URL_SAFE_NO_PAD.encode([55u8;115]);
        let alloc=allocation(&json!({"rtpAddress":"8.8.8.8:4200","sessId":tok_alloc})).unwrap();

        let str_mode_offer=json!({
            "session":tok_offer,
            "rtpAddress":"9.9.9.9:4200",
            "params":{"extendData":{"srtpMode":"0"}}
        });
        assert!(incoming(&str_mode_offer,&alloc).srtp_key.is_none());

        let nested_offer=json!({
            "rtpAddress":"9.9.9.9:4200",
            "callSetting":{"session":tok_call_setting},
            "data":{
                "params":{
                    "extendData":{
                        "srtpMode":"0",
                        "negoVidQual":1,
                        "serverResult":[{"rtp":"8.8.4.4:4200","rtt":12}]
                    }
                }
            }
        });
        let event=incoming(&nested_offer,&alloc);
        assert_eq!(event.session_id,tok_call_setting);
        assert_eq!(event.token,tok_call_setting);
        assert!(event.backup_relays.contains(&RelayEndpoint {rtp_address:"8.8.4.4:4200".into(),rtcp_address:"8.8.4.4:4200".into()}));
        assert!(event.srtp_key.is_none());
        let ext:Value=serde_json::from_str(&native_extend(&event,false,true,&nested_offer)).unwrap();
        assert_eq!(ext["negoVidQual"],1);
    }

    #[test]
    fn m10_negotiate_codec_with_cannot_override_offer_and_only_narrows() {
        assert_eq!(
            negotiate_codec_with(
                r#"[{"dynamicFptime":0,"frmPtime":20,"name":"opus/48000/2","payload":112}]"#,
                Some(SUPPORTED_CODEC_JSON),
            ),
            Err("unsupported_codec")
        );
        assert_eq!(
            negotiate_codec_with(
                SUPPORTED_CODEC_JSON,
                Some(r#"[{"name":"pcma/8000/1","payload":8}]"#),
            ),
            Err("unsupported_codec")
        );
        let two_tuples = r#"[{"dynamicFptime":0,"frmPtime":20,"name":"opus/16000/1","payload":112},{"dynamicFptime":1,"frmPtime":20,"name":"opus/16000/1","payload":112}]"#;
        let dyn1 = r#"[{"dynamicFptime":1,"frmPtime":20,"name":"opus/16000/1","payload":112}]"#;
        let dyn0 = r#"[{"dynamicFptime":0,"frmPtime":20,"name":"opus/16000/1","payload":112}]"#;
        assert_eq!(negotiate_codec_with(two_tuples, Some(dyn1)), Ok(dyn1.to_string()));
        assert_eq!(negotiate_codec_with(dyn1, Some(dyn0)), Err("unsupported_codec"));
        let overflow_dyn = r#"[{"dynamicFptime":4294967296,"frmPtime":20,"name":"opus/16000/1","payload":112}]"#;
        let str_dyn = r#"[{"dynamicFptime":"x","frmPtime":20,"name":"opus/16000/1","payload":112}]"#;
        assert_eq!(negotiate_codec_with(overflow_dyn, Some(dyn0)), Err("unsupported_codec"));
        assert_eq!(negotiate_codec_with(str_dyn, Some(dyn0)), Err("unsupported_codec"));
        assert_eq!(negotiate_codec_with(dyn0, Some(overflow_dyn)), Err("unsupported_codec"));
        assert_eq!(negotiate_codec_with(dyn0, Some(str_dyn)), Err("unsupported_codec"));
        assert_eq!(
            negotiate_codec_with(
                r#"[{"dynamicFptime":0,"frmPtime":20,"name":"\u006fpus/16000/1","payload":112}]"#,
                None,
            ),
            Ok(SUPPORTED_CODEC_JSON.to_string())
        );
    }

    #[test]
    fn zrtc_config_and_params_call_setting_srtp_mode_zero_disable_srtp_key() {
        let tok_alloc = URL_SAFE_NO_PAD.encode([21u8; 115]);
        let tok_offer = URL_SAFE_NO_PAD.encode([33u8; 115]);
        let alloc = allocation(&json!({"rtpAddress": "8.8.8.8:4200", "sessId": tok_alloc})).unwrap();

        let zrtc_zero = json!({
            "rtpAddress": "9.9.9.9:4200",
            "session": tok_offer,
            "zrtcConfig": json!({"srtpMode": 0}).to_string(),
        });
        assert!(incoming(&zrtc_zero, &alloc).srtp_key.is_none());

        let nested_call_setting_zero = json!({
            "rtpAddress": "9.9.9.9:4200",
            "session": tok_offer,
            "params": {"callSetting": {"srtpMode": 0}},
        });
        assert!(incoming(&nested_call_setting_zero, &alloc).srtp_key.is_none());
    }

    #[test]
    fn incoming_extracts_nested_and_raw_explicit_srtp_keys() {
        let tok_alloc = URL_SAFE_NO_PAD.encode([21u8; 115]);
        let tok_offer = URL_SAFE_NO_PAD.encode([33u8; 115]);
        let alloc = allocation(&json!({"rtpAddress": "8.8.8.8:4200", "sessId": tok_alloc})).unwrap();
        let raw_key = "ExplicitMasterKey16Salt14Bytes";
        let b64_key = STANDARD.encode(raw_key.as_bytes());

        let offers = [
            json!({"rtpAddress": "9.9.9.9:4200", "session": tok_offer, "masterKey": b64_key}),
            json!({"rtpAddress": "9.9.9.9:4200", "session": tok_offer, "encKey": b64_key}),
            json!({"rtpAddress": "9.9.9.9:4200", "session": tok_offer, "enc": {"key": b64_key}}),
            json!({"rtpAddress": "9.9.9.9:4200", "session": tok_offer, "srtp": {"key": b64_key}}),
            json!({"rtpAddress": "9.9.9.9:4200", "session": tok_offer, "encryption": {"key": b64_key}}),
            json!({"rtpAddress": "9.9.9.9:4200", "session": tok_offer, "zrtcConfig": json!({"srtpKey": b64_key}).to_string()}),
            json!({"rtpAddress": "9.9.9.9:4200", "session": tok_offer, "zrtcConfig": {"srtpKey": raw_key}}),
        ];
        for offer in offers {
            assert!(has_explicit_key(&layers(&offer)));
            let relay = incoming(&offer, &alloc);
            assert_eq!(relay.srtp_key.as_deref(), Some(raw_key.as_bytes()));
        }
    }

    #[test]
    fn incoming_accepts_server_addr_and_rtp_server_without_falling_back_to_allocated() {
        let tok_alloc = URL_SAFE_NO_PAD.encode([21u8; 115]);
        let tok_offer = URL_SAFE_NO_PAD.encode([33u8; 115]);
        let alloc = allocation(&json!({"rtpAddress": "8.8.8.8:4200", "sessId": tok_alloc})).unwrap();

        let offer_server_addr = json!({
            "serverAddr": [{"rtp": "9.9.9.9:4200", "rtcp": "9.9.9.9:4201"}],
            "session": tok_offer,
            "extendData": {"srtpMode": 1},
        });
        let ev_sa = incoming(&offer_server_addr, &alloc);
        assert_eq!(ev_sa.rtp_address, "9.9.9.9:4200");
        assert_eq!(ev_sa.rtcp_address, "9.9.9.9:4201");
        assert_eq!(ev_sa.session_id, tok_offer);
        assert_eq!(ev_sa.srtp_key, key_from_session(&tok_offer));
        assert_ne!(ev_sa.srtp_key, key_from_session(&tok_alloc));

        let offer_rtp_server = json!({
            "rtpServer": "1.1.1.1:5200",
            "rtcpServer": "1.1.1.1:5201",
            "session": tok_offer,
            "extendData": {"srtpMode": 1},
        });
        let ev_rs = incoming(&offer_rtp_server, &alloc);
        assert_eq!(ev_rs.rtp_address, "1.1.1.1:5200");
        assert_eq!(ev_rs.rtcp_address, "1.1.1.1:5201");
        assert_eq!(ev_rs.session_id, tok_offer);
        assert_eq!(ev_rs.srtp_key, key_from_session(&tok_offer));
    }

    #[test]
    fn mobile_incoming_extend_data_srtp_zero_overrides_zrtc_config_srtp_one() {
        let tok_offer = URL_SAFE_NO_PAD.encode([33u8; 115]);
        let raw_key = "ExplicitMasterKey16Salt14Bytes";
        let offer = json!({
            "rtpAddress": "9.9.9.9:4200",
            "session": tok_offer,
            "zrtc_config": json!({"srtpMode": 1, "srtpKey": raw_key}).to_string(),
            "extendData": json!({"callType": 0, "platform": 1, "packetMode": 2, "srtpMode": 0}).to_string(),
        });
        let (mode, src) = mobile_srtp_mode_with_source(&offer);
        assert_eq!(mode, Some(0));
        assert_eq!(src, "extendData.srtpMode");

        let mobile = incoming_mobile(&offer, &RelayInfo::default());
        assert!(mobile.is_mobile);
        assert!(mobile.srtp_key.is_none());
        assert!(!mobile.srtp_fallback_plain);
        let mob_ext: Value = serde_json::from_str(&mobile_extend_with(&mobile, false, true, &offer, &ExtendOptions::default())).unwrap();
        assert_eq!(mob_ext["platform"], 1);
        assert_eq!(mob_ext["packetMode"], 2);
        assert_eq!(mob_ext["srtpMode"], 0);
        assert_eq!(mob_ext["callType"], 0);
        assert!(mob_ext.get("video").is_none());
        assert!(mob_ext.get("supportHevcDecode").is_none());
        assert!(mob_ext.get("negoVidQual").is_none());

        // PC path stays unchanged.
        let pc = incoming(&offer, &RelayInfo::default());
        assert!(!pc.is_mobile);
        assert_eq!(pc.srtp_key.as_deref(), Some(raw_key.as_bytes()));
        let pc_ext: Value = serde_json::from_str(&native_extend(&pc, false, true, &offer)).unwrap();
        assert_eq!(pc_ext["platform"], 2);
        assert_eq!(pc_ext["srtpMode"], 1);
    }

    #[test]
    fn mobile_incoming_real_srtp_offer_keeps_srtp_and_arms_fallback_for_audio_and_video() {
        let tok_offer = URL_SAFE_NO_PAD.encode([44u8; 115]);
        let raw_key = "ExplicitMasterKey16Salt14Bytes";
        let offer = json!({
            "rtpAddress": "9.9.9.9:4200",
            "session": tok_offer,
            "zrtc_config": json!({"srtpMode": 1, "srtpKey": raw_key}).to_string(),
            "extendData": json!({"callType": 1, "platform": 1, "packetMode": 2, "srtpMode": 1, "negoVidQual": 1}).to_string(),
        });
        let (mode, src) = mobile_srtp_mode_with_source(&offer);
        assert_eq!(mode, Some(1));
        assert_eq!(src, "extendData.srtpMode");

        let mobile = incoming_mobile(&offer, &RelayInfo::default());
        assert!(mobile.is_mobile);
        assert!(mobile.srtp_fallback_plain);
        assert_eq!(mobile.srtp_key.as_deref(), Some(raw_key.as_bytes()));

        let mob_ext: Value = serde_json::from_str(&mobile_extend_with(&mobile, true, true, &offer, &ExtendOptions::default())).unwrap();
        assert_eq!(mob_ext["platform"], 1);
        assert_eq!(mob_ext["packetMode"], 2);
        assert_eq!(mob_ext["srtpMode"], 1);
        assert_eq!(mob_ext["callType"], 1);
        assert_eq!(mob_ext["negoVidQual"], 1);
        assert_eq!(mob_ext["supportHevcDecode"], 0);
        assert_eq!(mob_ext["video"]["codec"][0]["payload"], 97);

        let mob_voice: Value = serde_json::from_str(&mobile_extend_with(&mobile, false, true, &offer, &ExtendOptions::default())).unwrap();
        assert_eq!(mob_voice["callType"], 0);
        assert!(mob_voice.get("video").is_none());
        assert!(mob_voice.get("supportHevcDecode").is_none());
        assert!(mob_voice.get("negoVidQual").is_none());
    }

    #[test]
    fn mobile_incoming_extend_data_srtp_one_overrides_zrtc_config_srtp_zero_with_fallback() {
        let tok_offer = URL_SAFE_NO_PAD.encode([33u8; 115]);
        let raw_key = "ExplicitMasterKey16Salt14Bytes";

        let offer = json!({
            "rtpAddress": "9.9.9.9:4200",
            "session": tok_offer,
            "zrtc_config": json!({"srtpMode": 0, "srtpKey": raw_key}).to_string(),
            "extendData": json!({"callType": 0, "platform": 1, "packetMode": 2, "srtpMode": 1}).to_string(),
        });
        assert_eq!(
            mobile_srtp_mode_with_source(&offer),
            (Some(1), "extendData.srtpMode".to_string())
        );

        let mobile = incoming_mobile(&offer, &RelayInfo::default());
        assert!(mobile.is_mobile);
        assert_eq!(mobile.srtp_key.as_deref(), Some(raw_key.as_bytes()));
        assert!(mobile.srtp_fallback_plain);

        let mob_ext: Value = serde_json::from_str(&mobile_extend_with(
            &mobile,
            false,
            true,
            &offer,
            &ExtendOptions::default(),
        ))
        .unwrap();
        assert_eq!(mob_ext["srtpMode"], 1);

        let offer_zrtc_only = json!({
            "rtpAddress": "9.9.9.9:4200",
            "session": tok_offer,
            "zrtc_config": json!({"srtpMode": 0, "srtpKey": raw_key}).to_string(),
            "extendData": json!({"callType": 0, "platform": 1, "packetMode": 2}).to_string(),
        });
        assert_eq!(
            mobile_srtp_mode_with_source(&offer_zrtc_only),
            (Some(0), "zrtc_config.srtpMode".to_string())
        );

        let mobile_zrtc_only = incoming_mobile(&offer_zrtc_only, &RelayInfo::default());
        assert!(mobile_zrtc_only.srtp_key.is_none());
        assert!(!mobile_zrtc_only.srtp_fallback_plain);
    }
}
