//! Hồ sơ rút gọn theo phiên; không giữ khóa danh bạ trong lúc tra mạng.
use std::collections::{HashMap, HashSet};
use super::*;

const TTL:Duration=Duration::from_secs(600);
const MISSING_TTL:Duration=Duration::from_secs(60);
const LIMIT:usize=5000;
pub(super) struct Entry { pub(super) row:Option<Value>,pub(super) at:Instant }
#[derive(Default)]
pub(super) struct ProfileCache { pub(super) entries:HashMap<String,Entry>,pub(super) next:Option<Instant> }

pub(super) fn valid_id(id:&str)->bool { !id.trim().is_empty() && id.len()<=128 && !id.chars().any(char::is_control) }
pub(crate) fn attach_name_aliases(row: &mut Value, value: &Value, primary: &str) {
    let Some(obj) = row.as_object_mut() else { return; };
    for (field, keys) in [
        ("displayName", &["displayName", "display_name", "dpn"][..]),
        ("dName", &["dName"][..]),
        ("zaloName", &["zaloName", "zalo_name"][..]),
    ] {
        let cleaned: String = first(value, keys).chars().filter(|c| !c.is_control()).take(256).collect();
        if !cleaned.is_empty() && cleaned != primary {
            obj.insert(field.to_owned(), json!(cleaned));
        }
    }
}

pub(super) fn profile(value:&Value,fallback:&str)->Option<Value> {
    let orig = value;
    let value=if value["profile"].is_object(){&value["profile"]}else{value};
    let id=first(value,&["id","userId","uid"]);
    let id=if id.is_empty(){
        let fb = fallback
            .rsplit_once('_')
            .and_then(|(base, ver)| {
                (!base.is_empty() && !ver.is_empty() && ver.bytes().all(|b| b.is_ascii_digit()))
                    .then_some(base)
            })
            .unwrap_or(fallback);
        fb.to_owned()
    }else{id};
    if !valid_id(&id){return None;}
    let name:String=first(value,&["displayName","dName","dpn","zaloName","name","display_name","zalo_name"]).chars().filter(|c|!c.is_control()).take(256).collect();
    let avatar:String=first(value,&["avatar","avt","fullAvt","avatarUrl"]).chars().filter(|c|!c.is_control()).take(4096).collect();
    let mut row = json!({"id":id,"name":name,"avatar":avatar});
    attach_name_aliases(&mut row, value, &name);
    let meta = super::classify_contact_meta(orig, false, false);
    meta.attach_to_value(&mut row);
    Some(row)
}
fn extract_rows(container:&Value,out:&mut Vec<Value>,seen:&mut HashSet<String>) {
    if let Some(array)=container.as_array() {
        for v in array {
            if out.len()>=50 { break; }
            if let Some(row)=profile(v,"") {
                let id=row["id"].as_str().unwrap_or("").to_owned();
                if seen.insert(id) { out.push(row); }
            }
        }
    } else if let Some(obj)=container.as_object() {
        for (id,v) in obj {
            if out.len()>=50 { break; }
            if let Some(row)=profile(v,id) {
                let rid=row["id"].as_str().unwrap_or("").to_owned();
                if seen.insert(rid) { out.push(row); }
            }
        }
    }
}
pub(super) fn rows(raw:&Value)->Vec<Value> {
    let has_v2 = raw.get("changed_profiles").is_some_and(|v|v.is_array()||v.is_object())
        || raw.get("unchanged_profiles").is_some_and(|v|v.is_array()||v.is_object());
    let mut out=Vec::new();
    let mut seen=HashSet::new();
    if has_v2 {
        if let Some(changed)=raw.get("changed_profiles") {
            extract_rows(changed,&mut out,&mut seen);
        }
        if let Some(unchanged)=raw.get("unchanged_profiles") {
            extract_rows(unchanged,&mut out,&mut seen);
        }
        out
    } else {
        let data=["profiles","items","data"].iter().find_map(|key|raw.get(key).filter(|v|v.is_array()||v.is_object())).unwrap_or(raw);
        extract_rows(data,&mut out,&mut seen);
        out
    }
}
fn remaining(next:Option<Instant>)->u64 {
    next.map(|at|at.saturating_duration_since(Instant::now()).as_secs_f64().ceil() as u64).unwrap_or(0)
}
impl Contacts {
    pub fn valid_profile_ids(ids:&[String])->bool { ids.len()<=50 && ids.iter().all(|id|valid_id(id)) }

