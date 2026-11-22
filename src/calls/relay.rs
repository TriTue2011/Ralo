//! Relay/allocation parsing only. No socket or DNS is opened in M4a.
use base64::{Engine,engine::general_purpose::{STANDARD,URL_SAFE_NO_PAD}};
use serde_json::{Value,json};
use super::{RelayEndpoint,RelayInfo};

pub fn object(value:&Value)->Option<Value> {
    if value.is_object(){Some(value.clone())}else{value.as_str().and_then(|s|serde_json::from_str::<Value>(s).ok()).filter(Value::is_object)}
}
pub fn layers(root:&Value)->Vec<Value> {
    let mut out=vec![root.clone()];
    for holder in ["params","data","zrtc_config","extendData"] {
        if let Some(value)=object(&root[holder]){out.push(value);}
    }
    for holder in ["params","zrtc_config","extendData"] {
        if let Some(value)=object(&root["data"]).and_then(|v|object(&v[holder])){out.push(value);}
    }
    if let Some(value)=object(&root["params"]).and_then(|v|object(&v["extendData"])) {out.push(value);}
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
            if let Some(relay)=endpoint(&obj["rtpIPv6"],&obj["rtcpIPv6"]){out.push(relay);}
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
fn explicit_key(ls:&[Value])->Option<Vec<u8>> {
    let raw=get(ls,&["srtpKey","srtp_key"]);let raw=raw.as_str()?;
    decode(raw).filter(|v|v.len()==30)
}
pub fn allocation(value:&Value)->Option<RelayInfo> {
    let ls=layers(value);let mut relays=relay_list(&get(&ls,&["servers"]));
    let direct=endpoint(&get(&ls,&["rtpAddress","rtpIP"]),&get(&ls,&["rtcpAddress","rtcpIP"]));
    let primary=direct.or_else(||if relays.is_empty(){None}else{Some(relays.remove(0))})?;
    relays.retain(|r|r!=&primary);
    let session=text(&get(&ls,&["sessId","session"]));let token=text(&get(&ls,&["token"]));
    let key=explicit_key(&ls);
    Some(RelayInfo {rtp_address:primary.rtp_address,rtcp_address:primary.rtcp_address,
        token:if token.is_empty(){session.clone()}else{token},session_id:session,srtp_key:key,backup_relays:relays,
        local_session:u32_id(&get(&ls,&["fromId"])),peer_session:u32_id(&get(&ls,&["toId"])),codec:text(&get(&ls,&["codec"]))})
}
/// Event relay wins. Each backup retains the event's session/role, never an allocation token.
pub fn incoming(value:&Value,allocated:&RelayInfo)->RelayInfo {
    let ls=layers(value);let mut relay=allocation(value).unwrap_or_else(||allocated.clone());
    let session=text(&get(&ls,&["session","sessId"]));
    if !session.is_empty(){relay.session_id=session.clone();relay.token=session;}
    relay.local_session=u32_id(&get(&ls,&["uidTo"])).or(allocated.local_session);
    relay.peer_session=u32_id(&get(&ls,&["uidFrom"])).or(allocated.peer_session);
    relay.srtp_key=allocated.srtp_key.clone().or_else(||explicit_key(&ls)).or_else(||key_from_session(&relay.session_id));
    if get(&ls,&["srtpMode"])==0 {relay.srtp_key=None;}
    for layer in &ls {
        if let Some(results)=layer["serverResult"].as_array(){for result in results.iter().take(32) {
            if !result["rtt"].is_number(){continue;}
            if let Some(addr)=address(&result["rtp"]) {
                if addr.parse::<std::net::SocketAddr>().is_ok_and(|a|a.is_ipv6()){continue;}
                let ep=RelayEndpoint {rtp_address:addr.clone(),rtcp_address:addr};
                if ep.rtp_address!=relay.rtp_address&&!relay.backup_relays.contains(&ep){relay.backup_relays.push(ep);}
            }
        }}
    }
    relay
}
pub fn native_extend(relay:&RelayInfo,video:bool,early:bool,offer:&Value)->String {
    let mut ext=json!({"callType":if video{1}else{0},"fecTP":0,"gccAudio":1,"gccEarlyCall":0,"gccMode":1,"gccSVLR":1,"maxFT":60,
        "newZrtc":1,"p2p":[],"packetMode":2,"platform":2,"sP2P":0,
        "serverAddr":[{"rtcp":relay.rtcp_address,"rtcpIPv6":format!("::FFFF:{}",relay.rtcp_address),"rtp":relay.rtp_address,"rtpIPv6":format!("::FFFF:{}",relay.rtp_address),"tpType":0}],
        "spTcp":1,"srtcp":0,"srtpMode":if relay.srtp_key.is_some(){1}else{0},"supportCallBusy":1,"supportHevcDecode":0,"tpType":0,"video":{"codec":[{"name":"h264","payload":97}]}});
    for layer in layers(offer) {if let Some(flag)=layer.get("negoVidQual"){ext["negoVidQual"]=flag.clone();}}
    if early {ext["numServers"]=json!(0);ext["select2side"]=json!(1);ext["supportCallBusy"]=json!(0);}
    format!("{}{}",ext,if early{"\n"}else{""})
}

pub fn extend(relay:&RelayInfo,profile:&str,video:bool,early:bool,offer:&Value,advertise_key:bool)->String {
    let mut value:Value=serde_json::from_str(&native_extend(relay,video,early,offer)).unwrap();
    if profile=="zca" {
        for key in ["gccAudio","gccMode","gccSVLR","spTcp","supportCallBusy"] {value[key]=json!(0);}
        value["maxFT"]=json!(120);value["packetMode"]=json!(1);value.as_object_mut().unwrap().remove("p2p");
    }else if profile=="pc" {
        for key in ["newZrtc","gccAudio","gccMode","gccSVLR","spTcp","supportCallBusy"] {value[key]=json!(0);}
        value["platform"]=json!(3);value["p2p"]=json!("");value["extraInfo"]=json!({"type":0,"id":0});
        value["select2side"]=json!(0);value["serverResult"]=json!([]);
        let mut servers=vec![relay.rtp_address.clone()];servers.extend(relay.backup_relays.iter().map(|r|r.rtp_address.clone()));
        value["numServers"]=json!(servers.len());value["serverAddr"]=json!(servers);value["video"]=if video{json!({"codec":[{"name":"h264","payload":97}]})}else{json!({"codec":""})};
    }
    if advertise_key {if let Some(key)=&relay.srtp_key {value["srtpKey"]=json!(STANDARD.encode(key));}}
    format!("{}{}",value,if early{"\n"}else{""})
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn nested_allocation_event_session_ids_keys_and_backup_relays_are_preserved() {
        let token=URL_SAFE_NO_PAD.encode([42u8;115]);
        let data=json!({"data":{"params":{"servers":[{"rtpaddr":"127.0.0.1:4200","rtcpaddr":"127.0.0.1:4201"},{"rtpaddr":"127.0.0.1:4300","rtcpaddr":"127.0.0.1:4301"}],"sessId":token,"fromId":"22","toId":23}}});
        let alloc=allocation(&data).unwrap();assert_eq!(alloc.local_session,Some(22));assert_eq!(alloc.peer_session,Some(23));assert!(alloc.srtp_key.is_none());assert_eq!(key_from_session(&token),Some(token.as_bytes()[..30].to_vec()));assert_eq!(alloc.backup_relays.len(),1);
        let offer=json!({"session":URL_SAFE_NO_PAD.encode([13u8;115]),"uidTo":7,"uidFrom":8,"rtpAddress":"127.0.0.1:4400","rtcpAddress":"127.0.0.1:4401",
            "params":json!({"extendData":json!({"srtpMode":0,"negoVidQual":1,"serverResult":[{"rtp":"127.0.0.1:4500","rtt":999,"recv":1},{"rtp":"127.0.0.1:4500","rtt":5}]}).to_string()}).to_string()});
        let event=incoming(&offer,&alloc);assert_eq!(event.rtp_address,"127.0.0.1:4400");assert_eq!((event.local_session,event.peer_session),(Some(7),Some(8)));assert!(event.srtp_key.is_none());assert_eq!(event.backup_relays.len(),1);
        let ext:Value=serde_json::from_str(&native_extend(&event,false,true,&offer)).unwrap();assert_eq!(ext["negoVidQual"],1);assert_eq!(ext["supportCallBusy"],0);
        let debug=format!("{event:?}");for secret in [event.session_id.as_str(),event.rtp_address.as_str(),"4500"]{assert!(!debug.contains(secret));}
        assert!(allocation(&json!({"rtpAddress":"https://evil.invalid/","rtcpAddress":"127.0.0.1:4200"})).is_none());
    }
}
