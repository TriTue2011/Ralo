//! Only services with stateful or structural bodies live here; endpoints stay in data.
use axum::response::Response;
use serde_json::{Value, json};
use super::{bad, id, send, unavailable};
use crate::zalo::chat::Chat;

const SETTINGS: [&str; 13] = ["blockName", "signAdminMsg", "addMemberOnly", "setTopicOnly", "enableMsgHistory", "lockCreatePost", "lockCreatePoll", "joinAppr", "bannFeature", "dirtyMedia", "banDuration", "lockSendMsg", "lockViewMember"];

fn integer(input: &Value, key: &str, default: i64) -> Result<i64, Response> {
    match input.get(key).filter(|v| !v.is_null() && *v != "") {
        None => Ok(default),
        Some(v) => v.as_i64().or_else(|| v.as_str()?.parse().ok()).ok_or_else(|| bad(&format!("{key} phai la so nguyen"))),
    }
}

fn boolean(input: &Value, key: &str, default: bool) -> Result<bool, Response> {
    match input.get(key).filter(|v| !v.is_null()) {
        None => Ok(default), Some(Value::Bool(v)) => Ok(*v),
        Some(Value::String(v)) => match v.to_ascii_lowercase().as_str() {
            "true"|"1"|"yes"|"on" => Ok(true), "false"|"0"|"no"|"off" => Ok(false), _ => Err(bad("bool sai kieu")),
        }, _ => Err(bad("bool sai kieu")),
    }
}