    pub async fn profiles(&self,ids:&[String])->Value {
        // Không xếp hàng vô hạn sau request đang chậm; phía UI thử lại có nhịp.
        let Ok(mut cache)=self.profiles.try_lock() else{return json!({"rows":[],"retry_after_seconds":1});};
        if !Self::valid_profile_ids(ids){return json!({"rows":[],"retry_after_seconds":0});}
        cache.entries.retain(|_,v|v.at.elapsed()<if v.row.is_some(){TTL}else{MISSING_TTL});
        let mut missing=Vec::new();
        for id in ids {if !cache.entries.contains_key(id)&&!missing.contains(id){missing.push(id.clone());}}
        let mut retry=remaining(cache.next);
        if !missing.is_empty()&&retry==0 {
            cache.next=Some(Instant::now()+Duration::from_secs(1));
            let mut oa_ids=Vec::new();
            let mut regular_ids=Vec::new();
            for id in &missing {
                if self.book.is_oa_or_bot(id) { oa_ids.push(id.clone()); }
                else { regular_ids.push(id.clone()); }
            }
            let mut fetched:Vec<Value>=Vec::new();
            let mut failed_retry:Option<u64>=None;
            if !regular_ids.is_empty() {
                let fetch=async {
                    let mut url=self.url("https://profile-wpa.zalo.me","/api/social/group/members")?;
                    // Cùng wire get_group_members_info trong svc_catalog.json.
                    let body=json!({"friend_pversion_map":regular_ids.iter().map(|id|format!("{id}_0")).collect::<Vec<_>>()});
                    let encrypted=crypto::session_encrypt(self.session.encryption_key(),&body).map_err(|_|Error::Upstream)?;
                    url.query_pairs_mut().append_pair("params",&encrypted);
                    self.request(url,None).await
                };
                match tokio::time::timeout(Duration::from_secs(5),fetch).await {
                    Ok(Ok(raw))=>{ fetched=rows(&raw); }
                    result=>{
                        failed_retry=Some(if matches!(result,Ok(Err(Error::RateLimited(_)))){60}else{15});
                    }
                }
            }
            if failed_retry.is_none() {
                let mut v2_ids=oa_ids;
                for id in &regular_ids {
                    let has_non_empty=fetched.iter().any(|r|r["id"]==*id&&(r["name"]!=""||r["avatar"]!=""));
                    if !has_non_empty&&!v2_ids.contains(id) { v2_ids.push(id.clone()); }
                }
                if !v2_ids.is_empty() {
                    let versions:Vec<String>=v2_ids.iter().map(|id|if id.contains('_'){id.clone()}else{format!("{id}_0")}).collect();
                    match self.fetch_profiles_v2_batch(&versions,0).await {
                        Ok(v2_raw)=>{
                            for v2_row in rows(&v2_raw) {
                                let rid=text(&v2_row["id"]);
                                if let Some(pos)=fetched.iter().position(|r|r["id"]==rid) {
                                    if fetched[pos]["name"]==""&&fetched[pos]["avatar"]=="" {
                                        fetched[pos]=v2_row;
                                    }
                                } else {
                                    fetched.push(v2_row);
                                }
                            }
                        }
                        Err(err)=>{
                            if err=="rate_limited" {
                                failed_retry=Some(60);
                            } else if regular_ids.is_empty() {
                                failed_retry=Some(15);
                            }
                        }
                    }
                }
            }
            if let Some(r)=failed_retry {
                if !fetched.is_empty() {
                    self.book.update_profiles(&fetched);
                    for row in fetched {
                        if row["name"]!=""||row["avatar"]!="" {
                            let rid=text(&row["id"]);
                            if !rid.is_empty() {
                                if cache.entries.len()>=LIMIT {
                                    let oldest=cache.entries.iter().min_by_key(|(_,v)|v.at).map(|(id,_)|id.clone());
                                    if let Some(oldest)=oldest{cache.entries.remove(&oldest);}
                                }
                                cache.entries.insert(rid,Entry {row:Some(row),at:Instant::now()});
                            }
                        }
                    }
                }
                retry=r;
                cache.next=Some(Instant::now()+Duration::from_secs(retry));
            } else {
                self.book.update_profiles(&fetched);
                for id in missing {
                    if cache.entries.len()>=LIMIT {
                        let oldest=cache.entries.iter().min_by_key(|(_,v)|v.at).map(|(id,_)|id.clone());
                        if let Some(oldest)=oldest{cache.entries.remove(&oldest);}
                    }
                    let row=fetched.iter().find(|r|r["id"]==id).cloned().filter(|r|r["name"]!=""||r["avatar"]!="");
                    cache.entries.insert(id,Entry {row,at:Instant::now()});
                }
                retry=0;
            }
        }
        let found:Vec<Value>=ids.iter().filter_map(|id|cache.entries.get(id)?.row.clone()).collect();
        json!({"rows":found,"retry_after_seconds":retry})
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn profile_wire_shapes_and_input_limits() {
        for raw in [json!({"changed_profiles":{"fake-a":{"displayName":"An Mẫu","avatar":"fake.png"}}}),json!({"profiles":[{"userId":"fake-a","dName":"An Mẫu","avatar":"fake.png"}]})] {
            assert_eq!(rows(&raw),vec![json!({"id":"fake-a","name":"An Mẫu","avatar":"fake.png"})]);
        }
        assert!(Contacts::valid_profile_ids(&vec!["fake".into();50]));
        assert!(!Contacts::valid_profile_ids(&vec!["fake".into();51]));
        for id in ["", " ", "fake\n", &"x".repeat(129)] {assert!(!Contacts::valid_profile_ids(&[id.into()]));}
    }

    #[test]
    fn rows_parses_changed_and_unchanged_profiles_with_dpn_avatar_url_and_oa_meta() {
        let raw = json!({
            "changed_profiles": {
                "oa-1": {
                    "dpn": "OA Chính Thức",
                    "avatarUrl": "https://example.invalid/oa1-new.png",
                    "isOA": true,
                    "oaInfo": {"description": "Kênh hỗ trợ"}
                }
            },
            "unchanged_profiles": {
                "oa-1": {
                    "dpn": "OA Cũ",
                    "avatarUrl": "https://example.invalid/oa1-old.png",
                    "isOA": true
                },
                "oa-2": {
                    "dpn": "OA Hai",
                    "avatarUrl": "https://example.invalid/oa2.png",
                    "oaInfo": {"description": "Thông tin OA 2"}
                },
                "12345_0": {
                    "dpn": "Người Dùng 12345",
                    "avatarUrl": "https://example.invalid/12345.png"
                }
            }
        });
        let parsed = rows(&raw);
        assert_eq!(parsed.len(), 3);
        let oa1 = parsed.iter().find(|r| r["id"] == "oa-1").unwrap();
        assert_eq!(oa1["name"], "OA Chính Thức");
        assert_eq!(oa1["avatar"], "https://example.invalid/oa1-new.png");
        assert_eq!(oa1["is_oa"], true);
        assert_eq!(oa1["account_kind"], "oa");
        assert_eq!(oa1["description"], "Kênh hỗ trợ");
        let oa2 = parsed.iter().find(|r| r["id"] == "oa-2").unwrap();
        assert_eq!(oa2["name"], "OA Hai");
        assert_eq!(oa2["avatar"], "https://example.invalid/oa2.png");
        assert_eq!(oa2["is_oa"], true);
        assert_eq!(oa2["description"], "Thông tin OA 2");
        let u12345 = parsed.iter().find(|r| r["id"] == "12345").unwrap();
        assert_eq!(u12345["name"], "Người Dùng 12345");
        assert_eq!(u12345["avatar"], "https://example.invalid/12345.png");
    }
}
