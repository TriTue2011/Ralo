//! Python-compatible private device configuration; this module never opens sources.
use std::{path::{Path,PathBuf},sync::Mutex};
use serde_json::{Value,json};

pub fn defaults()->Value {json!({"mic_url":"","mic_format":"auto","camera_url":"","speaker_url":"","echo_guard":false,
    "mic_gain":0,"speaker_gain":0,"echo_delay_min_ms":null,"echo_delay_max_ms":null,"echo_ratio":null,
    "video":{"width":1280,"height":720,"fps":24,"bitrate_kbps":2500},"auto_mic":true,"auto_video_on_request":false,"auto_video_delay":0,
    "auto_answer":false,"auto_answer_delay":2,"auto_answer_scope":"all","auto_answer_allowlist":[]})}
pub fn defaults_personal()->Value {json!({"mic_url":"browser","mic_format":"auto","camera_url":"browser","speaker_url":"","echo_guard":false,
    "mic_gain":0,"speaker_gain":0,"echo_delay_min_ms":null,"echo_delay_max_ms":null,"echo_ratio":null,
    "video":{"width":1280,"height":720,"fps":24,"bitrate_kbps":2500},"auto_mic":false,"auto_video_on_request":false,"auto_video_delay":0,
    "auto_answer":false,"auto_answer_delay":2,"auto_answer_scope":"all","auto_answer_allowlist":[]})}
