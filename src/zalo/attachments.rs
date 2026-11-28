use std::time::{Duration,Instant};
use md5::{Digest,Md5};
use serde_json::{Value,json};
use super::{chat::{Chat,Error,Sent,FILES,confirmed,new_client_id},crypto};

pub(super) struct Uploaded {pub id:Value,pub url:String,pub client_id:u64,pub size:usize}
impl Chat {
    pub(super) async fn multipart(&self,kind:&str,path:&str,params:Value,field:&str,filename:&str,mime:&str,data:&[u8])->Result<Value,Error>{
        let mut url=self.url(FILES,path)?;
        let enc=crypto::session_encrypt(self.session.encryption_key(),&params)?;
        url.query_pairs_mut().append_pair("params",&enc).append_pair("type",if kind=="group"{"11"}else{"2"});
        let mut random=[0u8;16];getrandom::fill(&mut random).map_err(|_|Error::Protocol("khong_lay_duoc_ngau_nhien"))?;
        let boundary=format!("----zrs-{}",random.iter().map(|b|format!("{b:02x}")).collect::<String>());
        let name=filename.replace('"',"%22").replace('\r',"%0D").replace('\n',"%0A").replace('\\',"%5C");
        let mime = if mime.is_empty() || mime.bytes().any(|b| b < 0x20 || b == 0x7f) {
            "application/octet-stream"
        } else {
            mime
        };
        let mut body=format!("--{boundary}\r\nContent-Disposition: form-data; name=\"{field}\"; filename=\"{name}\"\r\nContent-Type: {mime}\r\n\r\n").into_bytes();
        body.extend_from_slice(data);body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
        for attempt in 0..3 {
            self.active()?;
            let (status,payload)=self.http.post_body(url.clone(),format!("multipart/form-data; boundary={boundary}"),body.clone(),Duration::from_secs(30)).await?;
            let result=self.decode(status,payload);
            if attempt<2&&matches!(result,Err(Error::Crypto(crypto::Error::Inner(Some(112))|crypto::Error::Outer(Some(112))))){tokio::time::sleep(Duration::from_secs(2)).await;}else{return result;}
        }unreachable!()
    }
    pub(super) async fn upload(&self,kind:&str,id:&str,name:&str,data:&[u8])->Result<Uploaded,Error>{
        let started=Instant::now();let client_id=new_client_id();let count=data.len().div_ceil(256000);let mut uploaded=Value::Null;
        for (index,chunk) in data.chunks(256000).enumerate(){
            let mut params=json!({"totalChunk":count,"fileName":name,"clientId":client_id,"totalSize":data.len(),"imei":self.session.device_id,"chunkId":index+1});
            params[if kind=="group"{"grid"}else{"toid"}]=json!(id);
            uploaded=self.multipart(kind,if kind=="group"{"/api/group/asyncfile/upload"}else{"/api/message/asyncfile/upload"},params,"chunkContent",name,"application/octet-stream",chunk).await?;
        }
        if !(uploaded["finished"]==1||uploaded["finished"]==true)||crate::zalo::cursor::text(&uploaded["fileId"]).is_empty(){return Err(Error::Protocol("upload_thieu_finished_fileId"));}
        let file_id=crate::zalo::cursor::text(&uploaded["fileId"]);
        let url=self.files.wait(&file_id,started,self.file_timeout).await?;
        // Kiểm URL nhận được ngay cả khi chỉ chuyển URL đó cho Zalo.
        self.endpoints.server_url(&url)?;self.active()?;
        Ok(Uploaded {id:uploaded["fileId"].clone(),url,client_id,size:data.len()})
    }
    pub async fn send_file(&self,kind:&str,id:&str,name:&str,data:&[u8],ttl:u64)->Result<Sent,Error>{
        let up=self.upload(kind,id,name,data).await?;
        let extension=name.rsplit_once('.').map(|(_,s)|s).filter(|s|s.chars().count()<7).unwrap_or("");
        let mut item=json!({"fileId":up.id,"checksum":format!("{:x}",Md5::digest(data)),"checksumSha":"","extension":extension,
            "totalSize":up.size,"fileName":name,"clientId":up.client_id,"fType":1,"fileCount":0,"fdata":"{}","zsource":-1,"fileUrl":up.url});
        if ttl>0{item["ttl"]=json!(ttl);}
        item[if kind=="group"{"grid"}else{"toid"}]=json!(id);if kind!="group"{item["imei"]=json!(self.session.device_id);}
        let data=self.post_retry(FILES,if kind=="group"{"/api/group/asyncfile/msg"}else{"/api/message/asyncfile/msg"},item).await?;
        confirmed(&data)?;Ok(Sent {data,client_id:up.client_id,file_url:Some(up.url),thumb_url:None})
    }
    pub async fn send_photo(&self,kind:&str,id:&str,name:&str,mime:&str,data:&[u8],mut params:Value)->Result<Sent,Error>{
        let client_id=new_client_id();params["clientId"]=json!(client_id);params[if kind=="group"{"grid"}else{"toid"}]=json!(id);
        if kind=="group"{params["visibility"]=json!(0);}
        let data=self.multipart(kind,if kind=="group"{"/api/group/sendpt"}else{"/api/message/photo"},params,"fileContent",name,mime,data).await?;
        confirmed(&data)?;
        let url=crate::store::first(&data,&["normalUrl","hdUrl","fileUrl","url","href"]);
        let thumb=crate::store::first(&data,&["thumbUrl","thumb","normalUrl"]);
        Ok(Sent {data,client_id,file_url:if url.is_empty(){None}else{Some(url)},thumb_url:if thumb.is_empty(){None}else{Some(thumb)}})
    }
    pub async fn send_video_file(&self,kind:&str,id:&str,name:&str,data:&[u8],ttl:u64,caption:&str,width:u64,height:u64,duration:u64,thumb:Option<&[u8]>)->Result<Sent,Error>{
        let up=self.upload(kind,id,name,data).await?;
        let thumb_url=if let Some(thumb)=thumb{self.upload(kind,id,"thumb.jpg",thumb).await?.url}else{up.url.clone()};
        let info=json!({"videoUrl":up.url,"thumbUrl":thumb_url,"duration":duration,"width":if width==0{1280}else{width},"height":if height==0{720}else{height},"fileSize":up.size,
            "properties":{"color":-1,"size":-1,"type":1003,"subType":0,"ext":{"sSrcType":-1,"sSrcStr":"","msg_warning_type":0}},"title":caption});
        let client_id=new_client_id();let mut body=json!({"clientId":client_id.to_string(),"ttl":ttl,"zsource":704,"msgType":5,"msgInfo":info.to_string(),"imei":self.session.device_id});
        body[if kind=="group"{"grid"}else{"toId"}]=json!(id);if kind=="group"{body["visibility"]=json!(0);}
        let data=self.post_retry(FILES,if kind=="group"{"/api/group/forward"}else{"/api/message/forward"},body).await?;
        confirmed(&data)?;Ok(Sent {data,client_id,file_url:Some(up.url),thumb_url:Some(thumb_url)})
    }
    pub async fn send_voice(&self,kind:&str,id:&str,data:&[u8],ttl:u64)->Result<(Sent,String),Error>{
        let up=self.upload(kind,id,"voice.aac",data).await?;
        let info=json!({"voiceUrl":up.url,"m4aUrl":up.url,"fileSize":up.size});
        let mut body=json!({"ttl":ttl,"zsource":-1,"msgType":3,"clientId":up.client_id.to_string(),"msgInfo":info.to_string(),"imei":self.session.device_id});
        body[if kind=="group"{"grid"}else{"toId"}]=json!(id);if kind=="group"{body["visibility"]=json!(0);}
        let data=self.post_retry(FILES,if kind=="group"{"/api/group/forward"}else{"/api/message/forward"},body).await?;
        confirmed(&data)?;Ok((Sent {data,client_id:up.client_id,file_url:Some(up.url.clone()),thumb_url:None},up.url))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex, atomic::AtomicBool};
    use axum::{Json, Router, body::to_bytes, extract::Request, routing::post};
    use crate::{test_support::FakeZalo, zalo::{http::{ZaloEndpoints, ZaloHttp}, session::Session}};

