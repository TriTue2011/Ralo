//! Native iOS 261002 sticker, GIF, Guggy, Tenor, and message effect builders/helpers.

use std::{
    collections::{BTreeMap, BTreeSet},
    time::Duration,
};

use serde_json::{Value, json};

use crate::mobile::{
    constants::{
        CLIENT_TYPE_IOS, CLIENT_VERSION_IOS, DEFAULT_STICKERS_DOWNLOAD_HOST,
        DEFAULT_SUGGEST_STICKER_HOST,
    },
    contacts::build_mode2_zcid_get,
    login::MobileError,
    session::MobileSession,
    svc_common::{
        PacketBuf, check_inner_code, http_get_raw_bytes, unwrap_mobile_envelope,
    },
};

// ---------------------------------------------------------------------------
// 1. Socket command constants (exact Java/Swift source references)
// ---------------------------------------------------------------------------

/// `cmd = 177, sub_cmd = 0` (`g1v.java:3461-3494`, `boo.java:1666-1678`, `zno.java:102-114`).
pub const CMD_STICKER_CATEGORIES: i16 = 177;
pub const SUBCMD_STICKER_CATEGORIES: i8 = 0;

/// `cmd = 175, sub_cmd = 0` (`g1v.java:461-490`, `kx7.java:29-64`).
pub const CMD_STICKER_CATEGORY_INFO: i16 = 175;
pub const SUBCMD_STICKER_CATEGORY_INFO: i8 = 0;

/// `cmd = 172, sub_cmd = 4` (`g1v.java:623-657`, `kx7.java:29-64`).
pub const CMD_STICKER_CATEGORY_LIST: i16 = 172;
pub const SUBCMD_STICKER_CATEGORY_LIST: i8 = 4;

/// `cmd = 176, sub_cmd = 1` (`g1v.java:3078-3099`, `boo.java:1341-1365`, `zno.java:49-78`).
pub const CMD_RECOMMENDED_STICKERS: i16 = 176;
pub const SUBCMD_RECOMMENDED_STICKERS: i8 = 1;

/// `cmd = 1400, sub_cmd = 5` (`nlb.java:27-81`, `ujp.java:19-50`, `da9.java:900-933`, `eto.java:1127-1172`).
pub const CMD_STICKER_SUGGESTION: i16 = 1400;
pub const SUBCMD_STICKER_SUGGESTION: i8 = 5;

/// `cmd = 1484, sub_cmd = 0` (`q3.java:22-57`, `p3.java:13-22`).
pub const CMD_AI_STICKER_LIST: i16 = 1484;
pub const SUBCMD_AI_STICKER_LIST: i8 = 0;

/// `cmd = 1411, sub_cmd = 0` (`boo.java:456-494`, `g85.java:482-503`).
pub const CMD_PERSONALIZED_STICKER_LIST: i16 = 1411;
pub const SUBCMD_PERSONALIZED_STICKER_LIST: i8 = 0;

/// `cmd = 1412, sub_cmd = 0` (`g1v.java:4147-4183`, `xt2.java:77-113`).
pub const CMD_UPDATE_PERSONALIZED_STICKER_LIST: i16 = 1412;
pub const SUBCMD_UPDATE_PERSONALIZED_STICKER_LIST: i8 = 0;

/// `cmd = 1480, sub_cmd = 4` (`psf.java:86-152`, `va2.java:86-192`, `k8b.java:884-970`, `bo1.java:862-874`, `q9e.java:358`, `qsf.java:145-171`).
pub const CMD_STICKER_SEARCH_COMPLETE: i16 = 1480;
pub const SUBCMD_STICKER_SEARCH_COMPLETE: i8 = 4;

/// `cmd = 1419, sub_cmd = 0` (`boo.java:1555-1597`, `zno.java:79-101`).
pub const CMD_TENOR_STICKER_MAPPING: i16 = 1419;
pub const SUBCMD_TENOR_STICKER_MAPPING: i8 = 0;

/// `cmd = 1399, sub_cmd = 0`: trending stickers/GIFs/Guggy catalog
/// (`tham-khao/apk-26-11-02/java-dex3/sources/defpackage/boo.java:1237-1275`,
/// `k0v.java:17-30`, `zno.java:230-301`, `x6r.java:38-112`,
/// `java-dex5/sources/defpackage/q6r.java:40-73`, `java-dex5/sources/defpackage/u6r.java:35-62`).
pub const CMD_TRENDING_STICKERS: i16 = 1399;
pub const SUBCMD_TRENDING_STICKERS: i8 = 0;

pub const TRENDING_TYPE_STICKER: i64 = 0;
pub const TRENDING_TYPE_GIF: i64 = 1;
pub const TRENDING_TYPE_GUGGY: i64 = 2;

/// `cmd = 1418, sub_cmd = 1` (`g1v.java:259-306`, `ou7.java:50-52`, `dc.java:376-415`, `wb8.java:164`).
pub const CMD_MESSAGE_EFFECTS: i16 = 1418;
pub const SUBCMD_MESSAGE_EFFECTS: i8 = 1;
/// Chat scene byte for `cmd = 1418/1` (`s6.java:586`, `bo4.java:530`, `am20.java:211`).
pub const MESSAGE_EFFECT_SCENE_CHAT: u8 = 1;

pub const COMPLETION_TYPE_STICKER: i32 = 0;
pub const COMPLETION_TYPE_GIF: i32 = 1;
pub const COMPLETION_TYPE_GUGGY: i32 = 3;

pub const DEFAULT_STICKER_ICON_SIZE: i32 = 18;
pub const DEFAULT_STICKER_VERSION: i32 = -1;
pub const STICKER_CDN_MAGIC: i32 = 20_000;

// ---------------------------------------------------------------------------
// 2. Binary param builders (Little Endian via PacketBuf)
// ---------------------------------------------------------------------------

/// `cmd = 177, sub_cmd = 0`: 10 bytes LE `i16LE(1) || i16LE(0) || i16LE(0) || i16LE(0) || i16LE(0)`.
pub fn build_sticker_categories_params() -> Vec<u8> {
    let mut buf = PacketBuf::with_capacity(10);
    buf.write_i16(1)
        .write_i16(0)
        .write_i16(0)
        .write_i16(0)
        .write_i16(0);
    buf.into_vec()
}

/// `cmd = 175, sub_cmd = 0`: 4 bytes LE `i32LE(cate_id)`.
pub fn build_sticker_category_info_params(cate_id: i32) -> Vec<u8> {
    let mut buf = PacketBuf::with_capacity(4);
    buf.write_i32(cate_id);
    buf.into_vec()
}