pub fn number(value:&Value)->Option<f64> {value.as_f64().or_else(||value.as_str()?.parse().ok()).filter(|n|n.is_finite())}
pub fn valid_source(raw:&str,speaker:bool)->bool {
    if raw.is_empty(){return true;}
    if !speaker&&(raw=="test"||raw=="browser"||(raw.starts_with('/')&&!raw.contains("..")&&!raw.contains(['\n','\r','\0']))){return true;}
    if raw.chars().any(char::is_whitespace)||raw.contains('\0'){return false;}
    reqwest::Url::parse(raw).ok().is_some_and(|u|u.host_str().is_some()&&if speaker{matches!(u.scheme(),"http"|"https")}else{matches!(u.scheme(),"http"|"https"|"rtsp"|"rtsps"|"rtmp"|"rtmps")})
}
pub fn valid_source_personal(raw:&str,speaker:bool)->bool {
    if raw.is_empty(){return true;}
    if !speaker&&raw=="browser"{return true;}
    if raw.chars().any(char::is_whitespace)||raw.contains('\0'){return false;}
    reqwest::Url::parse(raw).ok().is_some_and(|u|u.host_str().is_some()&&if speaker{matches!(u.scheme(),"http"|"https")}else{matches!(u.scheme(),"http"|"https"|"rtsp"|"rtsps"|"rtmp"|"rtmps")})
}
pub fn mask_url(raw:&str)->String {
    let mut result=raw.to_owned();
    if let Some(start)=result.find("://").map(|n|n+3) {
        let end=result[start..].find(['/', '?', '#']).map_or(result.len(),|n|start+n);
        if let Some(at)=result[start..end].rfind('@').map(|n|n+start) {
            if let Some(colon)=result[start..at].find(':').map(|n|n+start){result.replace_range(colon+1..at,"***");}
        }
    }
    if let Some(q)=result.find('?') {
        let suffix=result[q+1..].split('&').map(|part|{
            if let Some((name,_))=part.split_once('=') {
                let decoded=percent_encoding::percent_decode_str(name).decode_utf8_lossy().to_lowercase();
                if matches!(decoded.as_str(),"k"|"key"|"token"|"access_token"|"auth"|"pass"|"password"|"pwd"|"secret"){return format!("{name}=***");}
            }part.to_owned()
        }).collect::<Vec<_>>().join("&");result.truncate(q+1);result.push_str(&suffix);
    }result
}
pub fn preferred_url<'a>(device: &'a Value, kind: &str) -> Option<&'a str> {
    if kind == "camera" {
        device["sub_url"]
            .as_str()
            .filter(|s| !s.is_empty())
            .or_else(|| device["url"].as_str().filter(|s| !s.is_empty()))
    } else {
        device["url"].as_str().filter(|s| !s.is_empty())
    }
}
pub fn select_camera_url(settings: &Value) -> Option<&str> {
    let main = settings["camera_url"].as_str().map(str::trim).unwrap_or("");
    if main.eq_ignore_ascii_case("off") {
        return None;
    }
    if main == "browser" {
        return Some("browser");
    }
    if let Some(sub) = settings["camera_sub_url"]
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case("off"))
    {
        return Some(sub);
    }
    if !main.is_empty() {
        Some(main)
    } else {
        None
    }
}
pub fn public(mut data:Value)->Value {
    for key in ["mic_url","camera_url","speaker_url"]{data[key]=json!(mask_url(data[key].as_str().unwrap_or("")));}
    if data.get("camera_sub_url").is_some() {
        data["camera_sub_url"]=json!(mask_url(data["camera_sub_url"].as_str().unwrap_or("")));
    }
    data
}
pub fn merge(data:&mut Value,patch:&Value)->Result<(),String> {
    merge_mode(data, patch, false)
}
pub fn merge_mode(data:&mut Value,patch:&Value,personal:bool)->Result<(),String> {
    if !patch.is_object(){return Err("thieu noi dung".into());}
    for key in ["mic_url","camera_url","speaker_url"] {
        if let Some(val)=patch.get(key) {
            let val=if val.is_null(){""}else{val.as_str().ok_or_else(||format!("{key} phai la chuoi"))?}.trim();
            if val.contains("***@")||val.contains("=***"){continue;}
            let valid = if personal { valid_source_personal(val, key=="speaker_url") } else { valid_source(val, key=="speaker_url") };
            if !valid {return Err(if key=="speaker_url"{"speaker_url phai la URL http(s)".into()}else{format!("{key} khong hop le")});}
            if key=="camera_url" && patch.get("camera_sub_url").is_none() && (val.is_empty() || data["camera_url"].as_str().unwrap_or("") != val) {
                if let Some(obj) = data.as_object_mut() { obj.remove("camera_sub_url"); }
            }
            data[key]=json!(val);
        }
    }
    if let Some(val)=patch.get("camera_sub_url") {
        let val=if val.is_null(){""}else{val.as_str().ok_or("camera_sub_url phai la chuoi")?}.trim();
        if val.is_empty() {
            if let Some(obj) = data.as_object_mut() { obj.remove("camera_sub_url"); }
        } else if !val.contains("***@") && !val.contains("=***") {
            let valid = if personal { valid_source_personal(val, false) } else { valid_source(val, false) };
            if !valid { return Err("camera_sub_url khong hop le".into()); }
            data["camera_sub_url"]=json!(val);
        }
    }
    for key in ["echo_guard","auto_mic","auto_video_on_request","auto_answer"] {
        if let Some(val)=patch.get(key){if !val.is_boolean(){return Err(format!("{key} phai la bool"));}data[key]=val.clone();}
    }
    if let Some(val)=patch.get("auto_answer_delay") {
        let n=number(val).ok_or_else(||"auto_answer_delay phai la so".to_owned())?;
        data["auto_answer_delay"]=json!(n.round_ties_even().clamp(0.0,60.0) as u64);
    }
    if let Some(val)=patch.get("auto_answer_scope") {
        if !matches!(val.as_str(),Some("all"|"contacts"|"selected")){return Err("auto_answer_scope khong hop le".into());}
        data["auto_answer_scope"]=val.clone();
    }
    if let Some(val)=patch.get("auto_answer_allowlist") {
        let Some(arr)=val.as_array() else {return Err("auto_answer_allowlist khong hop le".into());};
        let mut out:Vec<Value>=Vec::new();
        for item in arr {
            let Some(raw)=item.as_str() else {return Err("auto_answer_allowlist khong hop le".into());};
            let trimmed=raw.trim();
            if trimmed.is_empty() || trimmed.len()>64 || trimmed.chars().any(char::is_whitespace) || trimmed.contains('\0') {
                return Err("auto_answer_allowlist khong hop le".into());
            }
            if out.len()<200 && !out.iter().any(|v|v.as_str()==Some(trimmed)) {
                out.push(json!(trimmed));
            }
        }
        data["auto_answer_allowlist"]=Value::Array(out);
    }
    if let Some(val)=patch.get("mic_format") {
        if !matches!(val.as_str(),Some("auto"|"s16le16k")){return Err("mic_format khong hop le".into());}data["mic_format"]=val.clone();
    }
    for key in ["mic_gain","speaker_gain","auto_video_delay"] {
        if let Some(val)=patch.get(key) {
            let n=number(val).ok_or_else(||format!("{key} phai la so"))?;
            data[key]=json!(n.round_ties_even().clamp(0.0,if key=="auto_video_delay"{120.0}else{300.0}) as u64);
        }
    }
    if patch.get("echo_delay_min_ms").is_some()||patch.get("echo_delay_max_ms").is_some() {
        let lo=patch.get("echo_delay_min_ms").unwrap_or(&data["echo_delay_min_ms"]);
        let hi=patch.get("echo_delay_max_ms").unwrap_or(&data["echo_delay_max_ms"]);
        if (lo.is_null()||lo=="")&&(hi.is_null()||hi==""){data["echo_delay_min_ms"]=Value::Null;data["echo_delay_max_ms"]=Value::Null;}
        else{
            let (lo,hi)=number(lo).zip(number(hi)).ok_or("echo_delay_min_ms / echo_delay_max_ms khong hop le")?;
            let (lo,hi)=(lo.round_ties_even(),hi.round_ties_even());
            if lo<0.0||hi>3000.0||lo>hi||(lo==hi&&lo!=0.0){return Err("echo_delay_min_ms / echo_delay_max_ms khong hop le".into());}
            data["echo_delay_min_ms"]=json!(lo as u64);data["echo_delay_max_ms"]=json!(hi as u64);
        }
    }
    if let Some(val)=patch.get("echo_ratio") {
        if val.is_null()||val==""{data["echo_ratio"]=Value::Null;}
        else{let n=number(val).filter(|n|(0.5..=10.0).contains(n)).ok_or("echo_ratio phai la so tu 0.5 den 10.0")?;data["echo_ratio"]=json!((n*100.0).round_ties_even()/100.0);}
    }
    if let Some(video)=patch.get("video").filter(|v|v.is_object()) {
        for (key,lo,hi) in [("width",160,1280),("height",120,720),("fps",5,30),("bitrate_kbps",50,2500)] {
            if let Some(val)=video.get(key){let n=number(val).ok_or_else(||format!("video.{key} khong hop le"))?;data["video"][key]=json!((n as i64).clamp(lo,hi));}
        }
    }Ok(())
}
fn is_legacy_default_video(video: &Value) -> bool {
    let Some(obj) = video.as_object() else { return false; };
    let eq_i64 = |key: &str, expected: i64| {
        obj.get(key)
            .and_then(number)
            .is_some_and(|n| n.fract() == 0.0 && (n as i64) == expected)
    };
    let is_360p_legacy = eq_i64("width", 640)
        && eq_i64("height", 360)
        && eq_i64("fps", 15)
        && eq_i64("bitrate_kbps", 300);
    let is_720p_legacy = eq_i64("width", 1280)
        && eq_i64("height", 720)
        && eq_i64("fps", 24)
        && eq_i64("bitrate_kbps", 900);
    is_360p_legacy || is_720p_legacy
}
pub struct Devices {path:PathBuf,sets:Mutex<Value>,ha_path:PathBuf,ha:Mutex<Value>,pub personal_mode:bool}
impl Devices {
    pub fn open(dir:&Path)->Self {
        Self::open_mode(dir, false)
    }
    pub fn open_mode(dir:&Path, personal_mode:bool)->Self {
        let path=dir.join("devices.json");
        let initial_def = if personal_mode { defaults_personal() } else { defaults() };
        let mut sets=json!({"version":2,"web":initial_def.clone(),"pc":initial_def});
        if let Some(raw)=std::fs::read(&path).ok().and_then(|v|serde_json::from_slice::<Value>(&v).ok()).filter(Value::is_object) {
            for client in ["web","pc"] {
                let patch=if raw["version"]==2{&raw[client]}else{&raw};
                // A malformed individual field must not discard the other legacy settings.
                if let Some(obj)=patch.as_object(){
                    for (key,val) in obj {
                        if matches!(key.as_str(),"echo_delay_min_ms"|"echo_delay_max_ms"|"camera_sub_url"){continue;}
                        if key == "video" && is_legacy_default_video(val) { continue; }
                        let mut one=json!({});
                        one[key]=val.clone();
                        let _=merge_mode(&mut sets[client],&one,personal_mode);
                    }
                    if let Some(val)=obj.get("camera_sub_url") {
                        let mut one=json!({});
                        one["camera_sub_url"]=val.clone();
                        let _=merge_mode(&mut sets[client],&one,personal_mode);
                    }
                    let mut window=json!({});
                    for key in ["echo_delay_min_ms","echo_delay_max_ms"]{
                        if let Some(value)=obj.get(key){window[key]=value.clone();}
                    }
                    let _=merge_mode(&mut sets[client],&window,personal_mode);
                }
            }
        }
        let ha_path=dir.join("ha_devices.json");
        let ha=if personal_mode {
            json!({"mic":[],"speaker":[],"camera":[]})
        } else {
            std::fs::read(&ha_path).ok().and_then(|v|serde_json::from_slice::<Value>(&v).ok()).map(|v|filter_catalog(&v)).unwrap_or_else(||json!({"mic":[],"speaker":[],"camera":[]}))
        };
        Self {path,sets:Mutex::new(sets),ha_path,ha:Mutex::new(ha),personal_mode}
    }
    pub fn which<'a>(active:&'a str,client:Option<&'a str>)->Result<&'a str,&'static str>{
        let client=client.filter(|v|!v.is_empty()).unwrap_or(active);
        if matches!(client,"web"|"pc"){Ok(client)}else{Err("client phai la web hoac pc")}
    }
    pub fn get(&self,client:&str)->Value {self.sets.lock().unwrap()[client].clone()}
    pub fn public_all(&self,active:&str)->Value {json!({"active":active,"web":public(self.get("web")),"pc":public(self.get("pc"))})}
    pub fn update(&self,client:&str,patch:&Value)->Result<Value,String> {
        let mut sets=self.sets.lock().unwrap();let mut next=sets.clone();merge_mode(&mut next[client],patch,self.personal_mode)?;
        crate::storage::write_private_atomic(&self.path,&serde_json::to_vec(&next).unwrap()).map_err(|_|"khong_luu_duoc_thiet_bi")?;
        *sets=next;Ok(public(sets[client].clone()))
    }
    pub fn replace_ha(&self,body:&Value)->Result<usize,&'static str> {
        if self.personal_mode { return Err("che_do_may_ca_nhan_khong_dung_ha"); }
        if !body.is_object(){return Err("thieu noi dung");}
        if ["mic","speaker","camera"].iter().any(|k|body.get(*k).is_some_and(|v|!v.is_null()&&!v.is_array())){return Err("danh_sach_thiet_bi_khong_hop_le");}
        let mut ha=self.ha.lock().unwrap();let next=filter_catalog(body);
        crate::storage::write_private_atomic(&self.ha_path,&serde_json::to_vec(&next).unwrap()).map_err(|_|"khong_luu_duoc_thiet_bi")?;
        let count=["mic","speaker","camera"].iter().map(|k|next[*k].as_array().unwrap().len()).sum();*ha=next;Ok(count)
    }
    pub fn lookup(&self,kind:&str,id:&str)->Option<Value>{
        if self.personal_mode { return None; }
        self.ha.lock().unwrap()[kind].as_array()?.iter().find(|v|v["id"]==id).cloned()
    }
    pub fn catalog(&self)->Value {
        if self.personal_mode { return json!({"mic":[],"speaker":[],"camera":[]}); }
        let ha=self.ha.lock().unwrap();let mut out=json!({});
        for kind in ["mic","speaker","camera"]{out[kind]=json!(ha[kind].as_array().unwrap().iter().map(|v|json!({"id":v["id"],"name":v["name"]})).collect::<Vec<_>>());}out
    }
}
fn filter_catalog(body:&Value)->Value {
    let mut out=json!({});
    for kind in ["mic","speaker","camera"] {
        let mut items=Vec::<Value>::new();
        for it in body[kind].as_array().into_iter().flatten().take(160) {
            let id=it["id"].as_str().unwrap_or("");let url=it["url"].as_str().unwrap_or("").trim();
            let valid=id.split_once('.').is_some_and(|(domain,name)|!domain.is_empty()&&!name.is_empty()&&domain.bytes().all(|b|b.is_ascii_lowercase()||b==b'_')&&name.bytes().all(|b|b.is_ascii_lowercase()||b.is_ascii_digit()||b==b'_'));
            if !valid||url.is_empty()||url=="test"||!valid_source(url,kind=="speaker")||items.iter().any(|v|v["id"]==id){continue;}
            let name=it["name"].as_str().filter(|s|!s.is_empty()).unwrap_or(id).split_whitespace().collect::<Vec<_>>().join(" ").chars().take(80).collect::<String>();
            let format=it["format"].as_str().filter(|s|matches!(*s,"auto"|"s16le16k")).unwrap_or("auto");
            let sub_url = if kind == "camera" {
                ["sub_url", "substream_url", "sub_stream_url"]
                    .iter()
                    .find_map(|k| it[*k].as_str().map(str::trim).filter(|s| !s.is_empty()))
                    .filter(|s| *s != "test" && valid_source(s, false))
            } else {
                None
            };
            let mut entry = json!({"id":id,"name":name,"url":url,"format":format});
            if let Some(sub) = sub_url { entry["sub_url"] = json!(sub); }
            items.push(entry);if items.len()==80{break;}
        }out[kind]=json!(items);
    }out
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn legacy_migration_isolation_masked_roundtrip_atomic_permissions_and_catalog() {
        let root=crate::test_support::Fixture::new();
        crate::storage::write_private_atomic(&root.0.join("devices.json"),br#"{"mic_url":"http://user:synthetic-pass@127.0.0.1/mic?k=synthetic-key","mic_gain":25,"echo_delay_min_ms":300,"echo_delay_max_ms":750}"#).unwrap();
        let devices=Devices::open(&root.0);assert_eq!(devices.get("pc"),devices.get("web"));
        assert_eq!(devices.get("pc")["echo_delay_min_ms"],300);assert_eq!(devices.get("pc")["echo_delay_max_ms"],750);
        let masked=public(devices.get("pc"));assert!(!masked.to_string().contains("synthetic-"));
        devices.update("pc",&masked).unwrap();assert!(devices.get("pc")["mic_url"].as_str().unwrap().contains("synthetic-key"));
        devices.update("pc",&json!({"mic_gain":999,"video":{"fps":2}})).unwrap();assert_eq!(devices.get("pc")["mic_gain"],300);assert_eq!(devices.get("pc")["video"]["fps"],5);assert_eq!(devices.get("web")["mic_gain"],25);
        let before=devices.get("pc");assert!(devices.update("pc",&json!({"mic_gain":4,"camera_url":"bad"})).is_err());assert_eq!(devices.get("pc"),before);
        assert_eq!(devices.replace_ha(&json!({"mic":[{"id":"sensor.fake","name":"  Fake  mic ","url":"http://127.0.0.1/mic?token=synthetic-token"},{"id":"sensor.fake","url":"http://127.0.0.1/other"},{"id":"bad","url":"file:///secret"}]})).unwrap(),1);
        assert_eq!(devices.catalog()["mic"][0],json!({"id":"sensor.fake","name":"Fake mic"}));assert!(!devices.catalog().to_string().contains("synthetic-token"));
        let restarted=Devices::open(&root.0);assert_eq!(restarted.get("pc"),before);assert!(restarted.lookup("mic","sensor.fake").is_some());
        use std::os::unix::fs::PermissionsExt;
        for file in ["devices.json","ha_devices.json"]{assert_eq!(std::fs::metadata(root.0.join(file)).unwrap().permissions().mode()&0o777,0o600);}
    }

    #[test]
    fn personal_mode_devices_behavior() {
        let root = crate::test_support::Fixture::new();
        let devices = Devices::open_mode(&root.0, true);
        assert!(devices.personal_mode);

        let pc = devices.get("pc");
        assert_eq!(pc["mic_url"], "browser");
        assert_eq!(pc["camera_url"], "browser");
        assert_eq!(pc["auto_mic"], false);
        assert_eq!(pc["auto_video_on_request"], false);
        assert_eq!(
            pc["video"],
            json!({"width":1280,"height":720,"fps":24,"bitrate_kbps":2500})
        );

        assert_eq!(devices.catalog(), json!({"mic":[],"speaker":[],"camera":[]}));
        assert!(devices.replace_ha(&json!({"mic":[]})).is_err());
        assert!(devices.lookup("mic", "sensor.fake").is_none());

        assert!(devices.update("pc", &json!({"mic_url":"browser"})).is_ok());
        assert!(devices.update("pc", &json!({"mic_url":"http://127.0.0.1:8080/audio"})).is_ok());
        assert!(devices.update("pc", &json!({"mic_url":"/dev/audio"})).is_err());
        assert!(devices.update("pc", &json!({"mic_url":"test"})).is_err());
    }

    #[test]
    fn mask_url_stops_authority_scan_at_query_or_fragment() {
        assert_eq!(
            mask_url("http://192.168.1.5:8080?user=a@b.com"),
            "http://192.168.1.5:8080?user=a@b.com"
        );
        assert_eq!(
            mask_url("http://user:pass@192.168.1.5?email=a@b.com"),
            "http://user:***@192.168.1.5?email=a@b.com"
        );
        assert_eq!(
            mask_url("http://192.168.1.5:8080#a@b"),
            "http://192.168.1.5:8080#a@b"
        );
    }

    #[test]
    fn ha_camera_substream_stored_privately_and_preferred() {
        let root = crate::test_support::Fixture::new();
        let devices = Devices::open(&root.0);
        assert_eq!(
            devices
                .replace_ha(&json!({
                    "camera": [
                        {
                            "id": "camera.front_sub",
                            "name": "Front Cam",
                            "url": "rtsp://127.0.0.1:8554/main",
                            "sub_url": "rtsp://127.0.0.1:8554/sub"
                        },
                        {
                            "id": "camera.alt_substream",
                            "name": "Alt Cam",
                            "url": "rtsp://127.0.0.1:8554/alt_main",
                            "substream_url": "rtsp://127.0.0.1:8554/alt_sub"
                        },
                        {
                            "id": "camera.bad_sub",
                            "name": "Bad Sub",
                            "url": "rtsp://127.0.0.1:8554/only_main",
                            "sub_url": "ftp://127.0.0.1/sub"
                        },
                        {
                            "id": "camera.no_sub",
                            "name": "Plain Cam",
                            "url": "rtsp://127.0.0.1:8554/plain"
                        }
                    ],
                    "mic": [
                        {
                            "id": "sensor.mic_one",
                            "name": "Mic One",
                            "url": "http://127.0.0.1:8080/mic",
                            "sub_url": "http://127.0.0.1:8080/ignored"
                        }
                    ]
                }))
                .unwrap(),
            5
        );

        let catalog = devices.catalog();
        assert_eq!(
            catalog["camera"][0],
            json!({"id": "camera.front_sub", "name": "Front Cam"})
        );
        assert!(!catalog.to_string().contains("rtsp://"));
        assert!(!catalog.to_string().contains("sub_url"));

        let dev_sub = devices.lookup("camera", "camera.front_sub").unwrap();
        assert_eq!(dev_sub["sub_url"], "rtsp://127.0.0.1:8554/sub");
        assert_eq!(
            preferred_url(&dev_sub, "camera"),
            Some("rtsp://127.0.0.1:8554/sub")
        );

        let dev_alt = devices.lookup("camera", "camera.alt_substream").unwrap();
        assert_eq!(
            preferred_url(&dev_alt, "camera"),
            Some("rtsp://127.0.0.1:8554/alt_sub")
        );

        let dev_bad = devices.lookup("camera", "camera.bad_sub").unwrap();
        assert!(dev_bad.get("sub_url").is_none());
        assert_eq!(
            preferred_url(&dev_bad, "camera"),
            Some("rtsp://127.0.0.1:8554/only_main")
        );

        let dev_plain = devices.lookup("camera", "camera.no_sub").unwrap();
        assert!(dev_plain.get("sub_url").is_none());
        assert_eq!(
            preferred_url(&dev_plain, "camera"),
            Some("rtsp://127.0.0.1:8554/plain")
        );

        let mic = devices.lookup("mic", "sensor.mic_one").unwrap();
        assert!(mic.get("sub_url").is_none());
        assert_eq!(
            preferred_url(&mic, "mic"),
            Some("http://127.0.0.1:8080/mic")
        );

        let restarted = Devices::open(&root.0);
        let reloaded = restarted.lookup("camera", "camera.front_sub").unwrap();
        assert_eq!(
            preferred_url(&reloaded, "camera"),
            Some("rtsp://127.0.0.1:8554/sub")
        );
    }

    #[test]
    fn camera_sub_url_saved_masked_roundtrip_preferred_and_cleared() {
        let root = crate::test_support::Fixture::new();
        let devices = Devices::open(&root.0);

        let updated = devices
            .update(
                "pc",
                &json!({
                    "camera_url": "rtsp://user:synthetic-main@127.0.0.1:8554/main?token=synthetic-m",
                    "camera_sub_url": "rtsp://user:synthetic-sub@127.0.0.1:8554/sub?token=synthetic-s"
                }),
            )
            .unwrap();
        assert!(!updated.to_string().contains("synthetic-main"));
        assert!(!updated.to_string().contains("synthetic-sub"));
        assert!(!updated.to_string().contains("synthetic-m"));
        assert!(!updated.to_string().contains("synthetic-s"));
        assert_eq!(
            updated["camera_sub_url"],
            "rtsp://user:***@127.0.0.1:8554/sub?token=***"
        );

        let pc = devices.get("pc");
        assert_eq!(
            select_camera_url(&pc),
            Some("rtsp://user:synthetic-sub@127.0.0.1:8554/sub?token=synthetic-s")
        );

        devices.update("pc", &updated).unwrap();
        assert_eq!(
            devices.get("pc")["camera_sub_url"],
            "rtsp://user:synthetic-sub@127.0.0.1:8554/sub?token=synthetic-s"
        );

        let restarted = Devices::open(&root.0);
        assert_eq!(
            restarted.get("pc")["camera_sub_url"],
            "rtsp://user:synthetic-sub@127.0.0.1:8554/sub?token=synthetic-s"
        );

        assert!(devices.update("pc", &json!({"camera_sub_url": 123})).is_err());
        assert!(devices.update("pc", &json!({"camera_sub_url": "bad"})).is_err());
        assert_eq!(
            devices.get("pc")["camera_sub_url"],
            "rtsp://user:synthetic-sub@127.0.0.1:8554/sub?token=synthetic-s"
        );

        // Changing camera_url to another camera clears stale camera_sub_url.
        devices
            .update("pc", &json!({"camera_url": "rtsp://127.0.0.1:8554/other"}))
            .unwrap();
        assert!(devices.get("pc").get("camera_sub_url").is_none());
        assert_eq!(
            select_camera_url(&devices.get("pc")),
            Some("rtsp://127.0.0.1:8554/other")
        );

        // Re-set substream, then clear camera_url with "".
        devices
            .update(
                "pc",
                &json!({
                    "camera_url": "rtsp://127.0.0.1:8554/cam1",
                    "camera_sub_url": "rtsp://127.0.0.1:8554/cam1_sub"
                }),
            )
            .unwrap();
        assert_eq!(
            select_camera_url(&devices.get("pc")),
            Some("rtsp://127.0.0.1:8554/cam1_sub")
        );
        devices.update("pc", &json!({"camera_url": ""})).unwrap();
        assert!(devices.get("pc").get("camera_sub_url").is_none());
        assert_eq!(select_camera_url(&devices.get("pc")), None);

        // Never overrides "browser" or "off".
        assert_eq!(
            select_camera_url(&json!({
                "camera_url": "browser",
                "camera_sub_url": "rtsp://127.0.0.1:8554/sub"
            })),
            Some("browser")
        );
        assert_eq!(
            select_camera_url(&json!({
                "camera_url": "off",
                "camera_sub_url": "rtsp://127.0.0.1:8554/sub"
            })),
            None
        );
    }

    #[test]
    fn legacy_default_video_migrates_in_memory_without_rewriting_file() {
        let root = crate::test_support::Fixture::new();
        let path = root.0.join("devices.json");
        let raw = br#"{"version":2,"web":{"video":{"width":640,"height":360,"fps":15,"bitrate_kbps":300}},"pc":{"video":{"width":640,"height":360,"fps":15,"bitrate_kbps":300}}}"#;
        crate::storage::write_private_atomic(&path, raw).unwrap();
        let before_bytes = std::fs::read(&path).unwrap();

        let devices = Devices::open(&root.0);
        let expected = json!({"width":1280,"height":720,"fps":24,"bitrate_kbps":2500});
        assert_eq!(devices.get("pc")["video"], expected);
        assert_eq!(devices.get("web")["video"], expected);

        let after_bytes = std::fs::read(&path).unwrap();
        assert_eq!(after_bytes, before_bytes);

        let root_720 = crate::test_support::Fixture::new();
        let path_720 = root_720.0.join("devices.json");
        let raw_720 = br#"{"version":2,"web":{"video":{"width":1280,"height":720,"fps":24,"bitrate_kbps":900}},"pc":{"video":{"width":1280,"height":720,"fps":24,"bitrate_kbps":1200}}}"#;
        crate::storage::write_private_atomic(&path_720, raw_720).unwrap();
        let before_720 = std::fs::read(&path_720).unwrap();

        let devices_720 = Devices::open(&root_720.0);
        assert_eq!(devices_720.get("web")["video"], expected);
        assert_eq!(
            devices_720.get("pc")["video"],
            json!({"width":1280,"height":720,"fps":24,"bitrate_kbps":1200})
        );
        assert_eq!(std::fs::read(&path_720).unwrap(), before_720);
    }

    #[test]
    fn custom_video_settings_preserved_and_bitrate_clamped_to_2500() {
        let root = crate::test_support::Fixture::new();
        let path = root.0.join("devices.json");
        let raw = br#"{"version":2,"web":{"video":{"width":640,"height":360,"fps":15,"bitrate_kbps":300}},"pc":{"video":{"width":640,"height":360,"fps":15,"bitrate_kbps":400}}}"#;
        crate::storage::write_private_atomic(&path, raw).unwrap();

        let devices = Devices::open(&root.0);
        assert_eq!(
            devices.get("pc")["video"],
            json!({"width":640,"height":360,"fps":15,"bitrate_kbps":400})
        );
        assert_eq!(
            devices.get("web")["video"],
            json!({"width":1280,"height":720,"fps":24,"bitrate_kbps":2500})
        );

        devices
            .update("pc", &json!({"video":{"bitrate_kbps":2500}}))
            .unwrap();
        assert_eq!(devices.get("pc")["video"]["bitrate_kbps"], 2500);

        devices
            .update("pc", &json!({"video":{"bitrate_kbps":3000}}))
            .unwrap();
        assert_eq!(devices.get("pc")["video"]["bitrate_kbps"], 2500);

        devices
            .update("pc", &json!({"video":{"bitrate_kbps":10}}))
            .unwrap();
        assert_eq!(devices.get("pc")["video"]["bitrate_kbps"], 50);
    }

    #[test]
    fn auto_answer_defaults_validation_and_legacy_reload() {
        let root = crate::test_support::Fixture::new();
        let legacy_path = root.0.join("devices.json");
        crate::storage::write_private_atomic(
            &legacy_path,
            br#"{"version":2,"pc":{"mic_gain":33},"web":{"mic_gain":11}}"#,
        )
        .unwrap();
        let devices = Devices::open(&root.0);
        for client in ["pc", "web"] {
            let d = devices.get(client);
            assert_eq!(d["auto_answer"], false);
            assert_eq!(d["auto_answer_delay"], 2);
            assert_eq!(d["auto_answer_scope"], "all");
            assert_eq!(d["auto_answer_allowlist"], json!([]));
        }
        assert_eq!(devices.get("pc")["mic_gain"], 33);
        assert_eq!(devices.get("web")["mic_gain"], 11);

        let personal_root = crate::test_support::Fixture::new();
        let personal = Devices::open_mode(&personal_root.0, true);
        assert_eq!(personal.get("pc")["auto_answer"], false);
        assert_eq!(personal.get("pc")["auto_answer_delay"], 2);
        assert_eq!(personal.get("pc")["auto_answer_scope"], "all");
        assert_eq!(personal.get("pc")["auto_answer_allowlist"], json!([]));

        devices
            .update(
                "pc",
                &json!({
                    "auto_answer": true,
                    "auto_answer_delay": 999,
                    "auto_answer_scope": "selected",
                    "auto_answer_allowlist": [" 111 ", "222", "111", "333"]
                }),
            )
            .unwrap();
        let pc = devices.get("pc");
        assert_eq!(pc["auto_answer"], true);
        assert_eq!(pc["auto_answer_delay"], 60);
        assert_eq!(pc["auto_answer_scope"], "selected");
        assert_eq!(pc["auto_answer_allowlist"], json!(["111", "222", "333"]));
        assert_eq!(devices.get("web")["auto_answer"], false);

        devices
            .update("pc", &json!({"auto_answer_delay": -5}))
            .unwrap();
        assert_eq!(devices.get("pc")["auto_answer_delay"], 0);

        let before = devices.get("pc");
        assert!(devices.update("pc", &json!({"auto_answer": "yes"})).is_err());
        assert!(devices.update("pc", &json!({"auto_answer_delay": "bad"})).is_err());
        assert!(devices.update("pc", &json!({"auto_answer_scope": "friends"})).is_err());
        assert!(devices.update("pc", &json!({"auto_answer_allowlist": "111"})).is_err());
        assert!(devices.update("pc", &json!({"auto_answer_allowlist": [123]})).is_err());
        assert!(devices.update("pc", &json!({"auto_answer_allowlist": ["   "]})).is_err());
        assert!(devices.update("pc", &json!({"auto_answer_allowlist": ["a b"]})).is_err());
        assert!(devices.update("pc", &json!({"auto_answer_allowlist": ["a\0b"]})).is_err());
        let too_long = "x".repeat(65);
        assert!(devices.update("pc", &json!({"auto_answer_allowlist": [too_long]})).is_err());
        assert_eq!(devices.get("pc"), before);

        let many: Vec<String> = (0..250).map(|i| format!("u{i}")).collect();
        devices
            .update("pc", &json!({"auto_answer_allowlist": many}))
            .unwrap();
        assert_eq!(devices.get("pc")["auto_answer_allowlist"].as_array().unwrap().len(), 200);
    }
}
