//! Multipart có giới hạn cho hợp đồng HA (tệp và trường chữ).
//!
//! Các trần dưới đây là trần tài nguyên Ralo, không phải trần Zalo:
//! bảng nguồn từng giới hạn, danh sách đuôi chặn và kiểm tra MIME dùng chung
//! cho cả hai đường gửi nằm ở `super::upload_policy` (phiếu
//! RALO-TRIEN-KHAI-1-B5).
use std::collections::HashMap;
use axum::{body::to_bytes,extract::Request,http::header,response::Response};
use super::send::bad;

pub const MAX_FILE:usize=100*1024*1024;
pub const MAX_PHOTO:usize=25*1024*1024;
const MAX_BODY:usize=MAX_FILE+1024*1024;
/// Thân multipart ≤ ngưỡng này không cần xếp hàng; lớn hơn/không rõ phải qua `BIG_UPLOADS` (đỉnh RAM mỗi lần ≈ 2 × thân: đệm + `payload.to_vec()`).
const SMALL_UPLOAD:u64=4*1024*1024;
/// Tối đa 1 thân upload lớn đang đọc+phân tích mỗi lúc (container 512 MiB).
static BIG_UPLOADS:tokio::sync::Semaphore=tokio::sync::Semaphore::const_new(1);
pub struct Part {pub filename:String,pub mime:String,pub data:Vec<u8>}
pub struct Attachment {pub fields:HashMap<String,String>,pub files:HashMap<String,Part>}

// Tách tham số MIME, giữ tên tệp có dấu ';' trong dấu nháy.
fn parameters(raw:&str)->Result<Vec<String>,&'static str>{
    let mut values=Vec::new();let mut value=String::new();let mut quoted=false;let mut escape=false;
    for c in raw.chars(){
        if c=='\r'||c=='\n'||c=='\0'{return Err("multipart_khong_hop_le");}
        if escape{value.push(c);escape=false;continue;}
        if c=='\\'&&quoted{escape=true;continue;}
        if c=='"'{quoted=!quoted;continue;}
        if c==';'&&!quoted{values.push(value.trim().to_owned());value.clear();}else{value.push(c);}
    }
    if quoted||escape{return Err("multipart_khong_hop_le");}
    values.push(value.trim().to_owned());Ok(values)
}
fn parameter(parts:&[String],name:&str)->Option<String>{parts.iter().skip(1).filter_map(|p|p.split_once('=')).find(|(k,_)|k.trim().eq_ignore_ascii_case(name)).map(|(_,v)|v.trim().to_owned())}