/// `cmd = 172, sub_cmd = 4`: 12 bytes LE `i32LE(cate_id) || i32LE(icon_size) || i32LE(version)`.
pub fn build_sticker_category_stickers_params(cate_id: i32, icon_size: i32, version: i32) -> Vec<u8> {
    let mut buf = PacketBuf::with_capacity(12);
    buf.write_i32(cate_id)
        .write_i32(icon_size)
        .write_i32(version);
    buf.into_vec()
}

/// `cmd = 176, sub_cmd = 1`: empty params `Vec::new()`.
pub fn build_recommended_stickers_params() -> Vec<u8> {
    Vec::new()
}

/// `cmd = 1400, sub_cmd = 5`: `write_str_u16(keyword) || [0xFF_u8; 9] || i32LE(0)`.
pub fn build_sticker_suggestion_params(keyword: &str) -> Result<Vec<u8>, MobileError> {
    let mut buf = PacketBuf::with_capacity(15 + keyword.len());
    buf.write_str_u16(keyword)?;
    buf.write_bytes(&[0xFF_u8; 9]).write_i32(0);
    Ok(buf.into_vec())
}

/// `cmd = 1484, sub_cmd = 0`: 9 bytes LE `u8(CLIENT_TYPE_IOS) || i32LE(CLIENT_VERSION_IOS) || i32LE(1)`.
pub fn build_ai_sticker_list_params() -> Vec<u8> {
    let mut buf = PacketBuf::with_capacity(9);
    buf.write_u8(CLIENT_TYPE_IOS)
        .write_i32(CLIENT_VERSION_IOS)
        .write_i32(1);
    buf.into_vec()
}

/// `cmd = 1411, sub_cmd = 0`: 5 bytes LE `u8(CLIENT_TYPE_IOS) || i32LE(CLIENT_VERSION_IOS)`.
pub fn build_personalized_sticker_list_params() -> Vec<u8> {
    let mut buf = PacketBuf::with_capacity(5);
    buf.write_u8(CLIENT_TYPE_IOS)
        .write_i32(CLIENT_VERSION_IOS);
    buf.into_vec()
}

/// `cmd = 1412, sub_cmd = 0`: `u8(CLIENT_TYPE_IOS) || i32LE(CLIENT_VERSION_IOS) || i32LE(version) || i16LE(cates.len()) || repeat(i32LE(cate_id))`.
pub fn build_update_personalized_sticker_list_params(
    version: i32,
    cates: &[i32],
) -> Result<Vec<u8>, MobileError> {
    let count = i16::try_from(cates.len()).map_err(|_| {
        MobileError::InvalidArgument(format!("Danh sách sticker quá dài ({})", cates.len()))
    })?;
    let mut buf = PacketBuf::with_capacity(11 + cates.len() * 4);
    buf.write_u8(CLIENT_TYPE_IOS)
        .write_i32(CLIENT_VERSION_IOS)
        .write_i32(version)
        .write_i16(count);
    for &cate_id in cates {
        buf.write_i32(cate_id);
    }
    Ok(buf.into_vec())
}

/// `cmd = 1480, sub_cmd = 4`: sticker (`completion_type = 0`), GIF (`1`), and Guggy (`3`) search/trending/default completion.
pub fn build_sticker_search_params(
    completion_type: i32,
    keyword: &str,
    limit: i16,
    is_group: u8,
    tracking_json: &str,
) -> Result<Vec<u8>, MobileError> {
    if keyword.trim().is_empty() {
        return Err(MobileError::InvalidArgument(
            "keyword khong duoc rong cho lenh 1480/4".into(),
        ));
    }
    let mut buf = PacketBuf::with_capacity(30 + tracking_json.len() + keyword.len());
    buf.write_u8(CLIENT_TYPE_IOS)
        .write_i32(CLIENT_VERSION_IOS);
    buf.write_str_i32(tracking_json)?;
    buf.write_i32(1)
        .write_i32(completion_type)
        .write_i16(limit);
    buf.write_str_i32(keyword)?;
    buf.write_u8(is_group)
        .write_bytes(&[0xFF_u8, 0xFF_u8, 0x00, 0xFF_u8, 0xFF_u8, 0x00]);
    Ok(buf.into_vec())
}

/// `cmd = 1419, sub_cmd = 0`: 9 bytes LE `i32LE(1) || i32LE(CLIENT_VERSION_IOS) || u8(1)`.
pub fn build_tenor_sticker_mapping_params() -> Vec<u8> {
    let mut buf = PacketBuf::with_capacity(9);
    buf.write_i32(1)
        .write_i32(CLIENT_VERSION_IOS)
        .write_u8(1);
    buf.into_vec()
}

/// `cmd = 1399, sub_cmd = 0`: 9 bytes LE `i32LE(1) || i32LE(CLIENT_VERSION_IOS) || u8(1)` (`boo.java:1248-1264`).
pub fn build_trending_stickers_params() -> Vec<u8> {
    let mut buf = PacketBuf::with_capacity(9);
    buf.write_i32(1)
        .write_i32(CLIENT_VERSION_IOS)
        .write_u8(1);
    buf.into_vec()
}

/// `cmd = 1418, sub_cmd = 1`: `u8(count) || repeat(i32LE(id)) || i32LE(1) || i32LE(CLIENT_VERSION_IOS) || u8(1) || write_str_i32("") || u8(MESSAGE_EFFECT_SCENE_CHAT)`.
pub fn build_message_effects_params(effect_ids: &[i32]) -> Result<Vec<u8>, MobileError> {
    if effect_ids.is_empty() {
        return Err(MobileError::InvalidArgument(
            "effect_ids không được rỗng cho lệnh 1418/1".into(),
        ));
    }
    if let Some(&bad_id) = effect_ids.iter().find(|&&id| id <= 0) {
        return Err(MobileError::InvalidArgument(format!(
            "effect_id phải là số nguyên dương (nhận {bad_id})"
        )));
    }
    let count = u8::try_from(effect_ids.len()).map_err(|_| {
        MobileError::InvalidArgument(format!(
            "Quá nhiều effect_ids ({}, tối đa 255)",
            effect_ids.len()
        ))
    })?;
    let mut buf = PacketBuf::with_capacity(15 + effect_ids.len() * 4);
    buf.write_u8(count);
    for &id in effect_ids {
        buf.write_i32(id);
    }
    buf.write_i32(1)
        .write_i32(CLIENT_VERSION_IOS)
        .write_u8(1);
    buf.write_str_i32("")?;
    buf.write_u8(MESSAGE_EFFECT_SCENE_CHAT);
    Ok(buf.into_vec())
}

// ---------------------------------------------------------------------------
// 3. HTTP / CDN helpers & response normalizers
// ---------------------------------------------------------------------------

/// Decoded 16-byte Little-Endian sticker CDN header (`ZolaZCA.swift:679-701`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StickerCdnHeader {
    pub magic: i32,
    pub cid: i32,
    pub sid: i32,
    pub stype: i32,
}

