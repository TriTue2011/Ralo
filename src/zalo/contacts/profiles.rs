//! Hồ sơ rút gọn theo phiên; không giữ khóa danh bạ trong lúc tra mạng.
use std::collections::HashMap;
use super::*;

const TTL:Duration=Duration::from_secs(600);
const MISSING_TTL:Duration=Duration::from_secs(60);
const LIMIT:usize=5000;
pub(super) struct Entry { pub(super) row:Option<Value>,pub(super) at:Instant }
#[derive(Default)]
pub(super) struct ProfileCache { pub(super) entries:HashMap<String,Entry>,pub(super) next:Option<Instant> }

pub(super) fn valid_id(id:&str)->bool { !id.trim().is_empty() && id.len()<=128 && !id.chars().any(char::is_control) }
pub(super) fn profile(value:&Value,fallback:&str)->Option<Value> {
    let orig = value;
    let value=if value["profile"].is_object(){&value["profile"]}else{value};
    let id=first(value,&["id","userId","uid"]);let id=if id.is_empty(){fallback.to_owned()}else{id};
    if !valid_id(&id){return None;}
    let name:String=first(value,&["displayName","dName","zaloName","name","display_name","zalo_name"]).chars().filter(|c|!c.is_control()).take(256).collect();
    let avatar:String=first(value,&["avatar","avt","fullAvt"]).chars().filter(|c|!c.is_control()).take(4096).collect();
    let mut row = json!({"id":id,"name":name,"avatar":avatar});
    let meta = super::classify_contact_meta(orig, false, false);
    meta.attach_to_value(&mut row);
    Some(row)
}
fn rows(raw:&Value)->Vec<Value> {
    let data=["changed_profiles","profiles","items","data"].iter().find_map(|key|raw.get(key).filter(|v|v.is_array()||v.is_object())).unwrap_or(raw);
    if let Some(array)=data.as_array(){array.iter().take(50).filter_map(|v|profile(v,"")).collect()}
    else {data.as_object().into_iter().flatten().take(50).filter_map(|(id,v)|profile(v,id)).collect()}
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
            let fetch=async {
                let mut url=self.url("https://profile-wpa.zalo.me","/api/social/group/members")?;
                // Cùng wire get_group_members_info trong svc_catalog.json.
                let body=json!({"friend_pversion_map":missing.iter().map(|id|format!("{id}_0")).collect::<Vec<_>>()});
                let encrypted=crypto::session_encrypt(self.session.encryption_key(),&body).map_err(|_|Error::Upstream)?;
                url.query_pairs_mut().append_pair("params",&encrypted);
                self.request(url,None).await
            };
            match tokio::time::timeout(Duration::from_secs(5),fetch).await {
                Ok(Ok(raw))=>{
                    let fetched=rows(&raw);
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
                result=>{
                    retry=if matches!(result,Ok(Err(Error::RateLimited(_)))){60}else{15};
                    cache.next=Some(Instant::now()+Duration::from_secs(retry));
                }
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
}