    #[tokio::test]
    async fn multipart_sanitizes_control_chars_and_empty_mime() {
        const KEY: &str = "MDEyMzQ1Njc4OWFiY2RlZg==";
        let captured = Arc::new(Mutex::new(Vec::<String>::new()));
        let cap = captured.clone();
        let fake = FakeZalo::spawn(Router::new().route("/api/message/photo", post(move |req: Request| {
            let cap = cap.clone();
            async move {
                let bytes = to_bytes(req.into_body(), 4096).await.unwrap();
                cap.lock().unwrap().push(String::from_utf8(bytes.to_vec()).unwrap());
                Json(json!({
                    "error_code": 0,
                    "data": crypto::session_encrypt(KEY, &json!({"error_code": 0, "data": {"ok": true}})).unwrap()
                }))
            }
        }))).await;
        let endpoints = ZaloEndpoints::loopback(fake.addr);
        let http = Arc::new(ZaloHttp::new(endpoints.clone(), "fake-agent").unwrap());
        let session: Session = serde_json::from_value(json!({
            "zpw_sek": "fake-cookie", "uid": "fake-own", "client": "pc", "device_id": "fake-device", "zpw_enk": KEY
        })).unwrap();
        let chat = Chat::new(http, endpoints, session, (24, 697), Arc::new(AtomicBool::new(true)), Arc::new(Default::default()));

        for bad_mime in ["image/jpeg\r\nX-Injected: 1", "image/png\nEvil: 2", ""] {
            chat.multipart("user", "/api/message/photo", json!({"a": 1}), "fileContent", "a.jpg", bad_mime, b"abc").await.unwrap();
        }
        let bodies = captured.lock().unwrap();
        assert_eq!(bodies.len(), 3);
        for body in bodies.iter() {
            assert!(body.contains("Content-Type: application/octet-stream\r\n\r\nabc"));
            assert!(!body.contains("X-Injected"));
            assert!(!body.contains("Evil"));
        }
    }
}
