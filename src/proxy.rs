//! Kho URL proxy riêng tư; API chỉ nhận bản chiếu không có thông tin xác thực.
use std::{path::{Path, PathBuf}, sync::Mutex};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use reqwest::Url;

#[derive(Clone, Default, Deserialize, Serialize)]
struct Record { #[serde(default)] active:String, #[serde(default)] items:Vec<Item> }
#[derive(Clone, Deserialize, Serialize)]
struct Item { id:String, #[serde(default)] name:String, url:String }

pub struct ProxyStore { path:PathBuf, gate:Mutex<()> }

pub fn validate(raw: &Value) -> Result<String, &'static str> {
    let raw=raw.as_str().ok_or("URL proxy phải là chuỗi")?.trim();
    if raw.is_empty() || raw.chars().count()>300 || raw.chars().any(char::is_whitespace) {
        return Err("URL proxy rỗng, quá dài hoặc có khoảng trắng");
    }
    let raw=if raw.contains("://"){raw.to_owned()}else{format!("http://{raw}")};
    let url=Url::parse(&raw).map_err(|_|"URL proxy không hợp lệ")?;
    if !matches!(url.scheme(),"http"|"https"){return Err("Chỉ hỗ trợ proxy http:// hoặc https:// (không có socks)");}
    if url.host_str().is_none(){return Err("URL proxy thiếu địa chỉ máy");}
    if url.port()==Some(0){return Err("Cổng proxy phải từ 1 đến 65535");}
    Ok(raw)
}

fn load(path:&Path)->Record {
    let mut record:Record=std::fs::read(path).ok().and_then(|b|serde_json::from_slice(&b).ok()).unwrap_or_default();
    record.items.retain(|i|!i.id.is_empty()&&validate(&json!(i.url)).is_ok());
    if !record.items.iter().any(|i|i.id==record.active){record.active.clear();}
    record
}

pub(crate) fn active_url(path:&Path)->Option<String> {
    let record=load(path);record.items.into_iter().find(|i|i.id==record.active).map(|i|i.url)
}

impl ProxyStore {
    pub fn new(dir:&Path)->Self {Self{path:dir.join("proxy.json"),gate:Mutex::new(())}}
    pub fn public(&self)->Value {let _guard=self.gate.lock().unwrap();Self::projection(&load(&self.path))}
    fn projection(record:&Record)->Value {
        json!({"active":record.active,"items":record.items.iter().map(|item|{
            let url=Url::parse(&item.url).unwrap();
            let host=url.host_str().unwrap_or("");
            // Url bỏ cổng mặc định; Python vẫn hiển thị :80/:443 nếu URL nhập có cổng đó.
            let authority=item.url.split_once("://").unwrap().1.split(['/', '?', '#']).next().unwrap();
            let has_auth=authority.contains('@');
            let authority=authority.rsplit('@').next().unwrap();
            let port=authority.rsplit_once(':').and_then(|(_,p)|p.parse::<u16>().ok());
            let display=format!("{}://{}{}",url.scheme(),host,port.map(|p|format!(":{p}")).unwrap_or_default());
            json!({"id":item.id,"name":item.name,"display":display,"has_auth":has_auth})
        }).collect::<Vec<_>>()})
    }
    pub fn url_of(&self,id:&str)->Option<String> {
        let _guard=self.gate.lock().unwrap();load(&self.path).items.into_iter().find(|i|i.id==id).map(|i|i.url)
    }
    pub fn update(&self,body:&Value)->Result<Value,&'static str> {
        let _guard=self.gate.lock().unwrap();let mut record=load(&self.path);
        let id=body["id"].as_str().unwrap_or("");
        match body["action"].as_str() {
            Some("add")=>{
                let url=validate(body.get("url").unwrap_or(&json!("")))?;
                if record.items.len()>=20{return Err("Tối đa 20 proxy");}
                if record.items.iter().any(|i|i.url==url){return Err("Proxy này đã có trong danh sách");}
                let id=crate::auth::random_token().map_err(|_|"Không tạo được mã proxy")?;
                let id=id[..8].to_owned();
                let name=body["name"].as_str().unwrap_or("").chars().take(60).collect::<String>();
                record.items.push(Item{id,name,url});
            },
            Some("remove")=>{record.items.retain(|i|i.id!=id);if record.active==id{record.active.clear();}},
            Some("activate")=>{
                if !id.is_empty()&&!record.items.iter().any(|i|i.id==id){return Err("Không có proxy này");}
                record.active=id.into();
            },
            Some("deactivate")=>record.active.clear(),
            _=>return Err("action khong hop le"),
        }
        let bytes=serde_json::to_vec(&record).unwrap();
        crate::storage::write_private_atomic(&self.path,&bytes).map_err(|_|"Không lưu được kho proxy")?;
        Ok(Self::projection(&record))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn store_projects_credentials_and_persists_private_atomic_updates() {
        use std::os::unix::fs::PermissionsExt;
        let root=crate::test_support::Fixture::new();let store=ProxyStore::new(&root.0);
        assert_eq!(store.public(),json!({"active":"","items":[]}));
        let public=store.update(&json!({"action":"add","url":"http://fake-user:fake-proxy-secret@192.0.2.1:3128","name":"Thử"})).unwrap();
        assert!(!public.to_string().contains("fake-user"));assert!(!public.to_string().contains("fake-proxy-secret"));
        let id=public["items"][0]["id"].as_str().unwrap();
        assert_eq!(public["items"][0]["display"],"http://192.0.2.1:3128");assert_eq!(public["items"][0]["has_auth"],true);
        assert_eq!(std::fs::metadata(root.0.join("proxy.json")).unwrap().permissions().mode()&0o777,0o600);
        store.update(&json!({"action":"activate","id":id})).unwrap();
        assert!(active_url(&root.0.join("proxy.json")).unwrap().contains("fake-proxy-secret"));
        assert_eq!(ProxyStore::new(&root.0).public()["active"],id);
        store.update(&json!({"action":"remove","id":id})).unwrap();
        assert_eq!(store.public(),json!({"active":"","items":[]}));
        for url in [json!(12),json!("socks5://example.com:1080"),json!("http://example.com:0"),json!("http://example.com:65536"),json!("http://a b"),json!("")] {
            assert!(validate(&url).is_err());
        }
        assert_eq!(validate(&json!("192.0.2.1:3128")).unwrap(),"http://192.0.2.1:3128");
        let public=store.update(&json!({"action":"add","url":"http://fake-user:fake-proxy-secret@192.0.2.1:80/private?key=fake-query-secret"})).unwrap();
        assert_eq!(public["items"][0]["display"],"http://192.0.2.1:80");
        assert!(!public.to_string().contains("fake-query-secret"));
    }
}
