use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use md5::{Digest,Md5};
use serde_json::{Value,json};
use super::{chat::{Chat,Error,Sent,FILES,confirmed,new_client_id},crypto,image_size};
use crate::rest::upload_policy::CHUNK_BYTES;

fn format_zalo_client_time() -> String {
    let secs: u64 = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
        + 7_u64 * 3600_u64;
    let minute: u64 = (secs / 60_u64) % 60_u64;
    let hour: u64 = (secs / 3600_u64) % 24_u64;
    let z: i64 = (secs / 86_400_u64) as i64 + 719_468_i64;
    let era: i64 = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe: u64 = (z - era * 146_097) as u64;
    let yoe: u64 = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y: i64 = (yoe as i64) + era * 400;
    let doy: u64 = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp: u64 = (5 * doy + 2) / 153;
    let day: u64 = doy - (153 * mp + 2) / 5 + 1;
    let month: u64 = if mp < 10 { mp + 3 } else { mp - 9 };
    let year: i64 = y + if month <= 2 { 1 } else { 0 };
    format!("{hour:02}:{minute:02} {day:02}/{month:02}/{year:04}")
}

pub(super) struct Uploaded {pub id:Value,pub url:String,pub client_id:u64,pub size:usize}
impl Chat {
    async fn multipart_raw(
        &self,
        host: &str,
        path: &str,
        params: Option<&Value>,
        query_type: Option<&str>,
        field: &str,
        filename: &str,
        mime: &str,
        data: &[u8],
    ) -> Result<Value, Error> {
        let mut url = self.url(host, path)?;
        if let Some(params) = params {
            let enc = crypto::session_encrypt(self.session.encryption_key(), params)?;
            url.query_pairs_mut().append_pair("params", &enc);
        }
        if let Some(qtype) = query_type {
            url.query_pairs_mut().append_pair("type", qtype);
        }
        let mut random = [0u8; 16];
        getrandom::fill(&mut random).map_err(|_| Error::Protocol("khong_lay_duoc_ngau_nhien"))?;
        let boundary = format!("----zrs-{}", random.iter().map(|b| format!("{b:02x}")).collect::<String>());
        let name = filename.replace('"', "%22").replace('\r', "%0D").replace('\n', "%0A").replace('\\', "%5C");
        let mime = if mime.is_empty() || mime.bytes().any(|b| b < 0x20 || b == 0x7f) {
            "application/octet-stream"
        } else {
            mime
        };
        let mut body = format!(
            "--{boundary}\r\nContent-Disposition: form-data; name=\"{field}\"; filename=\"{name}\"\r\nContent-Type: {mime}\r\n\r\n"
        )
        .into_bytes();
        body.extend_from_slice(data);
        body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
        for attempt in 0..3 {
            self.active()?;
            let (status, payload) = self
                .http
                .post_body(
                    url.clone(),
                    format!("multipart/form-data; boundary={boundary}"),
                    body.clone(),
                    Duration::from_secs(30),
                )
                .await?;
            let result = self.decode(status, payload);
            if attempt < 2
                && matches!(
                    result,
                    Err(Error::Crypto(crypto::Error::Inner(Some(112)) | crypto::Error::Outer(Some(112))))
                )
            {
                tokio::time::sleep(Duration::from_secs(2)).await;
            } else {
                return result;
            }
        }
        unreachable!()
    }