pub async fn read(request:Request)->Result<Attachment,Response>{
    read_limited(request, MAX_BODY).await
}
pub async fn read_limited(request:Request, limit:usize)->Result<Attachment,Response>{
    if request.headers().get(header::CONTENT_LENGTH).and_then(|v|v.to_str().ok()).and_then(|v|v.parse::<u64>().ok()).is_some_and(|n|n>limit as u64){return Err(bad("file qua lon (>100MB)"));}
    let declared=request.headers().get(header::CONTENT_LENGTH).and_then(|v|v.to_str().ok()).and_then(|v|v.parse::<u64>().ok());
    let ctype=request.headers().get(header::CONTENT_TYPE).and_then(|v|v.to_str().ok()).unwrap_or("").to_owned();
    // Giữ permit suốt lúc đọc thân + phân tích, thả khi `raw` đã giải phóng. Chờ lượt cũng nằm trong hạn 60 s.
    let _slot=if declared.is_some_and(|n|n<=SMALL_UPLOAD){None}else{
        Some(tokio::time::timeout(std::time::Duration::from_secs(60),BIG_UPLOADS.acquire()).await
            .map_err(|_|bad("het_thoi_gian_doc_file"))?.map_err(|_|bad("het_thoi_gian_doc_file"))?)
    };
    let raw=tokio::time::timeout(std::time::Duration::from_secs(60),to_bytes(request.into_body(),limit)).await
        .map_err(|_|bad("het_thoi_gian_doc_file"))?.map_err(|_|bad("file qua lon (>100MB)"))?;
    let parsed=parse(&raw,&ctype).map_err(bad);
    drop(raw);
    parsed
}
pub fn parse(raw:&[u8],ctype:&str)->Result<Attachment,&'static str>{
    let p=parameters(ctype)?;
    if !p.first().is_some_and(|p|p.eq_ignore_ascii_case("multipart/form-data")){return Err("thieu file (field 'file')");}
    let boundary=parameter(&p,"boundary").filter(|b|!b.is_empty()&&b.len()<=70&&b.is_ascii()).ok_or("multipart_khong_hop_le")?;
    let first=format!("--{boundary}");let marker=format!("\r\n--{boundary}").into_bytes();
    if !raw.starts_with(first.as_bytes()){return Err("multipart_khong_hop_le");}
    let mut at=first.len();let mut fields=HashMap::new();let mut files=HashMap::new();let mut total_text=0;
    for _ in 0..32 {
        if raw.get(at..at+2)==Some(b"--"){return Ok(Attachment {fields,files});}
        if raw.get(at..at+2)!=Some(b"\r\n"){return Err("multipart_khong_hop_le");}at+=2;
        let end=raw[at..].windows(4).position(|w|w==b"\r\n\r\n").filter(|n|*n<=8192).ok_or("multipart_khong_hop_le")?+at;
        let headers=std::str::from_utf8(&raw[at..end]).map_err(|_|"multipart_khong_hop_le")?;
        let mut disposition=None;let mut mime=None;
        for line in headers.split("\r\n"){
            let (name,value)=line.split_once(':').ok_or("multipart_khong_hop_le")?;
            if name.eq_ignore_ascii_case("Content-Disposition") {
                if disposition.is_some(){return Err("multipart_khong_hop_le");}disposition=Some(parameters(value.trim())?);
            }else if name.eq_ignore_ascii_case("Content-Type") {
                if value.contains(['\r','\n','\0']){return Err("multipart_khong_hop_le");}
                mime=Some(value.trim().to_owned());
            }
        }
        let disposition=disposition.ok_or("multipart_khong_hop_le")?;
        if disposition.first().map(String::as_str)!=Some("form-data"){return Err("multipart_khong_hop_le");}
        let name=parameter(&disposition,"name").filter(|s|!s.is_empty()&&s.len()<=128).ok_or("multipart_khong_hop_le")?;
        if fields.contains_key(&name)||files.contains_key(&name){return Err("multipart_field_bi_trung");}
        let start=end+4;
        let length=raw[start..].windows(marker.len()).enumerate().find_map(|(i,w)|{
            if w==marker && matches!(raw.get(start+i+marker.len()..start+i+marker.len()+2),Some(b"\r\n"|b"--")){Some(i)}else{None}
        }).ok_or("multipart_khong_hop_le")?;
        let payload=&raw[start..start+length];
        if let Some(filename)=parameter(&disposition,"filename"){
            if payload.len()>MAX_FILE{return Err("file qua lon (>100MB)");}
            if filename.len()>1024{return Err("ten_file_qua_dai");}
            files.insert(name,Part {filename,mime:mime.unwrap_or_else(||"application/octet-stream".into()),data:payload.to_vec()});
        }else{
            total_text+=payload.len();if total_text>64*1024{return Err("multipart_fields_qua_lon");}
            fields.insert(name,std::str::from_utf8(payload).map_err(|_|"multipart_khong_hop_le")?.into());
        }
        at=start+length+marker.len();
    }
    Err("multipart_qua_nhieu_field")
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn binary_boundary_prefix_and_quoted_filename_are_preserved(){
        let raw=b"--test\r\nContent-Disposition: form-data; name=\"file\"; filename=\"a;b.txt\"\r\n\r\nraw\0\r\n--testNOT_A_BOUNDARY\r\n--test--\r\n";
        let parsed=parse(raw,"multipart/form-data; boundary=\"test\"").unwrap();
        assert_eq!(parsed.files["file"].filename,"a;b.txt");assert_eq!(parsed.files["file"].data,b"raw\0\r\n--testNOT_A_BOUNDARY");
        assert!(parse(&raw[..raw.len()-10],"multipart/form-data; boundary=test").is_err());
    }
    #[test]
    fn actual_payload_over_100_mib_is_rejected(){
        let mut raw=b"--test\r\nContent-Disposition: form-data; name=\"file\"; filename=\"fake.bin\"\r\n\r\n".to_vec();
        raw.resize(raw.len()+MAX_FILE+1,b'x');raw.extend_from_slice(b"\r\n--test--\r\n");
        assert_eq!(parse(&raw,"multipart/form-data; boundary=test").err(),Some("file qua lon (>100MB)"));
    }
    #[test]
    fn bare_newline_in_part_content_type_is_rejected(){
        let raw=b"--test\r\nContent-Disposition: form-data; name=\"file\"; filename=\"a.jpg\"\r\nContent-Type: image/jpeg\nX-Injected: 1\r\n\r\nbody\r\n--test--\r\n";
        assert_eq!(parse(raw,"multipart/form-data; boundary=test").err(),Some("multipart_khong_hop_le"));
    }
}