/// Parses `[magic=20000, cid, sid, stype]` from the first 16 bytes of a sticker CDN response.
pub fn parse_sticker_cdn_header(bytes: &[u8]) -> Option<StickerCdnHeader> {
    if bytes.len() < 16 {
        return None;
    }
    let magic = i32::from_le_bytes(bytes[0..4].try_into().ok()?);
    if magic != STICKER_CDN_MAGIC {
        return None;
    }
    let cid = i32::from_le_bytes(bytes[4..8].try_into().ok()?);
    let sid = i32::from_le_bytes(bytes[8..12].try_into().ok()?);
    let stype = i32::from_le_bytes(bytes[12..16].try_into().ok()?);
    Some(StickerCdnHeader {
        magic,
        cid,
        sid,
        stype,
    })
}

/// Extra query parameters for Mode 1 signed GET `{suggest_sticker_host}/suggestion/v3/getListKeyword`.
pub fn build_suggest_keywords_query(imei: &str, model: &str) -> BTreeMap<String, String> {
    let mut params = BTreeMap::new();
    params.insert("platform_type".to_owned(), "1".to_owned());
    params.insert("imei".to_owned(), imei.to_owned());
    params.insert("model".to_owned(), model.to_owned());
    params.insert("client_version".to_owned(), CLIENT_VERSION_IOS.to_string());
    params
}

async fn http_get_mode2_zcid(
    client: &reqwest::Client,
    session: &MobileSession,
    url: &str,
    inner_extra: Value,
    path_label: &str,
) -> Result<Value, MobileError> {
    let (full_url, headers) = build_mode2_zcid_get(session, url, inner_extra)?;
    let resp = client
        .get(&full_url)
        .headers(headers)
        .timeout(Duration::from_secs(15))
        .send()
        .await
        .map_err(|e| {
            let clean = e.without_url();
            if clean.is_timeout() {
                MobileError::Timeout(format!("HTTP GET timeout on {path_label}: {clean}"))
            } else {
                MobileError::Transport(format!("HTTP GET failed on {path_label}: {clean}"))
            }
        })?;
    let status = resp.status();
    let bytes = resp.bytes().await.map_err(|e| {
        let clean = e.without_url();
        if clean.is_timeout() {
            MobileError::Timeout(format!("HTTP GET body timeout on {path_label}: {clean}"))
        } else {
            MobileError::Transport(format!(
                "HTTP GET body read failed on {path_label}: {clean}"
            ))
        }
    })?;
    if status.as_u16() >= 400 {
        if crate::mobile::service_map::is_retryable_http_status(status) {
            return Err(MobileError::Transport(format!(
                "HTTP GET {status} on {path_label}"
            )));
        }
        return Err(MobileError::Server {
            code: i32::from(status.as_u16()),
            message: format!("HTTP GET {status} on {path_label}"),
        });
    }
    let val = unwrap_mobile_envelope(&bytes, Some(&session.zcid))?;
    check_inner_code(&val)?;
    Ok(val)
}

/// Fetches sticker detail by `sid` when `cate_id` is omitted:
/// 1) 16-byte LE CDN header from `{stickers_download_host}/api/emoticon/sticker?eid={sid}&size=130`,
/// 2) fallback to Mode 2 ZCID-encrypted GET `{suggest_sticker_host}/api/message/sticker/sticker_detail`.
pub async fn fetch_sticker_detail_by_sid(
    client: &reqwest::Client,
    session: &MobileSession,
    sid: i32,
) -> Result<Value, MobileError> {
    if sid <= 0 {
        return Err(MobileError::InvalidArgument(
            "sticker_id phải là số nguyên dương".into(),
        ));
    }
    // Bảng máy chủ có CDN ⇒ CDN trong bảng, rồi suggest_sticker, CDN mặc định để cuối (mặc định chỉ là dự phòng cuối).
    // Bảng chưa có CDN ⇒ CDN mặc định thử trước như cũ.
    let mapped_cdn = session.resolved_service_hosts(&["stickers_download"], &[]);
    let default_cdn_last = !mapped_cdn.is_empty();
    let first_cdn = if default_cdn_last { mapped_cdn } else { vec![DEFAULT_STICKERS_DOWNLOAD_HOST.to_owned()] };
    for cdn_host in &first_cdn {
        if let Some(val) = sticker_detail_from_cdn(client, session, cdn_host, sid).await? {
            return Ok(val);
        }
    }

    let suggest_hosts = session.resolved_service_hosts(
        &["suggest_sticker", "sticker"],
        &[DEFAULT_SUGGEST_STICKER_HOST],
    );
    let path = "/api/message/sticker/sticker_detail";
    let mut last_err: Option<MobileError> = None;
    for suggest_host in &suggest_hosts {
        let detail_url = format!("{suggest_host}{path}");
        match http_get_mode2_zcid(client, session, &detail_url, json!({ "sid": sid }), path).await {
            Ok(val) => return Ok(val),
            Err(err) if crate::mobile::service_map::is_retryable_host_error(&err) => {
                last_err = Some(err);
            }
            Err(err) => return Err(err),
        }
    }
    if default_cdn_last
        && let Some(val) =
            sticker_detail_from_cdn(client, session, DEFAULT_STICKERS_DOWNLOAD_HOST, sid).await?
    {
        return Ok(val);
    }
    Err(last_err.unwrap_or_else(|| {
        MobileError::InvalidArgument("Không có suggest_sticker host hợp lệ".into())
    }))
}

/// Đọc chi tiết sticker từ một máy chủ CDN (đầu 16 byte LE hoặc phong bì mobile). `Ok(None)` = máy này không cho được, thử máy kế.
async fn sticker_detail_from_cdn(
    client: &reqwest::Client,
    session: &MobileSession,
    cdn_host: &str,
    sid: i32,
) -> Result<Option<Value>, MobileError> {
    let cdn_url = format!("{}/api/emoticon/sticker?eid={sid}&size=130", cdn_host.trim_end_matches('/'));
    match http_get_raw_bytes(client, &cdn_url).await {
        Ok(bytes) => {
            if let Some(hdr) = parse_sticker_cdn_header(&bytes) {
                return Ok(Some(json!({
                    "id": hdr.sid,
                    "sid": hdr.sid,
                    "cid": hdr.cid,
                    "cate_id": hdr.cid,
                    "cateId": hdr.cid,
                    "type": hdr.stype,
                    "stickerType": hdr.stype,
                    "magic": hdr.magic,
                    "url": cdn_url,
                    "stickerUrl": cdn_url,
                })));
            }
            if let Ok(val) = unwrap_mobile_envelope(&bytes, Some(&session.zcid)) {
                check_inner_code(&val)?;
                return Ok(Some(val));
            }
            Ok(None)
        }
        Err(e @ MobileError::InvalidArgument(_)) => Err(e),
        Err(_) => Ok(None),
    }
}