    pub(super) async fn multipart(&self,kind:&str,path:&str,params:Value,field:&str,filename:&str,mime:&str,data:&[u8])->Result<Value,Error>{
        self.multipart_raw(
            FILES,
            path,
            Some(&params),
            Some(if kind == "group" { "11" } else { "2" }),
            field,
            filename,
            mime,
            data,
        )
        .await
    }
    pub(super) async fn upload(&self,kind:&str,id:&str,name:&str,data:&[u8])->Result<Uploaded,Error>{
        let started=Instant::now();let client_id=new_client_id();let count=data.len().div_ceil(CHUNK_BYTES);let mut uploaded=Value::Null;
        for (index,chunk) in data.chunks(CHUNK_BYTES).enumerate(){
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

    pub async fn change_account_avatar(&self, mime: &str, data: &[u8]) -> Result<Value, Error> {
        let (dw, dh) = image_size::image_size(data);
        let (w, h) = if dw == 0 || dh == 0 { (1080, 1080) } else { (dw, dh) };
        let client_id = format!("{}{}", self.own(), format_zalo_client_time());
        let meta = json!({
            "origin": {"width": w, "height": h},
            "processed": {"width": w, "height": h, "size": data.len()}
        })
        .to_string();
        let params = json!({
            "avatarSize": 120,
            "clientId": client_id,
            "language": "vi",
            "metaData": meta
        });
        self.multipart_raw(
            FILES,
            "/api/profile/upavatar",
            Some(&params),
            None,
            "fileContent",
            "blob",
            mime,
            data,
        )
        .await
    }

    pub async fn change_group_avatar(
        &self,
        group_id: &str,
        mime: &str,
        data: &[u8],
        width: Option<u32>,
        height: Option<u32>,
    ) -> Result<Value, Error> {
        let (dw, dh) = image_size::image_size(data);
        let w = width.filter(|n| *n > 0).unwrap_or(if dw > 0 { dw } else { 1080 });
        let h = height.filter(|n| *n > 0).unwrap_or(if dh > 0 { dh } else { 1080 });
        let client_id = format!("g{}{}", group_id, format_zalo_client_time());
        let params = json!({
            "grid": group_id,
            "avatarSize": 120,
            "clientId": client_id,
            "imei": self.session.device_id,
            "originWidth": w,
            "originHeight": h
        });
        self.multipart_raw(
            FILES,
            "/api/group/upavatar",
            Some(&params),
            None,
            "fileContent",
            "blob",
            mime,
            data,
        )
        .await
    }

    pub async fn upload_attachment(
        &self,
        kind: &str,
        thread_id: &str,
        filename: &str,
        data: &[u8],
    ) -> Result<Value, Error> {
        let ext = filename
            .rsplit_once('.')
            .map(|(_, s)| s.to_ascii_lowercase())
            .unwrap_or_default();
        let is_image = matches!(ext.as_str(), "jpg" | "jpeg" | "png" | "webp");
        let is_video = ext == "mp4";
        let path = match (kind == "group", is_image) {
            (true, true) => "/api/group/photo_original/upload",
            (false, true) => "/api/message/photo_original/upload",
            (true, false) => "/api/group/asyncfile/upload",
            (false, false) => "/api/message/asyncfile/upload",
        };
        let started = Instant::now();
        let client_id = new_client_id();
        let chunk_size: usize = CHUNK_BYTES;
        let total_chunk = data.len().div_ceil(chunk_size);
        let mut final_res = Value::Null;
        for (index, chunk) in data.chunks(chunk_size).enumerate() {
            let mut params = json!({
                "totalChunk": total_chunk,
                "fileName": filename,
                "clientId": client_id,
                "totalSize": data.len(),
                "imei": self.session.device_id,
                "isE2EE": 0,
                "jxl": 0,
                "chunkId": index + 1
            });
            params[if kind == "group" { "grid" } else { "toid" }] = json!(thread_id);
            let res = self
                .multipart(
                    kind,
                    path,
                    params,
                    "chunkContent",
                    filename,
                    "application/octet-stream",
                    chunk,
                )
                .await?;
            let fid = crate::zalo::cursor::text(&res["fileId"]);
            let pid = crate::zalo::cursor::text(&res["photoId"]);
            if index + 1 == total_chunk
                || (!fid.is_empty() && fid != "-1" && !pid.is_empty() && pid != "-1")
            {
                final_res = res;
            }
        }
        if is_image {
            let pid = crate::zalo::cursor::text(&final_res["photoId"]);
            if !(final_res["finished"] == 1 || final_res["finished"] == true)
                || pid.is_empty()
                || pid == "-1"
            {
                return Err(Error::Protocol("upload_thieu_finished_photoId"));
            }
            let (w, h) = image_size::image_size(data);
            Ok(json!([{
                "fileType": "image",
                "width": w,
                "height": h,
                "totalSize": data.len(),
                "hdSize": data.len(),
                "finished": final_res["finished"],
                "normalUrl": final_res["normalUrl"],
                "hdUrl": final_res["hdUrl"],
                "thumbUrl": final_res["thumbUrl"],
                "chunkId": final_res["chunkId"],
                "photoId": final_res["photoId"],
                "clientFileId": final_res["clientFileId"]
            }]))
        } else {
            let file_id = crate::zalo::cursor::text(&final_res["fileId"]);
            if !(final_res["finished"] == 1 || final_res["finished"] == true)
                || file_id.is_empty()
                || file_id == "-1"
            {
                return Err(Error::Protocol("upload_thieu_finished_fileId"));
            }
            let url = self.files.wait(&file_id, started, self.file_timeout).await?;
            self.endpoints.server_url(&url)?;
            self.active()?;
            let checksum = format!("{:x}", Md5::digest(data));
            Ok(json!([{
                "fileType": if is_video { "video" } else { "others" },
                "finished": final_res["finished"],
                "fileId": final_res["fileId"],
                "chunkId": final_res["chunkId"],
                "clientFileId": final_res["clientFileId"],
                "fileUrl": url,
                "totalSize": data.len(),
                "fileName": filename,
                "checksum": checksum
            }]))
        }
    }

    pub async fn upload_product_photo(&self, ext: &str, data: &[u8]) -> Result<Value, Error> {
        let client_id = new_client_id();
        let clean_ext = if matches!(ext, "jpg" | "jpeg" | "png" | "webp") {
            ext
        } else {
            "jpg"
        };
        let z_filename = format!("Base64_Img_Picker_{client_id}.{clean_ext}");
        let toid = {
            let s = self.session.send2me_id();
            if s.is_empty() { self.own() } else { s.to_owned() }
        };
        let params = json!({
            "totalChunk": 1,
            "fileName": z_filename,
            "clientId": client_id,
            "totalSize": data.len(),
            "imei": self.session.device_id,
            "chunkId": 1,
            "toid": toid,
            "featureId": 1
        });
        self.multipart_raw(
            FILES,
            "/api/product/upload/photo",
            Some(&params),
            None,
            "chunkContent",
            "undefined",
            "application/octet-stream",
            data,
        )
        .await
    }

    pub async fn upload_backup_chunk(
        &self,
        host: &str,
        field_name: &str,
        filename: &str,
        data: &[u8],
    ) -> Result<Value, Error> {
        self.multipart_raw(
            host,
            "/api/backuppc2mb/upload",
            None,
            None,
            field_name,
            filename,
            "application/octet-stream",
            data,
        )
        .await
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

    #[test]
    fn format_zalo_client_time_matches_hh_mm_dd_mm_yyyy() {
        let formatted = format_zalo_client_time();
        let bytes = formatted.as_bytes();
        assert_eq!(bytes.len(), 16, "{formatted}");
        assert_eq!(bytes[2], b':', "{formatted}");
        assert_eq!(bytes[5], b' ', "{formatted}");
        assert_eq!(bytes[8], b'/', "{formatted}");
        assert_eq!(bytes[11], b'/', "{formatted}");
        for (idx, b) in bytes.iter().enumerate() {
            if !matches!(idx, 2 | 5 | 8 | 11) {
                assert!(b.is_ascii_digit(), "non-digit at {idx} in {formatted}");
            }
        }
    }

    #[tokio::test]
    async fn multipart_raw_without_params_or_query_type_omits_both_from_query() {
        const KEY: &str = "MDEyMzQ1Njc4OWFiY2RlZg==";
        let captured_queries = Arc::new(Mutex::new(Vec::<String>::new()));
        let cap = captured_queries.clone();
        let fake = FakeZalo::spawn(Router::new().route(
            "/api/backuppc2mb/upload",
            post(move |req: Request| {
                let cap = cap.clone();
                async move {
                    let query = req.uri().query().unwrap_or("").to_owned();
                    cap.lock().unwrap().push(query);
                    let _ = to_bytes(req.into_body(), 4096).await.unwrap();
                    Json(json!({
                        "error_code": 0,
                        "data": crypto::session_encrypt(KEY, &json!({"error_code": 0, "data": {"ok": true}})).unwrap()
                    }))
                }
            }),
        ))
        .await;
        let endpoints = ZaloEndpoints::loopback(fake.addr);
        let http = Arc::new(ZaloHttp::new(endpoints.clone(), "fake-agent").unwrap());
        let session: Session = serde_json::from_value(json!({
            "zpw_sek": "fake-cookie", "uid": "fake-own", "client": "pc", "device_id": "fake-device", "zpw_enk": KEY
        }))
        .unwrap();
        let chat = Chat::new(
            http,
            endpoints,
            session,
            (24, 697),
            Arc::new(AtomicBool::new(true)),
            Arc::new(Default::default()),
        );

        let res = chat
            .multipart_raw(
                FILES,
                "/api/backuppc2mb/upload",
                None,
                None,
                "chunkContent",
                "chunk.bin",
                "application/octet-stream",
                b"xyz",
            )
            .await
            .unwrap();
        assert_eq!(res, json!({"ok": true}));
        let queries = captured_queries.lock().unwrap();
        assert_eq!(queries.len(), 1);
        let q = &queries[0];
        let keys: Vec<&str> = q.split('&').filter_map(|pair| pair.split('=').next()).collect();
        assert!(!keys.contains(&"params"), "unexpected params in {q}");
        assert!(!keys.contains(&"type"), "unexpected type in {q}");
        assert!(q.contains("zpw_ver=697"), "missing zpw_ver in {q}");
        assert!(q.contains("zpw_type=24"), "missing zpw_type in {q}");
    }
}