pub(super) async fn build(chat: &Chat, builder: &str, input: &Value, thread: &str, group: bool) -> Result<Value, Response> {
    let imei=chat.device();
    Ok(match builder {
        "profile" => {
            let mut profile=json!({});
            for key in ["name","dob"] { let text=send::text(input,key)?; if !text.is_empty(){profile[key]=json!(text);} }
            if input.get("gender").is_some_and(|v| !v.is_null() && *v!="") {
                let n=integer(input,"gender",0)?;if !(0..=1).contains(&n){return Err(bad("gender phai la 0|1"));}profile["gender"]=json!(n);
            }
            if profile.as_object().unwrap().is_empty(){return Err(bad("can name, dob hoac gender"));}
            json!({"profile":profile.to_string(),"biz":"{}","language":"vi"})
        }
        "settings" => {
            let key=id(input,"setting_type")?;
            if !key.bytes().all(|c|c.is_ascii_alphanumeric()||c==b'_'){return Err(bad("setting_type khong hop le"));}
            id(input,"status")?;let mut out=json!({});out[&key]=json!(integer(input,"status",0)?);out
        }
        "mute" => {
            let duration=integer(input,"duration",-1)?;
            json!({"toid":thread,"duration":duration,"action":if duration==0{3}else{1},"startTime":crate::auth::now() as i64,"muteType":if group{2}else{1},"imei":imei})
        }
        "hidden" => {
            let hidden=boolean(input,"hidden",true)?;
            json!({"del_threads":if hidden{json!([])}else{json!([thread])}.to_string(),"add_threads":if hidden{json!([thread])}else{json!([])}.to_string(),"imei":imei})
        }
        "unread_add"|"unread_remove" => {
            let now=(crate::auth::now()*1000.0) as u64;
            let inner=if builder=="unread_add" {
                let entry=json!({"id":thread,"cliMsgId":now.to_string(),"fromUid":"0","ts":now});
                json!({"convsGroup":if group{json!([entry])}else{json!([])},"convsUser":if group{json!([])}else{json!([entry])},"imei":imei})
            }else{
                let entry=json!({"id":thread,"ts":now});
                json!({"convsGroup":if group{json!([thread])}else{json!([])},"convsUser":if group{json!([])}else{json!([thread])},"convsGroupData":if group{json!([entry])}else{json!([])},"convsUserData":if group{json!([])}else{json!([entry])}})
            };
            json!({"param":inner.to_string()})
        }
        "pin" => {
            // /api/pinconvers/update (có version+conversations đầy đủ, kiểu "ghi đè cả danh sách") là API Zalo CŨ — đối chiếu code thật
            // zca-js (RFS-ADRENO/zca-js, hàm setPinnedConversations đang dùng) xác nhận ứng dụng Zalo thật giờ gọi /api/pinconvers/updatev2
            // với actionType (1=ghim,2=bỏ ghim) + đúng một mục trong conversations — không cần đọc+gộp danh sách cũ nữa.
            // Gọi nhầm bản CŨ khiến web tưởng ghim thành công (server không báo lỗi) nhưng PC/APK không thấy — vì chúng chỉ đọc theo
            // trạng thái mà updatev2 ghi, không phải bản update cũ.
            if input.get("pinned").is_none_or(Value::is_null){return Err(bad("thieu pinned"));}
            let pinned=boolean(input,"pinned",true)?;
            let mine=format!("{}{thread}",if group{"g"}else{"u"});
            json!({"actionType":if pinned{1}else{2},"conversations":[mine]})
        }
        "group_settings" => {
            let mut changes=Vec::new();
            for key in SETTINGS {
                let Some(val)=input.get(key).filter(|v|!v.is_null()&&*v!="") else {continue;};
                let n=if key!="banDuration" && let Some(b)=val.as_bool() {
                    i64::from(b)
                } else {
                    integer(input,key,0)?
                };
                if n<0||(key!="banDuration"&&n>1){return Err(bad("cai dat nhom phai la 0|1 hoac banDuration khong am"));}
                changes.push((key,n));
            }
            if changes.is_empty(){return Err(bad("can it nhat mot cai dat nhom"));}
            let data=chat.request(true,crate::zalo::chat::GROUP,"/api/group/getmg",json!({"grids":[thread],"avatar_size":160,"member_avatar_size":160,"mpage":1,"mcount":50,"imei":imei})).await.map_err(send::upstream)?;
            let map=data.get("gridInfoMap").unwrap_or(&data);let info=map.get(thread).unwrap_or(map);
            let setting_parsed=info.get("setting").and_then(|v|v.as_str()).and_then(|s|serde_json::from_str::<Value>(s).ok());
            let current=info["setting"].as_object().or_else(||setting_parsed.as_ref().and_then(Value::as_object)).ok_or_else(||bad("khong doc duoc cai dat nhom"))?;
            let mut out=json!({"grid":thread,"imei":imei});
            for key in SETTINGS {
                let existing = if key != "banDuration"
                    && let Some(b) = current.get(key).and_then(Value::as_bool)
                {
                    i64::from(b)
                } else {
                    integer(&json!(current), key, 0)?
                };
                out[key] = json!(existing);
            }
            for (key,n) in changes{out[key]=json!(n);}out
        }
        "reminder_create"|"reminder_edit" => {
            let edit=builder=="reminder_edit";
            let start=match input.get("remind_time").filter(|v|!v.is_null()&&*v!="") {
                Some(value)=>remind_ms(value)?,None if edit=>-1,None=>return Err(bad("thieu remind_time")),
            };
            let mut topic=json!({"title":send::text(input,"title")?});
            let content=send::text(input,"content")?;if !content.is_empty(){topic["content"]=json!(content);}
            let mut out=json!({"type":0,"color":-16777216,"emoji":"⏰","startTime":start,"duration":-1,"params":topic,"needPin":false,"repeat":0});
            if !edit{out["src"]=json!(1);}
            if group {
                out["grid"]=json!(thread);out["imei"]=json!(imei);out["params"]=json!(out["params"].to_string());
                if edit{out["topicId"]=input["topic_id"].clone();id(input,"topic_id")?;}out
            } else {
                out["toUid"]=json!(thread);out["creatorUid"]=json!(chat.own());
                if edit{out["reminderId"]=input["topic_id"].clone();id(input,"topic_id")?;}
                let mut body=json!({"objectData":out.to_string()});if !edit{body["imei"]=json!(imei);}body
            }
        }
        "hidden_pin" => {
            let pin = send::text(input, "pin")?.trim();
            if pin.len() != 4 || !pin.bytes().all(|b| b.is_ascii_digit()) {
                return Err(bad("pin phai gom dung 4 chu so"));
            }
            let hashed = crate::zalo::crypto::md5_hex(pin);
            json!({"new_pin": hashed, "imei": imei})
        }
        _=>return Err(unavailable(builder,"manual","Builder chưa được triển khai.")),
    })
}