fn is_missing_or_empty(map: &serde_json::Map<String, Value>, key: &str) -> bool {
    match map.get(key) {
        None | Some(Value::Null) => true,
        Some(Value::String(s)) => s.trim().is_empty(),
        Some(_) => false,
    }
}

fn has_valid_item_id(map: &serde_json::Map<String, Value>, key: &str) -> bool {
    match map.get(key) {
        Some(Value::String(s)) => !s.trim().is_empty(),
        Some(Value::Number(n)) => n.is_i64() || n.is_u64(),
        _ => false,
    }
}

fn fill_missing_id(map: &mut serde_json::Map<String, Value>, dst_key: &str, src_key: &str) {
    if !is_missing_or_empty(map, dst_key) {
        return;
    }
    match map.get(src_key).cloned() {
        Some(Value::String(s)) => {
            let t = s.trim();
            if !t.is_empty() {
                map.insert(dst_key.to_owned(), Value::String(t.to_owned()));
            }
        }
        Some(Value::Number(n)) if n.is_i64() || n.is_u64() => {
            map.insert(dst_key.to_owned(), Value::Number(n));
        }
        _ => {}
    }
}

fn normalize_media_item(
    orig: &serde_json::Map<String, Value>,
    completion_type: i32,
) -> Option<Value> {
    let has_outer_id = ["id", "guggy_id", "gifId"]
        .iter()
        .any(|k| has_valid_item_id(orig, k));
    let mut norm = if !has_outer_id {
        if let Some(inner) = orig.get("content").and_then(Value::as_object) {
            let mut merged = inner.clone();
            for (k, v) in orig {
                if k.as_str() != "content" && !merged.contains_key(k) {
                    merged.insert(k.clone(), v.clone());
                }
            }
            merged
        } else {
            orig.clone()
        }
    } else {
        orig.clone()
    };

    match completion_type {
        COMPLETION_TYPE_GUGGY => {
            fill_missing_id(&mut norm, "id", "guggy_id");
            fill_missing_id(&mut norm, "guggy_id", "id");
        }
        COMPLETION_TYPE_GIF => {
            fill_missing_id(&mut norm, "id", "gifId");
            fill_missing_id(&mut norm, "gifId", "id");
        }
        _ => {}
    }

    if !has_valid_item_id(&norm, "id") {
        return None;
    }
    Some(Value::Object(norm))
}

/// Extracts and paginates trending GIF (`completion_type = 1`) or Guggy (`completion_type = 3`)
/// items from the `cmd = 1399, sub_cmd = 0` socket response (`trending_keyword.key_words`).
pub fn extract_trending_gifs_response(
    raw: &Value,
    completion_type: i32,
    offset: usize,
    limit: usize,
) -> Result<Value, MobileError> {
    let (target_type, list_key) = match completion_type {
        COMPLETION_TYPE_GIF => (TRENDING_TYPE_GIF, "gifs"),
        COMPLETION_TYPE_GUGGY => (TRENDING_TYPE_GUGGY, "guggys"),
        _ => {
            return Err(MobileError::InvalidArgument(format!(
                "Không có danh sách mặc định cho completion_type={completion_type}"
            )));
        }
    };

    let root = raw.get("data").filter(|v| v.is_object()).unwrap_or(raw);
    if !root.is_object() {
        return Err(MobileError::Transport(
            "Phản hồi lệnh 1399/0 không phải JSON object".into(),
        ));
    }

    let tk = match root.get("trending_keyword") {
        None => {
            return Err(MobileError::Transport(
                "Phản hồi lệnh 1399/0 thiếu trường trending_keyword".into(),
            ));
        }
        Some(v) => match v.as_object() {
            Some(obj) => obj,
            None => {
                return Err(MobileError::Transport(
                    "Trường trending_keyword của lệnh 1399/0 không phải object".into(),
                ));
            }
        },
    };

    let key_words: &[Value] = match tk.get("key_words") {
        None => &[][..],
        Some(Value::Array(arr)) => arr.as_slice(),
        Some(_) => {
            return Err(MobileError::Transport(
                "Trường trending_keyword.key_words của lệnh 1399/0 không phải mảng".into(),
            ));
        }
    };

    let mut matched_keywords = Vec::new();
    let mut all_items = Vec::new();
    for kw in key_words {
        let Some(kw_obj) = kw.as_object() else {
            return Err(MobileError::Transport(
                "Phần tử trong trending_keyword.key_words của lệnh 1399/0 không phải object"
                    .into(),
            ));
        };
        let kw_type = kw_obj.get("type").and_then(|v| {
            v.as_i64()
                .or_else(|| v.as_str().and_then(|s| s.trim().parse::<i64>().ok()))
        });
        if kw_type != Some(target_type) {
            continue;
        }
        matched_keywords.push(json!({
            "id": kw_obj.get("id").cloned().unwrap_or(Value::Null),
            "title": kw_obj.get("title").cloned().unwrap_or_else(|| json!("")),
            "title_eng": kw_obj.get("title_eng").cloned().unwrap_or_else(|| json!("")),
            "sub_title": kw_obj.get("sub_title").cloned().unwrap_or_else(|| json!("")),
            "sub_title_eng": kw_obj.get("sub_title_eng").cloned().unwrap_or_else(|| json!("")),
            "type": target_type,
        }));

        match kw_obj.get("trending_list") {
            None | Some(Value::Null) => {}
            Some(Value::Array(list)) => {
                let mut list_valid: usize = 0;
                for item in list {
                    let Some(orig) = item.as_object() else {
                        return Err(MobileError::Transport(
                            "Phần tử trong trending_list của lệnh 1399/0 không phải object".into(),
                        ));
                    };
                    if let Some(norm) = normalize_media_item(orig, completion_type) {
                        all_items.push(norm);
                        list_valid += 1;
                    }
                }
                if !list.is_empty() && list_valid == 0 {
                    return Err(MobileError::Transport(
                        "Danh sách trending_list của lệnh 1399/0 chứa phần tử thiếu id hợp lệ"
                            .into(),
                    ));
                }
            }
            Some(_) => {
                return Err(MobileError::Transport(
                    "Trường trending_list của lệnh 1399/0 không phải mảng".into(),
                ));
            }
        }
    }

    let paged: Vec<Value> = all_items.into_iter().skip(offset).take(limit).collect();
    let expired_time = root
        .get("expired_time")
        .and_then(|v| {
            v.as_i64()
                .or_else(|| v.as_str().and_then(|s| s.trim().parse::<i64>().ok()))
        })
        .unwrap_or(0);

    let mut out = serde_json::Map::new();
    out.insert(list_key.to_owned(), Value::Array(paged.clone()));
    out.insert("content".to_owned(), Value::Array(paged.clone()));
    out.insert("items".to_owned(), Value::Array(paged));
    out.insert("expired_time".to_owned(), json!(expired_time));
    out.insert("trending_keyword".to_owned(), Value::Array(matched_keywords));
    Ok(Value::Object(out))
}

