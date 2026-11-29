use std::collections::HashMap;
use axum::{extract::Request, http::header, response::Response};
use serde_json::Value;
use super::unavailable;
use super::super::{
    attachment::{self, MAX_PHOTO, Part},
    send::{bad, upstream},
};
use crate::{
    receive::Receive,
    zalo::{image_size, svc_transport::Host},
};

const BLOCKED_SOURCE_KEYS: &[&str] = &[
    "path",
    "file_path",
    "filePath",
    "filepath",
    "url",
    "file_url",
    "fileUrl",
    "source_url",
    "sourceUrl",
];

const BLOCKED_EXEC_EXTS: &[&str] = &[
    "exe", "bat", "cmd", "msi", "scr", "com", "vbs", "pif", "cpl",
];

const MAX_AVATAR_BYTES: usize = 10 * 1024 * 1024;
const MAX_BACKUP_CHUNK_BYTES: usize = 25 * 1024 * 1024;

fn clean_filename(raw: &str) -> Result<String, Response> {
    if raw.bytes().any(|b| b < 0x20 || b == 0x7f) {
        return Err(bad("ten_file_khong_hop_le"));
    }
    let base = raw
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or("")
        .trim();
    if base.is_empty() || base == "." || base == ".." || base.chars().count() > 255 {
        return Err(bad("ten_file_khong_hop_le"));
    }
    Ok(base.to_owned())
}

fn is_confirmed(fields: &HashMap<String, String>) -> bool {
    fields
        .get("confirm")
        .is_some_and(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "true" | "1" | "yes"))
}

fn validate_image_part(part: &Part, max_bytes: usize) -> Result<(&'static str, &'static str), Response> {
    if part.data.len() > max_bytes {
        return Err(bad("anh qua lon"));
    }
    let ext = match image_size::format(&part.data) {
        Some("jpg") => "jpg",
        Some("png") => "png",
        Some("webp") => "webp",
        _ => return Err(bad("file khong phai anh that (JPEG/PNG/WebP)")),
    };
    if part.mime.bytes().any(|b| b < 0x20 || b == 0x7f) {
        return Err(bad("mime_anh_khong_hop_le"));
    }
    let declared = part
        .mime
        .split(';')
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    if !matches!(
        declared.as_str(),
        "" | "application/octet-stream" | "image/jpeg" | "image/jpg" | "image/png" | "image/webp"
    ) {
        return Err(bad("mime_anh_khong_hop_le"));
    }
    let canonical_mime = match ext {
        "jpg" => "image/jpeg",
        "png" => "image/png",
        "webp" => "image/webp",
        _ => unreachable!(),
    };
    Ok((ext, canonical_mime))
}

fn parse_optional_dim(fields: &HashMap<String, String>, key: &str) -> Result<Option<u32>, Response> {
    let Some(raw) = fields.get(key).map(|s| s.trim()).filter(|s| !s.is_empty()) else {
        return Ok(None);
    };
    let dim = raw
        .parse::<u32>()
        .ok()
        .filter(|&n| (1..=16_384).contains(&n))
        .ok_or_else(|| bad("kich_thuoc_anh_khong_hop_le"))?;
    Ok(Some(dim))
}

fn field_non_empty<'a>(fields: &'a HashMap<String, String>, key: &str) -> Option<&'a str> {
    fields.get(key).map(|s| s.trim()).filter(|s| !s.is_empty())
}