// ISO 8601 calendar conversion, with UTC for timestamps without an offset (Python contract).
fn remind_ms(value: &Value) -> Result<i64, Response> {
    let invalid=||bad("remind_time phai la ISO-8601 hoac epoch");
    if let Some(n)=value.as_f64().or_else(||value.as_str()?.parse::<f64>().ok()) {
        return if n.is_finite()&&n>=1e9&&n<(i64::MAX/1000) as f64 {Ok(if n>=1e12{n as i64}else{n as i64*1000})}else{Err(invalid())};
    }
    let s=value.as_str().ok_or_else(invalid)?;
    let date=s.get(..10).ok_or_else(invalid)?;
    let parts=date.split('-').map(str::parse::<i64>).collect::<Result<Vec<_>,_>>().map_err(|_|invalid())?;
    if parts.len()!=3{return Err(invalid());}
    let (mut y,m,d)=(parts[0],parts[1],parts[2]);
    let leap=y%4==0&&(y%100!=0||y%400==0);
    let days=match m {1|3|5|7|8|10|12=>31,4|6|9|11=>30,2=>if leap{29}else{28},_=>return Err(invalid())};
    if !(1..=9999).contains(&y)||!(1..=days).contains(&d){return Err(invalid());}
    y-=i64::from(m<=2);let era=y.div_euclid(400);let yo=y-era*400;
    let doy=(153*(m+if m>2{-3}else{9})+2)/5+d-1;
    let days=era*146097+yo*365+yo/4-yo/100+doy-719468;
    let mut seconds=days*86400;let mut millis=0;
    if s.len()>10 {
        if !matches!(s.as_bytes()[10],b'T'|b' '){return Err(invalid());}
        let rest=&s[11..];let zone=rest.find(['Z','+','-']).unwrap_or(rest.len());let time=&rest[..zone];
        let fields=time.split(':').collect::<Vec<_>>();if !(2..=3).contains(&fields.len()){return Err(invalid());}
        let h=fields[0].parse::<i64>().map_err(|_|invalid())?;let min=fields[1].parse::<i64>().map_err(|_|invalid())?;
        let sec=fields.get(2).unwrap_or(&"0").parse::<f64>().map_err(|_|invalid())?;
        if !(0..24).contains(&h)||!(0..60).contains(&min)||!(0.0..60.0).contains(&sec){return Err(invalid());}
        seconds+=h*3600+min*60+sec as i64;millis=(sec*1000.0) as i64%1000;
        let offset=&rest[zone..];
        if !offset.is_empty()&&offset!="Z" {
            let sign=if offset.starts_with('+'){1}else{-1};let fields=offset[1..].split(':').collect::<Vec<_>>();
            if fields.len()!=2{return Err(invalid());}
            let h=fields[0].parse::<i64>().map_err(|_|invalid())?;let m=fields[1].parse::<i64>().map_err(|_|invalid())?;
            if !(0..24).contains(&h)||!(0..60).contains(&m){return Err(invalid());}seconds-=sign*(h*3600+m*60);
        }
    }
    Ok(seconds*1000+millis)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reminder_calendar_offsets_and_invalid_types() {
        for input in [json!(1800000000),json!(1800000000000i64),json!("1800000000"),json!("2027-01-15T08:00:00Z"),json!("2027-01-15T15:00:00+07:00")] {
            assert_eq!(remind_ms(&input).unwrap(),1800000000000);
        }
        for input in [json!(true),json!([]),json!("2027-02-29"),json!("2028-02-30"),json!(1),json!("2027-01-15T25:00:00Z")] {assert!(remind_ms(&input).is_err());}
        assert_eq!(remind_ms(&json!("2027-01-15T08:00:01.9999Z")).unwrap(),1800000001999);
    }
}