/// Normalizes `cmd = 1480, sub_cmd = 4` search/default completion responses for GIF (`1`) and Guggy (`3`).
pub fn normalize_search_complete_gifs_response(
    raw: &Value,
    completion_type: i32,
) -> Result<Value, MobileError> {
    let list_key = match completion_type {
        COMPLETION_TYPE_GIF => "gifs",
        COMPLETION_TYPE_GUGGY => "guggys",
        _ => return Ok(raw.clone()),
    };

    let root = raw.get("data").filter(|v| v.is_object()).unwrap_or(raw);
    let Some(root_obj) = root.as_object() else {
        return Err(MobileError::Transport(
            "Phản hồi lệnh 1480/4 không phải JSON object".into(),
        ));
    };

    let raw_list: &[Value] = match ["content", list_key, "items"]
        .iter()
        .find_map(|&k| root_obj.get(k).filter(|v| !v.is_null()).map(|v| (k, v)))
    {
        Some((k, v)) => v.as_array().map(Vec::as_slice).ok_or_else(|| {
            MobileError::Transport(format!("Trường {k} của lệnh 1480/4 không phải mảng"))
        })?,
        None => {
            return Err(MobileError::Transport(
                "Phản hồi lệnh 1480/4 thiếu trường content".into(),
            ));
        }
    };

    let mut items = Vec::with_capacity(raw_list.len());
    for item in raw_list {
        let orig = item.as_object().ok_or_else(|| {
            MobileError::Transport(
                "Phần tử trong content của lệnh 1480/4 không phải object".into(),
            )
        })?;
        if let Some(norm) = normalize_media_item(orig, completion_type) {
            items.push(norm);
        }
    }
    if !raw_list.is_empty() && items.is_empty() {
        return Err(MobileError::Transport(
            "Danh sách content của lệnh 1480/4 chứa phần tử thiếu id hợp lệ".into(),
        ));
    }

    let mut out = root_obj.clone();
    out.insert(list_key.to_owned(), Value::Array(items.clone()));
    out.insert("content".to_owned(), Value::Array(items.clone()));
    out.insert("items".to_owned(), Value::Array(items));
    Ok(Value::Object(out))
}

/// Merges `cmd = 175/0` category metadata (`cate`) and `cmd = 172/4` sticker list (`list`).
pub fn merge_sticker_category_detail(cate_id: i32, cate_raw: &Value, list_raw: &Value) -> Value {
    let cate = cate_raw
        .get("cate")
        .filter(|v| !v.is_null())
        .cloned()
        .unwrap_or_else(|| cate_raw.clone());
    let list_val = if let Some(arr) = list_raw.as_array() {
        Value::Array(arr.clone())
    } else {
        ["list", "stickers", "items", "data"]
            .iter()
            .find_map(|k| list_raw.get(*k).filter(|v| v.is_array()).cloned())
            .unwrap_or_else(|| json!([]))
    };
    let mut out = serde_json::Map::new();
    out.insert("cate_id".to_owned(), json!(cate_id));
    out.insert("cate".to_owned(), cate);
    out.insert("list".to_owned(), list_val.clone());
    out.insert("stickers".to_owned(), list_val);
    if let Some(ver) = list_raw.get("version").filter(|v| !v.is_null()) {
        out.insert("version".to_owned(), ver.clone());
    }
    Value::Object(out)
}

/// Extracts the matching single message effect from `cmd = 1418/1` output when wrapped in a list.
pub fn extract_single_effect(raw: &Value, id: i32) -> Value {
    let arr_opt = if let Some(arr) = raw.as_array() {
        Some(arr.as_slice())
    } else {
        ["effects", "list", "items", "data"]
            .iter()
            .find_map(|k| raw.get(*k).and_then(Value::as_array).map(Vec::as_slice))
    };
    if let Some(arr) = arr_opt {
        let target = i64::from(id);
        let matched = arr.iter().find(|item| {
            ["id", "effect_id", "effectId"].iter().any(|k| {
                item.get(*k).is_some_and(|v| {
                    v.as_i64() == Some(target)
                        || v.as_str().and_then(|s| s.trim().parse::<i64>().ok()) == Some(target)
                })
            })
        });
        if let Some(item) = matched {
            return item.clone();
        }
        if arr.len() == 1 {
            return arr[0].clone();
        }
    }
    raw.clone()
}

fn parse_pos_i32_value(val: &Value) -> Option<i32> {
    match val {
        Value::Number(n) => n
            .as_i64()
            .filter(|&x| x > 0)
            .and_then(|x| i32::try_from(x).ok()),
        Value::String(s) => s.trim().parse::<i32>().ok().filter(|&x| x > 0),
        _ => None,
    }
}

fn parse_effect_entry_id(val: &Value) -> Option<i32> {
    parse_pos_i32_value(val).or_else(|| {
        ["id", "effect_id", "effectId"]
            .iter()
            .find_map(|&k| val.get(k).and_then(parse_pos_i32_value))
    })
}

/// Extracts sorted, deduplicated positive message effect IDs (capped at 255) from `settings.emoticonEffect`.
pub fn extract_emoticon_effect_ids(raw: &Value) -> Vec<i32> {
    let Some(candidate) = [
        raw.pointer("/data/settings/emoticonEffect"),
        raw.pointer("/data/emoticonEffect"),
        raw.pointer("/settings/emoticonEffect"),
        raw.get("emoticonEffect"),
    ]
    .into_iter()
    .flatten()
    .find(|v| !v.is_null()) else {
        return Vec::new();
    };

    let parsed_owned: Value;
    let target = match candidate {
        Value::String(s) => {
            let Ok(v) = serde_json::from_str::<Value>(s.trim()) else {
                return Vec::new();
            };
            parsed_owned = v;
            &parsed_owned
        }
        other => other,
    };

    let mut ids = BTreeSet::new();
    match target {
        Value::Object(map) => {
            for (k, v) in map {
                if let Some(id) = parse_effect_entry_id(v)
                    .or_else(|| k.trim().parse::<i32>().ok().filter(|&x| x > 0))
                {
                    ids.insert(id);
                }
            }
        }
        Value::Array(arr) => {
            for item in arr {
                if let Some(id) = parse_effect_entry_id(item) {
                    ids.insert(id);
                }
            }
        }
        _ => {}
    }

    ids.into_iter().take(255).collect()
}