pub(super) async fn run(receive: &Receive, action: &str, request: Request) -> Result<Value, Response> {
    let is_multipart = request
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .map(str::trim_start)
        .is_some_and(|v| {
            let bytes = v.as_bytes();
            bytes.len() >= 19
                && bytes[..19].eq_ignore_ascii_case(b"multipart/form-data")
                && matches!(bytes.get(19), None | Some(b';') | Some(b' ') | Some(b'\t'))
        });
    if !is_multipart {
        return Err(bad("chi_nhan_upload_multipart"));
    }

    let attachment = attachment::read(request).await?;
    for key in BLOCKED_SOURCE_KEYS {
        if attachment.fields.get(*key).is_some_and(|v| !v.trim().is_empty()) {
            return Err(bad("khong_nhan_duong_dan_hoac_url_ngoai"));
        }
    }

    let Some(file) = attachment.files.get("file") else {
        return Err(bad("thieu file (field 'file')"));
    };
    if file.data.is_empty() {
        return Err(bad("file rong (0 byte)"));
    }
    let clean_name = clean_filename(&file.filename)?;

    match action {
        "change_account_avatar" => {
            if !is_confirmed(&attachment.fields) {
                return Err(bad("can confirm: true"));
            }
            let (_, mime) = validate_image_part(file, MAX_AVATAR_BYTES)?;
            receive
                .chat
                .change_account_avatar(mime, &file.data)
                .await
                .map_err(upstream)
        }
        "change_group_avatar" => {
            if !is_confirmed(&attachment.fields) {
                return Err(bad("can confirm: true"));
            }
            if field_non_empty(&attachment.fields, "type").is_some_and(|t| t != "group") {
                return Err(unavailable(
                    action,
                    "unsupported",
                    "Thao tác này chỉ áp dụng cho nhóm.",
                ));
            }
            let group_id = field_non_empty(&attachment.fields, "thread_id")
                .or_else(|| field_non_empty(&attachment.fields, "group_id"))
                .or_else(|| field_non_empty(&attachment.fields, "groupId"))
                .ok_or_else(|| bad("thieu thread_id"))?;
            let (_, mime) = validate_image_part(file, MAX_AVATAR_BYTES)?;
            let width = parse_optional_dim(&attachment.fields, "width")?;
            let height = parse_optional_dim(&attachment.fields, "height")?;
            receive
                .chat
                .change_group_avatar(group_id, mime, &file.data, width, height)
                .await
                .map_err(upstream)
        }
        "upload_attachment" => {
            let ext = clean_name
                .rsplit_once('.')
                .map(|(_, s)| s.to_ascii_lowercase())
                .unwrap_or_default();
            if BLOCKED_EXEC_EXTS.contains(&ext.as_str()) {
                return Err(bad("dinh_dang_tep_bi_chan"));
            }
            if matches!(ext.as_str(), "jpg" | "jpeg" | "png" | "webp") {
                validate_image_part(file, MAX_PHOTO)?;
            } else if file.mime.bytes().any(|b| b < 0x20 || b == 0x7f) {
                return Err(bad("mime_khong_hop_le"));
            }
            let thread_id = field_non_empty(&attachment.fields, "thread_id")
                .or_else(|| field_non_empty(&attachment.fields, "threadId"))
                .ok_or_else(|| bad("thieu thread_id"))?;
            let kind = match attachment
                .fields
                .get("type")
                .map(|s| s.trim().to_ascii_lowercase())
                .as_deref()
                .unwrap_or("")
            {
                "" | "user" | "0" => "user",
                "group" | "1" => "group",
                _ => return Err(bad("type phai la user|group")),
            };
            receive
                .chat
                .upload_attachment(kind, thread_id, &clean_name, &file.data)
                .await
                .map_err(upstream)
        }
        "upload_product_photo" => {
            let (ext, _) = validate_image_part(file, MAX_PHOTO)?;
            receive
                .chat
                .upload_product_photo(ext, &file.data)
                .await
                .map_err(upstream)
        }
        "upload_backup_chunk" => {
            if file.data.len() > MAX_BACKUP_CHUNK_BYTES {
                return Err(bad("chunk qua lon (>25MB)"));
            }
            if file.mime.bytes().any(|b| b < 0x20 || b == 0x7f) {
                return Err(bad("mime_sao_luu_khong_hop_le"));
            }
            let declared = file
                .mime
                .split(';')
                .next()
                .unwrap_or("")
                .trim()
                .to_ascii_lowercase();
            if !matches!(
                declared.as_str(),
                "" | "application/octet-stream"
                    | "binary/octet-stream"
                    | "application/gzip"
                    | "application/x-gzip"
                    | "application/zip"
                    | "application/x-tar"
                    | "application/x-sqlite3"
                    | "application/vnd.sqlite3"
                    | "application/zstd"
            ) {
                return Err(bad("mime_sao_luu_khong_hop_le"));
            }
            let field_name = match field_non_empty(&attachment.fields, "field_name") {
                Some(f) => {
                    if f.len() > 64
                        || !f.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
                    {
                        return Err(bad("field_name_khong_hop_le"));
                    }
                    f
                }
                None => "chunkContent",
            };
            let Some(host) = Host::Service {
                service: "backuppcmobile".into(),
                fallback: None,
            }
            .resolve(&receive.chat)
            .map_err(upstream)?
            else {
                return Err(unavailable(
                    "uploadBackupChunk",
                    "unsupported",
                    "Domain dịch vụ chưa có trong service map của phiên; cần đăng nhập lại để lấy map.",
                ));
            };
            receive
                .chat
                .upload_backup_chunk(&host, field_name, &clean_name, &file.data)
                .await
                .map_err(upstream)
        }
        _ => Err(bad("upload_khong_ho_tro")),
    }
}