/// Extracts `empty_keyword` for `completion_type` from `searchFunctions` in `getListZaloSettings`.
pub fn extract_default_search_keyword(raw: &Value, completion_type: i32) -> Option<String> {
    let candidate = [
        raw.pointer("/data/settings/searchFunctions"),
        raw.pointer("/data/searchFunctions"),
        raw.pointer("/settings/searchFunctions"),
        raw.get("searchFunctions"),
    ]
    .into_iter()
    .flatten()
    .find(|v| !v.is_null())?;

    let parsed_owned: Value;
    let items = match candidate {
        Value::Array(arr) => arr.as_slice(),
        Value::String(s) => {
            parsed_owned = serde_json::from_str::<Value>(s.trim()).ok()?;
            parsed_owned.as_array()?.as_slice()
        }
        _ => return None,
    };

    let target = i64::from(completion_type);
    for item in items {
        let ct = item
            .get("completionType")
            .or_else(|| item.get("completion_type"))
            .and_then(|v| {
                v.as_i64()
                    .or_else(|| v.as_str().and_then(|s| s.trim().parse::<i64>().ok()))
            });
        if ct == Some(target) {
            if let Some(kw) = item
                .get("empty_keyword")
                .or_else(|| item.get("emptyKeyword"))
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                return Some(kw.to_owned());
            }
        }
    }
    None
}

/// Builds the default-keyword `tracking_json` payload for `cmd = 1480/4` (`va2.java:126-143`).
pub fn build_default_search_tracking_json(completion_type: i32, keyword: &str) -> String {
    json!({
        "source": 0,
        "default_kwd": 1,
        "kwd": keyword,
        "type": completion_type,
    })
    .to_string()
}

// ---------------------------------------------------------------------------
// 4. Unit tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sticker_categories_and_recommended_and_lists_byte_layouts() {
        assert_eq!(
            build_sticker_categories_params(),
            vec![1, 0, 0, 0, 0, 0, 0, 0, 0, 0]
        );
        assert_eq!(
            build_sticker_category_info_params(42),
            42_i32.to_le_bytes().to_vec()
        );

        let cat_stickers = build_sticker_category_stickers_params(42, 18, -1);
        assert_eq!(cat_stickers.len(), 12);
        assert_eq!(&cat_stickers[0..4], &42_i32.to_le_bytes());
        assert_eq!(&cat_stickers[4..8], &18_i32.to_le_bytes());
        assert_eq!(&cat_stickers[8..12], &(-1_i32).to_le_bytes());

        assert!(build_recommended_stickers_params().is_empty());

        let ai = build_ai_sticker_list_params();
        assert_eq!(ai.len(), 9);
        assert_eq!(ai[0], CLIENT_TYPE_IOS);
        assert_eq!(&ai[1..5], &CLIENT_VERSION_IOS.to_le_bytes());
        assert_eq!(&ai[5..9], &1_i32.to_le_bytes());

        let pers = build_personalized_sticker_list_params();
        assert_eq!(pers.len(), 5);
        assert_eq!(pers[0], CLIENT_TYPE_IOS);
        assert_eq!(&pers[1..5], &CLIENT_VERSION_IOS.to_le_bytes());

        let tenor = build_tenor_sticker_mapping_params();
        assert_eq!(tenor.len(), 9);
        assert_eq!(&tenor[0..4], &1_i32.to_le_bytes());
        assert_eq!(&tenor[4..8], &CLIENT_VERSION_IOS.to_le_bytes());
        assert_eq!(tenor[8], 1);
    }

    #[test]
    fn sticker_suggestion_update_personalized_search_and_effects_layouts() {
        let sug = build_sticker_suggestion_params("hello").unwrap();
        assert_eq!(sug.len(), 20);
        assert_eq!(&sug[0..2], &5_u16.to_le_bytes());
        assert_eq!(&sug[2..7], b"hello");
        assert_eq!(&sug[7..16], &[0xFF_u8; 9]);
        assert_eq!(&sug[16..20], &0_i32.to_le_bytes());

        let upd = build_update_personalized_sticker_list_params(7, &[101, 202]).unwrap();
        assert_eq!(upd.len(), 19);
        assert_eq!(upd[0], CLIENT_TYPE_IOS);
        assert_eq!(&upd[1..5], &CLIENT_VERSION_IOS.to_le_bytes());
        assert_eq!(&upd[5..9], &7_i32.to_le_bytes());
        assert_eq!(&upd[9..11], &2_i16.to_le_bytes());
        assert_eq!(&upd[11..15], &101_i32.to_le_bytes());
        assert_eq!(&upd[15..19], &202_i32.to_le_bytes());

        let search = build_sticker_search_params(COMPLETION_TYPE_GIF, "cat", 10, 1, "").unwrap();
        assert_eq!(search.len(), 33);
        assert_eq!(search[0], CLIENT_TYPE_IOS);
        assert_eq!(&search[1..5], &CLIENT_VERSION_IOS.to_le_bytes());
        assert_eq!(&search[5..9], &0_i32.to_le_bytes()); // tracking_json len
        assert_eq!(&search[9..13], &1_i32.to_le_bytes()); // deviceType
        assert_eq!(&search[13..17], &1_i32.to_le_bytes()); // completionType = 1 (GIF)
        assert_eq!(&search[17..19], &10_i16.to_le_bytes()); // limit
        assert_eq!(&search[19..23], &3_i32.to_le_bytes()); // keyword len
        assert_eq!(&search[23..26], b"cat");
        assert_eq!(search[26], 1); // is_group
        assert_eq!(&search[27..33], &[0xFF, 0xFF, 0x00, 0xFF, 0xFF, 0x00]);
        assert!(matches!(
            build_sticker_search_params(COMPLETION_TYPE_GIF, "", 10, 0, ""),
            Err(MobileError::InvalidArgument(_))
        ));
        assert!(matches!(
            build_sticker_search_params(COMPLETION_TYPE_GUGGY, "   ", 10, 0, ""),
            Err(MobileError::InvalidArgument(_))
        ));

        let eff = build_message_effects_params(&[5, 9]).unwrap();
        assert_eq!(eff.len(), 23);
        assert_eq!(eff[0], 2);
        assert_eq!(&eff[1..5], &5_i32.to_le_bytes());
        assert_eq!(&eff[5..9], &9_i32.to_le_bytes());
        assert_eq!(&eff[9..13], &1_i32.to_le_bytes());
        assert_eq!(&eff[13..17], &CLIENT_VERSION_IOS.to_le_bytes());
        assert_eq!(eff[17], 1);
        assert_eq!(&eff[18..22], &0_i32.to_le_bytes());
        assert_eq!(eff[22], MESSAGE_EFFECT_SCENE_CHAT);
        assert!(matches!(
            build_message_effects_params(&[]),
            Err(MobileError::InvalidArgument(_))
        ));
        assert!(matches!(
            build_message_effects_params(&[0]),
            Err(MobileError::InvalidArgument(_))
        ));
        assert!(matches!(
            build_message_effects_params(&[1, -2]),
            Err(MobileError::InvalidArgument(_))
        ));
    }

    #[test]
    fn cdn_header_merge_and_effect_helpers_behave_accurately() {
        let mut raw_hdr = Vec::new();
        raw_hdr.extend_from_slice(&20_000_i32.to_le_bytes());
        raw_hdr.extend_from_slice(&3_i32.to_le_bytes());
        raw_hdr.extend_from_slice(&99_i32.to_le_bytes());
        raw_hdr.extend_from_slice(&7_i32.to_le_bytes());
        raw_hdr.extend_from_slice(b"WEBPDATA");
        assert_eq!(
            parse_sticker_cdn_header(&raw_hdr),
            Some(StickerCdnHeader {
                magic: 20_000,
                cid: 3,
                sid: 99,
                stype: 7
            })
        );
        assert_eq!(parse_sticker_cdn_header(b"{\"error\":1}"), None);
        assert_eq!(parse_sticker_cdn_header(&raw_hdr[..12]), None);

        let merged = merge_sticker_category_detail(
            3,
            &json!({"cate": {"id": 3, "name": "Cat Pack"}}),
            &json!({"list": [{"id": 99}], "version": 12}),
        );
        assert_eq!(merged["cate_id"], 3);
        assert_eq!(merged["cate"]["name"], "Cat Pack");
        assert_eq!(merged["list"][0]["id"], 99);
        assert_eq!(merged["stickers"][0]["id"], 99);
        assert_eq!(merged["version"], 12);

        let eff = extract_single_effect(
            &json!({"effects": [{"id": 1, "name": "a"}, {"id": 42, "name": "heart"}]}),
            42,
        );
        assert_eq!(eff["name"], "heart");
    }

    #[test]
    fn settings_extractors_and_default_tracking_work() {
        assert_eq!(
            extract_emoticon_effect_ids(&json!({
                "data": { "settings": { "emoticonEffect": { "smile": 1, "heart": 2 } } }
            })),
            vec![1, 2]
        );
        assert_eq!(
            extract_emoticon_effect_ids(&json!({
                "data": { "emoticonEffect": r#"{"a":5,"b":3,"c":0,"d":-1,"e":3}"# }
            })),
            vec![3, 5]
        );
        assert_eq!(
            extract_emoticon_effect_ids(&json!({
                "settings": { "emoticonEffect": [10, "20", { "id": 30 }, { "effectId": 40 }, 0, -5] }
            })),
            vec![10, 20, 30, 40]
        );
        let many: Vec<i32> = (1_i32..=300_i32).collect();
        let capped = extract_emoticon_effect_ids(&json!({ "emoticonEffect": many }));
        assert_eq!(capped.len(), 255);
        assert_eq!(capped[0], 1);
        assert_eq!(capped[254], 255);
        assert!(extract_emoticon_effect_ids(&json!({ "data": {} })).is_empty());

        let search_settings = json!({
            "data": {
                "settings": {
                    "searchFunctions": [
                        { "command": "@GIF", "completionType": 1, "empty_keyword": "trending" },
                        { "command": "@GUGGY", "completionType": 3, "emptyKeyword": " hello " }
                    ]
                }
            }
        });
        assert_eq!(
            extract_default_search_keyword(&search_settings, COMPLETION_TYPE_GIF),
            Some("trending".to_owned())
        );
        assert_eq!(
            extract_default_search_keyword(&search_settings, COMPLETION_TYPE_GUGGY),
            Some("hello".to_owned())
        );
        assert_eq!(
            extract_default_search_keyword(&search_settings, COMPLETION_TYPE_STICKER),
            None
        );

        let stringified = json!({
            "searchFunctions": r#"[{"completion_type":"1","empty_keyword":"  "},{"completion_type":3,"empty_keyword":"yay"}]"#
        });
        assert_eq!(
            extract_default_search_keyword(&stringified, COMPLETION_TYPE_GIF),
            None
        );
        assert_eq!(
            extract_default_search_keyword(&stringified, COMPLETION_TYPE_GUGGY),
            Some("yay".to_owned())
        );

        let tracking: Value = serde_json::from_str(&build_default_search_tracking_json(
            COMPLETION_TYPE_GIF,
            "trending",
        ))
        .unwrap();
        assert_eq!(tracking["source"], 0);
        assert_eq!(tracking["default_kwd"], 1);
        assert_eq!(tracking["kwd"], "trending");
        assert_eq!(tracking["type"], COMPLETION_TYPE_GIF);
    }

    #[test]
    fn trending_stickers_params_layout_and_extractor() {
        let params = build_trending_stickers_params();
        assert_eq!(params.len(), 9);
        assert_eq!(&params[0..4], &1_i32.to_le_bytes());
        assert_eq!(&params[4..8], &CLIENT_VERSION_IOS.to_le_bytes());
        assert_eq!(params[8], 1_u8);

        let raw = json!({
            "expired_time": 86400,
            "trending_keyword": {
                "icon_url": "https://cdn.zalo.invalid/icon.png",
                "key_words": [
                    {
                        "id": 1,
                        "title": "Sticker",
                        "type": 0,
                        "trending_list": [{ "order": 0, "Cate_id": 10, "Sticker_id": 20 }]
                    },
                    {
                        "id": 2,
                        "title": "GIF",
                        "type": 1,
                        "trending_list": [
                            { "order": 0, "gifId": "gif_1", "thumbGif": { "url": "https://cdn.zalo.invalid/1.gif" } },
                            { "order": 1, "gifId": "gif_2", "thumbGif": { "url": "https://cdn.zalo.invalid/2.gif" } },
                            { "order": 2, "id": "gif_3", "thumbGif": { "url": "https://cdn.zalo.invalid/3.gif" } }
                        ]
                    },
                    {
                        "id": 3,
                        "title": "Guggy",
                        "title_eng": "Guggy EN",
                        "sub_title": "Sub",
                        "sub_title_eng": "Sub EN",
                        "type": 2,
                        "trending_list": [
                            {
                                "order": 0,
                                "guggy_id": "gug_1",
                                "thumb": { "url": "https://cdn.zalo.invalid/t1.webp" },
                                "small": { "url": "https://cdn.zalo.invalid/s1.webp" },
                                "normal": { "url": "https://cdn.zalo.invalid/n1.webp" }
                            },
                            {
                                "order": 1,
                                "id": "gug_2_existing",
                                "guggy_id": "gug_2_ignored",
                                "thumb": { "url": "https://cdn.zalo.invalid/t2.webp" }
                            }
                        ]
                    }
                ]
            }
        });

        let gif_page = extract_trending_gifs_response(&raw, COMPLETION_TYPE_GIF, 1, 2).unwrap();
        assert_eq!(gif_page["expired_time"], 86400);
        assert_eq!(gif_page["gifs"].as_array().unwrap().len(), 2);
        assert_eq!(gif_page["gifs"][0]["id"], "gif_2");
        assert_eq!(gif_page["gifs"][0]["gifId"], "gif_2");
        assert_eq!(gif_page["gifs"][1]["id"], "gif_3");
        assert_eq!(gif_page["gifs"][1]["gifId"], "gif_3");
        assert_eq!(gif_page["content"], gif_page["gifs"]);
        assert_eq!(gif_page["items"], gif_page["gifs"]);
        assert_eq!(gif_page["trending_keyword"].as_array().unwrap().len(), 1);
        assert_eq!(gif_page["trending_keyword"][0]["type"], TRENDING_TYPE_GIF);

        let gug_page = extract_trending_gifs_response(&raw, COMPLETION_TYPE_GUGGY, 0, 10).unwrap();
        assert_eq!(gug_page["guggys"].as_array().unwrap().len(), 2);
        assert_eq!(gug_page["guggys"][0]["id"], "gug_1");
        assert_eq!(gug_page["guggys"][0]["guggy_id"], "gug_1");
        assert_eq!(gug_page["guggys"][1]["id"], "gug_2_existing");
        assert_eq!(gug_page["trending_keyword"][0]["title_eng"], "Guggy EN");

        let only_0_1 = json!({
            "data": {
                "expired_time": 100,
                "trending_keyword": {
                    "key_words": [
                        { "id": 1, "type": 0, "trending_list": [{ "Sticker_id": 1 }] },
                        { "id": 2, "type": 1, "trending_list": [{ "gifId": "g1" }] }
                    ]
                }
            }
        });
        let empty_gug =
            extract_trending_gifs_response(&only_0_1, COMPLETION_TYPE_GUGGY, 0, 10).unwrap();
        assert_eq!(empty_gug["guggys"], json!([]));
        assert_eq!(empty_gug["content"], json!([]));
        assert_eq!(empty_gug["items"], json!([]));
        assert_eq!(empty_gug["expired_time"], 100);

        for malformed in [
            json!("not_an_object"),
            json!({ "data": {} }),
            json!({ "trending_keyword": "not_an_object" }),
            json!({ "trending_keyword": { "key_words": "not_an_array" } }),
            json!({ "trending_keyword": { "key_words": [{ "type": 1, "trending_list": "not_an_array" }] } }),
        ] {
            assert!(
                matches!(
                    extract_trending_gifs_response(&malformed, COMPLETION_TYPE_GIF, 0, 10),
                    Err(MobileError::Transport(_))
                ),
                "expected Transport error for {malformed}"
            );
        }

        assert!(matches!(
            extract_trending_gifs_response(&raw, 0, 0, 10),
            Err(MobileError::InvalidArgument(_))
        ));

        for malformed_trending in [
            json!({ "trending_keyword": { "key_words": [{ "type": 2, "trending_list": [17] }] } }),
            json!({ "trending_keyword": { "key_words": [{ "type": 2, "trending_list": [{}] }] } }),
        ] {
            assert!(
                matches!(
                    extract_trending_gifs_response(&malformed_trending, COMPLETION_TYPE_GUGGY, 0, 10),
                    Err(MobileError::Transport(_))
                ),
                "expected Transport error for {malformed_trending}"
            );
        }

        let empty_list = json!({
            "trending_keyword": {
                "key_words": [{ "id": 1, "type": 2, "trending_list": [] }]
            }
        });
        let empty_gug_list =
            extract_trending_gifs_response(&empty_list, COMPLETION_TYPE_GUGGY, 0, 10).unwrap();
        assert_eq!(empty_gug_list["guggys"], json!([]));
        assert_eq!(empty_gug_list["content"], json!([]));
        assert_eq!(empty_gug_list["items"], json!([]));

        let partial_valid = json!({
            "trending_keyword": {
                "key_words": [{
                    "id": 1,
                    "type": 2,
                    "trending_list": [{ "guggy_id": "g1" }, {}]
                }]
            }
        });
        let partial_out =
            extract_trending_gifs_response(&partial_valid, COMPLETION_TYPE_GUGGY, 0, 10).unwrap();
        assert_eq!(partial_out["guggys"].as_array().unwrap().len(), 1);
        assert_eq!(partial_out["guggys"][0]["id"], "g1");
        assert_eq!(partial_out["guggys"][0]["guggy_id"], "g1");
    }

    #[test]
    fn normalize_search_complete_gifs_response_handles_nested_direct_empty_and_errors() {
        let nested_gug = json!({
            "error_code": 0,
            "data": {
                "content": [
                    { "type": 3, "content": { "guggy_id": "gug_1", "thumb": { "url": "https://cdn.zalo.invalid/t.webp" } } }
                ]
            }
        });
        let norm_gug =
            normalize_search_complete_gifs_response(&nested_gug, COMPLETION_TYPE_GUGGY).unwrap();
        assert_eq!(norm_gug["guggys"].as_array().unwrap().len(), 1);
        assert_eq!(norm_gug["guggys"][0]["id"], "gug_1");
        assert_eq!(norm_gug["guggys"][0]["guggy_id"], "gug_1");
        assert_eq!(norm_gug["guggys"][0]["type"], 3);
        assert_eq!(norm_gug["content"], norm_gug["guggys"]);
        assert_eq!(norm_gug["items"], norm_gug["guggys"]);

        let direct_gif = json!({
            "data": {
                "content": [{ "gifId": "gif_direct_1" }]
            }
        });
        let norm_gif =
            normalize_search_complete_gifs_response(&direct_gif, COMPLETION_TYPE_GIF).unwrap();
        assert_eq!(norm_gif["gifs"].as_array().unwrap().len(), 1);
        assert_eq!(norm_gif["gifs"][0]["id"], "gif_direct_1");
        assert_eq!(norm_gif["gifs"][0]["gifId"], "gif_direct_1");
        assert_eq!(norm_gif["content"], norm_gif["gifs"]);
        assert_eq!(norm_gif["items"], norm_gif["gifs"]);

        let empty_content = json!({ "data": { "content": [] } });
        let norm_empty =
            normalize_search_complete_gifs_response(&empty_content, COMPLETION_TYPE_GUGGY)
                .unwrap();
        assert_eq!(norm_empty["guggys"], json!([]));
        assert_eq!(norm_empty["content"], json!([]));
        assert_eq!(norm_empty["items"], json!([]));

        for bad in [
            json!({ "data": {} }),
            json!({ "data": { "content": [17] } }),
            json!({ "data": { "content": [{}] } }),
        ] {
            assert!(
                matches!(
                    normalize_search_complete_gifs_response(&bad, COMPLETION_TYPE_GUGGY),
                    Err(MobileError::Transport(_))
                ),
                "expected Transport error for {bad}"
            );
        }
    }
}
