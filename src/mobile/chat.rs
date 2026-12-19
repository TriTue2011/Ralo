//! Native iOS 261002 chat wire codecs, unified ingress, and socket listener.
use super::*;
use base64::{Engine as _, engine::general_purpose::STANDARD};
use crypto::{ChatElementFrame, aes_cbc_decrypt, aes_cbc_encrypt, md5_hex};
use transport::BinaryCommand;
use upload::{ChatUploadKind, UploadedChatMedia, upload_chat_media};

pub const CMD_LAST_SEEN_REACTION_PUSH: i16 = 137;

fn invalid() -> MobileError { MobileError::InvalidArgument("Gói chữ Điện thoại không hợp lệ".into()) }

fn random_tracking() -> Result<String, MobileError> {
    let mut iv = [0_u8; 16];
    getrandom::fill(&mut iv).map_err(|_| invalid())?;
    Ok(iv.iter().map(|b| format!("{b:02x}")).collect::<String>())
}

fn clamp_utf8(raw: &str, max_bytes: usize) -> &[u8] {
    let bytes = raw.as_bytes();
    if bytes.len() <= max_bytes {
        return bytes;
    }
    let mut end = max_bytes;
    while end > 0 && (bytes[end] & 0xC0) == 0x80 {
        end -= 1;
    }
    &bytes[..end]
}

fn dest_for_thread(
    is_group: bool,
    thread_id: i64,
    session: &MobileSession,
) -> Result<(i32, i8), MobileError> {
    if thread_id <= 0 {
        return Err(invalid());
    }
    let raw = if !is_group && thread_id == session.uid {
        session.send_to_me_id
    } else {
        thread_id
    };
    let dest = u32::try_from(raw).map_err(|_| invalid())? as i32;
    let dest_type = if is_group { 4 } else { 3 };
    Ok((dest, dest_type))
}

fn adts_duration_ms(data: &[u8]) -> u64 {
    const RATES: [u64; 13] = [
        96_000, 88_200, 64_000, 48_000, 44_100, 32_000, 24_000, 22_050, 16_000, 12_000, 11_025,
        8_000, 7_350,
    ];
    let mut at = 0_usize;
    let mut samples = 0_u64;
    let mut rate = 0_u64;
    while at + 7 <= data.len() {
        let h = &data[at..at + 7];
        if h[0] != 0xFF || (h[1] & 0xF6) != 0xF0 {
            break;
        }
        let sf_idx = ((h[2] >> 2) & 0x0F) as usize;
        let Some(&sr) = RATES.get(sf_idx) else {
            break;
        };
        let frame_len =
            (((h[3] & 3) as usize) << 11) | ((h[4] as usize) << 3) | ((h[5] >> 5) as usize);
        let hdr_len = if (h[1] & 1) == 1 { 7 } else { 9 };
        if frame_len <= hdr_len || at + frame_len > data.len() {
            break;
        }
        rate = sr;
        samples = samples.saturating_add(1024 * (u64::from(h[6] & 3) + 1));
        at += frame_len;
    }
    if samples > 0 && rate > 0 {
        (samples.saturating_mul(1000) / rate).max(1_000)
    } else {
        1_000
    }
}

/// Maps Zalo string `msgType` to the native `i32` server message subtype
/// (`ZolaModels.swift:1286-1323`, `rfg.java:1057-1120`, `pc.java:74-211`).
pub fn wire_server_msg_type(msg_type: &str) -> i32 {
    let mt = msg_type.trim().to_ascii_lowercase();
    match mt.as_str() {
        "chat.voice" => 31,
        "chat.photo" | "photo" | "image" => 32,
        "chat.sticker" | "sticker" => 36,
        "chat.doodle" => 37,
        "chat.recommended" => 38,
        "chat.list.action" => 42,
        "chat.location.new" => 43,
        "chat.video.msg" => 44,
        "chat.undo" => 45,
        "share.file" | "file" => 46,
        "chat.delete" => 47,
        "chat.ecard" => 48,
        "chat.gif" => 49,
        "chat.video.live.msg" => 50,
        "chat.webcontent" | "chat.link" => 52,
        "chat.video.memo" => 53,
        "chat.sync.theme" => 54,
        "chat.reaction" => 55,
        "chat.livelocation" => 59,
        "chat.webcontent.v2" => 61,
        _ if mt.contains("voice") => 31,
        _ if mt.ends_with(".gif") => 49,
        _ if mt.contains("photo") || mt.contains("image") => 32,
        _ if mt.contains("sticker") || mt.contains("emoticon") => 36,
        _ if mt.contains("doodle") => 37,
        _ if mt.contains("recommend") => 38,
        _ if mt.contains("location") => 43,
        _ if mt.contains("video") => 44,
        _ if mt.contains("file") => 46,
        _ => 1,
    }
}

fn encode_mentions_tag11(text: &str, mentions: &[Value], out: &mut Vec<u8>) -> Result<(), MobileError> {
    let count = u16::try_from(mentions.len()).map_err(|_| invalid())?;
    let utf16_len = text.encode_utf16().count();
    let mut encoded = Vec::with_capacity(3 + mentions.len() * 9);
    encoded.push(11_u8);
    encoded.extend_from_slice(&count.to_le_bytes());
    for m in mentions {
        let pos = m["pos"]
            .as_i64()
            .or_else(|| m["pos"].as_str().and_then(|s| s.trim().parse().ok()))
            .ok_or_else(invalid)?;
        let len = m["len"]
            .as_i64()
            .or_else(|| m["len"].as_str().and_then(|s| s.trim().parse().ok()))
            .ok_or_else(invalid)?;
        let uid = m["uid"]
            .as_i64()
            .or_else(|| m["uid"].as_str().and_then(|s| s.trim().parse().ok()))
            .unwrap_or(0);
        let mtype = m["type"]
            .as_i64()
            .or_else(|| m["type"].as_str().and_then(|s| s.trim().parse().ok()))
            .unwrap_or(if uid == -1 { 1 } else { 0 });
        if pos < 0 || len <= 0 {
            return Err(invalid());
        }
        let pos_u16 = i16::try_from(pos).map_err(|_| invalid())?;
        let len_u16 = i16::try_from(len).map_err(|_| invalid())?;
        let end = (pos as usize).checked_add(len as usize).filter(|e| *e <= utf16_len);
        if end.is_none() {
            return Err(invalid());
        }
        let mtype_i8 = i8::try_from(mtype).map_err(|_| invalid())?;
        encoded.push(mtype_i8 as u8);
        encoded.extend_from_slice(&pos_u16.to_le_bytes());
        encoded.extend_from_slice(&len_u16.to_le_bytes());
        if mtype_i8 == 0 {
            let uid32 = u32::try_from(uid).ok().filter(|&v| v > 0).ok_or_else(invalid)?;
            encoded.extend_from_slice(&(uid32 as i32).to_le_bytes());
        }
    }
    out.extend_from_slice(&encoded);
    Ok(())
}

fn push_tracking_tag5(tracking: &str, cid: i64, props: &mut Vec<u8>) -> Result<(), MobileError> {
    if tracking.bytes().any(|b| b == b'"' || b == b'\\') {
        return Err(invalid());
    }
    let ref_json = format!("{{\"id\":\"{tracking}\",\"ts\":{cid},\"logSrcType\":5,\"fwLvl\":0}}");
    let ref_len = i32::try_from(ref_json.len()).map_err(|_| invalid())?;
    props.push(5_u8);
    props.extend_from_slice(&3_i32.to_le_bytes());
    props.extend_from_slice(&ref_len.to_le_bytes());
    props.extend_from_slice(ref_json.as_bytes());
    Ok(())
}

pub fn encode_quote_tag2(
    quote: &crate::mobile::msg_ops::QuoteData<'_>,
    wire_mt: i16,
    out: &mut Vec<u8>,
) -> Result<(), MobileError> {
    let qmsg_b = quote.qmsg.as_bytes();
    let attach_b = quote.attach_json.as_bytes();
    let qmsg_len = u16::try_from(qmsg_b.len()).map_err(|_| invalid())?;
    let attach_len = u16::try_from(attach_b.len()).map_err(|_| invalid())?;
    let ts = if quote.ts_ms > 0 {
        quote.ts_ms
    } else {
        quote.cli_msg_id
    };
    out.push(2_u8);
    out.extend_from_slice(&quote.owner_id.to_le_bytes());
    out.extend_from_slice(&quote.cli_msg_id.to_le_bytes());
    out.extend_from_slice(&quote.global_msg_id.to_le_bytes());
    out.extend_from_slice(&ts.to_le_bytes());
    out.extend_from_slice(&wire_mt.to_le_bytes());
    out.extend_from_slice(&qmsg_len.to_le_bytes());
    out.extend_from_slice(qmsg_b);
    out.extend_from_slice(&attach_len.to_le_bytes());
    out.extend_from_slice(attach_b);
    out.extend_from_slice(&quote.qmsg_ttl.to_le_bytes());
    Ok(())
}

pub fn encode_styles_tag15(text_props_json: &str, out: &mut Vec<u8>) -> Result<(), MobileError> {
    let bytes = text_props_json.as_bytes();
    let len = i32::try_from(bytes.len()).map_err(|_| invalid())?;
    out.push(15_u8);
    out.extend_from_slice(&len.to_le_bytes());
    out.extend_from_slice(bytes);
    Ok(())
}

/// Group text body with optional mentions (`Tag 11`), quote (`Tag 2`), TTL (`Tag 8`),
/// and styles (`Tag 15`). Returns `(201, text)` when no TLV props, or
/// `(207, i16LE(1) || u8(prop_count) || props || text)`.
pub fn group_text_body_ext(
    text: &str,
    mentions: &[Value],
    ttl_ms: u64,
    quote: Option<(&crate::mobile::msg_ops::QuoteData<'_>, i16)>,
    text_properties_json: Option<&str>,
) -> Result<(i16, Vec<u8>), MobileError> {
    if text.is_empty() {
        return Err(invalid());
    }
    let mut prop_count = 0_u8;
    let mut props = Vec::new();
    if !mentions.is_empty() {
        encode_mentions_tag11(text, mentions, &mut props)?;
        prop_count = prop_count.checked_add(1).ok_or_else(invalid)?;
    }
    if let Some((q, wire_mt)) = quote {
        encode_quote_tag2(q, wire_mt, &mut props)?;
        prop_count = prop_count.checked_add(1).ok_or_else(invalid)?;
    }
    if ttl_ms > 0 {
        let ttl_i64 = i64::try_from(ttl_ms).map_err(|_| invalid())?;
        props.push(8_u8);
        props.extend_from_slice(&ttl_i64.to_le_bytes());
        prop_count = prop_count.checked_add(1).ok_or_else(invalid)?;
    }
    if let Some(tp) = text_properties_json.filter(|s| !s.is_empty()) {
        encode_styles_tag15(tp, &mut props)?;
        prop_count = prop_count.checked_add(1).ok_or_else(invalid)?;
    }
    if prop_count == 0 {
        return Ok((201, text.as_bytes().to_vec()));
    }
    let mut out = Vec::with_capacity(3 + props.len() + text.len());
    out.extend_from_slice(&1_i16.to_le_bytes());
    out.push(prop_count);
    out.extend_from_slice(&props);
    out.extend_from_slice(text.as_bytes());
    Ok((207, out))
}

/// Group text body: `(201, text)` when no TLV props, or
/// `(207, i16LE(1) || u8(prop_count) || [Tag 11 mentions] || [Tag 8 ttl] || text)`
/// (`ZolaCrypto.swift:921-1035`, `g1v.java:729-1347`, `gco.java:37`).
pub fn group_text_body(
    text: &str,
    mentions: &[Value],
    ttl_ms: u64,
) -> Result<(i16, Vec<u8>), MobileError> {
    group_text_body_ext(text, mentions, ttl_ms, None, None)
}

/// Exact 28-byte LE recall payload (`ZolaMessageActions.swift:41-47`, `g1v.java:4882-4895`).
pub fn recall_body(
    thread_id: i32,
    cli_msg_id: i64,
    global_msg_id: i64,
    wire_mt: i32,
    sender_id: i32,
) -> Vec<u8> {
    let mut out = Vec::with_capacity(28);
    out.extend_from_slice(&thread_id.to_le_bytes());
    out.extend_from_slice(&cli_msg_id.to_le_bytes());
    out.extend_from_slice(&global_msg_id.to_le_bytes());
    out.extend_from_slice(&wire_mt.to_le_bytes());
    out.extend_from_slice(&sender_id.to_le_bytes());
    out
}

/// Native delete JSON payload (`kqv.java:39-61`, `u6x.java:131-147`, `iqv.java:23-63`,
/// `he7.java:17-22`, `qe7.java:29-196`, `bb20.java:66-86`).
/// `thread_id`, `own_uid`, `owner_uid` are `i64` so unsigned 32-bit IDs > `i32::MAX`
/// (`2_147_483_648..=4_294_967_295`) stay positive in JSON `"ti"`, `"si"`, `"di"`.
pub fn delete_for_me_body(
    is_group: bool,
    thread_id: i64,
    own_uid: i64,
    owner_uid: i64,
    cli_msg_id: &str,
    global_msg_id: &str,
    wire_mt: i32,
    only_me: bool,
    action_cmi: i64,
) -> Value {
    let di = if is_group || owner_uid == own_uid {
        thread_id
    } else {
        own_uid
    };
    json!({
        "cmi": action_cmi,
        "il": if only_me { 1 } else { 2 },
        "data": [{
            "t": if is_group { 3 } else { 1 },
            "ti": thread_id,
            "si": owner_uid,
            "di": di,
            "cmi": cli_msg_id,
            "gmi": global_msg_id,
            "mt": wire_mt,
        }]
    })
}

/// Native reaction bubble body (`subCmd=55` prefix + empty media fields + param JSON;
/// `g1v.java:1734-1752`, `ZolaGroupMedia.swift:53`, `ZolaCrypto.swift:1091-1176`).
pub fn reaction_body(param_json: &str) -> Result<Vec<u8>, MobileError> {
    let valid_obj = serde_json::from_str::<Value>(param_json)
        .ok()
        .filter(|v| v.is_object())
        .is_some();
    if !valid_obj {
        return Err(invalid());
    }
    build_media_bubble_body(55, true, 0, "", "", "", "", "", "", param_json, 0, None)
}

fn build_media_bubble_body_inner(
    sub_cmd: i16,
    with_prefix: bool,
    cid: i64,
    tracking: &str,
    title: &str,
    desc: &str,
    href: &str,
    thumb: &str,
    action: &str,
    param_json: &str,
    ttl_ms: u64,
    extra_json: Option<&str>,
    mentions: &[Value],
) -> Result<Vec<u8>, MobileError> {
    let mut prop_count = 0_u8;
    let mut props = Vec::new();
    if !mentions.is_empty() {
        encode_mentions_tag11(desc, mentions, &mut props)?;
        prop_count = prop_count.checked_add(1).ok_or_else(invalid)?;
    }
    if !tracking.is_empty() {
        push_tracking_tag5(tracking, cid, &mut props)?;
        prop_count = prop_count.checked_add(1).ok_or_else(invalid)?;
    }
    if ttl_ms > 0 {
        let ttl_i64 = i64::try_from(ttl_ms).map_err(|_| invalid())?;
        props.push(8_u8);
        props.extend_from_slice(&ttl_i64.to_le_bytes());
        prop_count = prop_count.checked_add(1).ok_or_else(invalid)?;
    }
    if let Some(extra) = extra_json.filter(|s| !s.is_empty()) {
        let extra_len = i32::try_from(extra.len()).map_err(|_| invalid())?;
        props.push(16_u8);
        props.extend_from_slice(&extra_len.to_le_bytes());
        props.extend_from_slice(extra.as_bytes());
        prop_count = prop_count.checked_add(1).ok_or_else(invalid)?;
    }
    if !with_prefix && prop_count > 0 {
        return Err(invalid());
    }

    let title_b = clamp_utf8(title, 2_048);
    let desc_b = clamp_utf8(desc, 4_096);
    let href_b = clamp_utf8(href, 4_096);
    let thumb_b = clamp_utf8(thumb, 4_096);
    let action_b = clamp_utf8(action, 256);
    let param_b = clamp_utf8(param_json, 16_384);

    let mut out = Vec::with_capacity(
        3 + props.len()
            + 14
            + title_b.len()
            + desc_b.len()
            + href_b.len()
            + thumb_b.len()
            + action_b.len()
            + param_b.len(),
    );
    if with_prefix {
        out.extend_from_slice(&sub_cmd.to_le_bytes());
        out.push(prop_count);
        out.extend_from_slice(&props);
    }
    out.extend_from_slice(&(title_b.len() as i16).to_le_bytes());
    out.extend_from_slice(title_b);
    out.extend_from_slice(&(desc_b.len() as i16).to_le_bytes());
    out.extend_from_slice(desc_b);
    out.extend_from_slice(&(href_b.len() as i16).to_le_bytes());
    out.extend_from_slice(href_b);
    out.extend_from_slice(&(thumb_b.len() as i16).to_le_bytes());
    out.extend_from_slice(thumb_b);
    out.extend_from_slice(&0_i16.to_le_bytes());
    out.extend_from_slice(&(action_b.len() as i16).to_le_bytes());
    out.extend_from_slice(action_b);
    out.extend_from_slice(&(param_b.len() as i16).to_le_bytes());
    out.extend_from_slice(param_b);
    Ok(out)
}

/// Native media bubble body (`subCmd` 31 voice, 32 photo, 46 file, 55 reaction;
/// `ZolaCrypto.swift:1091-1176`, `ZolaGroupMedia.swift:38-44`, `g1v.java:920-1188`).
#[allow(clippy::too_many_arguments)]
pub fn build_media_bubble_body(
    sub_cmd: i16,
    with_prefix: bool,
    cid: i64,
    tracking: &str,
    title: &str,
    desc: &str,
    href: &str,
    thumb: &str,
    action: &str,
    param_json: &str,
    ttl_ms: u64,
    extra_json: Option<&str>,
) -> Result<Vec<u8>, MobileError> {
    build_media_bubble_body_inner(
        sub_cmd,
        with_prefix,
        cid,
        tracking,
        title,
        desc,
        href,
        thumb,
        action,
        param_json,
        ttl_ms,
        extra_json,
        &[],
    )
}

/// Native sticker bubble body (`subCmd=36`; `ZolaCrypto.swift:1040-1085`, `g1v.java:1189-1310`).
pub fn build_sticker_body(
    with_prefix: bool,
    cid: i64,
    tracking: &str,
    sticker_id: i32,
    cate_id: i32,
    sticker_type: i8,
    ttl_ms: u64,
) -> Result<Vec<u8>, MobileError> {
    if sticker_id <= 0 || cate_id < 0 {
        return Err(invalid());
    }
    let mut prop_count = 0_u8;
    let mut props = Vec::new();
    if !tracking.is_empty() {
        push_tracking_tag5(tracking, cid, &mut props)?;
        prop_count = prop_count.checked_add(1).ok_or_else(invalid)?;
    }
    if ttl_ms > 0 {
        let ttl_i64 = i64::try_from(ttl_ms).map_err(|_| invalid())?;
        props.push(8_u8);
        props.extend_from_slice(&ttl_i64.to_le_bytes());
        prop_count = prop_count.checked_add(1).ok_or_else(invalid)?;
    }
    if !with_prefix && prop_count > 0 {
        return Err(invalid());
    }
    let mut out = Vec::with_capacity(3 + props.len() + 13);
    if with_prefix {
        out.extend_from_slice(&36_i16.to_le_bytes());
        out.push(prop_count);
        out.extend_from_slice(&props);
    }
    out.extend_from_slice(&sticker_id.to_le_bytes());
    out.extend_from_slice(&cate_id.to_le_bytes());
    out.push(sticker_type as u8);
    out.extend_from_slice(&0_i32.to_le_bytes());
    Ok(out)
}

#[allow(clippy::too_many_arguments)]
fn build_video_bubble_body(
    with_prefix: bool,
    cid: i64,
    tracking: &str,
    caption: &str,
    video_url: &str,
    thumb_url: &str,
    width: u32,
    height: u32,
    duration_ms: u64,
    file_size: usize,
    mentions: &[Value],
    ttl_ms: u64,
) -> Result<Vec<u8>, MobileError> {
    let raw_cfid = (cid & 0x7fff_ffff) as i32;
    let client_file_id = if raw_cfid > 0 { raw_cfid } else { 1_000_001 };
    let param_json = json!({
        "clientFileId": client_file_id,
        "duration": duration_ms,
        "fileSize": file_size,
        "video_width": width,
        "video_height": height,
        "video_rotation": 0,
    })
    .to_string();
    build_media_bubble_body_inner(
        44,
        with_prefix,
        cid,
        tracking,
        "",
        caption,
        video_url,
        thumb_url,
        "chat.video.msg",
        &param_json,
        ttl_ms,
        None,
        mentions,
    )
}

#[allow(clippy::too_many_arguments)]
fn build_link_bubble_body(
    with_prefix: bool,
    cid: i64,
    tracking: &str,
    href: &str,
    title: &str,
    desc: &str,
    thumb: &str,
    message: &str,
    ttl_ms: u64,
) -> Result<Vec<u8>, MobileError> {
    let href_clean = href.trim();
    if href_clean.is_empty() {
        return Err(invalid());
    }
    let domain = reqwest::Url::parse(href_clean)
        .ok()
        .and_then(|u| {
            u.host_str()
                .map(|h| h.strip_prefix("www.").unwrap_or(h).to_owned())
        })
        .unwrap_or_else(|| href_clean.to_owned());
    let clean_title = title.trim();
    let resolved_title = if !clean_title.is_empty() && clean_title != "sendBubbleMessage" {
        clean_title
    } else {
        domain.as_str()
    };
    let clean_desc = desc.trim();
    let clean_msg = message.trim();
    let resolved_desc = if !clean_desc.is_empty() && clean_desc != "sendBubbleMessage" {
        clean_desc
    } else if !clean_msg.is_empty() && clean_msg != "sendBubbleMessage" {
        clean_msg
    } else {
        domain.as_str()
    };
    let mut param_obj = json!({
        "linkTitle": resolved_title,
        "mediaTitle": resolved_title,
        "src": domain,
        "type": 0,
    });
    if !clean_msg.is_empty() {
        param_obj["caption"] = json!(clean_msg);
    }
    let param_json = serde_json::to_string(&param_obj).map_err(|_| invalid())?;
    build_media_bubble_body(
        38,
        with_prefix,
        cid,
        tracking,
        resolved_title,
        resolved_desc,
        href_clean,
        thumb.trim(),
        "recommened.link",
        &param_json,
        ttl_ms,
        None,
    )
}

/// Native location bubble body (`subCmd=43`, `action="chat.location.new"`).
#[allow(clippy::too_many_arguments)]
pub fn build_location_bubble_body(
    with_prefix: bool,
    cid: i64,
    tracking: &str,
    lat: f64,
    lon: f64,
    title: &str,
    desc: &str,
    thumb: &str,
    ttl_ms: u64,
) -> Result<Vec<u8>, MobileError> {
    if !lat.is_finite()
        || !(-90.0_f64..=90.0_f64).contains(&lat)
        || !lon.is_finite()
        || !(-180.0_f64..=180.0_f64).contains(&lon)
    {
        return Err(invalid());
    }
    let clean_title = std::str::from_utf8(clamp_utf8(title.trim(), 2_048)).unwrap_or("");
    let clean_desc = std::str::from_utf8(clamp_utf8(desc.trim(), 4_096)).unwrap_or("");
    let clean_thumb = thumb.trim();
    let fallback_title = format!("{lat:.6}, {lon:.6}");
    let resolved_title = if !clean_title.is_empty() {
        clean_title
    } else {
        fallback_title.as_str()
    };
    let mut param_obj = json!({
        "lat": lat,
        "lon": lon,
    });
    if !clean_title.is_empty() {
        param_obj["locationName"] = json!(clean_title);
    }
    if !clean_desc.is_empty() {
        param_obj["address"] = json!(clean_desc);
    }
    let param_json = serde_json::to_string(&param_obj).map_err(|_| invalid())?;
    if param_json.len() > 16_384 {
        return Err(invalid());
    }
    build_media_bubble_body(
        43,
        with_prefix,
        cid,
        tracking,
        resolved_title,
        clean_desc,
        "",
        clean_thumb,
        "chat.location.new",
        &param_json,
        ttl_ms,
        None,
    )
}

pub(crate) fn parse_location_bubble_body(body: &[u8]) -> Result<Value, MobileError> {
    fn read_u8(buf: &[u8], pos: &mut usize) -> Result<u8, MobileError> {
        let b = *buf.get(*pos).ok_or_else(invalid)?;
        *pos += 1;
        Ok(b)
    }
    fn read_i16(buf: &[u8], pos: &mut usize) -> Result<i16, MobileError> {
        let end = pos.checked_add(2).filter(|&e| e <= buf.len()).ok_or_else(invalid)?;
        let arr: [u8; 2] = buf[*pos..end].try_into().map_err(|_| invalid())?;
        *pos = end;
        Ok(i16::from_le_bytes(arr))
    }
    fn read_i32(buf: &[u8], pos: &mut usize) -> Result<i32, MobileError> {
        let end = pos.checked_add(4).filter(|&e| e <= buf.len()).ok_or_else(invalid)?;
        let arr: [u8; 4] = buf[*pos..end].try_into().map_err(|_| invalid())?;
        *pos = end;
        Ok(i32::from_le_bytes(arr))
    }
    fn read_i64(buf: &[u8], pos: &mut usize) -> Result<i64, MobileError> {
        let end = pos.checked_add(8).filter(|&e| e <= buf.len()).ok_or_else(invalid)?;
        let arr: [u8; 8] = buf[*pos..end].try_into().map_err(|_| invalid())?;
        *pos = end;
        Ok(i64::from_le_bytes(arr))
    }
    fn skip_len(pos: &mut usize, len: i32, total: usize) -> Result<(), MobileError> {
        let n = usize::try_from(len).map_err(|_| invalid())?;
        let end = pos.checked_add(n).filter(|&e| e <= total).ok_or_else(invalid)?;
        *pos = end;
        Ok(())
    }
    fn read_str_i16<'a>(buf: &'a [u8], pos: &mut usize) -> Result<&'a str, MobileError> {
        let len = read_i16(buf, pos)?;
        let n = usize::try_from(len).map_err(|_| invalid())?;
        let end = pos.checked_add(n).filter(|&e| e <= buf.len()).ok_or_else(invalid)?;
        let s = std::str::from_utf8(&buf[*pos..end]).map_err(|_| invalid())?;
        *pos = end;
        Ok(s)
    }

    let mut pos = 0_usize;
    let sub_cmd = read_i16(body, &mut pos)?;
    if sub_cmd != 43 {
        return Err(invalid());
    }
    let prop_count = read_u8(body, &mut pos)?;
    let mut ttl_ms: i64 = 0;
    for _ in 0..prop_count {
        let tag = read_u8(body, &mut pos)?;
        match tag {
            5 => {
                let _kind = read_i32(body, &mut pos)?;
                let len = read_i32(body, &mut pos)?;
                skip_len(&mut pos, len, body.len())?;
            }
            8 => {
                let val = read_i64(body, &mut pos)?;
                if val < 0 {
                    return Err(invalid());
                }
                ttl_ms = val;
            }
            16 => {
                let len = read_i32(body, &mut pos)?;
                skip_len(&mut pos, len, body.len())?;
            }
            _ => return Err(invalid()),
        }
    }

    let title = read_str_i16(body, &mut pos)?;
    let desc = read_str_i16(body, &mut pos)?;
    let href = read_str_i16(body, &mut pos)?;
    let thumb = read_str_i16(body, &mut pos)?;
    let reserved = read_str_i16(body, &mut pos)?;
    if !reserved.is_empty() {
        return Err(invalid());
    }
    let action = read_str_i16(body, &mut pos)?;
    let param_json = read_str_i16(body, &mut pos)?;
    if pos != body.len() {
        return Err(invalid());
    }

    let params: Value = serde_json::from_str(param_json).map_err(|_| invalid())?;
    let lat_ok = params
        .get("lat")
        .and_then(Value::as_f64)
        .is_some_and(f64::is_finite);
    let lon_ok = params
        .get("lon")
        .and_then(Value::as_f64)
        .is_some_and(f64::is_finite);
    if !lat_ok || !lon_ok {
        return Err(invalid());
    }

    Ok(json!({
        "sub_cmd": sub_cmd,
        "ttl_ms": ttl_ms,
        "title": title,
        "desc": desc,
        "href": href,
        "thumb": thumb,
        "action": action,
        "params": params,
    }))
}

#[allow(clippy::too_many_arguments)]
fn build_contact_bubble_body(
    with_prefix: bool,
    cid: i64,
    tracking: &str,
    contact_uid: &str,
    name: &str,
    avatar: &str,
    qr_code_url: &str,
    oa_short_link: &str,
    ttl_ms: u64,
) -> Result<Vec<u8>, MobileError> {
    let contact_clean = contact_uid.trim();
    if contact_clean.is_empty() {
        return Err(invalid());
    }
    let name_or_uid = if name.trim().is_empty() {
        contact_clean
    } else {
        name.trim()
    };
    let desc = json!({
        "phone": "",
        "qrCodeUrl": qr_code_url,
        "oaShortLink": oa_short_link,
    })
    .to_string();
    let href = "https://zaloapp.com";
    build_media_bubble_body(
        38,
        with_prefix,
        cid,
        tracking,
        name_or_uid,
        &desc,
        href,
        avatar.trim(),
        "recommened.user",
        contact_clean,
        ttl_ms,
        None,
    )
}

/// Builds `chat.sync.theme` (`subCmd=54`, internal msgType 29) JSON payload matching APK `uf4.h()`:
/// `{"id": "<theme_id>", "title": "<title>", "data": {"actionBarColor": <i32>, "backgroundUrl": "<background_url>"}}`.
///
/// APK sources:
/// - `tham-khao/apk-26-11-02/java-dex5/sources/com/zing/zalo/ui/chat/widget/theme/StickyChatThemesView.java:73-99, 125-138`
/// - `tham-khao/apk-26-11-02/java-dex3/sources/defpackage/bo4.java:91-114`
/// - `tham-khao/apk-26-11-02/java-dex5/sources/defpackage/sp4.java:547-674, 1378-1383`
/// - `tham-khao/apk-26-11-02/java-dex3/sources/defpackage/ztz.java:210-220`
/// - `tham-khao/apk-26-11-02/java-dex3/sources/defpackage/uf4.java:16-38`
/// - `tham-khao/apk-26-11-02/java-dex5/sources/defpackage/ym4.java:16-50`
/// - `tham-khao/apk-26-11-02/java-dex3/sources/defpackage/ry3.java:4502-4507, 4592-4605, 5117-5138, 5943-5960`
/// - `tham-khao/apk-26-11-02/java-dex/sources/defpackage/rfg.java:1106-1107` (`subCmd = 54` for internal type 29)
/// - `tham-khao/apk-26-11-02/java-bad-dex1/sources/defpackage/g1v.java:770-833` + `java-dex/sources/defpackage/g1v.java:797-800, 920-923, 1133-1188`
/// - `tham-khao/apk-26-11-02/java-dex5/sources/defpackage/bm20.java:181-191`, `urr.java:32`
pub fn build_chat_theme_params(
    theme_id: &str,
    title: &str,
    background_url: &str,
    action_bar_color: i32,
) -> String {
    json!({
        "id": theme_id,
        "title": title,
        "data": {
            "actionBarColor": action_bar_color,
            "backgroundUrl": background_url,
        }
    })
    .to_string()
}

pub const CMD_GET_LIST_CHAT_THEMES: i16 = 1565;
pub const SUB_CMD_GET_LIST_CHAT_THEMES: i8 = 0;
pub const CHAT_THEME_PAGE_SIZE: i32 = 30;
pub const DEFAULT_CHAT_THEME_ACTION_BAR_COLOR: i32 = 0x4000_0000_u32 as i32;
pub const RESET_CHAT_THEME_ACTION_BAR_COLOR: i32 = 0xFF00_68FF_u32 as i32;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ChatThemeCatalogItem {
    pub id: String,
    pub title: String,
    pub background_url: String,
    pub thumb_url: String,
    pub action_bar_color: i32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChatThemeCatalogPage {
    pub items: Vec<ChatThemeCatalogItem>,
    pub has_more: bool,
    pub next_last_id: String,
    pub expired_secs: u64,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct ChatThemeCatalogResult {
    pub items: Vec<ChatThemeCatalogItem>,
    pub cached: bool,
    pub expired_secs: u64,
}

#[derive(Clone)]
struct CachedChatThemeCatalog {
    items: Vec<ChatThemeCatalogItem>,
    expired_secs: u64,
    expires_at: std::time::Instant,
}

static CHAT_THEME_CATALOG_CACHE: std::sync::LazyLock<
    Mutex<crate::bounded_cache::BoundedCache<CachedChatThemeCatalog>>,
> = std::sync::LazyLock::new(|| {
    Mutex::new(crate::bounded_cache::BoundedCache::new(
        32,
        Duration::from_secs(86_400),
    ))
});

/// Xoá danh mục hình nền chat đệm theo `uid` khi đăng xuất phiên Điện thoại.
pub(super) fn clear_chat_theme_catalog_cache_for_uid(uid: i64) {
    let prefix = format!("{uid}:");
    CHAT_THEME_CATALOG_CACHE
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .remove_prefix(&prefix);
}

/// Đóng gói tham số 12 byte LE cho lệnh `1565` (`getListChatThemes`: `page`, `count`, `lastId`).
pub fn build_chat_themes_catalog_params(page: i32, count: i32, last_id: i32) -> Vec<u8> {
    let mut out = Vec::with_capacity(12);
    out.extend_from_slice(&page.max(1_i32).to_le_bytes());
    out.extend_from_slice(&count.clamp(1_i32, 100_i32).to_le_bytes());
    out.extend_from_slice(&last_id.max(0_i32).to_le_bytes());
    out
}

fn chat_theme_catalog_url_ok(u: &str) -> bool {
    u.len() <= 1024
        && !u.bytes().any(|b| b.is_ascii_control() || b == b'"' || b == b'\'' || b == b' ')
        && crate::theme_sync::url_ok(u)
}

/// Phân tích phản hồi JSON của lệnh `1565` thành một trang danh mục chủ đề Zalo hợp lệ.
pub fn parse_chat_themes_catalog_response(val: &Value) -> Result<ChatThemeCatalogPage, MobileError> {
    if let Some(ec) = val.get("error_code").and_then(|v| match v {
        Value::Number(n) => n.as_i64().and_then(|x| i32::try_from(x).ok()),
        Value::String(s) => s.trim().parse::<i32>().ok(),
        _ => None,
    }) {
        if ec != 0 {
            let message = val
                .get("error_message")
                .or_else(|| val.get("message"))
                .and_then(Value::as_str)
                .unwrap_or("Không tải được danh sách hình nền từ máy chủ")
                .to_owned();
            return Err(MobileError::Server { code: ec, message });
        }
    }

    let parsed_data: Value = match val.get("data") {
        Some(Value::Object(_)) => val["data"].clone(),
        Some(Value::String(s)) => serde_json::from_str::<Value>(s).unwrap_or(Value::Null),
        _ if val.get("listThemes").is_some() => val.clone(),
        _ => Value::Null,
    };

    let mut items = Vec::new();
    let mut seen = HashSet::new();
    let mut raw_last_id = String::new();

    if let Some(list) = parsed_data.get("listThemes").and_then(Value::as_array) {
        for item in list {
            let raw_id = match item.get("id") {
                Some(Value::String(s)) => s.trim().to_owned(),
                Some(Value::Number(n)) => n.to_string(),
                _ => String::new(),
            };
            raw_last_id = raw_id.clone();
            if !crate::wallpaper::zalo_theme_id_ok(&raw_id) {
                continue;
            }

            let item_data: Value = match item.get("data") {
                Some(Value::Object(_)) => item["data"].clone(),
                Some(Value::String(s)) => serde_json::from_str::<Value>(s).unwrap_or(Value::Null),
                _ => Value::Null,
            };

            let Some(background_url) = [
                item_data.get("backgroundUrl"),
                item.get("backgroundUrl"),
                item_data.get("bgUrl"),
                item.get("bgUrl"),
            ]
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .map(str::trim)
            .find(|s| !s.is_empty())
            .filter(|u| chat_theme_catalog_url_ok(u))
            .map(str::to_owned) else {
                continue;
            };

            let thumb_url = [
                item_data.get("thumUrl"),
                item.get("thumUrl"),
                item_data.get("thumbUrl"),
                item.get("thumbUrl"),
                item_data.get("thumbnailUrl"),
                item.get("thumbnailUrl"),
                item_data.get("thumbnail"),
                item.get("thumbnail"),
                item_data.get("previewUrl"),
                item.get("previewUrl"),
            ]
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .map(str::trim)
            .find(|s| !s.is_empty())
            .filter(|u| chat_theme_catalog_url_ok(u))
            .map(str::to_owned)
            .unwrap_or_else(|| background_url.clone());

            let action_bar_color = item_data
                .get("actionBarColor")
                .or_else(|| item.get("actionBarColor"))
                .and_then(|v| match v {
                    Value::Number(n) => n.as_i64().and_then(|x| i32::try_from(x).ok()),
                    Value::String(s) => s
                        .trim()
                        .parse::<i64>()
                        .ok()
                        .and_then(|x| i32::try_from(x).ok()),
                    _ => None,
                })
                .unwrap_or(DEFAULT_CHAT_THEME_ACTION_BAR_COLOR);

            let title: String = item
                .get("title")
                .or_else(|| item_data.get("title"))
                .or_else(|| item.get("name"))
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim()
                .chars()
                .take(128)
                .collect();

            if seen.insert(raw_id.clone()) {
                items.push(ChatThemeCatalogItem {
                    id: raw_id,
                    title,
                    background_url,
                    thumb_url,
                    action_bar_color,
                });
            }
        }
    }

    let is_load_more = parsed_data
        .get("isLoadMore")
        .or_else(|| parsed_data.get("hasMore"))
        .or_else(|| parsed_data.get("has_more"))
        .is_some_and(|v| match v {
            Value::Bool(b) => *b,
            Value::Number(n) => {
                n.as_i64().is_some_and(|x| x != 0) || n.as_u64().is_some_and(|x| x != 0)
            }
            Value::String(s) => matches!(s.trim().to_ascii_lowercase().as_str(), "1" | "true"),
            _ => false,
        });
    let has_more = is_load_more && !items.is_empty();

    let expired_secs = parsed_data
        .get("expiredDuration")
        .and_then(|v| match v {
            Value::Number(n) => n.as_u64(),
            Value::String(s) => s.trim().parse::<u64>().ok(),
            _ => None,
        })
        .unwrap_or(3600_u64)
        .clamp(60_u64, 86_400_u64);

    Ok(ChatThemeCatalogPage {
        items,
        has_more,
        next_last_id: raw_last_id,
        expired_secs,
    })
}

#[allow(clippy::too_many_arguments)]
pub fn text_body_ext(
    text: &str,
    key: &[u8],
    iv: &[u8; 16],
    cid: i64,
    tracking: &str,
    quote: Option<(&crate::mobile::msg_ops::QuoteData<'_>, i16)>,
    ttl_ms: u64,
    text_properties_json: Option<&str>,
) -> Result<Vec<u8>, MobileError> {
    if !matches!(key.len(), 16 | 32)
        || text.is_empty()
        || tracking.len() != 32
        || tracking.bytes().any(|b| b == b'"' || b == b'\\')
    {
        return Err(invalid());
    }
    let ct = aes_cbc_encrypt(key, iv, text.as_bytes())?;
    let len = u16::try_from(ct.len()).map_err(|_| invalid())?;
    let ext = br#"{"emoji":{"content":0},"shouldParseLinkOrContact":1}"#;
    let reference = format!("{{\"id\":\"{tracking}\",\"ts\":{cid},\"logSrcType\":5,\"fwLvl\":0}}");
    let ref_len = i32::try_from(reference.len()).map_err(|_| invalid())?;
    let styles = text_properties_json.filter(|s| !s.is_empty());
    let prop_count = 2_u8
        + u8::from(quote.is_some())
        + u8::from(ttl_ms > 0)
        + u8::from(styles.is_some());
    let mut out = Vec::with_capacity(128 + ct.len());
    out.extend_from_slice(&41_i16.to_le_bytes());
    out.push(prop_count);
    out.push(7_u8);
    out.push(0_u8);
    out.extend_from_slice(&(-1_i64).to_le_bytes());
    out.extend_from_slice(&1_i32.to_le_bytes());
    out.extend_from_slice(&(ext.len() as i32).to_le_bytes());
    out.extend_from_slice(ext);
    out.push(5_u8);
    out.extend_from_slice(&3_i32.to_le_bytes());
    out.extend_from_slice(&ref_len.to_le_bytes());
    out.extend_from_slice(reference.as_bytes());
    if let Some((q, wire_mt)) = quote {
        encode_quote_tag2(q, wire_mt, &mut out)?;
    }
    if ttl_ms > 0 {
        let ttl_i64 = i64::try_from(ttl_ms).map_err(|_| invalid())?;
        out.push(8_u8);
        out.extend_from_slice(&ttl_i64.to_le_bytes());
    }
    if let Some(tp) = styles {
        encode_styles_tag15(tp, &mut out)?;
    }
    out.push(1_u8);
    out.extend_from_slice(iv);
    out.extend_from_slice(&len.to_le_bytes());
    out.extend_from_slice(&ct);
    Ok(out)
}

pub fn text_body(text: &str, key: &[u8], iv: &[u8;16], cid: i64, tracking: &str) -> Result<Vec<u8>, MobileError> {
    text_body_ext(text, key, iv, cid, tracking, None, 0, None)
}
fn unhex(s:&str)->Option<Vec<u8>> {
    if !s.len().is_multiple_of(2) {return None;}
    s.as_bytes().chunks_exact(2).map(|b| {
        Some(((*b.first()? as char).to_digit(16)?*16+(*b.get(1)? as char).to_digit(16)?) as u8)
    }).collect()
}
fn decode(s:&str)->Result<Vec<u8>,MobileError> { STANDARD.decode(s).ok().or_else(||unhex(s)).ok_or_else(invalid) }
fn decrypt(text:&str,iv:Option<&str>,key:&[u8])->Result<String,MobileError> {
    let bytes=decode(text)?;
    let plain=if let Some(iv)=iv.filter(|s|!s.is_empty()) {
        let iv:[u8;16]=decode(iv)?.try_into().map_err(|_|invalid())?;
        aes_cbc_decrypt(key,&iv,&bytes)?
    } else {
        let mut pos=0;
        if bytes.first()!=Some(&1) {
            if bytes.get(..2)!=Some(&[41,0]) {return Err(invalid());}
            let count=*bytes.get(2).ok_or_else(invalid)?; pos=3;
            for _ in 0..count {
                let tag=*bytes.get(pos).ok_or_else(invalid)?; pos+=1;
                if tag == 2 {
                    pos = pos.checked_add(30).filter(|p| *p <= bytes.len()).ok_or_else(invalid)?;
                    let qmsg_end = pos.checked_add(2).ok_or_else(invalid)?;
                    let qmsg_len = u16::from_le_bytes(
                        bytes.get(pos..qmsg_end).ok_or_else(invalid)?.try_into().unwrap(),
                    ) as usize;
                    pos = qmsg_end.checked_add(qmsg_len).filter(|p| *p <= bytes.len()).ok_or_else(invalid)?;
                    let attach_end = pos.checked_add(2).ok_or_else(invalid)?;
                    let attach_len = u16::from_le_bytes(
                        bytes.get(pos..attach_end).ok_or_else(invalid)?.try_into().unwrap(),
                    ) as usize;
                    pos = attach_end
                        .checked_add(attach_len)
                        .and_then(|p| p.checked_add(8))
                        .filter(|p| *p <= bytes.len())
                        .ok_or_else(invalid)?;
                } else if tag == 11 {
                    let count_end = pos.checked_add(2).ok_or_else(invalid)?;
                    let mention_count = u16::from_le_bytes(
                        bytes.get(pos..count_end).ok_or_else(invalid)?.try_into().unwrap(),
                    ) as usize;
                    pos = count_end;
                    for _ in 0..mention_count {
                        let mtype = *bytes.get(pos).ok_or_else(invalid)? as i8;
                        pos = pos.checked_add(5).filter(|p| *p <= bytes.len()).ok_or_else(invalid)?;
                        if mtype == 0 {
                            pos = pos.checked_add(4).filter(|p| *p <= bytes.len()).ok_or_else(invalid)?;
                        }
                    }
                } else {
                    let (fixed,len_offset)=match tag {7=>(17,Some(13)),5|6|9=>(8,Some(4)),8=>(8,None),10=>(2,None),15|16=>(4,Some(0)),_=>(0,None)};
                    if fixed==0 {return Err(invalid());}
                    let header_end = pos.checked_add(fixed).ok_or_else(invalid)?;
                    let header=bytes.get(pos..header_end).ok_or_else(invalid)?;
                    let extra=if let Some(offset)=len_offset {u32::from_le_bytes(header[offset..offset+4].try_into().unwrap()) as usize}else{0};
                    pos=header_end.checked_add(extra).filter(|p|*p<=bytes.len()).ok_or_else(invalid)?;
                }
            }
        }
        let envelope=bytes.get(pos..).ok_or_else(invalid)?;
        if envelope.len()<19 || envelope[0]!=1 {return Err(invalid());}
        let iv:[u8;16]=envelope[1..17].try_into().unwrap();
        let len=u16::from_le_bytes(envelope[17..19].try_into().unwrap()) as usize;
        if len+19!=envelope.len() {return Err(invalid());}
        aes_cbc_decrypt(key,&iv,&envelope[19..])?
    };
    String::from_utf8(plain).map_err(|_|invalid())
}
fn number(v:&Value,keys:&[&str])->i64 {
    keys.iter().find_map(|k|v[*k].as_i64().or_else(||v[*k].as_str()?.parse().ok())).unwrap_or(0)
}
fn items(v:&Value,out:&mut Vec<Value>) {
    if let Some(a)=v.as_array() {for v in a {items(v,out);} return;}
    if !v.is_object(){return;}
    let has_msg_identity = (v["msgType"].as_str().is_some_and(|s| !s.is_empty()) || v["msgType"].is_i64())
        && ["id", "msgId", "globalMsgId", "gmi", "fromU", "uidFrom"]
            .iter()
            .any(|k| !v[*k].is_null());
    let is_strict_batch = ["msgs", "groupMsgs", "lastMsgs"]
        .iter()
        .any(|k| v[*k].is_array());
    let is_batch_wrapper = is_strict_batch
        || ["msg", "list"].iter().any(|k| v[*k].is_array());
    if (!is_strict_batch && has_msg_identity)
        || (!is_batch_wrapper
            && (v["msg"].is_string()
                || v["content"].is_string()
                || v["content"].is_object()
                || v["params"].is_object()
                || v["params"].is_string()
                || v["text"]["data"].is_object()
                || v["text"]["data"]
                    .as_str()
                    .is_some_and(|s| s.trim_start().starts_with('{'))
                || v["text"]
                    .as_str()
                    .is_some_and(|s| s.trim_start().starts_with('{'))
                || v["attach"].is_object()
                || v["attach"].is_string()))
    {
        out.push(v.clone());
        return;
    }
    for k in ["msg","msgs","groupMsgs","lastMsgs","data","list"] {if let Some(v)=v.get(k){items(v,out);}}
}

fn parse_json_obj_value(v: &Value) -> Option<Value> {
    if v.is_object() && v.as_object().is_some_and(|m| !m.is_empty()) {
        return Some(v.clone());
    }
    let s = v.as_str()?.trim();
    if !s.starts_with('{') {
        return None;
    }
    serde_json::from_str::<Value>(s)
        .ok()
        .filter(|val| val.as_object().is_some_and(|m| !m.is_empty()))
}

fn parse_json_array_value(v: &Value) -> Option<Value> {
    if v.is_array() && v.as_array().is_some_and(|a| !a.is_empty()) {
        return Some(v.clone());
    }
    let s = v.as_str()?.trim();
    if !s.starts_with('[') {
        return None;
    }
    serde_json::from_str::<Value>(s)
        .ok()
        .filter(|val| val.as_array().is_some_and(|a| !a.is_empty()))
}

fn non_empty_payload_value(v: Option<&Value>) -> Option<Value> {
    let val = v?;
    match val {
        Value::Null => None,
        Value::String(s) => {
            let t = s.trim();
            if t.is_empty() || t == "{}" || t == "[]" {
                None
            } else {
                Some(val.clone())
            }
        }
        Value::Object(map) => (!map.is_empty()).then(|| val.clone()),
        Value::Array(arr) => (!arr.is_empty()).then(|| val.clone()),
        _ => Some(val.clone()),
    }
}

fn extract_attach(v: &Value) -> Option<Value> {
    if let Some(a) = v.get("attach").and_then(parse_json_obj_value) {
        return Some(a);
    }
    if let Some(c) = v.get("content").and_then(parse_json_obj_value) {
        return Some(c);
    }
    if let Some(m) = v.get("msg").and_then(parse_json_obj_value) {
        return Some(m);
    }
    None
}

fn extract_attach_array(v: &Value) -> Option<Value> {
    for key in ["attach", "content", "msg"] {
        if let Some(arr) = v.get(key).and_then(parse_json_array_value) {
            return Some(arr);
        }
    }
    None
}

fn is_msginfo_webchat(mt: &str, v: &Value) -> bool {
    if mt != "webchat" {
        return false;
    }
    if number(v, &["layoutType"]) == 1 || v.get("msg").is_some_and(Value::is_object) {
        return true;
    }
    let has_msginfo_params = |p: Option<&Value>| -> bool {
        let Some(p_val) = p.and_then(parse_json_obj_value) else {
            return false;
        };
        p_val.get("highLightsV2").is_some_and(|x| !x.is_null())
            || p_val.get("actions").is_some_and(|x| !x.is_null())
            || p_val.get("ttl_section").is_some_and(|x| !x.is_null())
    };
    if has_msginfo_params(v.get("params")) {
        return true;
    }
    if let Some(attach) = extract_attach(v) {
        if attach["action"].as_str().is_some_and(|a| {
            a.starts_with("msginfo")
                || a.starts_with("chat.tip")
                || a.starts_with("show.profile")
                || a.starts_with("recommened.fst")
        }) {
            return true;
        }
        if has_msginfo_params(attach.get("params")) {
            return true;
        }
    }
    false
}

fn extract_group_event_payload(v: &Value, crypt_key: &[u8]) -> Result<Value, MobileError> {
    const KEYS: &[&str] = &[
        "id",
        "groupId",
        "senderId",
        "sourceId",
        "actorId",
        "senderName",
        "sourceName",
        "actorName",
        "creatorId",
        "newOwnerId",
        "ownerId",
        "name",
        "groupName",
        "newName",
        "title",
        "msg",
        "description",
        "desc",
        "avt",
        "fullAvt",
        "visibility",
        "totalMembers",
        "type",
        "subType",
        "updateType",
        "block",
        "isBlock",
        "action",
        "setting",
        "extraInfo",
        "updateMems",
        "updateMembers",
        "currentMems",
        "hideMsgInfo",
        "ttl",
        "ts",
        "params",
        "attach",
    ];
    let mut map = serde_json::Map::new();
    for &k in KEYS {
        if k == "msg" && v.get("msg").is_some_and(Value::is_string) {
            continue;
        }
        if let Some(val) = v.get(k).filter(|val| !val.is_null()) {
            map.insert(k.to_owned(), val.clone());
        }
    }
    if let Some(plain) = decrypt_optional_msg_str(v, crypt_key)? {
        map.insert("msg".to_owned(), Value::String(plain));
    }
    Ok(Value::Object(map))
}

fn decrypt_optional_msg_str(v: &Value, crypt_key: &[u8]) -> Result<Option<String>, MobileError> {
    let Some(m_str) = v["msg"]
        .as_str()
        .filter(|s| !s.is_empty() && *s != "sendBubbleMessage")
    else {
        return Ok(None);
    };
    let mcrypt = number(v, &["mcrypt"]);
    if !matches!(mcrypt, 0 | 1) {
        return Err(MobileError::InvalidArgument(format!(
            "mcrypt không được hỗ trợ: {mcrypt}"
        )));
    }
    let plain = if mcrypt == 1 {
        decrypt(m_str, v["iv"].as_str(), crypt_key)?
    } else {
        m_str.to_owned()
    };
    if plain.trim().is_empty() || plain == "sendBubbleMessage" {
        Ok(None)
    } else {
        Ok(Some(plain))
    }
}

fn build_params_content_fallback(v: &Value, crypt_key: &[u8]) -> Result<Value, MobileError> {
    let mut obj = json!({ "params": v["params"].clone() });
    if let Some(plain) = decrypt_optional_msg_str(v, crypt_key)? {
        obj["msg"] = Value::String(plain);
    }
    Ok(obj)
}

fn first_http_url_in(v: &Value, keys: &[&str]) -> Option<String> {
    let obj = v.as_object()?;
    for k in keys {
        if let Some(s) = obj.get(*k).and_then(Value::as_str) {
            let trimmed = s.trim();
            if trimmed.starts_with("http://")
                || trimmed.starts_with("https://")
                || trimmed.starts_with("//")
            {
                return Some(if trimmed.starts_with("//") {
                    format!("https:{trimmed}")
                } else {
                    trimmed.to_owned()
                });
            }
        }
    }
    None
}

fn has_media_url_or_sticker(mt: &str, attach: &mut Value) -> bool {
    let params = attach
        .get("params")
        .and_then(|p| {
            if p.is_object() {
                Some(p.clone())
            } else {
                p.as_str()
                    .and_then(|s| serde_json::from_str::<Value>(s).ok())
                    .filter(|val| val.is_object())
            }
        })
        .unwrap_or(Value::Null);

    if mt == "chat.sticker" {
        let sid = number(attach, &["id", "stickerId", "sticker_id"])
            .max(number(&params, &["id", "stickerId", "sticker_id"]));
        if sid <= 0 {
            return false;
        }
        if number(attach, &["id", "stickerId", "sticker_id"]) <= 0 {
            attach["id"] = json!(sid);
            let cid = number(&params, &["catId", "cateId", "cat_id", "cate_id"]);
            if cid > 0 {
                attach["catId"] = json!(cid);
            }
        }
        return true;
    }

    const URL_KEYS: &[&str] = &[
        "href",
        "oriUrl",
        "normalUrl",
        "hd",
        "hdUrl",
        "fileUrl",
        "url",
        "thumb",
        "thumbUrl",
        "m4a",
        "aac",
    ];
    let found = first_http_url_in(attach, URL_KEYS)
        .or_else(|| first_http_url_in(&params, URL_KEYS));
    if let Some(ref url) = found {
        if first_http_url_in(attach, &["href", "oriUrl", "normalUrl", "hd", "fileUrl", "url"]).is_none()
            && first_http_url_in(&params, &["hd", "oriUrl", "normalUrl", "href", "url"]).is_none()
        {
            attach["href"] = json!(url);
        }
        true
    } else {
        false
    }
}

fn normalize_change_item(item: &Value) -> Option<Value> {
    let obj = item.as_object()?;
    let gid = number(item, &["globalDelMsgId", "globalMsgId", "msgId", "gmi", "id"]);
    let cid = number(item, &["clientDelMsgId", "cliMsgId", "cmi"]);
    let gid_str = if gid > 0 {
        gid.to_string()
    } else {
        ["globalDelMsgId", "globalMsgId", "msgId", "gmi", "id"]
            .iter()
            .find_map(|k| {
                obj.get(*k)
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty() && *s != "0")
            })
            .unwrap_or("")
            .to_owned()
    };
    let cid_str = if cid > 0 {
        cid.to_string()
    } else {
        ["clientDelMsgId", "cliMsgId", "cmi"]
            .iter()
            .find_map(|k| {
                obj.get(*k)
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty() && *s != "0")
            })
            .unwrap_or("")
            .to_owned()
    };
    if gid_str.is_empty() && cid_str.is_empty() {
        return None;
    }
    let mut out = item.clone();
    if !gid_str.is_empty()
        && out.get("globalMsgId").is_none()
        && out.get("globalDelMsgId").is_none()
        && out.get("msgId").is_none()
    {
        out["globalMsgId"] = json!(gid_str);
    }
    if !cid_str.is_empty()
        && out.get("cliMsgId").is_none()
        && out.get("clientDelMsgId").is_none()
    {
        out["cliMsgId"] = json!(cid_str);
    }
    Some(out)
}

fn extract_change_targets(attach: &Value) -> Option<Value> {
    if let Some(arr) = attach
        .get("contents")
        .or_else(|| attach.get("data"))
        .and_then(Value::as_array)
    {
        let targets: Vec<Value> = arr.iter().filter_map(normalize_change_item).collect();
        if !targets.is_empty() {
            return Some(Value::Array(targets));
        }
    }
    normalize_change_item(attach)
}

fn find_reaction_payload(node: &Value, depth: usize) -> Option<Value> {
    if node.get("rIcon").is_some_and(Value::is_string)
        && node.get("rMsg").is_some_and(Value::is_array)
    {
        return Some(node.clone());
    }
    if depth >= 4 {
        return None;
    }
    for key in ["msg", "content", "attach", "params", "param", "data"] {
        if let Some(child) = node.get(key).and_then(parse_json_obj_value)
            && let Some(found) = find_reaction_payload(&child, depth + 1)
        {
            return Some(found);
        }
    }
    None
}

fn has_json_error(val: &Value) -> bool {
    for key in ["error_code", "e", "err"] {
        let Some(raw) = val.get(key) else { continue };
        if raw.is_null() {
            continue;
        }
        if let Some(n) = raw.as_i64() {
            if n != 0 {
                return true;
            }
        } else if let Some(s) = raw.as_str() {
            if s.trim() != "0" {
                return true;
            }
        } else {
            return true;
        }
    }
    false
}

fn extract_last_seen_msg_id_val(val: &Value) -> Option<String> {
    match val {
        Value::Number(n) => {
            if let Some(u) = n.as_u64() {
                (u > 0).then(|| u.to_string())
            } else if let Some(i) = n.as_i64() {
                (i > 0).then(|| i.to_string())
            } else {
                None
            }
        }
        Value::String(s) => {
            let t = s.trim();
            (!t.is_empty() && t != "0").then(|| t.to_owned())
        }
        _ => None,
    }
}

fn extract_last_seen_msg_id(obj: &Value) -> Option<String> {
    [
        "msgId",
        "msg_id",
        "lastSeenMsgId",
        "last_seen_msg_id",
        "gmi",
        "globalMsgId",
    ]
    .iter()
    .find_map(|&k| obj.get(k).and_then(extract_last_seen_msg_id_val))
}

fn extract_last_seen_raw_id(obj: &Value) -> Option<String> {
    [
        "id",
        "threadId",
        "thread_id",
        "convId",
        "conv_id",
        "gid",
        "groupId",
        "grid",
        "uid",
        "userId",
        "user_id",
    ]
    .iter()
    .find_map(|&k| match obj.get(k) {
        Some(Value::String(s)) => {
            let t = s.trim();
            (!t.is_empty() && t != "0").then(|| t.to_owned())
        }
        Some(Value::Number(n)) => {
            if let Some(u) = n.as_u64() {
                (u > 0).then(|| u.to_string())
            } else if let Some(i) = n.as_i64() {
                (i > 0).then(|| i.to_string())
            } else {
                None
            }
        }
        _ => None,
    })
}

fn parse_last_seen_reaction_id(raw: &str) -> Option<(bool, String)> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed == "0" {
        return None;
    }
    if let Some(rest) = trimmed.strip_prefix("group_") {
        let digits = rest.trim();
        if !digits.is_empty() && digits != "0" && digits.bytes().all(|b| b.is_ascii_digit()) {
            return Some((true, digits.to_owned()));
        }
        return None;
    }
    if let Some(rest) = trimmed.strip_prefix('g').or_else(|| trimmed.strip_prefix('G'))
        && !rest.is_empty()
        && rest != "0"
        && rest.bytes().all(|b| b.is_ascii_digit())
    {
        return Some((true, rest.to_owned()));
    }
    Some((false, trimmed.to_owned()))
}

fn detect_last_seen_reaction_group(obj: &Value, hint_is_group: Option<bool>) -> bool {
    for k in ["isGroup", "is_group"] {
        if let Some(Value::Bool(b)) = obj.get(k) {
            return *b;
        }
    }
    for k in ["thread_type", "threadType", "convType", "chatType"] {
        if let Some(Value::String(s)) = obj.get(k) {
            match s.trim().to_ascii_lowercase().as_str() {
                "group" => return true,
                "user" | "oneone" => return false,
                _ => {}
            }
        }
    }
    let has_non_empty = |keys: &[&str]| {
        keys.iter().any(|&k| {
            obj.get(k).is_some_and(|v| match v {
                Value::Null => false,
                Value::String(s) => {
                    let t = s.trim();
                    !t.is_empty() && t != "0"
                }
                Value::Number(n) => {
                    n.as_i64().is_some_and(|x| x > 0) || n.as_u64().is_some_and(|x| x > 0)
                }
                _ => false,
            })
        })
    };
    if has_non_empty(&["gid", "groupId", "grid"]) && !has_non_empty(&["uid", "userId"]) {
        return true;
    }
    for k in ["desType", "des_type"] {
        if let Some(n) = obj.get(k).and_then(Value::as_i64) {
            if n == 4 {
                return true;
            }
            if n == 3 {
                return false;
            }
        }
    }
    for k in ["type", "convType", "threadType"] {
        if let Some(n) = obj.get(k).and_then(Value::as_i64) {
            if matches!(n, 1 | 2) {
                return true;
            }
            if n == 0 {
                return false;
            }
        }
    }
    hint_is_group.unwrap_or(false)
}

const MAX_LAST_SEEN_JSON_DEPTH: usize = 8;

fn collect_last_seen_reaction_entries(
    node: &Value,
    hint_is_group: Option<bool>,
    depth: usize,
    out: &mut Vec<(bool, String, String)>,
) {
    if depth >= MAX_LAST_SEEN_JSON_DEPTH {
        return;
    }
    match node {
        Value::String(s) => {
            let trimmed = s.trim();
            if (trimmed.starts_with('{') || trimmed.starts_with('['))
                && let Ok(parsed) = serde_json::from_str::<Value>(trimmed)
            {
                collect_last_seen_reaction_entries(&parsed, hint_is_group, depth + 1, out);
            }
        }
        Value::Array(arr) => {
            for item in arr {
                collect_last_seen_reaction_entries(item, hint_is_group, depth + 1, out);
            }
        }
        Value::Object(map) => {
            let buckets: [(&[&str], bool); 2] = [
                (&["group", "groups"], true),
                (&["oneone", "user", "users"], false),
            ];
            for (keys, bucket_is_group) in buckets {
                for &k in keys {
                    let Some(raw_bucket) = map.get(k) else {
                        continue;
                    };
                    let parsed_bucket;
                    let bucket_val = match raw_bucket {
                        Value::String(s) => {
                            let t = s.trim();
                            if (t.starts_with('{') || t.starts_with('['))
                                && let Ok(v) = serde_json::from_str::<Value>(t)
                            {
                                parsed_bucket = v;
                                &parsed_bucket
                            } else {
                                continue;
                            }
                        }
                        other => other,
                    };
                    match bucket_val {
                        Value::Array(arr) => {
                            for item in arr {
                                collect_last_seen_reaction_entries(
                                    item,
                                    Some(bucket_is_group),
                                    depth + 1,
                                    out,
                                );
                            }
                        }
                        Value::Object(m) => {
                            if extract_last_seen_raw_id(bucket_val).is_some()
                                && extract_last_seen_msg_id(bucket_val).is_some()
                            {
                                collect_last_seen_reaction_entries(
                                    bucket_val,
                                    Some(bucket_is_group),
                                    depth + 1,
                                    out,
                                );
                            } else {
                                for (entry_id, entry_val) in m {
                                    if entry_val.is_object() {
                                        if extract_last_seen_raw_id(entry_val).is_some() {
                                            collect_last_seen_reaction_entries(
                                                entry_val,
                                                Some(bucket_is_group),
                                                depth + 1,
                                                out,
                                            );
                                        } else if let Some(mid) = extract_last_seen_msg_id(entry_val)
                                            && let Some((prefixed, clean_id)) =
                                                parse_last_seen_reaction_id(entry_id)
                                        {
                                            out.push((
                                                prefixed || bucket_is_group,
                                                clean_id,
                                                mid,
                                            ));
                                        }
                                    } else if let Some(mid) =
                                        extract_last_seen_msg_id_val(entry_val)
                                        && let Some((prefixed, clean_id)) =
                                            parse_last_seen_reaction_id(entry_id)
                                    {
                                        out.push((prefixed || bucket_is_group, clean_id, mid));
                                    }
                                }
                            }
                        }
                        _ => {}
                    }
                }
            }
            if let Some(data_val) = map.get("data")
                && !data_val.is_null()
            {
                collect_last_seen_reaction_entries(data_val, hint_is_group, depth + 1, out);
            }
            if let (Some(raw_id), Some(msg_id)) = (
                extract_last_seen_raw_id(node),
                extract_last_seen_msg_id(node),
            ) && let Some((prefixed, clean_id)) = parse_last_seen_reaction_id(&raw_id)
            {
                let is_group = prefixed || detect_last_seen_reaction_group(node, hint_is_group);
                out.push((is_group, clean_id, msg_id));
            }
        }
        _ => {}
    }
}

fn parse_last_seen_reaction_push(root: &Value) -> Vec<(bool, String, String)> {
    let mut out = Vec::new();
    collect_last_seen_reaction_entries(root, None, 0, &mut out);
    out
}

#[derive(Debug, Default)]
pub struct IngestOutcome {
    pub chat_ack: Option<(bool, Vec<u8>)>,
    pub offline_next_page: Option<(bool, i64)>,
    pub status_ack: Option<(i16, i8, Vec<u8>)>,
    pub status_pull: Option<i16>,
    pub reaction_ack: Option<(bool, Vec<i64>)>,
    pub reaction_next_page: Option<(bool, i64)>,
    pub saved_count: usize,
    pub duplicate_count: usize,
    pub skipped_count: usize,
    pub applied_signal: bool,
    pub summary_reason: &'static str,
    pub skipped_msg_types: Vec<String>,
}

fn sanitize_msg_type_for_log(raw: &str) -> String {
    let clean: String = raw
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-' | ':' | '/'))
        .take(64)
        .collect();
    if clean.is_empty() {
        "<empty>".to_owned()
    } else {
        clean
    }
}

fn push_skipped_msg_type(out: &mut Vec<String>, mt: &str) {
    let clean = sanitize_msg_type_for_log(mt);
    if out.len() < 8 && !out.contains(&clean) {
        out.push(clean);
    }
}

pub(crate) fn format_chat_rx_note(outcome: &IngestOutcome) -> String {
    let base = format!(
        "chat_rx res={} saved={} dup={} skipped={}",
        outcome.summary_reason, outcome.saved_count, outcome.duplicate_count, outcome.skipped_count
    );
    if outcome.skipped_msg_types.is_empty() {
        base
    } else {
        format!("{base} msgType={}", outcome.skipped_msg_types.join(","))
    }
}

/// Unified inbound handler for messages (`101/113/121/201/207/224/...`),
/// receipts (`102..213`), typing (`106/206`), and reactions (`1780/1782/1785/1787`).
pub async fn ingest_frame(
    ingress: &crate::ingress::Ingress,
    session: &MobileSession,
    frame: &ChatElementFrame,
) -> Result<IngestOutcome, MobileError> {
    ingest_frame_with_id_map(ingress, session, frame, None).await
}

pub async fn ingest_frame_with_id_map(
    ingress: &crate::ingress::Ingress,
    session: &MobileSession,
    frame: &ChatElementFrame,
    id_map: Option<&Arc<crate::mobile::id_map::IdMapStore>>,
) -> Result<IngestOutcome, MobileError> {
    // 1. Receipts (delivered / seen queues & own-device read sync)
    if matches!(frame.cmd, 102 | 104 | 107 | 1996 | 202 | 203 | 208 | 209 | 212 | 213) {
        if frame.decoded_body_data.is_empty() {
            return Ok(IngestOutcome {
                skipped_count: 1,
                summary_reason: "skipped:receipt_empty_body",
                ..Default::default()
            });
        }
        let Ok(value) = serde_json::from_slice::<Value>(&frame.decoded_body_data) else {
            return Ok(IngestOutcome {
                skipped_count: 1,
                summary_reason: "skipped:receipt_invalid_json",
                ..Default::default()
            });
        };
        if has_json_error(&value) {
            return Ok(IngestOutcome {
                skipped_count: 1,
                summary_reason: "skipped:receipt_json_error",
                ..Default::default()
            });
        }
        let Some(entries) = value.get("data").and_then(Value::as_array) else {
            return Ok(IngestOutcome {
                skipped_count: 1,
                summary_reason: "skipped:receipt_no_data",
                ..Default::default()
            });
        };
        if entries.is_empty() {
            return Ok(IngestOutcome {
                skipped_count: 1,
                summary_reason: "skipped:receipt_empty_data",
                ..Default::default()
            });
        }
        let is_group = matches!(frame.cmd, 202 | 203 | 208 | 209 | 212 | 213);
        let is_seen_queue = matches!(frame.cmd, 107 | 1996 | 203 | 209 | 213);
        let thread_kind = if is_group { "group" } else { "user" };
        let mut applied_reads = 0usize;
        for entry in entries {
            let dest = number(entry, &["di"]);
            if dest <= 0 {
                continue;
            }
            let dest_str = dest.to_string();
            let kind = if is_group {
                crate::mobile::id_map::IdKind::Group
            } else {
                crate::mobile::id_map::IdKind::User
            };
            let aliases = match id_map {
                Some(map) => map.alias_ids(kind, &dest_str),
                None => vec![dest_str.clone()],
            };
            let Some(msgs) = entry.get("msg").and_then(Value::as_array) else {
                continue;
            };
            for m in msgs {
                let cmi = number(m, &["cmi", "cliMsgId"]);
                let gmi = number(m, &["gmi", "globalMsgId", "msgId"]);
                if cmi > 0 && gmi > 0 && gmi != cmi {
                    let store = ingress.store.clone();
                    let k = thread_kind.to_owned();
                    let aliases_bf = aliases.clone();
                    let cmi_s = cmi.to_string();
                    let gmi_s = gmi.to_string();
                    let _ = tokio::task::spawn_blocking(move || {
                        store.backfill_global_msg_id_many(&k, &aliases_bf, &cmi_s, &gmi_s)
                    })
                    .await;
                }
            }
            let entry_seen = is_seen_queue || number(entry, &["seen"]) == 1;
            if !entry_seen {
                continue;
            }
            let canonical_tid = id_map
                .map(|m| m.canonical_id(kind, &dest_str))
                .unwrap_or_else(|| dest_str.clone());
            for m in msgs {
                let sid = number(m, &["sid", "si"]);
                if sid != session.uid && entry.get("is_self") != Some(&Value::Bool(true)) {
                    continue;
                }
                let gmi = number(m, &["gmi", "globalMsgId", "msgId"]);
                let ts = m
                    .get("ts")
                    .and_then(|v| v.as_f64().or_else(|| v.as_str().and_then(|s| s.parse().ok())))
                    .filter(|t| t.is_finite() && *t > 0.0);
                let mid_opt = (gmi > 0).then(|| gmi.to_string());
                let store = ingress.store.clone();
                let k = thread_kind.to_owned();
                let aliases_mr = aliases.clone();
                let mid_clone = mid_opt.clone();
                if let Ok(Ok((true, remaining))) = tokio::task::spawn_blocking(move || {
                    store.mark_read_up_to_many(&k, &aliases_mr, ts, mid_clone.as_deref())
                })
                .await
                {
                    applied_reads += 1;
                    ingress.events.publish_for(
                        ingress.own_uid(),
                        json!({
                            "type": "mark_seen",
                            "thread_type": thread_kind,
                            "thread_id": canonical_tid,
                            "unread": remaining,
                            "at": crate::auth::now(),
                        }),
                    );
                }
            }
        }
        let ack_cmd = if is_seen_queue {
            if is_group { 211 } else { 108 }
        } else if is_group {
            210
        } else {
            103
        };
        let ack_sub_cmd = if is_seen_queue { 1 } else { 3 };
        let ack_body = serde_json::to_vec(&json!({"data": entries})).map_err(|_| invalid())?;
        let has_more = number(&value, &["more", "hasMore"]) == 1;
        let status_pull = if has_more {
            match ack_cmd {
                103 => Some(104),
                108 => Some(1996),
                210 => Some(212),
                211 => Some(213),
                _ => None,
            }
        } else {
            None
        };
        return Ok(IngestOutcome {
            status_ack: Some((ack_cmd, ack_sub_cmd, ack_body)),
            status_pull,
            applied_signal: true,
            summary_reason: if applied_reads > 0 {
                "receipt_seen_applied"
            } else {
                "receipt_acked"
            },
            ..Default::default()
        });
    }

    // 2. Typing (`106 | 206`)
    if matches!(frame.cmd, 106 | 206) {
        let is_group = frame.cmd == 206;
        let source = (frame.src_id as u32) as i64;
        if source <= 0 {
            return Ok(IngestOutcome {
                skipped_count: 1,
                summary_reason: "skipped:typing_invalid_source",
                ..Default::default()
            });
        }
        let root = if !is_group
            && (frame.decoded_body_data.is_empty() || frame.decoded_body_data == [0_u8])
        {
            json!({})
        } else {
            let Ok(v) = serde_json::from_slice::<Value>(&frame.decoded_body_data) else {
                return Ok(IngestOutcome {
                    skipped_count: 1,
                    summary_reason: "skipped:typing_invalid_json",
                    ..Default::default()
                });
            };
            if has_json_error(&v) {
                return Ok(IngestOutcome {
                    skipped_count: 1,
                    summary_reason: "skipped:typing_json_error",
                    ..Default::default()
                });
            }
            v
        };
        let actor = if is_group {
            number(&root, &["uid", "fromU", "si"])
        } else {
            source
        };
        if actor <= 0 || actor == session.uid {
            return Ok(IngestOutcome {
                skipped_count: 1,
                summary_reason: "skipped:typing_self_or_invalid",
                ..Default::default()
            });
        }
        let thread_kind = if is_group {
            crate::mobile::id_map::IdKind::Group
        } else {
            crate::mobile::id_map::IdKind::User
        };
        let canon_thread = id_map
            .map(|m| m.canonical_id(thread_kind, &source.to_string()))
            .unwrap_or_else(|| source.to_string());
        let canon_actor = id_map
            .map(|m| m.canonical_id(crate::mobile::id_map::IdKind::User, &actor.to_string()))
            .unwrap_or_else(|| actor.to_string());
        ingress.events.publish_for(
            ingress.own_uid(),
            json!({
                "type": "typing",
                "thread_type": if is_group { "group" } else { "user" },
                "thread_id": canon_thread,
                "uid": canon_actor,
                "sub_cmd": frame.sub_cmd,
                "at": crate::auth::now(),
            }),
        );
        return Ok(IngestOutcome {
            applied_signal: true,
            summary_reason: "typing_emitted",
            ..Default::default()
        });
    }

    // 3. Reactions (`1780 | 1782 | 1785 | 1787`)
    if matches!(frame.cmd, 1780 | 1782 | 1785 | 1787) {
        let root: Value = serde_json::from_slice(&frame.decoded_body_data).map_err(|_| {
            MobileError::InvalidArgument("Khung reaction không phải JSON hợp lệ".into())
        })?;
        if has_json_error(&root) {
            return Ok(IngestOutcome {
                skipped_count: 1,
                summary_reason: "skipped:reaction_json_error",
                ..Default::default()
            });
        }
        let is_group = matches!(frame.cmd, 1785 | 1787);
        let thread_kind = if is_group { "group" } else { "user" };
        let mut raw_items: Vec<Value> = Vec::new();
        for k in ["msg", "msgs", "data"] {
            if let Some(arr) = root.get(k).and_then(Value::as_array) {
                raw_items.extend(arr.iter().cloned());
                break;
            }
        }
        if raw_items.is_empty() {
            if let Some(arr) = root.as_array() {
                raw_items.extend(arr.iter().cloned());
            } else if root.is_object()
                && (root["text"]["data"].is_object() || root["rIcon"].is_string())
            {
                raw_items.push(root.clone());
            }
        }
        let mut envelope_ids: Vec<i64> = Vec::new();
        let mut max_envelope_id = frame.global_msg_id;
        let mut rows: Vec<crate::zalo::reaction::Row> = Vec::new();
        let mut sse_events: Vec<Value> = Vec::new();
        let mut webhook_payloads: Vec<Value> = Vec::new();
        let item_count = raw_items.len();

        for item in &raw_items {
            let inner = item
                .get("text")
                .and_then(|t| t.get("data"))
                .filter(|d| d.is_object())
                .unwrap_or(item);
            let mut env_id = number(inner, &["id", "globalMsgId", "msgId", "gmi"])
                .max(number(item, &["id", "globalMsgId", "msgId", "gmi"]));
            if env_id <= 0 && item_count == 1 {
                env_id = frame.global_msg_id;
            }
            if env_id > 0 {
                envelope_ids.push(env_id);
                max_envelope_id = max_envelope_id.max(env_id);
            }
            let Some(payload) = find_reaction_payload(inner, 0) else {
                continue;
            };
            let raw_icon = payload.get("rIcon").and_then(Value::as_str).unwrap_or("").trim();
            let r_type = payload
                .get("rType")
                .and_then(|v| v.as_i64().or_else(|| v.as_str().and_then(|s| s.trim().parse().ok())));
            let stored_icon = if r_type == Some(-1) || raw_icon.is_empty() {
                String::new()
            } else {
                raw_icon.to_owned()
            };
            let Some(targets) = payload.get("rMsg").and_then(Value::as_array) else {
                continue;
            };
            let mut actor = number(inner, &["fromU", "uidFrom", "src", "si"])
                .max(number(item, &["fromU", "uidFrom", "src", "si"]));
            let mut dest = number(inner, &["to", "idTo", "des", "gId", "groupId", "grid", "di"])
                .max(number(item, &["to", "idTo", "des", "gId", "groupId", "grid", "di"]));
            if frame.msg_type != 3 {
                if actor == 0 {
                    actor = (frame.src_id as u32) as i64;
                }
                if dest == 0 {
                    dest = (frame.des_id as u32) as i64;
                }
            }
            if !is_group && dest == 0 && actor > 0 && actor != session.uid {
                dest = session.uid;
            }
            let thread_id = if is_group || actor == session.uid {
                dest
            } else {
                actor
            };
            if actor <= 0 || thread_id <= 0 {
                continue;
            }
            let id_kind = if is_group {
                crate::mobile::id_map::IdKind::Group
            } else {
                crate::mobile::id_map::IdKind::User
            };
            let raw_thread_str = thread_id.to_string();
            let thread_str = id_map
                .map(|m| m.canonical_id(id_kind, &raw_thread_str))
                .unwrap_or(raw_thread_str);
            let sender_str = if actor == session.uid {
                ingress.own_uid().to_owned()
            } else {
                let raw_actor = actor.to_string();
                id_map
                    .map(|m| m.canonical_id(crate::mobile::id_map::IdKind::User, &raw_actor))
                    .unwrap_or(raw_actor)
            };
            for target in targets {
                let gmi = number(target, &["gMsgID", "globalMsgId", "msgId", "gmi"]);
                let cmi = number(target, &["cMsgID", "cliMsgId", "cmi"]);
                if gmi <= 0 && cmi <= 0 {
                    continue;
                }
                let mut msg_id_str = if gmi > 0 {
                    gmi.to_string()
                } else {
                    cmi.to_string()
                };
                if gmi <= 0 && cmi > 0 {
                    let store = ingress.store.clone();
                    let k = thread_kind.to_owned();
                    let aliases = id_map
                        .map(|m| m.alias_ids(id_kind, &thread_str))
                        .unwrap_or_else(|| vec![thread_str.clone()]);
                    let c = cmi.to_string();
                    if let Ok(Ok(Some(resolved))) =
                        tokio::task::spawn_blocking(move || store.resolve_msg_id_many(&k, &aliases, &c))
                            .await
                    {
                        msg_id_str = resolved;
                    }
                }
                rows.push([
                    thread_kind.into(),
                    thread_str.clone(),
                    msg_id_str.clone(),
                    sender_str.clone(),
                    stored_icon.clone(),
                ]);
                let mut ev_data = json!({
                    "thread_id": thread_str,
                    "message_id": msg_id_str,
                    "sender_id": sender_str,
                    "icon": stored_icon,
                    "thread_type": if is_group { 1 } else { 0 },
                });
                if cmi > 0 {
                    ev_data["cli_msg_id"] = json!(cmi.to_string());
                }
                let mut hook_payload = ev_data.clone();
                hook_payload["event"] = json!("reaction");
                hook_payload["type"] = json!("reaction.received");
                hook_payload["account_id"] = json!(ingress.own_uid());
                hook_payload["account"] = json!(ingress.own_uid());
                hook_payload["sent_at"] = json!(crate::auth::now() as u64);
                sse_events.push(json!({"type": "reaction", "data": ev_data}));
                webhook_payloads.push(hook_payload);
            }
        }
        let rows_len = rows.len();
        if !rows.is_empty() {
            let store = ingress.reactions.clone();
            tokio::task::spawn_blocking(move || store.update(rows))
                .await
                .map_err(|_| MobileError::Transport("Không lưu được reaction Điện thoại".into()))?;
            for ev in sse_events {
                ingress.events.publish_for(ingress.own_uid(), ev);
            }
            for payload in webhook_payloads {
                ingress.hooks.enqueue("reaction", payload);
            }
        }
        let more = number(&root, &["more", "hasMore"]) == 1
            || number(&root["data"], &["more", "hasMore"]) == 1;
        let cursor = number(&root, &["lastGlobalMsgId", "lastMsgId", "lastId"]).max(max_envelope_id);
        let reaction_next_page =
            if matches!(frame.cmd, 1782 | 1787) && more && cursor > 0 {
                Some((is_group, cursor))
            } else {
                None
            };
        let has_envelopes = !envelope_ids.is_empty();
        let reaction_ack = has_envelopes.then_some((is_group, envelope_ids));
        return Ok(IngestOutcome {
            reaction_ack,
            reaction_next_page,
            saved_count: rows_len,
            applied_signal: rows_len > 0,
            skipped_count: usize::from(rows_len == 0),
            summary_reason: if rows_len > 0 {
                "reaction_saved"
            } else if has_envelopes {
                "skipped:reaction_no_rows"
            } else {
                "skipped:reaction_empty"
            },
            ..Default::default()
        });
    }

    // 3b. Last-seen reaction push (`137`)
    if frame.cmd == CMD_LAST_SEEN_REACTION_PUSH {
        let Ok(root) = serde_json::from_slice::<Value>(&frame.decoded_body_data) else {
            return Ok(IngestOutcome {
                skipped_count: 1,
                summary_reason: "skipped:last_seen_reaction_invalid_json",
                ..Default::default()
            });
        };
        if has_json_error(&root) {
            return Ok(IngestOutcome {
                skipped_count: 1,
                summary_reason: "skipped:last_seen_reaction_json_error",
                ..Default::default()
            });
        }
        let parsed = parse_last_seen_reaction_push(&root);
        if parsed.is_empty() {
            return Ok(IngestOutcome {
                skipped_count: 1,
                summary_reason: "skipped:last_seen_reaction_empty",
                ..Default::default()
            });
        }
        let mut items_to_apply: Vec<(&'static str, String, String)> = Vec::with_capacity(parsed.len());
        for (is_group, raw_id, msg_id) in parsed {
            let kind_str = if is_group { "group" } else { "user" };
            let id_kind = if is_group {
                crate::mobile::id_map::IdKind::Group
            } else {
                crate::mobile::id_map::IdKind::User
            };
            let canonical_tid = id_map
                .map(|m| m.canonical_id(id_kind, &raw_id))
                .unwrap_or(raw_id);
            items_to_apply.push((kind_str, canonical_tid, msg_id));
        }
        let store = ingress.reactions.clone();
        let updated = tokio::task::spawn_blocking(move || {
            let mut applied = Vec::new();
            for (kind_str, canonical_tid, msg_id) in items_to_apply {
                if store.update_last_seen(kind_str, &canonical_tid, &msg_id) {
                    applied.push((kind_str, canonical_tid, msg_id));
                }
            }
            applied
        })
        .await
        .map_err(|_| MobileError::Transport("Không lưu được dấu đã xem reaction Điện thoại".into()))?;
        for (kind_str, canonical_tid, msg_id) in updated {
            ingress.events.publish_for(
                ingress.own_uid(),
                json!({
                    "type": "last_seen_reaction",
                    "thread_type": kind_str,
                    "thread_id": canonical_tid,
                    "msg_id": msg_id,
                    "at": crate::auth::now(),
                }),
            );
        }
        return Ok(IngestOutcome {
            applied_signal: true,
            summary_reason: "last_seen_reaction_synced",
            ..Default::default()
        });
    }

    // 4. Chat messages (1-1 and group, live and offline)
    if !matches!(
        frame.cmd,
        101 | 113 | 121 | 201 | 207 | 224 | 245 | 1992 | 10109 | 10207 | 10209
    ) {
        return Ok(IngestOutcome {
            skipped_count: 1,
            summary_reason: "skipped:unsupported_cmd",
            ..Default::default()
        });
    }
    let value: Value = serde_json::from_slice(&frame.decoded_body_data)
        .map_err(|_| MobileError::InvalidArgument("Khung tin nhắn không phải JSON hợp lệ".into()))?;
    let is_group_cmd = matches!(frame.cmd, 201 | 207 | 224 | 245 | 1992 | 10207 | 10209);
    let is_offline_batch = matches!(frame.cmd, 121 | 224);
    let mut raw = Vec::new();
    items(&value, &mut raw);
    let count = raw.len();
    let mut ack = Vec::new();
    let mut ack_is_group = is_group_cmd;
    let mut max_batch_mid = 0_i64;
    let mut saved_count = 0usize;
    let mut duplicate_count = 0usize;
    let mut skipped_count = 0usize;
    let mut applied_signal = false;
    let mut skipped_msg_types: Vec<String> = Vec::new();
    let mut last_skip_reason = "skipped:empty_batch";

    for item in raw {
        let mut merged = item.clone();
        let text_obj = item.get("text").and_then(parse_json_obj_value);
        if let Some(inner_val) = text_obj
            .as_ref()
            .and_then(|t| t.get("data"))
            .and_then(parse_json_obj_value)
            && let Some(inner) = inner_val.as_object()
        {
            for (key, value) in inner {
                merged[key] = value.clone();
            }
        }
        let v = &merged;
        let mt_num_owned;
        let mt = if let Some(s) = text_obj
            .as_ref()
            .and_then(|t| t.get("type"))
            .and_then(Value::as_str)
            .or_else(|| v["msgType"].as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            s
        } else if let Some(n) = v["msgType"].as_i64() {
            mt_num_owned = n.to_string();
            mt_num_owned.as_str()
        } else {
            "webchat"
        };
        let is_msginfo = is_msginfo_webchat(mt, v);
        let is_group_event = mt.starts_with("group.") && mt != "group.poll";
        let is_text = matches!(mt, "webchat" | "chat.text" | "text") && !is_msginfo;
        let is_media = matches!(
            mt,
            "chat.photo" | "share.file" | "chat.sticker" | "chat.voice" | "chat.video.msg"
        );
        let is_change = matches!(mt, "chat.undo" | "chat.delete");
        let is_reaction = mt == "chat.reaction";

        let mut mid = number(v, &["globalMsgId", "msgId", "id", "gmi"]);
        if mid <= 0 && count == 1 {
            mid = frame.global_msg_id;
        }
        let mut sender = number(
            v,
            if is_group_event {
                &["senderId", "sourceId", "actorId", "fromU", "uidFrom", "src", "si"]
            } else {
                &["fromU", "uidFrom", "src", "si", "senderId", "sourceId", "actorId"]
            },
        );
        let mut dest = number(v, &["to", "idTo", "des", "gId", "groupId", "grid", "di"]);
        if frame.msg_type != 3 {
            if sender == 0 {
                sender = frame.src_id as u32 as i64;
            }
            if dest == 0 {
                dest = frame.des_id as u32 as i64;
            }
        }
        // Native pushes may omit `to`; ZolaMessage.fromRawItem defaults incoming to self.
        if !is_group_cmd && dest == 0 && sender > 0 && sender != session.uid {
            dest = session.uid;
        }
        if !is_group_cmd && sender == 0 && dest > 0 && dest != session.uid {
            sender = session.uid;
        }
        if !is_group_cmd
            && session.send_to_me_id > 0
            && sender == session.uid
            && (dest == 0 || dest == session.uid)
        {
            dest = session.send_to_me_id;
        }
        let is_group = is_group_cmd || session.group_ids.contains(&dest);
        if is_group {
            ack_is_group = true;
        }
        if is_group_event && dest > 0 && sender == dest {
            sender = 0;
        }
        let allow_zero_sender =
            (is_group_event || is_msginfo || mt == "chat.sync.theme" || mt == "group.poll")
                && mid > 0
                && dest > 0;
        if mid <= 0 || dest <= 0 || (sender <= 0 && !allow_zero_sender) {
            if is_text || is_media || is_change {
                return Err(MobileError::InvalidArgument(
                    "Thiếu mid/sender/dest hợp lệ trong khung tin nhắn".into(),
                ));
            }
            skipped_count += 1;
            last_skip_reason = "skipped:missing_ids";
            push_skipped_msg_type(&mut skipped_msg_types, mt);
            continue;
        }
        max_batch_mid = max_batch_mid.max(mid);
        let cmi = number(v, &["cliMsgId", "cmi"]);
        let ts = number(v, &["ts", "timestamp"]);
        let sender_uid = if sender <= 0 {
            String::new()
        } else if sender == session.uid {
            ingress.own_uid().to_owned()
        } else {
            let raw = sender.to_string();
            id_map
                .map(|m| m.canonical_id(crate::mobile::id_map::IdKind::User, &raw))
                .unwrap_or(raw)
        };
        let dest_uid = if is_group {
            let raw = dest.to_string();
            id_map
                .map(|m| m.canonical_id(crate::mobile::id_map::IdKind::Group, &raw))
                .unwrap_or(raw)
        } else if dest == session.uid {
            ingress.own_uid().to_owned()
        } else {
            let raw = dest.to_string();
            id_map
                .map(|m| m.canonical_id(crate::mobile::id_map::IdKind::User, &raw))
                .unwrap_or(raw)
        };
        let d_name = if is_group_event && sender <= 0 {
            v["senderName"].as_str().unwrap_or("")
        } else {
            v["fromD"]
                .as_str()
                .or_else(|| v["dName"].as_str())
                .or_else(|| v["senderName"].as_str())
                .unwrap_or("")
        };

        let mut msg = if is_text {
            let text = v["msg"]
                .as_str()
                .or_else(|| v["content"].as_str())
                .ok_or_else(|| {
                    MobileError::InvalidArgument("Thiếu nội dung text trong khung tin nhắn".into())
                })?;
            let mcrypt = number(v, &["mcrypt"]);
            if !matches!(mcrypt, 0 | 1) {
                return Err(MobileError::InvalidArgument(format!(
                    "mcrypt không được hỗ trợ: {mcrypt}"
                )));
            }
            let text = if mcrypt == 1 {
                decrypt(text, v["iv"].as_str(), &session.crypt_key)?
            } else {
                text.to_owned()
            };
            json!({
                "msgId": mid.to_string(),
                "globalMsgId": mid.to_string(),
                "cliMsgId": cmi.to_string(),
                "uidFrom": sender_uid,
                "idTo": dest_uid,
                "ts": ts,
                "msgType": "webchat",
                "content": text,
                "dName": d_name,
            })
        } else if is_media {
            let Some(mut attach) = extract_attach(v) else {
                skipped_count += 1;
                last_skip_reason = "skipped:media_missing_attach";
                push_skipped_msg_type(&mut skipped_msg_types, mt);
                continue;
            };
            if !has_media_url_or_sticker(mt, &mut attach) {
                skipped_count += 1;
                last_skip_reason = "skipped:media_no_url";
                push_skipped_msg_type(&mut skipped_msg_types, mt);
                continue;
            }
            json!({
                "msgId": mid.to_string(),
                "globalMsgId": mid.to_string(),
                "cliMsgId": cmi.to_string(),
                "uidFrom": sender_uid,
                "idTo": dest_uid,
                "ts": ts,
                "msgType": mt,
                "content": attach,
                "dName": d_name,
            })
        } else if is_change {
            // chat.undo / chat.delete require attach with target message ID or contents.
            let Some(attach) = extract_attach(v) else {
                skipped_count += 1;
                last_skip_reason = "skipped:change_missing_attach";
                push_skipped_msg_type(&mut skipped_msg_types, mt);
                continue;
            };
            let Some(change_content) = extract_change_targets(&attach) else {
                skipped_count += 1;
                last_skip_reason = "skipped:change_no_target";
                push_skipped_msg_type(&mut skipped_msg_types, mt);
                continue;
            };
            json!({
                "msgId": mid.to_string(),
                "globalMsgId": mid.to_string(),
                "cliMsgId": cmi.to_string(),
                "uidFrom": sender_uid,
                "idTo": dest_uid,
                "ts": ts,
                "msgType": mt,
                "content": change_content,
                "dName": d_name,
            })
        } else {
            let content_val = if is_group_event {
                // Giải mã `msg` (mcrypt) trong extract_group_event_payload; gộp thêm attach / data / nội dung JSON của msg
                // để tìm đủ người làm & người bị tác động (sự kiện nhóm).
                let mut payload = extract_group_event_payload(v, &session.crypt_key)?;
                if let Some(payload_map) = payload.as_object_mut() {
                    let merge_missing =
                        |dst: &mut serde_json::Map<String, Value>, src: Option<Value>| {
                            if let Some(src_obj) = src.as_ref().and_then(Value::as_object) {
                                for (k, val) in src_obj {
                                    if !val.is_null() && !dst.contains_key(k) {
                                        dst.insert(k.clone(), val.clone());
                                    }
                                }
                            }
                        };
                    merge_missing(payload_map, extract_attach(v));
                    merge_missing(payload_map, v.get("data").and_then(parse_json_obj_value));
                    let msg_obj = payload_map.get("msg").and_then(parse_json_obj_value);
                    merge_missing(payload_map, msg_obj);
                }
                payload
            } else if is_msginfo {
                let base = v
                    .get("attach")
                    .and_then(parse_json_obj_value)
                    .or_else(|| v.get("content").and_then(parse_json_obj_value));
                if let Some(mut obj_val) = base {
                    if let Some(map) = obj_val.as_object_mut() {
                        for k in ["params", "ttl_section", "layoutType"] {
                            if !map.contains_key(k)
                                && let Some(val) = v.get(k).filter(|x| !x.is_null())
                            {
                                map.insert(k.to_owned(), val.clone());
                            }
                        }
                    }
                    obj_val
                } else if v.get("params").is_some_and(|p| !p.is_null()) {
                    let mut obj = build_params_content_fallback(v, &session.crypt_key)?;
                    if let Some(map) = obj.as_object_mut() {
                        if v["msg"].is_object() {
                            map.insert("msg".to_owned(), v["msg"].clone());
                        }
                        if let Some(ts_sec) = v.get("ttl_section").filter(|x| !x.is_null()) {
                            map.insert("ttl_section".to_owned(), ts_sec.clone());
                        }
                    }
                    obj
                } else if let Some(msg_obj) = v.get("msg").and_then(parse_json_obj_value) {
                    msg_obj
                } else if let Some(m_str) = v["msg"].as_str() {
                    let mcrypt = number(v, &["mcrypt"]);
                    if !matches!(mcrypt, 0 | 1) {
                        return Err(MobileError::InvalidArgument(format!(
                            "mcrypt không được hỗ trợ: {mcrypt}"
                        )));
                    }
                    let plain = if mcrypt == 1 {
                        decrypt(m_str, v["iv"].as_str(), &session.crypt_key)?
                    } else {
                        m_str.to_owned()
                    };
                    if plain == "sendBubbleMessage" || plain.trim().is_empty() {
                        json!({})
                    } else {
                        let s_val = Value::String(plain.clone());
                        parse_json_obj_value(&s_val)
                            .or_else(|| parse_json_array_value(&s_val))
                            .unwrap_or_else(|| json!({ "msg": plain }))
                    }
                } else {
                    json!({})
                }
            } else if let Some(a) = extract_attach(v).or_else(|| extract_attach_array(v)) {
                a
            } else if let Some(c) = non_empty_payload_value(v.get("content")) {
                c
            } else if let Some(a) = non_empty_payload_value(v.get("attach")) {
                a
            } else if v.get("params").is_some_and(|p| !p.is_null()) {
                build_params_content_fallback(v, &session.crypt_key)?
            } else if let Some(m_str) = v["msg"].as_str() {
                let mcrypt = number(v, &["mcrypt"]);
                if !matches!(mcrypt, 0 | 1) {
                    return Err(MobileError::InvalidArgument(format!(
                        "mcrypt không được hỗ trợ: {mcrypt}"
                    )));
                }
                let plain = if mcrypt == 1 {
                    decrypt(m_str, v["iv"].as_str(), &session.crypt_key)?
                } else {
                    m_str.to_owned()
                };
                if plain == "sendBubbleMessage" || plain.trim().is_empty() {
                    json!({})
                } else {
                    let s_val = Value::String(plain);
                    parse_json_obj_value(&s_val)
                        .or_else(|| parse_json_array_value(&s_val))
                        .unwrap_or(s_val)
                }
            } else {
                json!({})
            };
            let mut built = json!({
                "msgId": mid.to_string(),
                "globalMsgId": mid.to_string(),
                "cliMsgId": cmi.to_string(),
                "uidFrom": sender_uid,
                "idTo": dest_uid,
                "ts": ts,
                "msgType": mt,
                "content": content_val,
                "dName": d_name,
            });
            if let Some(lt) = v.get("layoutType").filter(|x| !x.is_null()) {
                built["layoutType"] = lt.clone();
            }
            for extra_key in ["paramsExt", "extraData", "propertyExt", "cliMsgType", "mt", "action"] {
                if let Some(val) = v.get(extra_key).filter(|val| !val.is_null()) {
                    built[extra_key] = val.clone();
                }
            }
            if let Some(map) = id_map {
                crate::mobile::id_map::canonicalize_system_event_raw(
                    &mut built,
                    map,
                    session.uid,
                    ingress.own_uid(),
                );
            }
            built
        };

        if msg.get("layoutType").is_none_or(Value::is_null)
            && let Some(lt) = v.get("layoutType").filter(|x| !x.is_null())
        {
            msg["layoutType"] = lt.clone();
        }
        for extra_key in [
            "paramsExt",
            "extraData",
            "propertyExt",
            "cliMsgType",
            "mt",
            "action",
        ] {
            if msg.get(extra_key).is_none_or(Value::is_null)
                && let Some(val) = v.get(extra_key).filter(|val| !val.is_null())
            {
                msg[extra_key] = val.clone();
            }
        }

        if v["mentions"].is_array() {
            msg["mentions"] = v["mentions"].clone();
        }
        if v["quote"].is_object() {
            msg["quote"] = v["quote"].clone();
        }
        if let Some(map) = id_map {
            crate::mobile::id_map::canonicalize_mentions_and_quote(
                &mut msg,
                map,
                session.uid,
                ingress.own_uid(),
            );
        }
        let ttl = number(v, &["ttl", "msgTtl"]);
        if ttl > 0 {
            msg["ttl"] = json!(ttl);
        }

        let change_content_val = is_change.then(|| msg["content"].clone());
        let batch_key = if is_group { "groupMsgs" } else { "msgs" };
        let data = json!({ batch_key: [msg] });

        if is_reaction {
            let via = if is_offline_batch || frame.cmd == 245 {
                "phone_sync_lp"
            } else {
                "mobile"
            };
            let stats = ingress
                .handle_from_with_stats(data, via)
                .await
                .map_err(|e| {
                    MobileError::Transport(format!("Không lưu được reaction Điện thoại: {e:?}"))
                })?;
            if stats.control_events > 0 {
                saved_count += stats.control_events;
                applied_signal = true;
            } else if stats.reactions_extracted > 0 {
                duplicate_count += stats.reactions_extracted;
                applied_signal = true;
            } else {
                skipped_count += 1;
                last_skip_reason = "skipped:reaction_empty";
                push_skipped_msg_type(&mut skipped_msg_types, mt);
                continue;
            }
        } else {
            let normalized = crate::ingress::messages(&data, ingress.own_uid());
            if normalized.len() != 1 {
                if is_text || is_media || is_change {
                    return Err(invalid());
                }
                skipped_count += 1;
                last_skip_reason = "skipped:unnormalized_msg";
                push_skipped_msg_type(&mut skipped_msg_types, mt);
                continue;
            }
            let thread = normalized[0]["thread_id"]
                .as_str()
                .ok_or_else(invalid)?
                .to_owned();
            let thread_kind = if is_group { "group" } else { "user" };
            let via = if is_offline_batch || frame.cmd == 245 {
                "phone_sync_lp"
            } else {
                "mobile"
            };
            let mut handled_pc_change = false;
            if is_change {
                if let (Some(map), Some(change_content)) = (id_map, change_content_val.as_ref()) {
                    let kind = if is_group {
                        crate::mobile::id_map::IdKind::Group
                    } else {
                        crate::mobile::id_map::IdKind::User
                    };
                    let aliases = map.alias_ids(kind, &thread);
                    if aliases.len() > 1 {
                        let store = ingress.store.clone();
                        let tk = thread_kind.to_owned();
                        let content_owned = change_content.clone();
                        let is_del = mt == "chat.delete";
                        if let Ok(Ok((changed, ralo_kept_match))) = tokio::task::spawn_blocking(move || {
                            let changed = store.change_message_many(&tk, &aliases, &content_owned, is_del)?;
                            let ralo_kept_match = if changed.is_empty() {
                                store.has_ralo_auto_deleted_match(&tk, &aliases, &content_owned)?
                            } else {
                                false
                            };
                            Ok::<_, crate::store::Error>((changed, ralo_kept_match))
                        })
                        .await
                        {
                            if !changed.is_empty() {
                                handled_pc_change = true;
                                ingress.events.publish_for(
                                    ingress.own_uid(),
                                    json!({
                                        "type": if is_del { "delete" } else { "recall" },
                                        "thread_type": thread_kind,
                                        "thread_id": thread,
                                        "msg_ids": changed,
                                        "at": crate::auth::now(),
                                    }),
                                );
                            } else if ralo_kept_match {
                                handled_pc_change = true;
                            }
                        }
                    }
                }
            }
            if !handled_pc_change {
                let stats = ingress
                    .handle_from_with_stats(data, via)
                    .await
                    .map_err(|e| {
                        MobileError::Transport(format!("Không lưu được tin Điện thoại: {e:?}"))
                    })?;
                let saved_n = stats.messages.max(stats.message_changes).max(stats.enriched);
                if saved_n > 0 {
                    saved_count += saved_n;
                } else {
                    duplicate_count += 1;
                }
            } else {
                saved_count += 1;
            }
            if !is_change
                && !ingress
                    .store
                    .has_message_id(thread_kind, &thread, &mid.to_string())
                    .map_err(|_| invalid())?
            {
                return Err(invalid());
            }
        }

        let from_di = number(v, &["fromDI"]);
        if frame.cmd != 245
            && !(!is_offline_batch
                && sender == session.uid
                && from_di == 0
                && !is_group_event
                && !is_msginfo)
        {
            let default_cmd = if is_group {
                201_i64
            } else if frame.cmd == 121 {
                101_i64
            } else {
                frame.cmd as i64
            };
            let item_cmd = if number(v, &["cmd"]) > 0 {
                number(v, &["cmd"])
            } else {
                default_cmd
            };
            let raw_mt = number(v, &["cliMsgType", "mt"]);
            let mt_val = if raw_mt > 0 {
                raw_mt
            } else {
                wire_server_msg_type(mt).max(1) as i64
            };
            if is_group {
                ack.push(json!({
                    "gmi": mid,
                    "cmi": cmi,
                    "fromDI": from_di,
                    "ts": ts,
                    "si": sender,
                    "cmd": item_cmd,
                    "mt": mt_val,
                    "at": v.get("at").cloned().unwrap_or(json!(3)),
                    "di": dest,
                }));
            } else {
                ack.push(json!({
                    "gmi": mid,
                    "cmi": cmi,
                    "at": v.get("at").cloned().unwrap_or(json!(5)),
                    "fromDI": from_di,
                    "ts": ts,
                    "si": sender,
                    "cmd": item_cmd,
                    "mt": mt_val,
                    "st": 5,
                    "di": dest,
                }));
            }
        }
    }

    let chat_ack = if ack.is_empty() {
        None
    } else {
        let body = serde_json::to_vec(&json!({"data": ack, "seen": 0})).map_err(|_| invalid())?;
        Some((ack_is_group, body))
    };
    let offline_next_page = if is_offline_batch {
        let more = number(&value, &["more", "hasMore"]) == 1
            || number(&value["data"], &["more", "hasMore"]) == 1;
        let cursor = number(&value, &["lastGlobalMsgId", "lastMsgId"])
            .max(frame.global_msg_id)
            .max(max_batch_mid);
        if more && cursor > 0 {
            Some((is_group_cmd, cursor))
        } else {
            None
        }
    } else {
        None
    };

    let summary_reason = if saved_count > 0 && duplicate_count > 0 {
        "saved+duplicate"
    } else if saved_count > 0 {
        "saved"
    } else if duplicate_count > 0 {
        "duplicate"
    } else {
        last_skip_reason
    };

    Ok(IngestOutcome {
        chat_ack,
        offline_next_page,
        saved_count,
        duplicate_count,
        skipped_count,
        applied_signal,
        summary_reason,
        skipped_msg_types,
        ..Default::default()
    })
}

/// Normalizes Cloud history items (`/api/cm/femc`) into unified ingress message objects
/// and returns `(out_msgs, oldest_cursor)` where `oldest_cursor` is `(cmi, mid)` for the smallest positive `mid`.
pub(crate) fn normalize_my_cloud_history_items(
    raw_items: &[Value],
    session: &MobileSession,
    own_uid: &str,
    canonical_cloud_tid: &str,
    id_map: Option<&Arc<crate::mobile::id_map::IdMapStore>>,
) -> (Vec<Value>, Option<(i64, i64)>) {
    let mut out_msgs = Vec::with_capacity(raw_items.len());
    let mut oldest_cursor: Option<(i64, i64)> = None;

    for item in raw_items {
        if !item.is_object() {
            continue;
        }
        let mut merged = item.clone();
        let text_obj = item.get("text").and_then(parse_json_obj_value);
        if let Some(inner_val) = text_obj
            .as_ref()
            .and_then(|t| t.get("data"))
            .and_then(parse_json_obj_value)
            && let Some(inner) = inner_val.as_object()
        {
            for (key, value) in inner {
                merged[key] = value.clone();
            }
        }
        let v = &merged;
        let mt_num_owned;
        let mt = if let Some(s) = text_obj
            .as_ref()
            .and_then(|t| t.get("type"))
            .and_then(Value::as_str)
            .or_else(|| v["msgType"].as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            s
        } else if let Some(n) = v["msgType"].as_i64() {
            mt_num_owned = n.to_string();
            mt_num_owned.as_str()
        } else {
            "webchat"
        };

        if matches!(mt, "chat.undo" | "chat.delete" | "chat.reaction") {
            continue;
        }
        let mid = number(v, &["globalMsgId", "msgId", "id", "gmi"]);
        if mid <= 0 {
            continue;
        }
        let cmi = number(v, &["cliMsgId", "cmi"]);
        let ts = number(v, &["ts", "timestamp"]);
        if oldest_cursor.is_none_or(|(_, cur_mid)| mid < cur_mid) {
            oldest_cursor = Some((cmi.max(0_i64), mid));
        }

        let raw_sender = number(
            v,
            &["fromU", "uidFrom", "src", "si", "senderId", "sourceId", "actorId"],
        );
        let (sender_uid, dest_uid) = if (session.send_to_me_id > 0
            && raw_sender == session.send_to_me_id)
            || (raw_sender > 0 && raw_sender.to_string() == canonical_cloud_tid)
        {
            (canonical_cloud_tid.to_owned(), own_uid.to_owned())
        } else {
            (own_uid.to_owned(), canonical_cloud_tid.to_owned())
        };
        let d_name = v["fromD"]
            .as_str()
            .or_else(|| v["dName"].as_str())
            .or_else(|| v["senderName"].as_str())
            .unwrap_or("");

        let is_msginfo = is_msginfo_webchat(mt, v);
        let is_text = matches!(mt, "webchat" | "chat.text" | "text") && !is_msginfo;
        let is_media = matches!(
            mt,
            "chat.photo"
                | "chat.gif"
                | "chat.doodle"
                | "share.file"
                | "chat.file"
                | "chat.sticker"
                | "chat.voice"
                | "chat.video.msg"
        );

        let mut msg = if is_text {
            let Some(raw_text) = v["msg"].as_str().or_else(|| v["content"].as_str()) else {
                continue;
            };
            let mcrypt = number(v, &["mcrypt"]);
            if !matches!(mcrypt, 0 | 1) {
                continue;
            }
            let plain = if mcrypt == 1 {
                let Ok(dec) = decrypt(raw_text, v["iv"].as_str(), &session.crypt_key) else {
                    continue;
                };
                dec
            } else {
                raw_text.to_owned()
            };
            json!({
                "msgId": mid.to_string(),
                "globalMsgId": mid.to_string(),
                "cliMsgId": cmi.to_string(),
                "uidFrom": sender_uid,
                "idTo": dest_uid,
                "ts": ts,
                "msgType": "webchat",
                "content": plain,
                "dName": d_name,
            })
        } else if is_media {
            let Some(mut attach) = extract_attach(v) else {
                continue;
            };
            if !has_media_url_or_sticker(mt, &mut attach) {
                let has_meta_text = |obj: &Value| {
                    ["title", "fileName", "description"].iter().any(|k| {
                        obj.get(*k)
                            .and_then(Value::as_str)
                            .is_some_and(|s| !s.trim().is_empty())
                    })
                };
                let attach_params = attach.get("params").and_then(parse_json_obj_value);
                if !has_meta_text(&attach) && !attach_params.as_ref().is_some_and(has_meta_text) {
                    continue;
                }
            }
            json!({
                "msgId": mid.to_string(),
                "globalMsgId": mid.to_string(),
                "cliMsgId": cmi.to_string(),
                "uidFrom": sender_uid,
                "idTo": dest_uid,
                "ts": ts,
                "msgType": mt,
                "content": attach,
                "dName": d_name,
            })
        } else {
            let content_val = if is_msginfo {
                let base = v
                    .get("attach")
                    .and_then(parse_json_obj_value)
                    .or_else(|| v.get("content").and_then(parse_json_obj_value));
                if let Some(mut obj_val) = base {
                    if let Some(map) = obj_val.as_object_mut() {
                        for k in ["params", "ttl_section", "layoutType"] {
                            if !map.contains_key(k)
                                && let Some(val) = v.get(k).filter(|x| !x.is_null())
                            {
                                map.insert(k.to_owned(), val.clone());
                            }
                        }
                    }
                    obj_val
                } else if v.get("params").is_some_and(|p| !p.is_null()) {
                    let Ok(mut obj) = build_params_content_fallback(v, &session.crypt_key) else {
                        continue;
                    };
                    if let Some(map) = obj.as_object_mut() {
                        if v["msg"].is_object() {
                            map.insert("msg".to_owned(), v["msg"].clone());
                        }
                        if let Some(ts_sec) = v.get("ttl_section").filter(|x| !x.is_null()) {
                            map.insert("ttl_section".to_owned(), ts_sec.clone());
                        }
                    }
                    obj
                } else if let Some(msg_obj) = v.get("msg").and_then(parse_json_obj_value) {
                    msg_obj
                } else if let Some(m_str) = v["msg"].as_str() {
                    let mcrypt = number(v, &["mcrypt"]);
                    if !matches!(mcrypt, 0 | 1) {
                        continue;
                    }
                    let plain = if mcrypt == 1 {
                        let Ok(dec) = decrypt(m_str, v["iv"].as_str(), &session.crypt_key) else {
                            continue;
                        };
                        dec
                    } else {
                        m_str.to_owned()
                    };
                    if plain == "sendBubbleMessage" || plain.trim().is_empty() {
                        json!({})
                    } else {
                        let s_val = Value::String(plain.clone());
                        parse_json_obj_value(&s_val)
                            .or_else(|| parse_json_array_value(&s_val))
                            .unwrap_or_else(|| json!({ "msg": plain }))
                    }
                } else {
                    json!({})
                }
            } else if let Some(a) = extract_attach(v).or_else(|| extract_attach_array(v)) {
                a
            } else if let Some(c) = non_empty_payload_value(v.get("content")) {
                c
            } else if let Some(a) = non_empty_payload_value(v.get("attach")) {
                a
            } else if v.get("params").is_some_and(|p| !p.is_null()) {
                let Ok(obj) = build_params_content_fallback(v, &session.crypt_key) else {
                    continue;
                };
                obj
            } else if let Some(m_str) = v["msg"].as_str() {
                let mcrypt = number(v, &["mcrypt"]);
                if !matches!(mcrypt, 0 | 1) {
                    continue;
                }
                let plain = if mcrypt == 1 {
                    let Ok(dec) = decrypt(m_str, v["iv"].as_str(), &session.crypt_key) else {
                        continue;
                    };
                    dec
                } else {
                    m_str.to_owned()
                };
                if plain == "sendBubbleMessage" || plain.trim().is_empty() {
                    json!({})
                } else {
                    let s_val = Value::String(plain);
                    parse_json_obj_value(&s_val)
                        .or_else(|| parse_json_array_value(&s_val))
                        .unwrap_or(s_val)
                }
            } else {
                json!({})
            };
            let mut built = json!({
                "msgId": mid.to_string(),
                "globalMsgId": mid.to_string(),
                "cliMsgId": cmi.to_string(),
                "uidFrom": sender_uid,
                "idTo": dest_uid,
                "ts": ts,
                "msgType": mt,
                "content": content_val,
                "dName": d_name,
            });
            if let Some(map) = id_map {
                crate::mobile::id_map::canonicalize_system_event_raw(
                    &mut built,
                    map,
                    session.uid,
                    own_uid,
                );
            }
            built
        };

        if let Some(lt) = v.get("layoutType").filter(|x| !x.is_null()) {
            msg["layoutType"] = lt.clone();
        }
        for extra_key in [
            "paramsExt",
            "extraData",
            "propertyExt",
            "cliMsgType",
            "mt",
            "action",
        ] {
            if let Some(val) = v.get(extra_key).filter(|val| !val.is_null()) {
                msg[extra_key] = val.clone();
            }
        }
        if let Some(m) = v.get("mentions").and_then(parse_json_array_value) {
            msg["mentions"] = m;
        } else if v["mentions"].is_array() {
            msg["mentions"] = v["mentions"].clone();
        }
        if let Some(q) = v.get("quote").and_then(parse_json_obj_value) {
            msg["quote"] = q;
        } else if v["quote"].is_object() {
            msg["quote"] = v["quote"].clone();
        }
        if let Some(map) = id_map {
            crate::mobile::id_map::canonicalize_mentions_and_quote(
                &mut msg,
                map,
                session.uid,
                own_uid,
            );
        }
        let ttl = number(v, &["ttl", "msgTtl"]);
        if ttl > 0 {
            msg["ttl"] = json!(ttl);
        }
        out_msgs.push(msg);
    }

    (out_msgs, oldest_cursor)
}

/// Unsupported commands/media/receipts never enter the message store or get a text ACK.
pub async fn ingest(
    ingress: &crate::ingress::Ingress,
    session: &MobileSession,
    frame: &ChatElementFrame,
) -> Result<Vec<u8>, MobileError> {
    if !matches!(
        frame.cmd,
        101 | 113 | 121 | 201 | 207 | 224 | 245 | 1992 | 10109 | 10207 | 10209
    ) {
        return Ok(Vec::new());
    }
    Ok(ingest_frame(ingress, session, frame)
        .await?
        .chat_ack
        .map(|(_, body)| body)
        .unwrap_or_default())
}

impl MobileRuntime {
    pub fn set_chat_hooks(&self,hooks:Arc<crate::webhooks::Webhooks>) { *self.inner.chat_hooks.lock().unwrap()=Some(hooks); }
    pub fn set_chat_autoreply(
        &self,
        sender: Option<tokio::sync::mpsc::Sender<crate::ai::autoreply::IncomingMessage>>,
    ) {
        *self.inner.chat_autoreply.lock().unwrap() = sender.clone();
        if let Some(ing) = self.chat_ingress() {
            match sender {
                Some(tx) => ing.set_autoreply(tx),
                None => ing.clear_autoreply(),
            }
        }
    }
    pub fn has_chat_autoreply(&self) -> bool {
        self.inner.chat_autoreply.lock().unwrap().is_some()
    }
    pub(crate) fn set_chat_file_downloads(
        &self,
        sender: Option<tokio::sync::mpsc::Sender<crate::zalo::file_inbox::Attachment>>,
    ) {
        *self.inner.chat_file_downloads.lock().unwrap() = sender.clone();
        if let Some(ing) = self.chat_ingress() {
            ing.set_file_downloads(sender);
        }
    }
    pub fn configure_chat(&self,dir:&std::path::Path,hooks:Arc<crate::webhooks::Webhooks>)->Result<Arc<crate::ingress::Ingress>,MobileError> {
        let session=self.session_snapshot().filter(|s|!s.is_expired()).ok_or_else(invalid)?;
        let own=self.routing_uid().unwrap_or_else(||session.uid.to_string());
        let mut slot=self.inner.chat_ingress.lock().unwrap();
        if let Some(i)=slot.as_ref().filter(|i|i.own_uid()==own && Arc::ptr_eq(&i.hooks,&hooks)) {
            return Ok(i.clone());
        }
        let store=Arc::new(crate::store::Store::open(dir,&own).map_err(|_|invalid())?);
        store.set_contacts(self.inner.contact_book.clone());
        let ingress=Arc::new(crate::ingress::Ingress::new(store,self.inner.events.clone(),hooks,own).with_reactions(dir));
        if session.uid > 0 {
            self.inner.contact_book.set_own_mobile_uid(&session.uid.to_string());
        }
        if session.send_to_me_id > 0 {
            let canon_s2m = self.inner.id_map.canonical_id(
                crate::mobile::id_map::IdKind::User,
                &session.send_to_me_id.to_string(),
            );
            ingress.set_send2me_id(&canon_s2m);
            self.inner.contact_book.set_send2me_id(&canon_s2m);
        }
        ingress.set_contacts(self.inner.contact_book.clone());
        *slot=Some(ingress.clone());
        drop(slot);
        if let Some(tx) = self.inner.chat_autoreply.lock().unwrap().clone() {
            ingress.set_autoreply(tx);
        }
        if let Some(tx) = self.inner.chat_file_downloads.lock().unwrap().clone() {
            ingress.set_file_downloads(Some(tx));
        }
        if let Some(calls) = self.inner.call_service.lock().unwrap().clone() {
            ingress.set_call_service(calls);
        }
        if let Some(raw) = self.inner.contacts_cache.cached_data() {
            let canon = crate::mobile::id_map::canonicalize_contacts_value(raw, &self.inner.id_map);
            let ids: HashSet<String> = canon["friends"]["rows"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|v| v["id"].as_str().map(str::to_owned))
                .collect();
            *ingress.friends.lock().unwrap() = Some(ids);
        }
        if tokio::runtime::Handle::try_current().is_ok() {
            let hydrate_store = ingress.store.clone();
            let hydrate_book = self.inner.contact_book.clone();
            tokio::spawn(async move {
                if let Ok(Ok(rows)) = tokio::task::spawn_blocking(move || hydrate_store.threads()).await {
                    for row in rows {
                        if row["thread_type"].as_str() != Some("user") {
                            continue;
                        }
                        let tid = row["thread_id"].as_str().unwrap_or("");
                        if tid.is_empty() {
                            continue;
                        }
                        let meta = crate::zalo::contacts::classify_contact_meta(&row, false, false);
                        if !meta.is_empty() {
                            hydrate_book.remember_meta(tid, meta);
                        }
                    }
                }
            });
        }
        Ok(ingress)
    }

    fn check_expected_gen(&self, expected_gen: Option<u64>) -> Result<(), MobileError> {
        if let Some(exp) = expected_gen {
            let matches = self.session_with_gen().is_some_and(|(cur_gen, sess)| {
                cur_gen == exp && !sess.is_expired() && self.is_session_active()
            });
            if !matches {
                return Err(MobileError::InvalidArgument("phien_da_dong".into()));
            }
        }
        Ok(())
    }

    async fn connect_and_check_gen(
        &self,
        expected_gen: Option<u64>,
    ) -> Result<(ActiveSocket, MobileSession), MobileError> {
        self.check_expected_gen(expected_gen)?;
        if let Err(err) = self.ensure_connected().await {
            self.check_expected_gen(expected_gen)?;
            return Err(err);
        }
        let stale_err = || {
            if expected_gen.is_some() {
                MobileError::InvalidArgument("phien_da_dong".into())
            } else {
                invalid()
            }
        };
        let active = self
            .inner
            .socket
            .lock()
            .await
            .clone()
            .ok_or_else(&stale_err)?;
        let (generation, session) = self.session_with_gen().ok_or_else(&stale_err)?;
        if generation != active.session_gen {
            return Err(stale_err());
        }
        if let Some(exp) = expected_gen {
            if active.session_gen != exp
                || generation != exp
                || session.is_expired()
                || !self.is_session_active()
            {
                return Err(MobileError::InvalidArgument("phien_da_dong".into()));
            }
        }
        Ok((active, session))
    }

    #[allow(clippy::too_many_arguments)]
    async fn send_checked_frame_for_gen(
        &self,
        cmd: i16,
        sub_cmd: i8,
        destination: i32,
        destination_type: i8,
        client_id: i64,
        body: &[u8],
        reject_msg: &str,
        expected_gen: Option<u64>,
    ) -> Result<ChatElementFrame, MobileError> {
        let (active, _session) = self.connect_and_check_gen(expected_gen).await?;
        // One attempt only: once handed to transport, loss of ACK is ambiguous.
        let ack = match active
            .sock
            .send_frame(
                BinaryCommand {
                    cmd,
                    sub_cmd,
                    msg_type: 2,
                    destination,
                    destination_type,
                    client_id,
                    response_type: 4,
                    body,
                },
                Duration::from_secs(15),
            )
            .await
        {
            Ok(frame) => frame,
            Err(e @ (MobileError::Server { .. } | MobileError::SessionExpired { .. })) => {
                return Err(e);
            }
            Err(_) => {
                return Err(MobileError::Transport(format!(
                    "chua_ro_da_gui client_id={client_id}"
                )));
            }
        };
        if ack.ret_code != 0 {
            return Err(MobileError::Server {
                code: ack.ret_code,
                message: reject_msg.to_owned(),
            });
        }
        Ok(ack)
    }

    async fn send_checked_frame(
        &self,
        cmd: i16,
        sub_cmd: i8,
        destination: i32,
        destination_type: i8,
        client_id: i64,
        body: &[u8],
        reject_msg: &str,
    ) -> Result<ChatElementFrame, MobileError> {
        self.send_checked_frame_for_gen(
            cmd,
            sub_cmd,
            destination,
            destination_type,
            client_id,
            body,
            reject_msg,
            None,
        )
        .await
    }

    pub async fn send_text_1to1_ext_for_gen(
        &self,
        to: i64,
        text: &str,
        quote: Option<(&crate::mobile::msg_ops::QuoteData<'_>, i16)>,
        ttl_ms: u64,
        text_properties_json: Option<&str>,
        expected_gen: Option<u64>,
    ) -> Result<(i64, ChatElementFrame), MobileError> {
        if to <= 0 {
            return Err(invalid());
        }
        let (active, session) = self.connect_and_check_gen(expected_gen).await?;
        if session.group_ids.contains(&to) {
            return Err(MobileError::InvalidArgument(
                "chua_ho_tro_dien_thoai".into(),
            ));
        }
        let mut iv = [0_u8; 16];
        getrandom::fill(&mut iv).map_err(|_| invalid())?;
        let tracking = iv.iter().map(|b| format!("{b:02x}")).collect::<String>();
        let cid = crate::zalo::chat::new_client_id() as i64;
        let body = text_body_ext(
            text,
            &session.crypt_key,
            &iv,
            cid,
            &tracking,
            quote,
            ttl_ms,
            text_properties_json,
        )?;
        let destination = if to == session.uid {
            session.send_to_me_id
        } else {
            to
        };
        let destination = u32::try_from(destination).map_err(|_| invalid())? as i32;
        // One attempt only: once handed to transport, loss of ACK is ambiguous.
        let ack = active
            .sock
            .send_frame(
                BinaryCommand {
                    cmd: 113,
                    sub_cmd: 41,
                    msg_type: 2,
                    destination,
                    destination_type: 3,
                    client_id: cid,
                    response_type: 4,
                    body: &body,
                },
                Duration::from_secs(15),
            )
            .await
            .map_err(|_| MobileError::Transport(format!("chua_ro_da_gui client_id={cid}")))?;
        if ack.ret_code != 0 {
            return Err(MobileError::Server {
                code: ack.ret_code,
                message: "Gửi chữ bị từ chối".into(),
            });
        }
        Ok((cid, ack))
    }

    pub async fn send_text_1to1_ext(
        &self,
        to: i64,
        text: &str,
        quote: Option<(&crate::mobile::msg_ops::QuoteData<'_>, i16)>,
        ttl_ms: u64,
        text_properties_json: Option<&str>,
    ) -> Result<(i64, ChatElementFrame), MobileError> {
        self.send_text_1to1_ext_for_gen(to, text, quote, ttl_ms, text_properties_json, None)
            .await
    }

    pub async fn send_text_1to1(&self, to: i64, text: &str) -> Result<(i64, ChatElementFrame), MobileError> {
        self.send_text_1to1_ext(to, text, None, 0, None).await
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn send_text_group_ext_for_gen(
        &self,
        gid: i64,
        text: &str,
        mentions: &[Value],
        ttl_ms: u64,
        quote: Option<(&crate::mobile::msg_ops::QuoteData<'_>, i16)>,
        text_properties_json: Option<&str>,
        expected_gen: Option<u64>,
    ) -> Result<(i64, ChatElementFrame), MobileError> {
        if gid <= 0 {
            return Err(invalid());
        }
        let destination = u32::try_from(gid).map_err(|_| invalid())? as i32;
        let (cmd, body) =
            group_text_body_ext(text, mentions, ttl_ms, quote, text_properties_json)?;
        let cid = crate::zalo::chat::new_client_id() as i64;
        let ack = self
            .send_checked_frame_for_gen(
                cmd,
                1,
                destination,
                4,
                cid,
                &body,
                "Gửi chữ nhóm bị từ chối",
                expected_gen,
            )
            .await?;
        Ok((cid, ack))
    }

    pub async fn send_text_group_ext(
        &self,
        gid: i64,
        text: &str,
        mentions: &[Value],
        ttl_ms: u64,
        quote: Option<(&crate::mobile::msg_ops::QuoteData<'_>, i16)>,
        text_properties_json: Option<&str>,
    ) -> Result<(i64, ChatElementFrame), MobileError> {
        self.send_text_group_ext_for_gen(gid, text, mentions, ttl_ms, quote, text_properties_json, None)
            .await
    }

    /// Sends native group text (`201/1` plain, `207/1` with Tag 11 mentions / Tag 8 ttl;
    /// `ZolaCrypto.swift:921-1035`, `g1v.java:729-1347`, `gco.java:37`). One attempt only.
    pub async fn send_text_group(
        &self,
        gid: i64,
        text: &str,
        mentions: &[Value],
        ttl_ms: u64,
    ) -> Result<(i64, ChatElementFrame), MobileError> {
        self.send_text_group_ext(gid, text, mentions, ttl_ms, None, None)
            .await
    }

    /// Sends native seen signal (`102/3` 1-1, `202/3` group, `{"data": items, "seen": 1}`;
    /// `ZolaNativeChatSignals.swift:161-182`, `cfg.java:682-704`).
    pub async fn send_seen(&self, is_group: bool, items: Vec<Value>) -> Result<(), MobileError> {
        if items.is_empty() {
            return Ok(());
        }
        self.ensure_connected().await?;
        let active = self.inner.socket.lock().await.clone().ok_or_else(invalid)?;
        let body = serde_json::to_vec(&json!({"data": items, "seen": 1})).map_err(|_| invalid())?;
        if is_group {
            active.sock.ack_chat_group(&body).await
        } else {
            active.sock.ack_chat(&body).await
        }
    }

    /// Sends native typing signal (`106/1` 1-1, `206/1` group;
    /// `ZolaNativeChatSignals.swift:152-159,216-234`, `g1v.java:1480-1518`).
    pub async fn send_typing(&self, is_group: bool, thread_id: i64) -> Result<(), MobileError> {
        if thread_id <= 0 {
            return Err(invalid());
        }
        let tid = u32::try_from(thread_id).map_err(|_| invalid())? as i32;
        self.ensure_connected().await?;
        let active = self.inner.socket.lock().await.clone().ok_or_else(invalid)?;
        let ts_ms = (crate::auth::now() * 1000.0) as i64;
        active.sock.send_typing_frame(is_group, tid, 1, ts_ms).await
    }

    /// Recalls a message (`114/2` `des_type=3` 1-1, `204/2` `des_type=4` group;
    /// `ZolaMessageActions.swift:49-104`, `g1v.java:4848-4915`). Checks JSON `error_code == 0`.
    pub async fn recall_message(
        &self,
        is_group: bool,
        thread_id: i64,
        cli_msg_id: i64,
        global_msg_id: i64,
        wire_mt: i32,
        sender_id: i64,
    ) -> Result<Value, MobileError> {
        if thread_id <= 0 || cli_msg_id <= 0 || global_msg_id <= 0 || sender_id <= 0 {
            return Err(invalid());
        }
        let tid = u32::try_from(thread_id).map_err(|_| invalid())? as i32;
        let sid = u32::try_from(sender_id).map_err(|_| invalid())? as i32;
        let body = recall_body(tid, cli_msg_id, global_msg_id, wire_mt, sid);
        self.ensure_connected().await?;
        let active = self.inner.socket.lock().await.clone().ok_or_else(invalid)?;
        let (generation, _) = self.session_with_gen().ok_or_else(invalid)?;
        if generation != active.session_gen {
            return Err(invalid());
        }
        let cmd = if is_group { 204 } else { 114 };
        let destination_type = if is_group { 4 } else { 3 };
        let val = active
            .sock
            .send_binary_json_command(
                BinaryCommand {
                    cmd,
                    sub_cmd: 2,
                    msg_type: 2,
                    destination: tid,
                    destination_type,
                    client_id: 0,
                    response_type: 3,
                    body: &body,
                },
                Duration::from_secs(15),
            )
            .await?;
        let code = match val.get("error_code") {
            Some(Value::Number(n)) => n.as_i64().and_then(|v| i32::try_from(v).ok()),
            Some(Value::String(s)) => s.trim().parse::<i32>().ok(),
            _ => None,
        };
        match code {
            Some(0) => Ok(val),
            Some(ec) => Err(MobileError::Server {
                code: ec,
                message: val
                    .get("error_message")
                    .and_then(Value::as_str)
                    .unwrap_or("Thu hồi tin nhắn thất bại")
                    .to_owned(),
            }),
            None => Err(MobileError::Transport(
                "Máy chủ chưa xác nhận thu hồi tin nhắn".into(),
            )),
        }
    }

    /// Deletes a message (`118/3` 1-1, `205/3` group; `kqv.java:39-61`, `u6x.java:131-147`,
    /// `iqv.java:23-63`, `he7.java:17-22`, `qe7.java:29-196`, `bb20.java:66-86`).
    /// Checks JSON `error_code == 0`.
    pub async fn delete_message(
        &self,
        is_group: bool,
        thread_id: i64,
        owner_id: i64,
        cli_msg_id: &str,
        global_msg_id: &str,
        wire_mt: i32,
        only_me: bool,
    ) -> Result<Value, MobileError> {
        if thread_id <= 0 || owner_id <= 0 {
            return Err(invalid());
        }
        let tid = i64::from(u32::try_from(thread_id).map_err(|_| invalid())?);
        let owner_uid = i64::from(u32::try_from(owner_id).map_err(|_| invalid())?);
        if tid <= 0 || owner_uid <= 0 {
            return Err(invalid());
        }
        let cli_clean = cli_msg_id.trim();
        let gmi_clean = global_msg_id.trim();
        let gmi_wire: &str = if !only_me {
            if !is_group {
                return Err(MobileError::InvalidArgument(
                    "Xoá cho mọi người chỉ áp dụng cho tin nhắn nhóm".into(),
                ));
            }
            if !cli_clean.parse::<i64>().is_ok_and(|v| v > 0) {
                return Err(MobileError::InvalidArgument(
                    "Thiếu cliMsgId hợp lệ để xoá cho mọi người".into(),
                ));
            }
            if gmi_clean.is_empty() || gmi_clean == "0" || gmi_clean == cli_clean {
                ""
            } else if gmi_clean.parse::<i64>().is_ok_and(|v| v > 0) {
                gmi_clean
            } else {
                return Err(MobileError::InvalidArgument(
                    "globalMsgId không hợp lệ để xoá cho mọi người".into(),
                ));
            }
        } else {
            if cli_clean.is_empty() && gmi_clean.is_empty() {
                return Err(invalid());
            }
            if !cli_clean.is_empty() && (gmi_clean == "0" || gmi_clean == cli_clean) {
                ""
            } else {
                gmi_clean
            }
        };
        let session = self.session_snapshot().filter(|s| !s.is_expired()).ok_or_else(invalid)?;
        if session.uid <= 0 {
            return Err(invalid());
        }
        let own_uid = i64::from(u32::try_from(session.uid).map_err(|_| invalid())?);
        if own_uid <= 0 {
            return Err(invalid());
        }
        let effective_mt = if wire_mt > 0 { wire_mt } else { 1 };
        let action_cmi = crate::zalo::chat::new_client_id() as i64;
        let body_val = delete_for_me_body(
            is_group,
            tid,
            own_uid,
            owner_uid,
            cli_clean,
            gmi_wire,
            effective_mt,
            only_me,
            action_cmi,
        );
        let params = serde_json::to_vec(&body_val).map_err(|_| invalid())?;
        let cmd = if is_group { 205 } else { 118 };
        let val = self.send_socket_command(cmd, 3, params).await?;
        let code = match val.get("error_code") {
            Some(Value::Number(n)) => n.as_i64().and_then(|v| i32::try_from(v).ok()),
            Some(Value::String(s)) => s.trim().parse::<i32>().ok(),
            None if val.get("ok").and_then(Value::as_bool) == Some(true) => Some(0),
            _ => None,
        };
        match code {
            Some(0) => Ok(val),
            Some(ec) => Err(MobileError::Server {
                code: ec,
                message: val
                    .get("error_message")
                    .and_then(Value::as_str)
                    .unwrap_or("Xoá tin nhắn thất bại")
                    .to_owned(),
            }),
            None => Err(MobileError::Transport(
                "Máy chủ chưa xác nhận xoá tin nhắn".into(),
            )),
        }
    }

    /// Adds or removes a reaction (`cmd=1780` 1-1 `des_type=3`, `1785` group `des_type=4`,
    /// `sub_cmd=55`, `msg_type=2`, `response_type=4`; `g1v.java:1694-1756`, `ZolaGroupMedia.swift:53`).
    #[allow(clippy::too_many_arguments)]
    pub async fn add_reaction(
        &self,
        is_group: bool,
        thread_id: i64,
        msg_sender: &str,
        global_msg_id: i64,
        cli_msg_id: i64,
        wire_mt: i32,
        r_type: i64,
        r_icon: &str,
    ) -> Result<i64, MobileError> {
        if thread_id <= 0
            || msg_sender.trim().is_empty()
            || (cli_msg_id <= 0 && global_msg_id <= 0)
        {
            return Err(invalid());
        }
        let destination = u32::try_from(thread_id).map_err(|_| invalid())? as i32;
        let param = json!({
            "msgSender": msg_sender.trim(),
            "rIcon": r_icon,
            "rType": r_type,
            "rCount": 1,
            "source": 6,
            "rMsg": [{
                "cMsgID": cli_msg_id,
                "gMsgID": global_msg_id,
                "msgType": wire_mt.max(1),
            }],
        });
        let param_json = serde_json::to_string(&param).map_err(|_| invalid())?;
        let body = reaction_body(&param_json)?;
        let cid = crate::zalo::chat::new_client_id() as i64;
        let cmd = if is_group { 1785 } else { 1780 };
        let destination_type = if is_group { 4 } else { 3 };
        self.send_checked_frame(
            cmd,
            55,
            destination,
            destination_type,
            cid,
            &body,
            "Thả cảm xúc bị từ chối",
        )
        .await?;
        Ok(cid)
    }

    async fn handle_upload_result(
        &self,
        start_gen: u64,
        res: Result<UploadedChatMedia, MobileError>,
    ) -> Result<UploadedChatMedia, MobileError> {
        match res {
            Ok(uploaded) => Ok(uploaded),
            Err(MobileError::SessionExpired { code, message }) => {
                self.mark_session_expired_for_gen(start_gen, code, &message)
                    .await;
                Err(MobileError::SessionExpired { code, message })
            }
            Err(err) => Err(err),
        }
    }

    pub(crate) async fn send_photo_with_upload_override(
        &self,
        is_group: bool,
        thread_id: i64,
        file_name: &str,
        data: &[u8],
        caption: &str,
        width: u32,
        height: u32,
        mentions: &[Value],
        ttl_ms: u64,
        group_layout: Option<&Value>,
        upload_config_override: Option<&str>,
    ) -> Result<(i64, ChatElementFrame, UploadedChatMedia), MobileError> {
        if thread_id <= 0 || data.is_empty() {
            return Err(invalid());
        }
        self.ensure_connected().await?;
        let (start_gen, session) = self
            .session_with_gen()
            .filter(|(_, s)| !s.is_expired())
            .ok_or_else(invalid)?;
        let (destination, destination_type) = dest_for_thread(is_group, thread_id, &session)?;
        let upload_dest_id = i64::from(destination as u32);
        let (w, h) = if width > 0 && height > 0 {
            (width, height)
        } else {
            let sniffed = crate::zalo::image_size::image_size(data);
            (
                if sniffed.0 > 0 { sniffed.0 } else { 720 },
                if sniffed.1 > 0 { sniffed.1 } else { 720 },
            )
        };
        let ext = crate::zalo::image_size::format(data)
            .map(str::to_owned)
            .or_else(|| {
                file_name
                    .trim()
                    .rsplit_once('.')
                    .map(|(_, e)| e.trim().to_ascii_lowercase())
                    .filter(|e| !e.is_empty())
            })
            .unwrap_or_else(|| "jpg".to_owned());
        let client = self.http_client()?;
        let uploaded = self
            .handle_upload_result(
                start_gen,
                upload_chat_media(
                    &client,
                    &session,
                    data,
                    file_name,
                    upload_dest_id,
                    is_group,
                    ChatUploadKind::Photo,
                    w,
                    h,
                    upload_config_override,
                    Some((self, start_gen)),
                )
                .await,
            )
            .await?;
        if !self.session_with_gen().is_some_and(|(g, _)| g == start_gen) {
            return Err(MobileError::SafetyGate(
                "Phiên Điện thoại đã thay đổi trong lúc tải media".into(),
            ));
        }
        let thumb = if uploaded.thumb_url.is_empty() {
            uploaded.url.clone()
        } else {
            uploaded.thumb_url.clone()
        };
        let mut param_obj = json!({
            "fileExt": ext,
            "height": h,
            "thumb": thumb,
            "thumb_height": h,
            "thumb_width": w,
            "url": uploaded.url,
            "width": w,
        });
        let mut extra_json: Option<String> = None;
        if let Some(gl) = group_layout.filter(|v| v.is_object()) {
            let gl_id = number(gl, &["group_layout_id", "groupLayoutId"]);
            let idx = number(gl, &["id_in_group", "idInGroup"]);
            let tot = number(gl, &["total_item_in_group", "totalItemInGroup"]);
            let is_gl = number(gl, &["is_group_layout", "isGroupLayout"]);
            if gl_id > 0 && tot >= 2 {
                param_obj["is_group_layout"] = json!(if is_gl > 0 { is_gl } else { 1 });
                param_obj["id_in_group"] = json!(idx);
                param_obj["group_layout_id"] = json!(gl_id);
                param_obj["total_item_in_group"] = json!(tot);
                extra_json = Some(json!({"groupMediaMsg": {"groupLayoutId": gl_id}}).to_string());
            }
        }
        let param_json = serde_json::to_string(&param_obj).map_err(|_| invalid())?;
        let cid = crate::zalo::chat::new_client_id() as i64;
        let tracking = if !session.crypt_key.is_empty() {
            random_tracking()?
        } else {
            String::new()
        };
        let has_props = !tracking.is_empty()
            || ttl_ms > 0
            || extra_json.is_some()
            || !mentions.is_empty();
        let with_prefix = !is_group || has_props;
        let cmd = if !is_group {
            113
        } else if has_props {
            207
        } else {
            201
        };
        let body = build_media_bubble_body_inner(
            32,
            with_prefix,
            cid,
            &tracking,
            "",
            caption,
            &uploaded.url,
            &thumb,
            "chat.photo",
            &param_json,
            ttl_ms,
            extra_json.as_deref(),
            mentions,
        )?;
        let ack = self
            .send_checked_frame(
                cmd,
                32,
                destination,
                destination_type,
                cid,
                &body,
                "Gửi ảnh bị từ chối",
            )
            .await?;
        Ok((cid, ack, uploaded))
    }

    /// Uploads and sends a native photo bubble (`subCmd=32`, `action="chat.photo"`).
    #[allow(clippy::too_many_arguments)]
    pub async fn send_photo(
        &self,
        is_group: bool,
        thread_id: i64,
        file_name: &str,
        data: &[u8],
        caption: &str,
        width: u32,
        height: u32,
        mentions: &[Value],
        ttl_ms: u64,
        group_layout: Option<&Value>,
    ) -> Result<(i64, ChatElementFrame, UploadedChatMedia), MobileError> {
        self.send_photo_with_upload_override(
            is_group,
            thread_id,
            file_name,
            data,
            caption,
            width,
            height,
            mentions,
            ttl_ms,
            group_layout,
            None,
        )
        .await
    }

    pub(crate) async fn send_file_with_upload_override(
        &self,
        is_group: bool,
        thread_id: i64,
        file_name: &str,
        data: &[u8],
        ttl_ms: u64,
        upload_config_override: Option<&str>,
    ) -> Result<(i64, ChatElementFrame, UploadedChatMedia), MobileError> {
        if thread_id <= 0 || data.is_empty() {
            return Err(invalid());
        }
        self.ensure_connected().await?;
        let (start_gen, session) = self
            .session_with_gen()
            .filter(|(_, s)| !s.is_expired())
            .ok_or_else(invalid)?;
        let (destination, destination_type) = dest_for_thread(is_group, thread_id, &session)?;
        let upload_dest_id = i64::from(destination as u32);
        let checksum = md5_hex(data);
        let trimmed = file_name.trim();
        let ext = trimmed
            .rsplit_once('.')
            .map(|(_, e)| e.trim().to_ascii_lowercase())
            .filter(|e| !e.is_empty())
            .unwrap_or_else(|| "dat".to_owned());
        let clean_name = if trimmed.is_empty() || trimmed == "sendBubbleMessage" {
            format!("{checksum}.{ext}")
        } else {
            trimmed.to_owned()
        };
        let client = self.http_client()?;
        let uploaded = self
            .handle_upload_result(
                start_gen,
                upload_chat_media(
                    &client,
                    &session,
                    data,
                    &clean_name,
                    upload_dest_id,
                    is_group,
                    ChatUploadKind::File,
                    0,
                    0,
                    upload_config_override,
                    Some((self, start_gen)),
                )
                .await,
            )
            .await?;
        if !self.session_with_gen().is_some_and(|(g, _)| g == start_gen) {
            return Err(MobileError::SafetyGate(
                "Phiên Điện thoại đã thay đổi trong lúc tải media".into(),
            ));
        }
        let param_json = json!({
            "fType": 1,
            "fileExt": ext,
            "fileName": clean_name,
            "fileSize": data.len(),
            "checksum": checksum,
        })
        .to_string();
        let cid = crate::zalo::chat::new_client_id() as i64;
        let tracking = if !session.crypt_key.is_empty() {
            random_tracking()?
        } else {
            String::new()
        };
        let has_props = !tracking.is_empty() || ttl_ms > 0;
        let with_prefix = !is_group || has_props;
        let cmd = if !is_group {
            113
        } else if has_props {
            207
        } else {
            201
        };
        let body = build_media_bubble_body(
            46,
            with_prefix,
            cid,
            &tracking,
            &clean_name,
            "",
            &uploaded.url,
            "",
            "share.file",
            &param_json,
            ttl_ms,
            None,
        )?;
        let ack = self
            .send_checked_frame(
                cmd,
                46,
                destination,
                destination_type,
                cid,
                &body,
                "Gửi tệp bị từ chối",
            )
            .await?;
        Ok((cid, ack, uploaded))
    }

    /// Uploads and sends a native file bubble (`subCmd=46`, `action="share.file"`).
    pub async fn send_file(
        &self,
        is_group: bool,
        thread_id: i64,
        file_name: &str,
        data: &[u8],
        ttl_ms: u64,
    ) -> Result<(i64, ChatElementFrame, UploadedChatMedia), MobileError> {
        self.send_file_with_upload_override(is_group, thread_id, file_name, data, ttl_ms, None)
            .await
    }

    pub(crate) async fn send_voice_with_upload_override(
        &self,
        is_group: bool,
        thread_id: i64,
        data: &[u8],
        ttl_ms: u64,
        upload_config_override: Option<&str>,
    ) -> Result<(i64, ChatElementFrame, UploadedChatMedia), MobileError> {
        if thread_id <= 0 || data.is_empty() {
            return Err(invalid());
        }
        self.ensure_connected().await?;
        let (start_gen, session) = self
            .session_with_gen()
            .filter(|(_, s)| !s.is_expired())
            .ok_or_else(invalid)?;
        let (destination, destination_type) = dest_for_thread(is_group, thread_id, &session)?;
        let upload_dest_id = i64::from(destination as u32);
        let file_name = format!("{}.aac", md5_hex(data));
        let duration_ms = adts_duration_ms(data);
        let client = self.http_client()?;
        let uploaded = self
            .handle_upload_result(
                start_gen,
                upload_chat_media(
                    &client,
                    &session,
                    data,
                    &file_name,
                    upload_dest_id,
                    is_group,
                    ChatUploadKind::Voice,
                    0,
                    0,
                    upload_config_override,
                    Some((self, start_gen)),
                )
                .await,
            )
            .await?;
        if !self.session_with_gen().is_some_and(|(g, _)| g == start_gen) {
            return Err(MobileError::SafetyGate(
                "Phiên Điện thoại đã thay đổi trong lúc tải media".into(),
            ));
        }
        let m4a = if uploaded.m4a_url.is_empty() {
            &uploaded.url
        } else {
            &uploaded.m4a_url
        };
        let param_json = json!({
            "duration": duration_ms,
            "m4a": m4a,
            "fileSize": data.len(),
        })
        .to_string();
        let cid = crate::zalo::chat::new_client_id() as i64;
        let tracking = if !session.crypt_key.is_empty() {
            random_tracking()?
        } else {
            String::new()
        };
        let has_props = !tracking.is_empty() || ttl_ms > 0;
        let with_prefix = !is_group || has_props;
        let cmd = if !is_group {
            113
        } else if has_props {
            207
        } else {
            201
        };
        let body = build_media_bubble_body(
            31,
            with_prefix,
            cid,
            &tracking,
            "",
            "",
            &uploaded.url,
            "",
            "chat.voice",
            &param_json,
            ttl_ms,
            None,
        )?;
        let ack = self
            .send_checked_frame(
                cmd,
                31,
                destination,
                destination_type,
                cid,
                &body,
                "Gửi tin thoại bị từ chối",
            )
            .await?;
        Ok((cid, ack, uploaded))
    }

    /// Uploads and sends a native voice bubble (`subCmd=31`, `action="chat.voice"`).
    pub async fn send_voice(
        &self,
        is_group: bool,
        thread_id: i64,
        data: &[u8],
        ttl_ms: u64,
    ) -> Result<(i64, ChatElementFrame, UploadedChatMedia), MobileError> {
        self.send_voice_with_upload_override(is_group, thread_id, data, ttl_ms, None)
            .await
    }

    /// Sends a native sticker bubble (`subCmd=36`; `ZolaClient.swift:2669-2706`, `ZolaGroupMedia.swift:26-36`).
    pub async fn send_sticker(
        &self,
        is_group: bool,
        thread_id: i64,
        sticker_id: i32,
        cate_id: i32,
        sticker_type: i8,
        ttl_ms: u64,
    ) -> Result<(i64, ChatElementFrame), MobileError> {
        if thread_id <= 0 || sticker_id <= 0 || cate_id < 0 {
            return Err(invalid());
        }
        self.ensure_connected().await?;
        let session = self.session_snapshot().filter(|s| !s.is_expired()).ok_or_else(invalid)?;
        let (destination, destination_type) = dest_for_thread(is_group, thread_id, &session)?;
        let cid = crate::zalo::chat::new_client_id() as i64;
        let tracking = if !session.crypt_key.is_empty() {
            random_tracking()?
        } else {
            String::new()
        };
        let has_props = !tracking.is_empty() || ttl_ms > 0;
        let with_prefix = !is_group || has_props;
        let cmd = if !is_group {
            113
        } else if has_props {
            207
        } else {
            201
        };
        let body = build_sticker_body(
            with_prefix,
            cid,
            &tracking,
            sticker_id,
            cate_id,
            sticker_type,
            ttl_ms,
        )?;
        let ack = self
            .send_checked_frame(
                cmd,
                36,
                destination,
                destination_type,
                cid,
                &body,
                "Gửi sticker bị từ chối",
            )
            .await?;
        Ok((cid, ack))
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) async fn send_video_with_upload_override(
        &self,
        is_group: bool,
        thread_id: i64,
        file_name: &str,
        data: &[u8],
        caption: &str,
        width: u32,
        height: u32,
        duration_ms: u64,
        thumb_bytes: Option<&[u8]>,
        mentions: &[Value],
        ttl_ms: u64,
        upload_config_override: Option<&str>,
    ) -> Result<(i64, ChatElementFrame, UploadedChatMedia), MobileError> {
        if thread_id <= 0 || data.is_empty() {
            return Err(invalid());
        }
        self.ensure_connected().await?;
        let (start_gen, session) = self
            .session_with_gen()
            .filter(|(_, s)| !s.is_expired())
            .ok_or_else(invalid)?;
        let (destination, destination_type) = dest_for_thread(is_group, thread_id, &session)?;
        let upload_dest_id = i64::from(destination as u32);
        let (w, h) = if width > 0 && height > 0 {
            (width, height)
        } else if let Some(tb) = thumb_bytes.filter(|b| !b.is_empty()) {
            let sniffed = crate::zalo::image_size::image_size(tb);
            (
                if width > 0 {
                    width
                } else if sniffed.0 > 0 {
                    sniffed.0
                } else {
                    720
                },
                if height > 0 {
                    height
                } else if sniffed.1 > 0 {
                    sniffed.1
                } else {
                    720
                },
            )
        } else {
            (
                if width > 0 { width } else { 720 },
                if height > 0 { height } else { 720 },
            )
        };
        let trimmed = file_name.trim();
        let clean_name = if trimmed.is_empty() || trimmed == "sendBubbleMessage" {
            format!("{}.mp4", md5_hex(data))
        } else {
            trimmed.to_owned()
        };
        let client = self.http_client()?;
        let mut uploaded = self
            .handle_upload_result(
                start_gen,
                upload_chat_media(
                    &client,
                    &session,
                    data,
                    &clean_name,
                    upload_dest_id,
                    is_group,
                    ChatUploadKind::Video,
                    w,
                    h,
                    upload_config_override,
                    Some((self, start_gen)),
                )
                .await,
            )
            .await?;
        if uploaded.thumb_url.is_empty()
            && let Some(tb) = thumb_bytes.filter(|b| !b.is_empty())
        {
            let (tw, th) = {
                let sniffed = crate::zalo::image_size::image_size(tb);
                (
                    if sniffed.0 > 0 { sniffed.0 } else { w },
                    if sniffed.1 > 0 { sniffed.1 } else { h },
                )
            };
            let thumb_ext = crate::zalo::image_size::format(tb).unwrap_or("jpg");
            let thumb_name = format!("{}.{thumb_ext}", md5_hex(tb));
            match self
                .handle_upload_result(
                    start_gen,
                    upload_chat_media(
                        &client,
                        &session,
                        tb,
                        &thumb_name,
                        upload_dest_id,
                        is_group,
                        ChatUploadKind::Photo,
                        tw,
                        th,
                        upload_config_override,
                        Some((self, start_gen)),
                    )
                    .await,
                )
                .await
            {
                Ok(poster) => {
                    uploaded.thumb_url = if poster.thumb_url.is_empty() {
                        poster.url
                    } else {
                        poster.thumb_url
                    };
                }
                Err(err @ MobileError::SessionExpired { .. }) => return Err(err),
                Err(_) => {}
            }
        }
        if !self.session_with_gen().is_some_and(|(g, _)| g == start_gen) {
            return Err(MobileError::SafetyGate(
                "Phiên Điện thoại đã thay đổi trong lúc tải media".into(),
            ));
        }
        let cid = crate::zalo::chat::new_client_id() as i64;
        let tracking = if !session.crypt_key.is_empty() {
            random_tracking()?
        } else {
            String::new()
        };
        let has_props = !tracking.is_empty() || ttl_ms > 0 || !mentions.is_empty();
        let with_prefix = !is_group || has_props;
        let cmd = if !is_group {
            113
        } else if has_props {
            207
        } else {
            201
        };
        let body = build_video_bubble_body(
            with_prefix,
            cid,
            &tracking,
            caption,
            &uploaded.url,
            &uploaded.thumb_url,
            w,
            h,
            duration_ms,
            data.len(),
            mentions,
            ttl_ms,
        )?;
        let ack = self
            .send_checked_frame(
                cmd,
                44,
                destination,
                destination_type,
                cid,
                &body,
                "Gửi video bị từ chối",
            )
            .await?;
        Ok((cid, ack, uploaded))
    }

    /// Uploads and sends a native video bubble (`subCmd=44`, `action="chat.video.msg"`).
    #[allow(clippy::too_many_arguments)]
    pub async fn send_video(
        &self,
        is_group: bool,
        thread_id: i64,
        file_name: &str,
        data: &[u8],
        caption: &str,
        width: u32,
        height: u32,
        duration_ms: u64,
        thumb_bytes: Option<&[u8]>,
        mentions: &[Value],
        ttl_ms: u64,
    ) -> Result<(i64, ChatElementFrame, UploadedChatMedia), MobileError> {
        self.send_video_with_upload_override(
            is_group,
            thread_id,
            file_name,
            data,
            caption,
            width,
            height,
            duration_ms,
            thumb_bytes,
            mentions,
            ttl_ms,
            None,
        )
        .await
    }

    /// Sends a native link bubble (`subCmd=38`, `action="recommened.link"`).
    #[allow(clippy::too_many_arguments)]
    pub async fn send_link(
        &self,
        is_group: bool,
        thread_id: i64,
        href: &str,
        title: &str,
        desc: &str,
        thumb: &str,
        message: &str,
        ttl_ms: u64,
    ) -> Result<(i64, ChatElementFrame), MobileError> {
        if thread_id <= 0 || href.trim().is_empty() {
            return Err(invalid());
        }
        self.ensure_connected().await?;
        let session = self
            .session_snapshot()
            .filter(|s| !s.is_expired())
            .ok_or_else(invalid)?;
        let (destination, destination_type) = dest_for_thread(is_group, thread_id, &session)?;
        let cid = crate::zalo::chat::new_client_id() as i64;
        let tracking = if !session.crypt_key.is_empty() {
            random_tracking()?
        } else {
            String::new()
        };
        let has_props = !tracking.is_empty() || ttl_ms > 0;
        let with_prefix = !is_group || has_props;
        let cmd = if !is_group {
            113
        } else if has_props {
            207
        } else {
            201
        };
        let body = build_link_bubble_body(
            with_prefix,
            cid,
            &tracking,
            href,
            title,
            desc,
            thumb,
            message,
            ttl_ms,
        )?;
        let ack = self
            .send_checked_frame(
                cmd,
                38,
                destination,
                destination_type,
                cid,
                &body,
                "Gửi liên kết bị từ chối",
            )
            .await?;
        Ok((cid, ack))
    }

    /// Sends a native location bubble (`subCmd=43`, `action="chat.location.new"`).
    #[allow(clippy::too_many_arguments)]
    pub async fn send_location(
        &self,
        is_group: bool,
        thread_id: i64,
        lat: f64,
        lon: f64,
        title: &str,
        desc: &str,
        thumb: &str,
        ttl_ms: u64,
    ) -> Result<(i64, ChatElementFrame), MobileError> {
        if thread_id <= 0
            || !lat.is_finite()
            || !(-90.0_f64..=90.0_f64).contains(&lat)
            || !lon.is_finite()
            || !(-180.0_f64..=180.0_f64).contains(&lon)
        {
            return Err(invalid());
        }
        self.ensure_connected().await?;
        let session = self
            .session_snapshot()
            .filter(|s| !s.is_expired())
            .ok_or_else(invalid)?;
        let (destination, destination_type) = dest_for_thread(is_group, thread_id, &session)?;
        let cid = crate::zalo::chat::new_client_id() as i64;
        let tracking = if !session.crypt_key.is_empty() {
            random_tracking()?
        } else {
            String::new()
        };
        let cmd = if is_group { 207 } else { 113 };
        let body = build_location_bubble_body(
            true,
            cid,
            &tracking,
            lat,
            lon,
            title,
            desc,
            thumb,
            ttl_ms,
        )?;
        let ack = self
            .send_checked_frame(
                cmd,
                43,
                destination,
                destination_type,
                cid,
                &body,
                "Gửi vị trí bị từ chối",
            )
            .await?;
        Ok((cid, ack))
    }

    /// Sends a native contact card bubble (`subCmd=38`, `action="recommened.user"`).
    #[allow(clippy::too_many_arguments)]
    pub async fn send_contact(
        &self,
        is_group: bool,
        thread_id: i64,
        contact_uid: &str,
        name: &str,
        avatar: &str,
        qr_code_url: &str,
        oa_short_link: &str,
        ttl_ms: u64,
    ) -> Result<(i64, ChatElementFrame), MobileError> {
        if thread_id <= 0 || contact_uid.trim().is_empty() {
            return Err(invalid());
        }
        self.ensure_connected().await?;
        let session = self
            .session_snapshot()
            .filter(|s| !s.is_expired())
            .ok_or_else(invalid)?;
        let (destination, destination_type) = dest_for_thread(is_group, thread_id, &session)?;
        let cid = crate::zalo::chat::new_client_id() as i64;
        let tracking = if !session.crypt_key.is_empty() {
            random_tracking()?
        } else {
            String::new()
        };
        let has_props = !tracking.is_empty() || ttl_ms > 0;
        let with_prefix = !is_group || has_props;
        let cmd = if !is_group {
            113
        } else if has_props {
            207
        } else {
            201
        };
        let body = build_contact_bubble_body(
            with_prefix,
            cid,
            &tracking,
            contact_uid,
            name,
            avatar,
            qr_code_url,
            oa_short_link,
            ttl_ms,
        )?;
        let ack = self
            .send_checked_frame(
                cmd,
                38,
                destination,
                destination_type,
                cid,
                &body,
                "Gửi danh thiếp bị từ chối",
            )
            .await?;
        Ok((cid, ack))
    }

    /// Uploads (when `image` is `Some`) and sends a native `chat.sync.theme` frame (`subCmd=54`),
    /// matching APK `StickyChatThemesView` / `bo4` / `sp4` / `ztz` / `uf4` / `ym4` / `ry3` / `rfg` / `g1v` / `bm20` / `urr`.
    /// When `image` is `None`, resets the conversation to the default theme (`id="0"`, `backgroundUrl=""`, `actionBarColor=0xFF0068FF`).
    #[allow(clippy::too_many_arguments)]
    pub(crate) async fn send_chat_theme_with_upload_override(
        &self,
        is_group: bool,
        thread_id: i64,
        image: Option<(&str, &[u8])>,
        theme_id: Option<&str>,
        title: &str,
        action_bar_color: Option<i32>,
        upload_config_override: Option<&str>,
    ) -> Result<(i64, ChatElementFrame, String), MobileError> {
        if thread_id <= 0 {
            return Err(invalid());
        }
        if let Some((_, data)) = image {
            if data.is_empty() {
                return Err(invalid());
            }
        }
        self.ensure_connected().await?;
        let (start_gen, session) = self
            .session_with_gen()
            .filter(|(_, s)| !s.is_expired())
            .ok_or_else(invalid)?;
        let (destination, destination_type) = dest_for_thread(is_group, thread_id, &session)?;
        let (resolved_id, bg_url, color) = if let Some((file_name, data)) = image {
            if data.is_empty() {
                return Err(invalid());
            }
            let sniffed = crate::zalo::image_size::image_size(data);
            let (w, h) = (
                if sniffed.0 > 0 { sniffed.0 } else { 720_u32 },
                if sniffed.1 > 0 { sniffed.1 } else { 1280_u32 },
            );
            let client = self.http_client()?;
            let upload_dest_id = i64::from(destination as u32);
            let uploaded = self
                .handle_upload_result(
                    start_gen,
                    upload_chat_media(
                        &client,
                        &session,
                        data,
                        file_name,
                        upload_dest_id,
                        is_group,
                        ChatUploadKind::Photo,
                        w,
                        h,
                        upload_config_override,
                        Some((self, start_gen)),
                    )
                    .await,
                )
                .await?;
            if !self.session_with_gen().is_some_and(|(g, _)| g == start_gen) {
                return Err(MobileError::SafetyGate(
                    "Phiên Điện thoại đã thay đổi trong lúc tải media".into(),
                ));
            }
            let bg_url = uploaded.url;
            let explicit_id = theme_id
                .map(str::trim)
                .filter(|s| !s.is_empty() && *s != "0");
            let file_stem = std::path::Path::new(file_name)
                .file_stem()
                .and_then(|s| s.to_str())
                .map(str::trim)
                .filter(|s| !s.is_empty() && *s != "0");
            let resolved_id = explicit_id
                .or(file_stem)
                .map(str::to_owned)
                .unwrap_or_else(|| md5_hex(data)[..16].to_owned());
            // Default custom `actionBarColor`: `ym4.i` (`black_25` = `0x40000000`).
            let color = action_bar_color.unwrap_or(DEFAULT_CHAT_THEME_ACTION_BAR_COLOR);
            (resolved_id, bg_url, color)
        } else {
            // Reset-to-default (`StickyChatThemesView.java:97-99`, `ym4.j` = `0xFF0068FF`).
            (
                "0".to_owned(),
                String::new(),
                action_bar_color.unwrap_or(RESET_CHAT_THEME_ACTION_BAR_COLOR),
            )
        };
        self.send_chat_theme_frame(
            is_group,
            destination,
            destination_type,
            &session,
            &resolved_id,
            title,
            &bg_url,
            color,
        )
        .await
    }

    #[allow(clippy::too_many_arguments)]
    async fn send_chat_theme_frame(
        &self,
        is_group: bool,
        destination: i32,
        destination_type: i8,
        session: &MobileSession,
        theme_id: &str,
        title: &str,
        background_url: &str,
        action_bar_color: i32,
    ) -> Result<(i64, ChatElementFrame, String), MobileError> {
        let param_json = build_chat_theme_params(theme_id, title, background_url, action_bar_color);
        let cid = crate::zalo::chat::new_client_id() as i64;
        let tracking = if !session.crypt_key.is_empty() {
            random_tracking()?
        } else {
            String::new()
        };
        // Always `with_prefix = true` and `cmd = 207` (group) / `113` (1-1), never `201` without prefix;
        // `title`/`desc`/`href`/`thumb`/`action` stay empty (`g1v.java:797-798`, `ztz.java:211`).
        let body = build_media_bubble_body(
            54,
            true,
            cid,
            &tracking,
            "",
            "",
            "",
            "",
            "",
            &param_json,
            0,
            None,
        )?;
        let cmd = if is_group { 207 } else { 113 };
        let ack = self
            .send_checked_frame(
                cmd,
                54,
                destination,
                destination_type,
                cid,
                &body,
                "Đổi hình nền bị từ chối",
            )
            .await?;
        Ok((cid, ack, background_url.to_owned()))
    }

    /// Tải danh mục chủ đề/hình nền có sẵn của Zalo (`cmd=1565, subCmd=0`), có cache giới hạn theo phiên.
    pub async fn fetch_chat_themes_catalog(
        &self,
        force_refresh: bool,
    ) -> Result<ChatThemeCatalogResult, MobileError> {
        let Some((start_gen, session)) = self.session_with_gen() else {
            return Err(MobileError::SafetyGate(
                "Chưa đăng nhập phiên Điện thoại".into(),
            ));
        };
        if session.is_expired() {
            return Err(MobileError::SessionExpired {
                code: -1,
                message: "Phiên Điện thoại đã hết hạn".into(),
            });
        }
        let cache_key = format!("{}:{}", session.uid, start_gen);
        if !force_refresh {
            let cached = {
                let mut guard = CHAT_THEME_CATALOG_CACHE.lock().unwrap();
                guard
                    .get_cloned(&cache_key)
                    .filter(|entry| std::time::Instant::now() < entry.expires_at)
            };
            if let Some(entry) = cached {
                return Ok(ChatThemeCatalogResult {
                    items: entry.items,
                    cached: true,
                    expired_secs: entry.expired_secs,
                });
            }
        }

        const MAX_PAGES: i32 = 5;
        const MAX_ITEMS: usize = 150;
        let mut items = Vec::new();
        let mut seen = HashSet::new();
        let mut page = 1_i32;
        let mut last_id = 0_i32;
        let mut expired_secs = 3600_u64;

        while page <= MAX_PAGES && items.len() < MAX_ITEMS {
            let params = build_chat_themes_catalog_params(page, CHAT_THEME_PAGE_SIZE, last_id);
            let val = self
                .send_socket_command(
                    CMD_GET_LIST_CHAT_THEMES,
                    SUB_CMD_GET_LIST_CHAT_THEMES,
                    params,
                )
                .await?;
            let page_res = parse_chat_themes_catalog_response(&val)?;
            expired_secs = page_res.expired_secs;
            for item in page_res.items {
                if seen.insert(item.id.clone()) {
                    items.push(item);
                    if items.len() >= MAX_ITEMS {
                        break;
                    }
                }
            }
            if !page_res.has_more {
                break;
            }
            let next_last_id = page_res
                .next_last_id
                .trim()
                .parse::<i32>()
                .unwrap_or(0_i32);
            if next_last_id <= 0 || next_last_id == last_id {
                break;
            }
            last_id = next_last_id;
            page += 1;
        }

        if self.session_with_gen().is_some_and(|(g, _)| g == start_gen) {
            let entry = CachedChatThemeCatalog {
                items: items.clone(),
                expired_secs,
                expires_at: std::time::Instant::now() + Duration::from_secs(expired_secs),
            };
            let mut guard = CHAT_THEME_CATALOG_CACHE.lock().unwrap();
            guard.insert(cache_key, entry);
        }

        Ok(ChatThemeCatalogResult {
            items,
            cached: false,
            expired_secs,
        })
    }

    /// Sends a preset Zalo `chat.sync.theme` frame (`subCmd=54`) without re-uploading the background image.
    pub async fn send_chat_theme_preset(
        &self,
        is_group: bool,
        thread_id: i64,
        theme_id: &str,
        title: &str,
        background_url: &str,
        action_bar_color: Option<i32>,
    ) -> Result<(i64, ChatElementFrame, String), MobileError> {
        let theme_id = theme_id.trim();
        let background_url = background_url.trim();
        if thread_id <= 0
            || !crate::wallpaper::zalo_theme_id_ok(theme_id)
            || !chat_theme_catalog_url_ok(background_url)
        {
            return Err(invalid());
        }
        self.ensure_connected().await?;
        let (_, session) = self
            .session_with_gen()
            .filter(|(_, s)| !s.is_expired())
            .ok_or_else(invalid)?;
        let (destination, destination_type) = dest_for_thread(is_group, thread_id, &session)?;
        let trimmed_title: String = title.trim().chars().take(128).collect();
        self.send_chat_theme_frame(
            is_group,
            destination,
            destination_type,
            &session,
            theme_id,
            &trimmed_title,
            background_url,
            action_bar_color.unwrap_or(DEFAULT_CHAT_THEME_ACTION_BAR_COLOR),
        )
        .await
    }

    /// Sends a native `chat.sync.theme` frame (`subCmd=54`, `chat.sync.theme`) for 1-1 or group chat.
    pub async fn send_chat_theme(
        &self,
        is_group: bool,
        thread_id: i64,
        image: Option<(&str, &[u8])>,
        theme_id: Option<&str>,
        title: &str,
        action_bar_color: Option<i32>,
    ) -> Result<(i64, ChatElementFrame, String), MobileError> {
        self.send_chat_theme_with_upload_override(
            is_group,
            thread_id,
            image,
            theme_id,
            title,
            action_bar_color,
            None,
        )
        .await
    }

    pub fn chat_ingress(&self)->Option<Arc<crate::ingress::Ingress>> {self.inner.chat_ingress.lock().unwrap().clone()}
}
pub(super) fn spawn_listener(inner:&Arc<MobileRuntimeInner>,sock:&Arc<MobileSocket>,session:&MobileSession,generation:u64) {
    let Some(mut rx)=sock.take_chat_pushes() else{return;};
    let weak=Arc::downgrade(inner);let sock=sock.clone();let session=session.clone();
    let secrets = crate::mobile::session_secrets(&session);
    let uid_tag = crate::mobile::redact::mask_id(session.uid);
    let task=tokio::spawn(async move {
        let secret_refs: Vec<&str> = secrets.iter().map(String::as_str).collect();
        let fail_close = |inner_opt: Option<&Arc<MobileRuntimeInner>>,
                          kind: &str,
                          cmd: i16,
                          sub_cmd: i8,
                          resp_bytes: usize,
                          err_code: i32,
                          raw_reason: &str| {
            let reason = crate::mobile::redact::sanitize_log_note(raw_reason, &secret_refs);
            eprintln!("[mobile_chat] uid={uid_tag} cmd={cmd} sub={sub_cmd} {kind} reason={reason}");
            if let Some(inner) = inner_opt {
                match kind {
                    "pull_err" => inner.record_chat_pull_error(&reason, &secret_refs),
                    "ack_err" => inner.record_chat_ack_error(&reason, &secret_refs),
                    _ => inner.record_chat_ingest_error(Some(cmd), &reason, &secret_refs),
                }
                inner.record_socket_closed(&reason, &secret_refs);
                inner.trace.record(crate::mobile::redact::TraceEntry {
                    at_ms: crate::mobile::now_ms_u64(),
                    cmd,
                    sub_cmd,
                    req_bytes: 0,
                    resp_bytes,
                    error_code: err_code,
                    elapsed_ms: 0,
                    ok: false,
                    note: format!("chat_{kind}: {reason}"),
                });
                let mut core = inner.core.lock().unwrap();
                if core.session_gen == generation {
                    core.connected = false;
                }
            }
            sock.close_with_reason(&reason);
        };

        // Reconnect drains both native 1:1 (121) and group (224) offline queues through persist-before-ACK.
        match sock.get_offline_1to1(0, 1).await {
            Ok(()) => {
                if let Some(inner) = weak.upgrade() {
                    inner.record_offline_page_pulled();
                }
            }
            Err(e) => {
                let inner_opt = weak.upgrade();
                let raw_reason = format!("offline_1to1_init: {e}");
                fail_close(
                    inner_opt.as_ref(),
                    "pull_err",
                    121,
                    1,
                    0,
                    e.code().unwrap_or(-1),
                    &raw_reason,
                );
                return;
            }
        }
        match sock.get_offline_group(0, 1).await {
            Ok(()) => {
                if let Some(inner) = weak.upgrade() {
                    inner.record_offline_page_pulled();
                }
            }
            Err(e) => {
                let inner_opt = weak.upgrade();
                let raw_reason = format!("offline_group_init: {e}");
                fail_close(
                    inner_opt.as_ref(),
                    "pull_err",
                    224,
                    1,
                    0,
                    e.code().unwrap_or(-1),
                    &raw_reason,
                );
                return;
            }
        }
        let mut offline_1to1_pages=0usize;
        let mut offline_group_pages=0usize;
        let mut offline_react_pages=0usize;
        while let Some(frame)=rx.recv().await {
            let Some(inner)=weak.upgrade() else{break;};
            let current = {
                let core = inner.core.lock().unwrap();
                core.session_gen == generation && !core.reconnect_stopped
            };
            if !current {break;}
            let ingress=inner.chat_ingress.lock().unwrap().clone();
            let Some(ingress)=ingress else {
                fail_close(
                    Some(&inner),
                    "ingest_err",
                    frame.cmd,
                    frame.sub_cmd,
                    frame.decoded_body_data.len(),
                    -1,
                    "chat_ingress_missing",
                );
                break;
            };
            match ingest_frame_with_id_map(&ingress,&session,&frame,Some(&inner.id_map)).await {
                Ok(outcome)=>{
                    let current={let core=inner.core.lock().unwrap();core.session_gen==generation && !core.reconnect_stopped};
                    if !current {break;}
                    let saved = outcome.saved_count as u64;
                    let dup = outcome.duplicate_count as u64;
                    let applied = saved > 0 || outcome.applied_signal;
                    let skipped = saved == 0 && dup == 0 && !outcome.applied_signal;
                    inner.record_chat_frame(frame.cmd, saved, dup, applied, skipped);
                    let skipped_mt_suffix = if outcome.skipped_msg_types.is_empty() {
                        String::new()
                    } else {
                        format!(" msgType={}", outcome.skipped_msg_types.join(","))
                    };
                    eprintln!(
                        "[mobile_chat] uid={uid_tag} cmd={} sub={} res={} saved={} dup={} skipped={}{skipped_mt_suffix}",
                        frame.cmd,
                        frame.sub_cmd,
                        outcome.summary_reason,
                        outcome.saved_count,
                        outcome.duplicate_count,
                        outcome.skipped_count
                    );
                    inner.trace.record(crate::mobile::redact::TraceEntry {
                        at_ms: crate::mobile::now_ms_u64(),
                        cmd: frame.cmd,
                        sub_cmd: frame.sub_cmd,
                        req_bytes: 0,
                        resp_bytes: frame.decoded_body_data.len(),
                        error_code: frame.ret_code,
                        elapsed_ms: 0,
                        ok: true,
                        note: format_chat_rx_note(&outcome),
                    });
                    if let Some((is_group, body)) = outcome.chat_ack {
                        let (ack_cmd, ack_sub, ack_res) = if is_group {
                            (202_i16, 3_i8, sock.ack_chat_group(&body).await)
                        } else {
                            (102_i16, 3_i8, sock.ack_chat(&body).await)
                        };
                        if let Err(e) = ack_res {
                            let raw_reason = format!("ack_chat: {e}");
                            fail_close(
                                Some(&inner),
                                "ack_err",
                                ack_cmd,
                                ack_sub,
                                0,
                                e.code().unwrap_or(-1),
                                &raw_reason,
                            );
                            break;
                        }
                    }
                    if let Some((is_group, cursor)) = outcome.offline_next_page {
                        if is_group && offline_group_pages<200 {
                            offline_group_pages+=1;
                            match sock.get_offline_group(cursor, 0).await {
                                Ok(()) => inner.record_offline_page_pulled(),
                                Err(e) => {
                                    let raw_reason = format!("offline_group_next: {e}");
                                    fail_close(
                                        Some(&inner),
                                        "pull_err",
                                        224,
                                        0,
                                        0,
                                        e.code().unwrap_or(-1),
                                        &raw_reason,
                                    );
                                    break;
                                }
                            }
                        } else if !is_group && offline_1to1_pages<200 {
                            offline_1to1_pages+=1;
                            match sock.get_offline_1to1(cursor, 0).await {
                                Ok(()) => inner.record_offline_page_pulled(),
                                Err(e) => {
                                    let raw_reason = format!("offline_1to1_next: {e}");
                                    fail_close(
                                        Some(&inner),
                                        "pull_err",
                                        121,
                                        0,
                                        0,
                                        e.code().unwrap_or(-1),
                                        &raw_reason,
                                    );
                                    break;
                                }
                            }
                        }
                    }
                    if let Some((cmd, sub_cmd, body)) = outcome.status_ack {
                        if let Err(e) = sock.ack_status(cmd, sub_cmd, &body).await {
                            let raw_reason = format!("ack_status: {e}");
                            fail_close(
                                Some(&inner),
                                "ack_err",
                                cmd,
                                sub_cmd,
                                0,
                                e.code().unwrap_or(-1),
                                &raw_reason,
                            );
                            break;
                        }
                    }
                    if let Some(pull_cmd) = outcome.status_pull {
                        if let Err(e) = sock.pull_status(pull_cmd).await {
                            let raw_reason = format!("pull_status: {e}");
                            fail_close(
                                Some(&inner),
                                "pull_err",
                                pull_cmd,
                                0,
                                0,
                                e.code().unwrap_or(-1),
                                &raw_reason,
                            );
                            break;
                        }
                    }
                    if let Some((is_group, envelope_ids)) = outcome.reaction_ack {
                        if let Err(e) = sock.ack_reaction(is_group, &envelope_ids).await {
                            let raw_reason = format!("ack_reaction: {e}");
                            let cmd = if is_group { 1786_i16 } else { 1781_i16 };
                            let sub_cmd = if is_group { 1_i8 } else { 0_i8 };
                            fail_close(
                                Some(&inner),
                                "ack_err",
                                cmd,
                                sub_cmd,
                                0,
                                e.code().unwrap_or(-1),
                                &raw_reason,
                            );
                            break;
                        }
                    }
                    if let Some((is_group, cursor)) = outcome.reaction_next_page {
                        if offline_react_pages<200 {
                            offline_react_pages+=1;
                            match sock.get_offline_reactions(is_group, cursor, 0).await {
                                Ok(()) => inner.record_offline_page_pulled(),
                                Err(e) => {
                                    let raw_reason = format!("offline_reactions_next: {e}");
                                    let cmd = if is_group { 1787_i16 } else { 1782_i16 };
                                    fail_close(
                                        Some(&inner),
                                        "pull_err",
                                        cmd,
                                        0,
                                        0,
                                        e.code().unwrap_or(-1),
                                        &raw_reason,
                                    );
                                    break;
                                }
                            }
                        }
                    }
                },
                Err(e)=>{
                    let raw_reason = format!("ingest: {e}");
                    fail_close(
                        Some(&inner),
                        "ingest_err",
                        frame.cmd,
                        frame.sub_cmd,
                        frame.decoded_body_data.len(),
                        e.code().unwrap_or(-1),
                        &raw_reason,
                    );
                    break;
                }
            }
        }
    });
    if let Some(old)=inner.chat_task.lock().unwrap().replace(task){old.abort();}
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn swift_218_byte_fixture_and_crypto() {
        // ZolaKitTests.swift:398; ciphertext independently computed with OpenSSL.
        let iv: [u8;16]=unhex("433c220f4fafbbfea81a209f1c5f19fa").unwrap().try_into().unwrap();
        let body=text_body("Xin chào, tin nhắn thử 122",b"0123456789abcdef",&iv,1793167535592,"55f246ae9333ab20c9ba8a7e2fb32e0e").unwrap();
        assert_eq!(body,unhex(include_str!("../../tests/fixtures/mobile/text-1to1.hex").trim()).unwrap());
        assert_eq!(decrypt(&STANDARD.encode(&body),None,b"0123456789abcdef").unwrap(),"Xin chào, tin nhắn thử 122");
        assert!(text_body("x",&[],&iv,1,"00000000000000000000000000000000").is_err());
        assert!(text_body(&"x".repeat(65536),&[0;16],&iv,1,"00000000000000000000000000000000").is_err());
    }
    #[tokio::test]
    async fn shared_ingress_dedup_reconnect_and_ack() {
        let dir=std::env::current_dir().unwrap().join(format!("target/mobile-chat-test-{}",crate::zalo::chat::new_client_id()));
        std::fs::create_dir_all(&dir).unwrap();
        let events=Arc::new(crate::events::EventHub::default());
        let sub=events.subscribe(Some("100".into())).unwrap();
        let received=Arc::new(Mutex::new(Vec::<Value>::new()));
        let rec=received.clone();
        let sink=crate::test_support::FakeZalo::spawn(axum::Router::new().route("/hook",axum::routing::post(move |axum::Json(body):axum::Json<Value>| {
            let rec=rec.clone(); async move {rec.lock().unwrap().push(body);axum::Json(json!({"ok":true}))}
        }))).await;
        let hooks=crate::webhooks::Webhooks::open(&dir,&json!({"message_webhook_url":format!("http://{}/hook",sink.addr)}));
        let store=Arc::new(crate::store::Store::open(&dir,"100").unwrap());
        let ingress=crate::ingress::Ingress::new(store.clone(),events.clone(),hooks.clone(),"100".into());
        let session:MobileSession=serde_json::from_value(json!({"uid":100,"session_key":"fake","crypt_key":[17,17,17,17,17,17,17,17,17,17,17,17,17,17,17,17]})).unwrap();
        let encrypted=text_body("Alo",&session.crypt_key,&[0;16],123,"00000000000000000000000000000000").unwrap();
        let raw=json!({"id":456,"cliMsgId":123,"fromU":42,"to":100,"ts":1730538722000_i64,"msgType":"webchat","mcrypt":1,"msg":STANDARD.encode(encrypted)});
        let wire=crypto::pack_chat_element_frame(&serde_json::to_vec(&raw).unwrap(),42,3,2,113,41,1,1,100,3,456,0,constants::CHAT_ELEMENT_VERSION,constants::SOCKET_KEY_DATA);
        let frame=crypto::unpack_chat_element_frame(&wire,constants::SOCKET_KEY_DATA).unwrap();
        let ack=ingest(&ingress,&session,&frame).await.unwrap();
        assert_eq!(serde_json::from_slice::<Value>(&ack).unwrap()["data"][0]["gmi"],456);
        assert_eq!(sub.next().await["msg"]["text"],"Alo");
        assert_eq!(ingest(&ingress,&session,&frame).await.unwrap(),ack);
        let restored=crate::ingress::Ingress::new(store.clone(),events,hooks,"100".into());
        assert_eq!(ingest(&restored,&session,&frame).await.unwrap(),ack);
        assert!(tokio::time::timeout(Duration::from_millis(30),sub.next()).await.is_err());
        assert_eq!(store.history("user","42",50,0,None).unwrap().0.len(),1);
        let mut wrapped=frame.clone();
        wrapped.decoded_body_data=serde_json::to_vec(&json!({"id":456,"fromU":42,"to":100,"text":{"data":{"cliMsgId":123,"ts":1730538722000_i64,"msg":"Alo"}}})).unwrap();
        assert_eq!(ingest(&restored,&session,&wrapped).await.unwrap(),ack);
        // Wrapper type is authoritative: a recall/photo carrying string content is not text.
        for kind in ["chat.undo","chat.photo"] {
            let mut control=frame.clone();
            control.decoded_body_data=serde_json::to_vec(&json!({"id":999,"fromU":42,"to":100,"text":{"type":kind,"data":{"msg":"not text"}}})).unwrap();
            assert!(ingest(&restored,&session,&control).await.unwrap().is_empty());
        }
        assert!(!store.has_message_id("user","42","999").unwrap());
        // Unhandled encryption must stay unacknowledged for a later capable consumer.
        let mut unsupported=frame.clone();
        unsupported.decoded_body_data=serde_json::to_vec(&json!({"id":998,"fromU":42,"to":100,"mcrypt":2,"msg":"ciphertext"})).unwrap();
        assert!(ingest(&restored,&session,&unsupported).await.is_err());
        assert!(!store.has_message_id("user","42","998").unwrap());
        let mut missing_to=frame.clone();
        missing_to.decoded_body_data=serde_json::to_vec(&json!({"id":457,"fromU":42,"msg":"incoming without to"})).unwrap();
        assert!(!ingest(&restored,&session,&missing_to).await.unwrap().is_empty());
        assert_eq!(sub.next().await["msg"]["text"],"incoming without to");
        tokio::time::timeout(Duration::from_secs(3),async {
            loop {if received.lock().unwrap().len()==2 {break;} tokio::time::sleep(Duration::from_millis(10)).await;}
        }).await.unwrap();
        assert_eq!(received.lock().unwrap().iter().filter(|v|v["content"]=="Alo").count(),1);
        // Live same-device echoes need no delivered ACK; offline own messages do.
        let mut own=frame.clone();
        own.decoded_body_data=serde_json::to_vec(&json!({"id":458,"fromU":100,"to":42,"msg":"own"})).unwrap();
        assert!(ingest(&restored,&session,&own).await.unwrap().is_empty());
        own.cmd=121;
        assert!(!ingest(&restored,&session,&own).await.unwrap().is_empty());
        assert_eq!(sub.next().await["type"],"mark_seen");
        assert_eq!(sub.next().await["msg"]["text"],"own");
        assert!(tokio::time::timeout(Duration::from_millis(30),sub.next()).await.is_err());
        // A failed write returns no ACK and publishes no event.
        let db=rusqlite::Connection::open(dir.join("messages.db")).unwrap();
        db.execute_batch("CREATE TRIGGER fail_mobile_write BEFORE INSERT ON messages BEGIN SELECT RAISE(FAIL, 'disk failure'); END").unwrap();
        let mut unsaved=frame.clone();
        unsaved.decoded_body_data=serde_json::to_vec(&json!({"id":459,"fromU":42,"to":100,"msg":"disk failure"})).unwrap();
        assert!(ingest(&restored,&session,&unsaved).await.is_err());
        assert!(!store.has_message_id("user","42","459").unwrap());
        assert!(tokio::time::timeout(Duration::from_millis(30),sub.next()).await.is_err());
        let mut recall=frame.clone(); recall.cmd=114;
        assert!(ingest(&restored,&session,&recall).await.unwrap().is_empty());
        let mut bad=frame.clone();bad.decoded_body_data=b"bad".to_vec();
        assert!(ingest(&restored,&session,&bad).await.is_err());
        drop(restored);drop(ingress);drop(store);std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn text_body_ext_round_trips_quote_ttl_and_styles_through_decrypt() {
        let key = b"0123456789abcdef";
        let iv: [u8; 16] = [0x42_u8; 16];
        let tracking = "0123456789abcdef0123456789abcdef";
        let quote = crate::mobile::msg_ops::QuoteData {
            owner_id: 42,
            cli_msg_id: 1001,
            global_msg_id: 2002,
            ts_ms: 1_730_538_722_000,
            qmsg_type: "webchat",
            qmsg: "Tin gốc",
            attach_json: r#"{"k":"v"}"#,
            qmsg_ttl: 30_000,
        };
        let styles = r#"{"styles":[{"start":0,"len":3,"st":"b"}],"ver":0}"#;
        let body = text_body_ext(
            "Chào bạn",
            key,
            &iv,
            999,
            tracking,
            Some((&quote, 1)),
            60_000,
            Some(styles),
        )
        .unwrap();
        assert_eq!(&body[..2], &[41, 0]);
        assert_eq!(body[2], 5);
        assert_eq!(decrypt(&STANDARD.encode(&body), None, key).unwrap(), "Chào bạn");

        // Also test Tag 2 + Tag 11 + Tag 15 skipping in decrypt()
        let mut crafted = vec![41_u8, 0, 3];
        encode_quote_tag2(&quote, 1, &mut crafted).unwrap();
        encode_mentions_tag11("@all @u", &[json!({"pos": 0, "len": 4, "type": 1}), json!({"pos": 5, "len": 2, "uid": 77, "type": 0})], &mut crafted).unwrap();
        encode_styles_tag15(styles, &mut crafted).unwrap();
        let ct = aes_cbc_encrypt(key, &iv, "Xin chào".as_bytes()).unwrap();
        let ct_len = u16::try_from(ct.len()).unwrap();
        crafted.push(1);
        crafted.extend_from_slice(&iv);
        crafted.extend_from_slice(&ct_len.to_le_bytes());
        crafted.extend_from_slice(&ct);
        assert_eq!(decrypt(&STANDARD.encode(&crafted), None, key).unwrap(), "Xin chào");
    }

    #[test]
    fn group_text_body_ext_encodes_all_tags_and_plain_fallback() {
        let (cmd_plain, plain) = group_text_body_ext("hello", &[], 0, None, None).unwrap();
        assert_eq!(cmd_plain, 201);
        assert_eq!(plain, b"hello");

        let quote = crate::mobile::msg_ops::QuoteData {
            owner_id: 77,
            cli_msg_id: 501,
            global_msg_id: 601,
            ts_ms: 1_730_538_722_123,
            qmsg_type: "webchat",
            qmsg: "quoted",
            attach_json: "",
            qmsg_ttl: 0,
        };
        let mentions = vec![json!({"pos": 0, "len": 4, "uid": 88, "type": 0})];
        let styles = r#"{"styles":[],"ver":0}"#;
        let (cmd_ext, body) = group_text_body_ext(
            "@ban noi dung",
            &mentions,
            15_000,
            Some((&quote, 1)),
            Some(styles),
        )
        .unwrap();
        assert_eq!(cmd_ext, 207);
        assert_eq!(&body[..2], &1_i16.to_le_bytes());
        assert_eq!(body[2], 4);
        assert_eq!(body[3], 11);
        assert!(body.ends_with(b"@ban noi dung"));

        let mut zero_ts_quote = quote;
        zero_ts_quote.ts_ms = 0;
        let mut tag2_buf = Vec::new();
        encode_quote_tag2(&zero_ts_quote, 1, &mut tag2_buf).unwrap();
        assert_eq!(
            &tag2_buf[1 + 4 + 8 + 8..1 + 4 + 8 + 8 + 8],
            &501_i64.to_le_bytes()
        );
    }

    #[test]
    fn media_bubble_builders_video_link_and_contact() {
        let tracking = "0123456789abcdef0123456789abcdef";
        let vid = build_video_bubble_body(
            true,
            123_456,
            tracking,
            "Video caption",
            "https://v.zdn.vn/clip.mp4",
            "https://v.zdn.vn/poster.jpg",
            1280,
            720,
            4500,
            1024,
            &[json!({"pos": 0, "len": 5, "uid": 55, "type": 0})],
            30_000,
        )
        .unwrap();
        assert_eq!(&vid[..2], &44_i16.to_le_bytes());
        assert_eq!(vid[2], 3); // Tag 11 + Tag 5 + Tag 8
        let vid_str = String::from_utf8_lossy(&vid);
        assert!(vid_str.contains("chat.video.msg"));
        assert!(vid_str.contains(r#""video_width":1280"#));
        assert!(vid_str.contains(r#""video_height":720"#));
        assert!(vid_str.contains(r#""duration":4500"#));

        let lnk = build_link_bubble_body(
            true,
            987_654,
            tracking,
            "https://example.com/news",
            "Tin mới",
            "Mô tả",
            "https://example.com/thumb.jpg",
            "Xem bài này",
            0,
        )
        .unwrap();
        assert_eq!(&lnk[..2], &38_i16.to_le_bytes());
        assert_eq!(lnk[2], 1);
        let lnk_str = String::from_utf8_lossy(&lnk);
        assert!(lnk_str.contains("recommened.link"));
        assert!(lnk_str.contains("https://example.com/news"));
        assert!(lnk_str.contains("Tin mới"));

        let vid_zero_cfid = build_video_bubble_body(
            true,
            0x8000_0000_i64,
            tracking,
            "",
            "https://v.zdn.vn/clip.mp4",
            "https://v.zdn.vn/poster.jpg",
            1280,
            720,
            4500,
            1024,
            &[],
            0,
        )
        .unwrap();
        let vid_zero_cfid_str = String::from_utf8_lossy(&vid_zero_cfid);
        assert!(vid_zero_cfid_str.contains(r#""clientFileId":1000001"#));

        let cnt = build_contact_bubble_body(
            true,
            555_666,
            tracking,
            "200002",
            "Nguyễn Văn A",
            "https://ava.zdn.vn/a.jpg",
            "https://qr.zdn.vn/u/200002",
            "https://zalo.me/nva",
            10_000,
        )
        .unwrap();
        assert_eq!(&cnt[..2], &38_i16.to_le_bytes());
        assert_eq!(cnt[2], 2); // Tag 5 + Tag 8
        let cnt_str = String::from_utf8_lossy(&cnt);
        assert!(cnt_str.contains("recommened.user"));
        assert!(cnt_str.contains("Nguyễn Văn A"));
        assert!(cnt_str.contains("https://zaloapp.com"));
        assert!(cnt_str.contains("200002"));
        assert!(cnt_str.contains("qrCodeUrl"));
        assert!(cnt_str.contains("oaShortLink"));
    }

    #[test]
    fn sanitize_msg_type_and_format_chat_rx_note_helpers() {
        assert_eq!(sanitize_msg_type_for_log("chat.recommended"), "chat.recommended");
        assert_eq!(sanitize_msg_type_for_log("  \n\t "), "<empty>");
        assert_eq!(sanitize_msg_type_for_log("a b$c/1:2_3-4.5"), "abc/1:2_3-4.5");
        let long = "x".repeat(80);
        assert_eq!(sanitize_msg_type_for_log(&long).len(), 64);

        let clean_outcome = IngestOutcome {
            saved_count: 2,
            duplicate_count: 1,
            skipped_count: 0,
            summary_reason: "saved+duplicate",
            ..Default::default()
        };
        assert_eq!(
            format_chat_rx_note(&clean_outcome),
            "chat_rx res=saved+duplicate saved=2 dup=1 skipped=0"
        );

        let mut skipped_mts = Vec::new();
        push_skipped_msg_type(&mut skipped_mts, "chat.photo");
        push_skipped_msg_type(&mut skipped_mts, "chat.photo");
        push_skipped_msg_type(&mut skipped_mts, "chat.undo");
        assert_eq!(skipped_mts, vec!["chat.photo", "chat.undo"]);

        let skipped_outcome = IngestOutcome {
            skipped_count: 2,
            summary_reason: "skipped:media_no_url",
            skipped_msg_types: skipped_mts,
            ..Default::default()
        };
        assert_eq!(
            format_chat_rx_note(&skipped_outcome),
            "chat_rx res=skipped:media_no_url saved=0 dup=0 skipped=2 msgType=chat.photo,chat.undo"
        );
    }

    #[tokio::test]
    async fn ingest_handles_recommended_call_records_links_location_and_unknown_msg_types() {
        let dir = std::env::current_dir()
            .unwrap()
            .join(format!("target/mobile-chat-types-{}", crate::zalo::chat::new_client_id()));
        std::fs::create_dir_all(&dir).unwrap();
        let events = Arc::new(crate::events::EventHub::default());
        let hooks = crate::webhooks::Webhooks::open(&dir, &json!({}));
        let store = Arc::new(crate::store::Store::open(&dir, "100").unwrap());
        let ingress = crate::ingress::Ingress::new(store.clone(), events, hooks, "100".into());
        let session: MobileSession = serde_json::from_value(json!({
            "uid": 100,
            "session_key": "fake",
            "crypt_key": [17,17,17,17,17,17,17,17,17,17,17,17,17,17,17,17]
        }))
        .unwrap();

        let make_frame = |cmd: i16, payload: Value| -> ChatElementFrame {
            let raw_bytes = serde_json::to_vec(&payload).unwrap();
            let wire = crypto::pack_chat_element_frame(
                &raw_bytes,
                42,
                3,
                3,
                cmd,
                0,
                1,
                1,
                100,
                3,
                0,
                0,
                constants::CHAT_ELEMENT_VERSION,
                constants::SOCKET_KEY_DATA,
            );
            crypto::unpack_chat_element_frame(&wire, constants::SOCKET_KEY_DATA).unwrap()
        };

        // 1. Voice missed + video calltime call records via chat.recommended
        let f_voice_miss = make_frame(
            101,
            json!({
                "id": 5001,
                "cliMsgId": 101,
                "fromU": 42,
                "to": 100,
                "ts": 1_730_538_722_000_i64,
                "msgType": "chat.recommended",
                "content": {
                    "action": "recommened.misscall",
                    "title": "sendBubbleMessage",
                    "params": json!({"callId": "1101", "calltype": 0, "duration": 0, "isCaller": 0}).to_string()
                }
            }),
        );
        let out_vm = ingest_frame(&ingress, &session, &f_voice_miss).await.unwrap();
        assert_eq!(out_vm.saved_count, 1);
        assert!(out_vm.chat_ack.is_some());

        let f_video_done = make_frame(
            101,
            json!({
                "id": 5002,
                "cliMsgId": 102,
                "fromU": 42,
                "to": 100,
                "ts": 1_730_538_723_000_i64,
                "msgType": "chat.recommended",
                "content": {
                    "action": "recommened.calltime",
                    "title": "sendBubbleMessage",
                    "params": json!({"callId": "1102", "calltype": 1, "duration": 62, "isCaller": 1}).to_string()
                }
            }),
        );
        let out_vd = ingest_frame(&ingress, &session, &f_video_done).await.unwrap();
        assert_eq!(out_vd.saved_count, 1);

        // 2. chat.recommended link + chat.location.new + unknown msgType
        let f_link = make_frame(
            121,
            json!({
                "more": 0,
                "msgs": [
                    {
                        "id": 5003,
                        "cliMsgId": 103,
                        "fromU": 42,
                        "to": 100,
                        "ts": 1_730_538_724_000_i64,
                        "msgType": "chat.recommended",
                        "content": {
                            "action": "recommened.link",
                            "title": "Tin tuc hay",
                            "href": "https://example.invalid/news"
                        }
                    },
                    {
                        "id": 5004,
                        "cliMsgId": 104,
                        "fromU": 42,
                        "to": 100,
                        "ts": 1_730_538_725_000_i64,
                        "msgType": "chat.location.new",
                        "params": { "lat": 10.77, "lon": 106.69, "locationName": "Ben Thanh" }
                    },
                    {
                        "id": 5005,
                        "cliMsgId": 105,
                        "fromU": 42,
                        "to": 100,
                        "ts": 1_730_538_726_000_i64,
                        "msgType": "chat.alien.future",
                        "content": { "foo": "bar" }
                    }
                ]
            }),
        );
        let out_batch = ingest_frame(&ingress, &session, &f_link).await.unwrap();
        assert_eq!(out_batch.saved_count, 3);
        assert!(out_batch.chat_ack.is_some());

        let (hist, _) = store.history("user", "42", 20, 0, None).unwrap();
        assert_eq!(hist.len(), 5);
        let by_id = |id: &str| hist.iter().find(|m| m["id"] == id).unwrap().clone();

        let m5001 = by_id("5001");
        assert_eq!(m5001["kind"], "system");
        assert_eq!(m5001["text"], "Cuộc gọi nhỡ");
        assert_eq!(m5001["call_record"]["is_video"], false);
        assert_eq!(m5001["call_record"]["call_type"], "user");

        let m5002 = by_id("5002");
        assert_eq!(m5002["kind"], "system");
        assert_eq!(m5002["text"], "Cuộc gọi video · 1:02");
        assert_eq!(m5002["call_record"]["is_video"], true);
        assert_eq!(m5002["call_record"]["call_type"], "video");

        let m5003 = by_id("5003");
        assert_eq!(m5003["text"], "Tin tuc hay");
        assert_eq!(m5003["file_url"], "https://example.invalid/news");

        let m5004 = by_id("5004");
        assert_eq!(m5004["kind"], "unknown");
        assert_eq!(m5004["raw"]["content"]["params"]["locationName"], "Ben Thanh");

        let m5005 = by_id("5005");
        assert_eq!(m5005["kind"], "unknown");
        assert_eq!(m5005["raw"]["msgType"], "chat.alien.future");
        assert_eq!(m5005["raw"]["content"]["foo"], "bar");

        drop(ingress);
        drop(store);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[tokio::test]
    async fn ingest_handles_duplicate_reaction_empty_content_and_mcrypt_else_json() {
        let dir = std::env::current_dir()
            .unwrap()
            .join(format!("target/mobile-chat-ocr-{}", crate::zalo::chat::new_client_id()));
        std::fs::create_dir_all(&dir).unwrap();
        let events = Arc::new(crate::events::EventHub::default());
        let hooks = crate::webhooks::Webhooks::open(&dir, &json!({}));
        let store = Arc::new(crate::store::Store::open(&dir, "100").unwrap());
        let ingress = crate::ingress::Ingress::new(store.clone(), events, hooks, "100".into());
        let session: MobileSession = serde_json::from_value(json!({
            "uid": 100,
            "session_key": "fake",
            "crypt_key": [17,17,17,17,17,17,17,17,17,17,17,17,17,17,17,17]
        }))
        .unwrap();

        let make_frame = |cmd: i16, payload: Value| -> ChatElementFrame {
            let raw_bytes = serde_json::to_vec(&payload).unwrap();
            let wire = crypto::pack_chat_element_frame(
                &raw_bytes,
                42,
                3,
                3,
                cmd,
                0,
                1,
                1,
                100,
                3,
                0,
                0,
                constants::CHAT_ELEMENT_VERSION,
                constants::SOCKET_KEY_DATA,
            );
            crypto::unpack_chat_element_frame(&wire, constants::SOCKET_KEY_DATA).unwrap()
        };

        // 1. chat.reaction sent twice consecutively via cmd=101:
        //    1st -> saved_count == 1, chat_ack.is_some();
        //    2nd -> duplicate_count == 1, skipped_count == 0, chat_ack.is_some().
        let f_reaction = make_frame(
            101,
            json!({
                "id": 6001,
                "cliMsgId": 201,
                "fromU": 42,
                "to": 100,
                "ts": 1_730_538_730_000_i64,
                "msgType": "chat.reaction",
                "content": {
                    "rMsg": [{
                        "gMsgID": "5001",
                        "cMsgID": "101",
                        "rType": 5,
                        "rIcon": "/-heart"
                    }]
                }
            }),
        );
        let r1 = ingest_frame(&ingress, &session, &f_reaction).await.unwrap();
        assert_eq!(r1.saved_count, 1);
        assert_eq!(r1.duplicate_count, 0);
        assert_eq!(r1.skipped_count, 0);
        assert!(r1.chat_ack.is_some());

        let r2 = ingest_frame(&ingress, &session, &f_reaction).await.unwrap();
        assert_eq!(r2.saved_count, 0);
        assert_eq!(r2.duplicate_count, 1);
        assert_eq!(r2.skipped_count, 0);
        assert_eq!(r2.summary_reason, "duplicate");
        assert!(r2.chat_ack.is_some());

        // 2. chat.location.new with empty content ("" / {} / "{}") preserves params.
        let f_loc_empty_str = make_frame(
            101,
            json!({
                "id": 6002,
                "cliMsgId": 202,
                "fromU": 42,
                "to": 100,
                "ts": 1_730_538_731_000_i64,
                "msgType": "chat.location.new",
                "content": "",
                "params": { "lat": 10.77, "lon": 106.69, "locationName": "Ben Thanh" }
            }),
        );
        let out_loc_str = ingest_frame(&ingress, &session, &f_loc_empty_str).await.unwrap();
        assert_eq!(out_loc_str.saved_count, 1);

        let f_loc_empty_obj = make_frame(
            101,
            json!({
                "id": 6003,
                "cliMsgId": 203,
                "fromU": 42,
                "to": 100,
                "ts": 1_730_538_732_000_i64,
                "msgType": "chat.location.new",
                "content": {},
                "attach": "{}",
                "params": { "lat": 10.78, "lon": 106.70, "locationName": "Nha Tho Duc Ba" }
            }),
        );
        let out_loc_obj = ingest_frame(&ingress, &session, &f_loc_empty_obj).await.unwrap();
        assert_eq!(out_loc_obj.saved_count, 1);

        // 3. mcrypt == 1 in else branch decrypts and parses JSON object; invalid mcrypt errors.
        let iv: [u8; 16] = [0x33_u8; 16];
        let encrypted_json = aes_cbc_encrypt(
            &session.crypt_key,
            &iv,
            br#"{"locationName":"Tan Son Nhat","lat":10.81}"#,
        )
        .unwrap();
        let f_mcrypt_else = make_frame(
            101,
            json!({
                "id": 6004,
                "cliMsgId": 204,
                "fromU": 42,
                "to": 100,
                "ts": 1_730_538_733_000_i64,
                "msgType": "chat.location.new",
                "mcrypt": 1,
                "iv": STANDARD.encode(iv),
                "msg": STANDARD.encode(encrypted_json)
            }),
        );
        let out_mcrypt = ingest_frame(&ingress, &session, &f_mcrypt_else).await.unwrap();
        assert_eq!(out_mcrypt.saved_count, 1);
        assert!(out_mcrypt.chat_ack.is_some());

        let f_bad_mcrypt = make_frame(
            101,
            json!({
                "id": 6005,
                "cliMsgId": 205,
                "fromU": 42,
                "to": 100,
                "ts": 1_730_538_734_000_i64,
                "msgType": "chat.alien.future",
                "mcrypt": 2,
                "msg": "ciphertext"
            }),
        );
        assert!(ingest_frame(&ingress, &session, &f_bad_mcrypt).await.is_err());

        let (hist, _) = store.history("user", "42", 20, 0, None).unwrap();
        let by_id = |id: &str| hist.iter().find(|m| m["id"] == id).unwrap().clone();
        assert_eq!(
            by_id("6002")["raw"]["content"]["params"]["locationName"],
            "Ben Thanh"
        );
        assert_eq!(
            by_id("6003")["raw"]["content"]["params"]["locationName"],
            "Nha Tho Duc Ba"
        );
        assert_eq!(
            by_id("6004")["raw"]["content"]["locationName"],
            "Tan Son Nhat"
        );

        drop(ingress);
        drop(store);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[tokio::test]
    async fn ingest_group_event_with_params_decrypts_mcrypt_msg_and_rejects_invalid_mcrypt() {
        let dir = std::env::current_dir()
            .unwrap()
            .join(format!("target/mobile-chat-grp-mcrypt-{}", crate::zalo::chat::new_client_id()));
        std::fs::create_dir_all(&dir).unwrap();
        let events = Arc::new(crate::events::EventHub::default());
        let hooks = crate::webhooks::Webhooks::open(&dir, &json!({}));
        let store = Arc::new(crate::store::Store::open(&dir, "100").unwrap());
        let ingress = crate::ingress::Ingress::new(store.clone(), events, hooks, "100".into());
        let session: MobileSession = serde_json::from_value(json!({
            "uid": 100,
            "session_key": "fake",
            "crypt_key": [17,17,17,17,17,17,17,17,17,17,17,17,17,17,17,17]
        }))
        .unwrap();

        let make_frame = |cmd: i16, payload: Value| -> ChatElementFrame {
            let raw_bytes = serde_json::to_vec(&payload).unwrap();
            let wire = crypto::pack_chat_element_frame(
                &raw_bytes,
                42,
                3,
                3,
                cmd,
                0,
                1,
                1,
                900,
                3,
                0,
                0,
                constants::CHAT_ELEMENT_VERSION,
                constants::SOCKET_KEY_DATA,
            );
            crypto::unpack_chat_element_frame(&wire, constants::SOCKET_KEY_DATA).unwrap()
        };

        let iv: [u8; 16] = [0x33_u8; 16];
        let encrypted_msg = aes_cbc_encrypt(
            &session.crypt_key,
            &iv,
            b"Noi dung su kien nhom giai ma",
        )
        .unwrap();
        let f_ok = make_frame(
            201,
            json!({
                "id": 6010,
                "cliMsgId": 210,
                "fromU": 42,
                "to": 900,
                "groupId": 900,
                "ts": 1_730_538_900_000_i64,
                "msgType": "group.update_settings",
                "groupName": "Nhom Bi Mat",
                "params": { "topic": "ghim" },
                "mcrypt": 1,
                "iv": STANDARD.encode(iv),
                "msg": STANDARD.encode(encrypted_msg)
            }),
        );
        let out_ok = ingest_frame(&ingress, &session, &f_ok).await.unwrap();
        assert_eq!(out_ok.saved_count, 1);

        let (hist, _) = store.history("group", "900", 10, 0, None).unwrap();
        assert_eq!(hist.len(), 1);
        assert_eq!(hist[0]["raw"]["content"]["groupName"], "Nhom Bi Mat");
        assert_eq!(hist[0]["raw"]["content"]["params"]["topic"], "ghim");
        assert_eq!(
            hist[0]["raw"]["content"]["msg"],
            "Noi dung su kien nhom giai ma"
        );

        let f_bad_mcrypt = make_frame(
            201,
            json!({
                "id": 6011,
                "cliMsgId": 211,
                "fromU": 42,
                "to": 900,
                "groupId": 900,
                "ts": 1_730_538_901_000_i64,
                "msgType": "group.update_settings",
                "groupName": "Nhom Bi Mat",
                "params": { "topic": "ghim" },
                "mcrypt": 2,
                "msg": "ciphertext"
            }),
        );
        assert!(ingest_frame(&ingress, &session, &f_bad_mcrypt).await.is_err());

        drop(ingress);
        drop(store);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[tokio::test]
    async fn ingest_chat_list_action_array_and_stringified_array_into_link_list() {
        let root = crate::test_support::Fixture::new();
        let events = Arc::new(crate::events::EventHub::default());
        let hooks = crate::webhooks::Webhooks::open(&root.0, &json!({}));
        let store = Arc::new(crate::store::Store::open(&root.0, "100").unwrap());
        let ingress = crate::ingress::Ingress::new(store.clone(), events, hooks, "100".into());
        let session: MobileSession = serde_json::from_value(json!({
            "uid": 100,
            "session_key": "fake",
            "crypt_key": [17,17,17,17,17,17,17,17,17,17,17,17,17,17,17,17]
        }))
        .unwrap();

        let make_frame = |payload: Value| -> ChatElementFrame {
            let raw_bytes = serde_json::to_vec(&payload).unwrap();
            let wire = crypto::pack_chat_element_frame(
                &raw_bytes,
                376669503,
                3,
                3,
                101,
                0,
                1,
                1,
                100,
                3,
                0,
                0,
                constants::CHAT_ELEMENT_VERSION,
                constants::SOCKET_KEY_DATA,
            );
            crypto::unpack_chat_element_frame(&wire, constants::SOCKET_KEY_DATA).unwrap()
        };

        let list_payload = json!([
            {
                "type": "l.a.header.only",
                "title": "Bản tin sáng",
                "description": "Tổng hợp tin tức",
                "href": "https://zalo.me/v/video/123",
                "thumb": "https://zchannel-photo-resize.zadn.vn/header.jpg"
            },
            {
                "type": "l.a.child.full",
                "title": "Bài viết chi tiết",
                "description": "Mô tả bài viết",
                "href": "https://zalo.me/v/video/456",
                "thumb": "https://zchannel-photo-resize.zadn.vn/child.jpg"
            }
        ]);

        let f_arr = make_frame(json!({
            "id": 7001,
            "cliMsgId": 301,
            "fromU": 376669503,
            "to": 100,
            "ts": 1_730_538_800_000_i64,
            "msgType": "chat.list.action",
            "attach": list_payload.clone(),
            "dName": "Báo Mới OA"
        }));
        let out_arr = ingest_frame(&ingress, &session, &f_arr).await.unwrap();
        assert_eq!(out_arr.saved_count, 1);

        let f_str = make_frame(json!({
            "id": 7002,
            "cliMsgId": 302,
            "fromU": 376669503,
            "to": 100,
            "ts": 1_730_538_801_000_i64,
            "msgType": "chat.list.action",
            "content": list_payload.to_string(),
            "dName": "Báo Mới OA"
        }));
        let out_str = ingest_frame(&ingress, &session, &f_str).await.unwrap();
        assert_eq!(out_str.saved_count, 1);

        let f_msg_arr = make_frame(json!({
            "id": 7003,
            "cliMsgId": 303,
            "fromU": 376669503,
            "to": 100,
            "ts": 1_730_538_802_000_i64,
            "msgType": "chat.list.action",
            "msg": list_payload.clone(),
            "dName": "Báo Mới OA"
        }));
        let out_msg_arr = ingest_frame(&ingress, &session, &f_msg_arr).await.unwrap();
        assert_eq!(out_msg_arr.saved_count, 1);

        let (hist, _) = store.history("user", "376669503", 10, 0, None).unwrap();
        assert_eq!(hist.len(), 3);
        for id in ["7001", "7002", "7003"] {
            let msg = hist.iter().find(|m| m["id"] == id).unwrap();
            assert_eq!(msg["kind"], "link_list");
            assert_eq!(msg["text"], "Bản tin sáng");
            assert_eq!(msg["is_oa"], true);
            assert_eq!(msg["raw"]["msgType"], "chat.list.action");
            let items = msg["items"].as_array().unwrap();
            assert_eq!(items.len(), 2);
            assert_eq!(items[0]["role"], "header");
            assert_eq!(items[0]["title"], "Bản tin sáng");
            assert_eq!(items[1]["role"], "child");
            assert_eq!(items[1]["title"], "Bài viết chi tiết");
        }

        let single_msg = json!({
            "id": 7004,
            "msgType": "chat.list.action",
            "msg": list_payload.clone(),
        });
        let mut single_out = Vec::new();
        items(&single_msg, &mut single_out);
        assert_eq!(single_out.len(), 1);
        assert_eq!(single_out[0]["id"], 7004);
        assert_eq!(single_out[0]["msgType"], "chat.list.action");
        assert!(single_out[0]["msg"].is_array());

        let batch_wrapper = json!({
            "msg": [
                { "id": 7005, "msgType": "webchat", "msg": "tin 1" },
                { "id": 7006, "msgType": "webchat", "msg": "tin 2" },
            ]
        });
        let mut batch_out = Vec::new();
        items(&batch_wrapper, &mut batch_out);
        assert_eq!(batch_out.len(), 2);
        assert_eq!(batch_out[0]["id"], 7005);
        assert_eq!(batch_out[1]["id"], 7006);
    }

    #[tokio::test]
    async fn ingest_handles_last_seen_reaction_push_137_for_user_and_group() {
        let dir = std::env::current_dir()
            .unwrap()
            .join(format!("target/mobile-chat-lsr-{}", crate::zalo::chat::new_client_id()));
        std::fs::create_dir_all(&dir).unwrap();
        let events = Arc::new(crate::events::EventHub::default());
        let hooks = crate::webhooks::Webhooks::open(&dir, &json!({}));
        let store = Arc::new(crate::store::Store::open(&dir, "100").unwrap());
        let ingress = crate::ingress::Ingress::new(store.clone(), events, hooks, "100".into())
            .with_reactions(&dir);
        let session: MobileSession = serde_json::from_value(json!({
            "uid": 100,
            "session_key": "fake",
            "crypt_key": [17,17,17,17,17,17,17,17,17,17,17,17,17,17,17,17]
        }))
        .unwrap();

        let make_frame = |cmd: i16, payload: Value| -> ChatElementFrame {
            let raw_bytes = serde_json::to_vec(&payload).unwrap();
            let wire = crypto::pack_chat_element_frame(
                &raw_bytes,
                42,
                3,
                2,
                cmd,
                0,
                1,
                1,
                100,
                3,
                0,
                0,
                constants::CHAT_ELEMENT_VERSION,
                constants::SOCKET_KEY_DATA,
            );
            crypto::unpack_chat_element_frame(&wire, constants::SOCKET_KEY_DATA).unwrap()
        };

        let f_user = make_frame(
            CMD_LAST_SEEN_REACTION_PUSH,
            json!({"id": "201", "msgId": "5001"}),
        );
        let out_user = ingest_frame(&ingress, &session, &f_user).await.unwrap();
        assert!(out_user.applied_signal);
        assert_eq!(out_user.summary_reason, "last_seen_reaction_synced");

        let f_group = make_frame(
            CMD_LAST_SEEN_REACTION_PUSH,
            json!({"data": {"id": "group_901", "msgId": 6001}}),
        );
        let out_group = ingest_frame(&ingress, &session, &f_group).await.unwrap();
        assert!(out_group.applied_signal);

        let f_stale = make_frame(
            CMD_LAST_SEEN_REACTION_PUSH,
            json!({"oneone": {"201": "4999"}, "group": [{"id": "901", "msgId": "6005"}]}),
        );
        let out_stale = ingest_frame(&ingress, &session, &f_stale).await.unwrap();
        assert!(out_stale.applied_signal);

        let user_map = ingress.reactions.last_seen_snapshot("user");
        let group_map = ingress.reactions.last_seen_snapshot("group");
        assert_eq!(user_map.get("201").map(String::as_str), Some("5001"));
        assert_eq!(group_map.get("901").map(String::as_str), Some("6005"));

        drop(ingress);
        drop(store);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn chat_theme_params_and_media_bubble_wire_layout() {
        let custom_raw = build_chat_theme_params(
            "theme_01",
            "Hoàng hôn",
            "https://photo-1.zdn.vn/bg.jpg",
            0x4000_0000_u32 as i32,
        );
        let custom_val: Value = serde_json::from_str(&custom_raw).unwrap();
        assert_eq!(
            custom_val,
            json!({
                "id": "theme_01",
                "title": "Hoàng hôn",
                "data": {
                    "actionBarColor": 0x4000_0000_i64,
                    "backgroundUrl": "https://photo-1.zdn.vn/bg.jpg",
                }
            })
        );

        let reset_raw = build_chat_theme_params("0", "", "", 0xFF00_68FF_u32 as i32);
        let reset_val: Value = serde_json::from_str(&reset_raw).unwrap();
        assert_eq!(
            reset_val,
            json!({
                "id": "0",
                "title": "",
                "data": {
                    "actionBarColor": -16_750_337_i64,
                    "backgroundUrl": "",
                }
            })
        );

        let tracking = "0123456789abcdef0123456789abcdef";
        let body = build_media_bubble_body(
            54,
            true,
            777_888,
            tracking,
            "",
            "",
            "",
            "",
            "",
            &custom_raw,
            0,
            None,
        )
        .unwrap();
        assert_eq!(&body[..2], &54_i16.to_le_bytes());
        assert_eq!(body[2], 1);
        assert_eq!(body[3], 5);
        assert_eq!(&body[4..8], &3_i32.to_le_bytes());
        let ref_len = i32::from_le_bytes(body[8..12].try_into().unwrap()) as usize;
        let mut pos = 12 + ref_len;
        // title, desc, href, thumb, reserved 0_i16, action must all be empty (0 length)
        for _ in 0..6 {
            assert_eq!(&body[pos..pos + 2], &0_i16.to_le_bytes());
            pos += 2;
        }
        let param_len = i16::from_le_bytes(body[pos..pos + 2].try_into().unwrap()) as usize;
        pos += 2;
        assert_eq!(param_len, custom_raw.len());
        assert_eq!(&body[pos..], custom_raw.as_bytes());
    }

    #[tokio::test]
    async fn send_chat_theme_group_1to1_reset_and_server_rejection() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        use axum::{Json, Router, body::Bytes, extract::State, routing::{get, post}};
        use tokio::{io::{AsyncReadExt as _, AsyncWriteExt as _}, net::TcpListener};

        #[derive(Default)]
        struct UploadMockState {
            base_url: String,
            hits: AtomicUsize,
        }
        let st = Arc::new(Mutex::new(UploadMockState::default()));
        let app = Router::new()
            .route(
                "/upload-config",
                get(|State(st): State<Arc<Mutex<UploadMockState>>>| async move {
                    let base = st.lock().unwrap().base_url.clone();
                    Json(json!({"error_code": 0, "data": {"listUrls": [format!("{base}/upload")]}}))
                }),
            )
            .route(
                "/upload",
                post(|State(st): State<Arc<Mutex<UploadMockState>>>, _body: Bytes| async move {
                    st.lock().unwrap().hits.fetch_add(1, Ordering::SeqCst);
                    Json(json!({
                        "error_code": 0,
                        "data": {
                            "hdUrl": "https://photo-1.zdn.vn/theme_bg.jpg",
                            "thumbUrl": "https://photo-1.zdn.vn/theme_thumb.jpg"
                        }
                    }))
                }),
            )
            .with_state(Arc::clone(&st));
        let fake = crate::test_support::FakeZalo::spawn(app).await;
        let base_url = format!("http://{}", fake.addr);
        st.lock().unwrap().base_url = base_url.clone();
        let cfg_url = format!("{base_url}/upload-config");

        let srv_priv = [0x42_u8; 32];
        let srv_pub_b64 = STANDARD.encode(x25519::x25519_public_key(srv_priv));
        let key_set_id = "ks_theme_test_1";
        let key_32 = [0x61_u8; 32];
        let key_b64 = STANDARD.encode(key_32);
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();

        let extract_param_json = |body: &[u8]| -> Value {
            assert_eq!(&body[..2], &54_i16.to_le_bytes());
            let prop_count = body[2];
            let mut pos = 3_usize;
            for _ in 0..prop_count {
                assert_eq!(body[pos], 5);
                let ref_len = i32::from_le_bytes(body[pos + 5..pos + 9].try_into().unwrap()) as usize;
                pos += 9 + ref_len;
            }
            for _ in 0..6 {
                assert_eq!(&body[pos..pos + 2], &0_i16.to_le_bytes());
                pos += 2;
            }
            let param_len = i16::from_le_bytes(body[pos..pos + 2].try_into().unwrap()) as usize;
            pos += 2;
            serde_json::from_slice(&body[pos..pos + param_len]).unwrap()
        };

        let server_task = tokio::spawn(async move {
            let (mut sock, _) = listener.accept().await.unwrap();
            let mut buf = Vec::new();
            let mut tmp = [0_u8; 4096];

            loop {
                let n = sock.read(&mut tmp).await.unwrap();
                assert!(n > 0);
                buf.extend_from_slice(&tmp[..n]);
                if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                    buf.drain(..pos + 4);
                    break;
                }
            }
            while buf.len() < 4 {
                let n = sock.read(&mut tmp).await.unwrap();
                buf.extend_from_slice(&tmp[..n]);
            }
            let auth_len = u32::from_le_bytes([buf[0], buf[1], buf[2], buf[3]]) as usize;
            while buf.len() < auth_len {
                let n = sock.read(&mut tmp).await.unwrap();
                buf.extend_from_slice(&tmp[..n]);
            }
            let auth_wire: Vec<u8> = buf.drain(..auth_len).collect();
            let (ce_auth, _, _) = crypto::SocketCrypto::open_authen_frame(&auth_wire, srv_priv, |id| {
                if id == key_set_id { Some(key_32) } else { None }
            })
            .unwrap();
            let unpacked_auth = crypto::unpack_chat_element_frame(&ce_auth, constants::SOCKET_KEY_DATA).unwrap();
            let srv_crypto = crypto::SocketCrypto::new(key_set_id, &STANDARD.encode(key_32)).unwrap();
            let auth_ack_ce = crypto::pack_chat_element_frame(
                b"",
                100,
                3,
                3,
                1,
                5,
                unpacked_auth.seq_id,
                0,
                0,
                0,
                0,
                0,
                constants::CHAT_ELEMENT_VERSION,
                constants::SOCKET_KEY_DATA,
            );
            sock.write_all(b"HTTP/1.1 200 OK\r\nServer: Zalo\r\n\r\n").await.unwrap();
            sock.write_all(&srv_crypto.seal_data_frame(&auth_ack_ce).unwrap()).await.unwrap();

            let expected: [(i16, i32, i8, i32); 4] = [
                (207, 9001, 4, 0),
                (113, 42, 3, 0),
                (113, 42, 3, 0),
                (207, 9001, 4, -1),
            ];
            for (idx, (exp_cmd, exp_des, exp_type, ret_code)) in expected.into_iter().enumerate() {
                while buf.len() < 4 {
                    let n = sock.read(&mut tmp).await.unwrap();
                    assert!(n > 0);
                    buf.extend_from_slice(&tmp[..n]);
                }
                let flen = u32::from_le_bytes([buf[0], buf[1], buf[2], buf[3]]) as usize;
                while buf.len() < flen {
                    let n = sock.read(&mut tmp).await.unwrap();
                    assert!(n > 0);
                    buf.extend_from_slice(&tmp[..n]);
                }
                let wire: Vec<u8> = buf.drain(..flen).collect();
                let ce = srv_crypto.open_data_frame(&wire).unwrap();
                let req = crypto::unpack_chat_element_frame(&ce, constants::SOCKET_KEY_DATA).unwrap();
                assert_eq!((req.cmd, req.sub_cmd, req.des_id, req.des_type), (exp_cmd, 54, exp_des, exp_type));
                let p = extract_param_json(&req.decoded_body_data);
                if idx == 0 {
                    assert_eq!(p["id"], "theme_group");
                    assert_eq!(p["title"], "Nền nhóm");
                    assert_eq!(p["data"]["backgroundUrl"], "https://photo-1.zdn.vn/theme_bg.jpg");
                    assert_eq!(p["data"]["actionBarColor"], 0x4000_0000_i64);
                } else if idx == 1 {
                    assert_eq!(p["title"], "Nền riêng");
                    assert_eq!(p["data"]["backgroundUrl"], "https://photo-1.zdn.vn/theme_bg.jpg");
                    assert_ne!(p["id"], "0");
                } else if idx == 2 {
                    assert_eq!(p["id"], "0");
                    assert_eq!(p["data"]["backgroundUrl"], "");
                    assert_eq!(p["data"]["actionBarColor"], -16_750_337_i64);
                }
                let ack = crypto::pack_chat_element_frame(
                    b"",
                    100,
                    3,
                    4,
                    req.cmd,
                    0,
                    req.seq_id,
                    0,
                    0,
                    0,
                    0,
                    ret_code,
                    constants::CHAT_ELEMENT_VERSION,
                    constants::SOCKET_KEY_DATA,
                );
                sock.write_all(&srv_crypto.seal_data_frame(&ack).unwrap()).await.unwrap();
            }
        });

        let root = crate::test_support::Fixture::new();
        let events = Arc::new(crate::events::EventHub::default());
        let runtime = MobileRuntime::new(
            root.0.clone(),
            root.0.join("proxy.json"),
            events,
            Some("100".into()),
        );
        runtime.set_auto_reconcile_enabled(false);
        let session: MobileSession = serde_json::from_value(json!({
            "uid": 100,
            "session_key": "p-5E.100.a1.MOCK",
            "crypt_key": [17,17,17,17,17,17,17,17,17,17,17,17,17,17,17,17],
            "zcid": "1_ABCDEF"
        }))
        .unwrap();
        let cfg = MobileSocketConfig {
            uid: 100,
            session_key: session.session_key.clone(),
            zcid: session.zcid.clone(),
            key_set_id: key_set_id.into(),
            key_set_value: key_b64,
            endpoints: vec![("127.0.0.1".into(), addr.port(), srv_pub_b64)],
            heartbeat_interval: Duration::from_secs(30),
            per_endpoint_timeout: Duration::from_secs(3),
            ..MobileSocketConfig::default()
        };
        let (socket, _push_rx) = MobileSocket::connect_with_chat(cfg, None).await.unwrap();
        let socket = Arc::new(socket);
        runtime.inner.core.lock().unwrap().file.session = Some(session);
        *runtime.inner.socket.lock().await = Some(ActiveSocket {
            session_gen: 0,
            zcid: String::new(),
            sock: Arc::clone(&socket),
        });

        let jpeg = b"\xff\xd8\xff\xc0\x00\x0b\x08\x05\x00\x02\xd0\x01\x01\x11\x00\xff\xd9";
        // 1. Group custom theme upload + send (cmd=207, sub_cmd=54, dest_type=4)
        let (_cid1, ack1, url1) = runtime
            .send_chat_theme_with_upload_override(
                true,
                9001,
                Some(("bg.jpg", jpeg)),
                Some("theme_group"),
                "Nền nhóm",
                None,
                Some(&cfg_url),
            )
            .await
            .unwrap();
        assert_eq!(ack1.ret_code, 0);
        assert_eq!(url1, "https://photo-1.zdn.vn/theme_bg.jpg");
        assert_eq!(st.lock().unwrap().hits.load(Ordering::SeqCst), 1);

        // 2. 1-1 custom theme upload + send (cmd=113, sub_cmd=54, dest_type=3), fallback id when stem is "0"
        let (_cid2, ack2, url2) = runtime
            .send_chat_theme_with_upload_override(
                false,
                42,
                Some(("0.jpg", jpeg)),
                None,
                "Nền riêng",
                None,
                Some(&cfg_url),
            )
            .await
            .unwrap();
        assert_eq!(ack2.ret_code, 0);
        assert_eq!(url2, "https://photo-1.zdn.vn/theme_bg.jpg");
        assert_eq!(st.lock().unwrap().hits.load(Ordering::SeqCst), 2);

        // 3. Reset-to-default (no upload, id="0", backgroundUrl="")
        let (_cid3, ack3, url3) = runtime
            .send_chat_theme_with_upload_override(
                false,
                42,
                None,
                None,
                "Mặc định",
                None,
                Some(&cfg_url),
            )
            .await
            .unwrap();
        assert_eq!(ack3.ret_code, 0);
        assert!(url3.is_empty());
        assert_eq!(st.lock().unwrap().hits.load(Ordering::SeqCst), 2);

        // 4. Server rejection (ret_code != 0) returns Err(MobileError::Server { .. })
        let err = runtime
            .send_chat_theme_with_upload_override(
                true,
                9001,
                None,
                None,
                "Mặc định",
                None,
                Some(&cfg_url),
            )
            .await
            .unwrap_err();
        assert!(matches!(err, MobileError::Server { code: -1, .. }));

        tokio::time::timeout(Duration::from_secs(3), server_task)
            .await
            .unwrap()
            .unwrap();
        socket.close();
        runtime.pause().await;
    }

    #[test]
    fn chat_themes_catalog_params_and_parser() {
        let clamped = build_chat_themes_catalog_params(0, 200, -5);
        assert_eq!(clamped.len(), 12);
        assert_eq!(i32::from_le_bytes(clamped[0..4].try_into().unwrap()), 1);
        assert_eq!(i32::from_le_bytes(clamped[4..8].try_into().unwrap()), 100);
        assert_eq!(i32::from_le_bytes(clamped[8..12].try_into().unwrap()), 0);

        let exact = build_chat_themes_catalog_params(2, 30, 622);
        assert_eq!(i32::from_le_bytes(exact[0..4].try_into().unwrap()), 2);
        assert_eq!(i32::from_le_bytes(exact[4..8].try_into().unwrap()), 30);
        assert_eq!(i32::from_le_bytes(exact[8..12].try_into().unwrap()), 622);

        let err = parse_chat_themes_catalog_response(&json!({
            "error_code": -213,
            "error_message": "Tu choi"
        }))
        .unwrap_err();
        assert!(matches!(err, MobileError::Server { code: -213, .. }));

        let err_str = parse_chat_themes_catalog_response(&json!({
            "error_code": "500",
            "message": "Loi may chu"
        }))
        .unwrap_err();
        assert!(matches!(err_str, MobileError::Server { code: 500, .. }));

        let long_title = format!("  {}  ", "x".repeat(150));
        let inner_data = json!({
            "isLoadMore": "1",
            "expiredDuration": "999999",
            "listThemes": [
                {
                    "id": 622,
                    "title": long_title,
                    "data": json!({
                        "backgroundUrl": "https://res.zalocdn.com/bg_622.jpg",
                        "thumUrl": "https://res.zalocdn.com/thum_622.jpg",
                        "thumbUrl": "https://res.zalocdn.com/thumb_622.jpg",
                        "actionBarColor": "-16750337"
                    }).to_string()
                },
                {
                    "id": "622",
                    "title": "Duplicate",
                    "data": { "backgroundUrl": "https://res.zalocdn.com/dup.jpg" }
                },
                {
                    "id": "623",
                    "title": "Fallback thumb",
                    "data": {
                        "backgroundUrl": "https://res-zalo.zadn.vn/bg_623.jpg",
                        "thumUrl": "https://evil.com/bad.jpg"
                    }
                },
                {
                    "id": "624",
                    "title": "Bad host",
                    "data": { "backgroundUrl": "https://evil.com/bg.jpg" }
                },
                {
                    "id": "0",
                    "title": "Default skipped",
                    "data": { "backgroundUrl": "https://res.zalocdn.com/zero.jpg" }
                }
            ]
        })
        .to_string();

        let parsed = parse_chat_themes_catalog_response(&json!({
            "error_code": 0,
            "data": inner_data
        }))
        .unwrap();
        assert!(parsed.has_more);
        assert_eq!(parsed.next_last_id, "0");
        assert_eq!(parsed.expired_secs, 86_400);
        assert_eq!(parsed.items.len(), 2);
        assert_eq!(parsed.items[0].id, "622");
        assert_eq!(parsed.items[0].title, "x".repeat(128));
        assert_eq!(parsed.items[0].background_url, "https://res.zalocdn.com/bg_622.jpg");
        assert_eq!(parsed.items[0].thumb_url, "https://res.zalocdn.com/thum_622.jpg");
        assert_eq!(parsed.items[0].action_bar_color, -16_750_337);
        assert_eq!(parsed.items[1].id, "623");
        assert_eq!(parsed.items[1].thumb_url, "https://res-zalo.zadn.vn/bg_623.jpg");
        assert_eq!(parsed.items[1].action_bar_color, DEFAULT_CHAT_THEME_ACTION_BAR_COLOR);

        let fallback_page = parse_chat_themes_catalog_response(&json!({
            "error_code": 0,
            "data": {
                "hasMore": 1,
                "listThemes": [{
                    "id": "autumn-2",
                    "name": "Mùa thu",
                    "data": {
                        "bgUrl": "https://zinst-stc.zadn.vn/autumn.png"
                    }
                }]
            }
        }))
        .unwrap();
        assert!(fallback_page.has_more);
        assert_eq!(fallback_page.next_last_id, "autumn-2");
        assert_eq!(fallback_page.expired_secs, 3600);
        assert_eq!(fallback_page.items.len(), 1);
        assert_eq!(fallback_page.items[0].id, "autumn-2");
        assert_eq!(fallback_page.items[0].title, "Mùa thu");
        assert_eq!(fallback_page.items[0].background_url, "https://zinst-stc.zadn.vn/autumn.png");
        assert_eq!(fallback_page.items[0].thumb_url, "https://zinst-stc.zadn.vn/autumn.png");
        assert_eq!(fallback_page.items[0].action_bar_color, DEFAULT_CHAT_THEME_ACTION_BAR_COLOR);
    }

    #[tokio::test]
    async fn fetch_chat_themes_catalog_and_send_preset_direct() {
        use tokio::{io::{AsyncReadExt as _, AsyncWriteExt as _}, net::TcpListener};

        let srv_priv = [0x42_u8; 32];
        let srv_pub_b64 = STANDARD.encode(x25519::x25519_public_key(srv_priv));
        let key_set_id = "ks_preset_theme_1";
        let key_32 = [0x61_u8; 32];
        let key_b64 = STANDARD.encode(key_32);
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();

        let extract_param_json = |body: &[u8]| -> Value {
            assert_eq!(&body[..2], &54_i16.to_le_bytes());
            let prop_count = body[2];
            let mut pos = 3_usize;
            for _ in 0..prop_count {
                assert_eq!(body[pos], 5);
                let ref_len = i32::from_le_bytes(body[pos + 5..pos + 9].try_into().unwrap()) as usize;
                pos += 9 + ref_len;
            }
            for _ in 0..6 {
                assert_eq!(&body[pos..pos + 2], &0_i16.to_le_bytes());
                pos += 2;
            }
            let param_len = i16::from_le_bytes(body[pos..pos + 2].try_into().unwrap()) as usize;
            pos += 2;
            serde_json::from_slice(&body[pos..pos + param_len]).unwrap()
        };

        let recorded_cmds = Arc::new(Mutex::new(Vec::<(i16, i8, Vec<u8>)>::new()));
        let recorded_srv = Arc::clone(&recorded_cmds);

        let server_task = tokio::spawn(async move {
            let (mut sock, _) = listener.accept().await.unwrap();
            let mut buf = Vec::new();
            let mut tmp = [0_u8; 4096];

            loop {
                let n = sock.read(&mut tmp).await.unwrap();
                assert!(n > 0);
                buf.extend_from_slice(&tmp[..n]);
                if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                    buf.drain(..pos + 4);
                    break;
                }
            }
            while buf.len() < 4 {
                let n = sock.read(&mut tmp).await.unwrap();
                buf.extend_from_slice(&tmp[..n]);
            }
            let auth_len = u32::from_le_bytes([buf[0], buf[1], buf[2], buf[3]]) as usize;
            while buf.len() < auth_len {
                let n = sock.read(&mut tmp).await.unwrap();
                buf.extend_from_slice(&tmp[..n]);
            }
            let auth_wire: Vec<u8> = buf.drain(..auth_len).collect();
            let (ce_auth, _, _) = crypto::SocketCrypto::open_authen_frame(&auth_wire, srv_priv, |id| {
                if id == key_set_id { Some(key_32) } else { None }
            })
            .unwrap();
            let unpacked_auth = crypto::unpack_chat_element_frame(&ce_auth, constants::SOCKET_KEY_DATA).unwrap();
            let srv_crypto = crypto::SocketCrypto::new(key_set_id, &STANDARD.encode(key_32)).unwrap();
            let auth_ack_ce = crypto::pack_chat_element_frame(
                b"",
                777_101,
                3,
                3,
                1,
                5,
                unpacked_auth.seq_id,
                0,
                0,
                0,
                0,
                0,
                constants::CHAT_ELEMENT_VERSION,
                constants::SOCKET_KEY_DATA,
            );
            sock.write_all(b"HTTP/1.1 200 OK\r\nServer: Zalo\r\n\r\n").await.unwrap();
            sock.write_all(&srv_crypto.seal_data_frame(&auth_ack_ce).unwrap()).await.unwrap();

            for idx in 0..5_usize {
                while buf.len() < 4 {
                    let n = sock.read(&mut tmp).await.unwrap();
                    assert!(n > 0);
                    buf.extend_from_slice(&tmp[..n]);
                }
                let flen = u32::from_le_bytes([buf[0], buf[1], buf[2], buf[3]]) as usize;
                while buf.len() < flen {
                    let n = sock.read(&mut tmp).await.unwrap();
                    assert!(n > 0);
                    buf.extend_from_slice(&tmp[..n]);
                }
                let wire: Vec<u8> = buf.drain(..flen).collect();
                let ce = srv_crypto.open_data_frame(&wire).unwrap();
                let req = crypto::unpack_chat_element_frame(&ce, constants::SOCKET_KEY_DATA).unwrap();
                recorded_srv
                    .lock()
                    .unwrap()
                    .push((req.cmd, req.sub_cmd, req.decoded_body_data.clone()));

                let (resp_msg_type, resp_sub, resp_body) = match idx {
                    0 => {
                        assert_eq!((req.cmd, req.sub_cmd), (CMD_GET_LIST_CHAT_THEMES, SUB_CMD_GET_LIST_CHAT_THEMES));
                        assert_eq!(req.decoded_body_data, build_chat_themes_catalog_params(1, 30, 0));
                        let body = serde_json::to_vec(&json!({
                            "error_code": 0,
                            "data": {
                                "isLoadMore": 1,
                                "expiredDuration": 120,
                                "listThemes": [
                                    {"id": "10", "title": "Mot", "data": {"backgroundUrl": "https://res.zalocdn.com/10.jpg", "thumUrl": "https://res.zalocdn.com/10_t.jpg"}},
                                    {"id": "20", "title": "Hai", "data": {"backgroundUrl": "https://res.zalocdn.com/20.jpg"}}
                                ]
                            }
                        })).unwrap();
                        (3_i8, req.sub_cmd, body)
                    }
                    1 => {
                        assert_eq!((req.cmd, req.sub_cmd), (CMD_GET_LIST_CHAT_THEMES, SUB_CMD_GET_LIST_CHAT_THEMES));
                        assert_eq!(req.decoded_body_data, build_chat_themes_catalog_params(2, 30, 20));
                        let body = serde_json::to_vec(&json!({
                            "error_code": 0,
                            "data": {
                                "isLoadMore": 0,
                                "expiredDuration": 120,
                                "listThemes": [
                                    {"id": "20", "title": "Hai", "data": {"backgroundUrl": "https://res.zalocdn.com/20.jpg"}},
                                    {"id": "30", "title": "Ba", "data": {"backgroundUrl": "https://res.zalocdn.com/30.jpg"}}
                                ]
                            }
                        })).unwrap();
                        (3_i8, req.sub_cmd, body)
                    }
                    2 => {
                        assert_eq!((req.cmd, req.sub_cmd), (CMD_GET_LIST_CHAT_THEMES, SUB_CMD_GET_LIST_CHAT_THEMES));
                        assert_eq!(req.decoded_body_data, build_chat_themes_catalog_params(1, 30, 0));
                        let body = serde_json::to_vec(&json!({
                            "error_code": 0,
                            "data": {
                                "isLoadMore": 0,
                                "expiredDuration": 180,
                                "listThemes": [
                                    {"id": "622", "title": "general", "data": {"backgroundUrl": "https://res.zalocdn.com/622.jpg"}}
                                ]
                            }
                        })).unwrap();
                        (3_i8, req.sub_cmd, body)
                    }
                    3 => {
                        assert_eq!((req.cmd, req.sub_cmd, req.des_id, req.des_type), (113, 54, 42, 3));
                        let p = extract_param_json(&req.decoded_body_data);
                        assert_eq!(p, json!({
                            "id": "622",
                            "title": "general",
                            "data": {
                                "actionBarColor": i64::from(DEFAULT_CHAT_THEME_ACTION_BAR_COLOR),
                                "backgroundUrl": "https://res.zalocdn.com/622.jpg"
                            }
                        }));
                        (4_i8, 0_i8, Vec::new())
                    }
                    4 => {
                        assert_eq!((req.cmd, req.sub_cmd, req.des_id, req.des_type), (207, 54, 9001, 4));
                        let p = extract_param_json(&req.decoded_body_data);
                        assert_eq!(p, json!({
                            "id": "623",
                            "title": "Nhom",
                            "data": {
                                "actionBarColor": -16_750_337_i64,
                                "backgroundUrl": "https://res.zalocdn.com/623.jpg"
                            }
                        }));
                        (4_i8, 0_i8, Vec::new())
                    }
                    _ => unreachable!(),
                };
                let resp = crypto::pack_chat_element_frame(
                    &resp_body,
                    777_101,
                    3,
                    resp_msg_type,
                    req.cmd,
                    resp_sub,
                    req.seq_id,
                    0,
                    req.des_id,
                    req.des_type,
                    req.global_msg_id,
                    0,
                    constants::CHAT_ELEMENT_VERSION,
                    constants::SOCKET_KEY_DATA,
                );
                sock.write_all(&srv_crypto.seal_data_frame(&resp).unwrap()).await.unwrap();
            }
        });

        let root = crate::test_support::Fixture::new();
        let events = Arc::new(crate::events::EventHub::default());
        let runtime = MobileRuntime::new(
            root.0.clone(),
            root.0.join("proxy.json"),
            events,
            Some("777101".into()),
        );
        runtime.set_auto_reconcile_enabled(false);
        let session: MobileSession = serde_json::from_value(json!({
            "uid": 777_101,
            "session_key": "p-5E.777101.a1.MOCK",
            "crypt_key": [17,17,17,17,17,17,17,17,17,17,17,17,17,17,17,17],
            "zcid": "1_ABCDEF"
        }))
        .unwrap();
        let cfg = MobileSocketConfig {
            uid: 777_101,
            session_key: session.session_key.clone(),
            zcid: session.zcid.clone(),
            key_set_id: key_set_id.into(),
            key_set_value: key_b64,
            endpoints: vec![("127.0.0.1".into(), addr.port(), srv_pub_b64)],
            heartbeat_interval: Duration::from_secs(30),
            per_endpoint_timeout: Duration::from_secs(3),
            ..MobileSocketConfig::default()
        };
        let (socket, _push_rx) = MobileSocket::connect_with_chat(cfg, None).await.unwrap();
        let socket = Arc::new(socket);
        runtime.inner.core.lock().unwrap().file.session = Some(session);
        *runtime.inner.socket.lock().await = Some(ActiveSocket {
            session_gen: 0,
            zcid: String::new(),
            sock: Arc::clone(&socket),
        });

        // 1. Multi-page catalog fetch
        let first = runtime.fetch_chat_themes_catalog(false).await.unwrap();
        assert!(!first.cached);
        assert_eq!(first.expired_secs, 120);
        assert_eq!(
            first.items.iter().map(|i| i.id.as_str()).collect::<Vec<_>>(),
            vec!["10", "20", "30"]
        );
        assert_eq!(recorded_cmds.lock().unwrap().len(), 2);

        // 2. Cache hit (no extra socket roundtrip)
        let second = runtime.fetch_chat_themes_catalog(false).await.unwrap();
        assert!(second.cached);
        assert_eq!(second.items, first.items);
        assert_eq!(recorded_cmds.lock().unwrap().len(), 2);

        // 3. Force refresh
        let refreshed = runtime.fetch_chat_themes_catalog(true).await.unwrap();
        assert!(!refreshed.cached);
        assert_eq!(refreshed.expired_secs, 180);
        assert_eq!(refreshed.items.len(), 1);
        assert_eq!(refreshed.items[0].id, "622");
        assert_eq!(recorded_cmds.lock().unwrap().len(), 3);

        // 4. Invalid inputs rejected before socket
        assert!(matches!(
            runtime.send_chat_theme_preset(false, 42, "0", "Bad", "https://res.zalocdn.com/622.jpg", None).await,
            Err(MobileError::InvalidArgument(_))
        ));
        assert!(matches!(
            runtime.send_chat_theme_preset(false, 42, "622", "Bad", "https://evil.com/622.jpg", None).await,
            Err(MobileError::InvalidArgument(_))
        ));
        assert!(matches!(
            runtime.send_chat_theme_preset(false, 0, "622", "Bad", "https://res.zalocdn.com/622.jpg", None).await,
            Err(MobileError::InvalidArgument(_))
        ));

        // 5. Direct preset send 1-1 and group (0 HTTP upload calls)
        let (_cid1, ack1, url1) = runtime
            .send_chat_theme_preset(false, 42, "622", "general", "https://res.zalocdn.com/622.jpg", None)
            .await
            .unwrap();
        assert_eq!(ack1.ret_code, 0);
        assert_eq!(url1, "https://res.zalocdn.com/622.jpg");

        let (_cid2, ack2, url2) = runtime
            .send_chat_theme_preset(true, 9001, "623", "Nhom", "https://res.zalocdn.com/623.jpg", Some(-16_750_337))
            .await
            .unwrap();
        assert_eq!(ack2.ret_code, 0);
        assert_eq!(url2, "https://res.zalocdn.com/623.jpg");

        tokio::time::timeout(Duration::from_secs(3), server_task)
            .await
            .unwrap()
            .unwrap();
        socket.close();
        runtime.pause().await;
    }

    #[tokio::test]
    async fn ingest_handles_mobile_auto_delete_system_notices() {
        let dir = std::env::current_dir()
            .unwrap()
            .join(format!("target/mobile-chat-autodel-{}", crate::zalo::chat::new_client_id()));
        std::fs::create_dir_all(&dir).unwrap();
        let events = Arc::new(crate::events::EventHub::default());
        let hooks = crate::webhooks::Webhooks::open(&dir, &json!({}));
        let store = Arc::new(crate::store::Store::open(&dir, "100").unwrap());
        let ingress = crate::ingress::Ingress::new(store.clone(), events, hooks, "100".into());
        let session: MobileSession = serde_json::from_value(json!({
            "uid": 100,
            "session_key": "fake",
            "crypt_key": [17,17,17,17,17,17,17,17,17,17,17,17,17,17,17,17]
        }))
        .unwrap();

        let make_frame = |cmd: i16, payload: Value| -> ChatElementFrame {
            let raw_bytes = serde_json::to_vec(&payload).unwrap();
            let wire = crypto::pack_chat_element_frame(
                &raw_bytes,
                42,
                3,
                2,
                cmd,
                0,
                1,
                1,
                100,
                3,
                0,
                0,
                constants::CHAT_ELEMENT_VERSION,
                constants::SOCKET_KEY_DATA,
            );
            crypto::unpack_chat_element_frame(&wire, constants::SOCKET_KEY_DATA).unwrap()
        };

        let f_on = make_frame(
            101,
            json!({
                "id": 9101,
                "cliMsgId": 901,
                "fromU": 42,
                "to": 100,
                "ts": 1_730_538_800_000_i64,
                "msgType": 45,
                "msg": "Bạn đã đặt thời gian tự xóa tin nhắn là 1 ngày"
            }),
        );
        let out_on = ingest_frame(&ingress, &session, &f_on).await.unwrap();
        assert_eq!(out_on.saved_count, 1);

        let f_off = make_frame(
            101,
            json!({
                "id": 9102,
                "cliMsgId": 902,
                "fromU": 42,
                "to": 100,
                "ts": 1_730_538_801_000_i64,
                "msgType": "nf4",
                "msg": "Bạn đã tắt tin nhắn tự xóa"
            }),
        );
        let out_off = ingest_frame(&ingress, &session, &f_off).await.unwrap();
        assert_eq!(out_off.saved_count, 1);

        let (hist, _) = store.history("user", "42", 10, 0, None).unwrap();
        let m_on = hist.iter().find(|m| m["id"] == "9101").unwrap();
        assert_eq!(m_on["kind"], "system");
        assert_eq!(m_on["auto_delete_notice"], json!({"state": "on", "source": "zalo"}));

        let m_off = hist.iter().find(|m| m["id"] == "9102").unwrap();
        assert_eq!(m_off["kind"], "system");
        assert_eq!(m_off["auto_delete_notice"], json!({"state": "off", "source": "zalo"}));

        drop(ingress);
        drop(store);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn normalize_my_cloud_history_items_handles_cloud_types_and_skips_errors() {
        let session: MobileSession = serde_json::from_value(json!({
            "uid": 100,
            "session_key": "fake",
            "send_to_me_id": 23683521,
            "crypt_key": [17,17,17,17,17,17,17,17,17,17,17,17,17,17,17,17]
        }))
        .unwrap();
        let iv: [u8; 16] = [0x42_u8; 16];
        let enc_text = STANDARD.encode(
            aes_cbc_encrypt(&session.crypt_key, &iv, b"Ghi chu ma hoa").unwrap(),
        );
        let iv_b64 = STANDARD.encode(iv);

        let raw_items = vec![
            json!({
                "text": {
                    "type": "chat.text",
                    "data": {
                        "globalMsgId": 5005,
                        "cliMsgId": 105,
                        "fromU": 100,
                        "ts": 1_730_538_900_000_i64,
                        "mcrypt": 1,
                        "iv": iv_b64,
                        "msg": enc_text,
                        "ttl": 60000
                    }
                }
            }),
            json!({
                "id": 5003,
                "cliMsgId": 103,
                "fromU": 23683521,
                "ts": 1_730_538_899_000_i64,
                "msgType": "chat.file",
                "attach": { "fileName": "bao-cao.pdf", "title": "Bao cao" }
            }),
            json!({
                "id": 5002,
                "cliMsgId": 102,
                "fromU": 100,
                "ts": 1_730_538_898_000_i64,
                "msgType": "chat.webcontent.v2",
                "attach": { "title": "Bai viet", "href": "https://example.com" },
                "paramsExt": { "tag": "cloud" }
            }),
            json!({
                "id": 5001,
                "cliMsgId": 101,
                "fromU": 100,
                "msgType": "webchat",
                "mcrypt": 1,
                "iv": "bad-iv",
                "msg": "not-valid-cipher"
            }),
            json!({
                "id": 5000,
                "cliMsgId": 100,
                "msgType": "chat.undo",
                "attach": { "globalMsgId": "5005" }
            }),
            json!({
                "id": 4999,
                "cliMsgId": 99,
                "msgType": "chat.reaction",
                "content": { "rIcon": ":-h", "rMsg": [] }
            }),
            json!({
                "id": 0,
                "msgType": "webchat",
                "msg": "invalid id"
            }),
        ];

        let (msgs, oldest) =
            normalize_my_cloud_history_items(&raw_items, &session, "own-700", "cloud-pc-1", None);
        assert_eq!(msgs.len(), 3);
        assert_eq!(oldest, Some((101_i64, 5001_i64)));

        assert_eq!(msgs[0]["msgId"], "5005");
        assert_eq!(msgs[0]["globalMsgId"], "5005");
        assert_eq!(msgs[0]["uidFrom"], "own-700");
        assert_eq!(msgs[0]["idTo"], "cloud-pc-1");
        assert_eq!(msgs[0]["content"], "Ghi chu ma hoa");
        assert_eq!(msgs[0]["ttl"], 60000);

        assert_eq!(msgs[1]["msgId"], "5003");
        assert_eq!(msgs[1]["uidFrom"], "cloud-pc-1");
        assert_eq!(msgs[1]["idTo"], "own-700");
        assert_eq!(msgs[1]["msgType"], "chat.file");
        assert_eq!(msgs[1]["content"]["fileName"], "bao-cao.pdf");

        assert_eq!(msgs[2]["msgId"], "5002");
        assert_eq!(msgs[2]["msgType"], "chat.webcontent.v2");
        assert_eq!(msgs[2]["paramsExt"], json!({ "tag": "cloud" }));
    }

    #[tokio::test]
    async fn ingest_frame_routes_self_dest_to_send_to_me_and_sets_global_msg_id() {
        let root = crate::test_support::Fixture::new();
        let events = Arc::new(crate::events::EventHub::default());
        let hooks = crate::webhooks::Webhooks::open(&root.0, &json!({}));
        let store = Arc::new(crate::store::Store::open(&root.0, "100").unwrap());
        let ingress = crate::ingress::Ingress::new(store.clone(), events, hooks, "100".into());
        let session: MobileSession = serde_json::from_value(json!({
            "uid": 100,
            "session_key": "fake",
            "send_to_me_id": 23683521,
            "crypt_key": [17,17,17,17,17,17,17,17,17,17,17,17,17,17,17,17]
        }))
        .unwrap();

        let payload = json!({
            "id": 9201,
            "cliMsgId": 921,
            "fromU": 100,
            "to": 100,
            "ts": 1_730_538_910_000_i64,
            "msgType": "webchat",
            "msg": "Ghi chu tren may chu"
        });
        let raw_bytes = serde_json::to_vec(&payload).unwrap();
        let wire = crypto::pack_chat_element_frame(
            &raw_bytes,
            100,
            3,
            2,
            101,
            0,
            1,
            1,
            100,
            3,
            0,
            0,
            constants::CHAT_ELEMENT_VERSION,
            constants::SOCKET_KEY_DATA,
        );
        let frame = crypto::unpack_chat_element_frame(&wire, constants::SOCKET_KEY_DATA).unwrap();
        let out = ingest_frame(&ingress, &session, &frame).await.unwrap();
        assert_eq!(out.saved_count, 1);

        let (hist, _) = store.history("user", "23683521", 10, 0, None).unwrap();
        let saved = hist.iter().find(|m| m["id"] == "9201").unwrap();
        assert_eq!(saved["global_msg_id"], "9201");
        assert_eq!(saved["text"], "Ghi chu tren may chu");
    }

    #[test]
    fn clear_chat_theme_catalog_cache_for_uid_only_drops_that_uid() {
        let entry = CachedChatThemeCatalog {
            items: Vec::new(),
            expired_secs: 60,
            expires_at: std::time::Instant::now() + Duration::from_secs(60),
        };
        {
            let mut guard = CHAT_THEME_CATALOG_CACHE
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            guard.insert("990001:1".to_owned(), entry.clone());
            guard.insert("990002:1".to_owned(), entry);
        }

        clear_chat_theme_catalog_cache_for_uid(990001);

        let mut guard = CHAT_THEME_CATALOG_CACHE
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        assert!(guard.get_cloned("990001:1").is_none());
        assert!(guard.get_cloned("990002:1").is_some());
        guard.remove("990002:1");
    }

    #[tokio::test]
    async fn ingest_frame_preserves_text_extra_fields_for_1to1_and_group() {
        let root = crate::test_support::Fixture::new();
        let events = Arc::new(crate::events::EventHub::default());
        let hooks = crate::webhooks::Webhooks::open(&root.0, &json!({}));
        let store = Arc::new(crate::store::Store::open(&root.0, "100").unwrap());
        let ingress = crate::ingress::Ingress::new(store.clone(), events, hooks, "100".into());
        let session: MobileSession = serde_json::from_value(json!({
            "uid": 100,
            "session_key": "fake",
            "send_to_me_id": 23683521,
            "crypt_key": [17,17,17,17,17,17,17,17,17,17,17,17,17,17,17,17]
        }))
        .unwrap();

        let property_ext = json!({"styles": [{"start": 0, "len": 4, "st": "b"}], "ver": 0});
        let params_ext = json!({"count": 1});
        let extra_data = json!({"k": "v"});

        // 1. 1-1 webchat frame
        let dm_payload = json!({
            "id": 9202,
            "cliMsgId": 922,
            "fromU": 42,
            "to": 100,
            "ts": 1_730_538_920_000_i64,
            "msgType": "webchat",
            "msg": "Chao ban",
            "propertyExt": property_ext,
            "paramsExt": params_ext,
            "extraData": extra_data,
            "cliMsgType": 1,
            "mt": 1,
            "action": "chat.text"
        });
        let dm_bytes = serde_json::to_vec(&dm_payload).unwrap();
        let dm_wire = crypto::pack_chat_element_frame(
            &dm_bytes,
            42,
            3,
            2,
            101,
            0,
            1,
            1,
            100,
            3,
            0,
            0,
            constants::CHAT_ELEMENT_VERSION,
            constants::SOCKET_KEY_DATA,
        );
        let dm_frame =
            crypto::unpack_chat_element_frame(&dm_wire, constants::SOCKET_KEY_DATA).unwrap();
        let dm_out = ingest_frame(&ingress, &session, &dm_frame).await.unwrap();
        assert_eq!(dm_out.saved_count, 1);

        let (dm_hist, _) = store.history("user", "42", 10, 0, None).unwrap();
        let dm_saved = dm_hist.iter().find(|m| m["id"] == "9202").unwrap();
        assert_eq!(dm_saved["raw"]["propertyExt"], property_ext);
        assert_eq!(dm_saved["raw"]["paramsExt"], params_ext);
        assert_eq!(dm_saved["raw"]["extraData"], extra_data);
        assert_eq!(dm_saved["raw"]["cliMsgType"], json!(1));
        assert_eq!(dm_saved["raw"]["mt"], json!(1));
        assert_eq!(dm_saved["raw"]["action"], json!("chat.text"));

        // 2. Group webchat frame
        let grp_payload = json!({
            "id": 9203,
            "cliMsgId": 923,
            "fromU": 42,
            "to": 9001,
            "gId": 9001,
            "ts": 1_730_538_930_000_i64,
            "msgType": "webchat",
            "msg": "Chao nhom",
            "propertyExt": property_ext,
            "paramsExt": params_ext,
            "extraData": extra_data,
            "cliMsgType": 1,
            "mt": 1,
            "action": "chat.text"
        });
        let grp_bytes = serde_json::to_vec(&grp_payload).unwrap();
        let grp_wire = crypto::pack_chat_element_frame(
            &grp_bytes,
            42,
            3,
            2,
            201,
            0,
            2,
            1,
            9001,
            4,
            0,
            0,
            constants::CHAT_ELEMENT_VERSION,
            constants::SOCKET_KEY_DATA,
        );
        let grp_frame =
            crypto::unpack_chat_element_frame(&grp_wire, constants::SOCKET_KEY_DATA).unwrap();
        let grp_out = ingest_frame(&ingress, &session, &grp_frame).await.unwrap();
        assert_eq!(grp_out.saved_count, 1);

        let (grp_hist, _) = store.history("group", "9001", 10, 0, None).unwrap();
        let grp_saved = grp_hist.iter().find(|m| m["id"] == "9203").unwrap();
        assert_eq!(grp_saved["raw"]["propertyExt"], property_ext);
        assert_eq!(grp_saved["raw"]["paramsExt"], params_ext);
        assert_eq!(grp_saved["raw"]["extraData"], extra_data);
        assert_eq!(grp_saved["raw"]["cliMsgType"], json!(1));
        assert_eq!(grp_saved["raw"]["mt"], json!(1));
        assert_eq!(grp_saved["raw"]["action"], json!("chat.text"));
    }

    #[tokio::test]
    async fn location_bubble_round_trip_and_ingest() {
        let dir = std::env::temp_dir().join(format!(
            "ralo-loc-rt-{}",
            crate::zalo::chat::new_client_id()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let events = Arc::new(crate::events::EventHub::default());
        let hooks = crate::webhooks::Webhooks::open(&dir, &json!({}));
        let store = Arc::new(crate::store::Store::open(&dir, "100").unwrap());
        let ingress = crate::ingress::Ingress::new(store.clone(), events, hooks, "100".into());
        let session: MobileSession = serde_json::from_value(json!({
            "uid": 100,
            "session_key": "fake",
            "crypt_key": [17,17,17,17,17,17,17,17,17,17,17,17,17,17,17,17]
        }))
        .unwrap();

        let body = build_location_bubble_body(
            true,
            123_456,
            "0123456789abcdef0123456789abcdef",
            10.772,
            106.698,
            "Ben Thanh",
            "Quan 1, TP HCM",
            "",
            86_400_000_u64,
        )
        .unwrap();
        let decoded = parse_location_bubble_body(&body).unwrap();
        assert_eq!(decoded["sub_cmd"], 43);
        assert_eq!(decoded["ttl_ms"], 86_400_000);
        assert_eq!(decoded["title"], "Ben Thanh");
        assert_eq!(decoded["desc"], "Quan 1, TP HCM");
        assert_eq!(decoded["action"], "chat.location.new");
        assert_eq!(decoded["params"]["lat"], 10.772);
        assert_eq!(decoded["params"]["lon"], 106.698);
        assert_eq!(decoded["params"]["locationName"], "Ben Thanh");
        assert_eq!(decoded["params"]["address"], "Quan 1, TP HCM");

        let payload = json!({
            "id": 9301,
            "cliMsgId": 931,
            "fromU": 42,
            "to": 100,
            "ts": 1_730_538_920_000_i64,
            "msgType": "chat.location.new",
            "params": decoded["params"].clone(),
        });
        let raw_bytes = serde_json::to_vec(&payload).unwrap();
        let wire = crypto::pack_chat_element_frame(
            &raw_bytes,
            42,
            3,
            2,
            101,
            0,
            1,
            1,
            100,
            3,
            0,
            0,
            constants::CHAT_ELEMENT_VERSION,
            constants::SOCKET_KEY_DATA,
        );
        let frame = crypto::unpack_chat_element_frame(&wire, constants::SOCKET_KEY_DATA).unwrap();
        let out = ingest_frame(&ingress, &session, &frame).await.unwrap();
        assert_eq!(out.saved_count, 1);

        let (hist, _) = store.history("user", "42", 10, 0, None).unwrap();
        let saved = hist.iter().find(|m| m["id"] == "9301").unwrap();
        assert_eq!(saved["raw"]["content"]["params"]["lat"], 10.772);
        assert_eq!(saved["raw"]["content"]["params"]["lon"], 106.698);
        assert_eq!(saved["raw"]["content"]["params"]["locationName"], "Ben Thanh");

        drop(ingress);
        drop(store);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn location_bubble_rejects_invalid_coords() {
        for (lat, lon) in [
            (f64::NAN, 106.0),
            (10.0, f64::NAN),
            (f64::INFINITY, 106.0),
            (10.0, f64::INFINITY),
            (90.1, 106.0),
            (-90.1, 106.0),
            (10.0, 180.1),
            (10.0, -180.1),
        ] {
            assert!(build_location_bubble_body(true, 1, "", lat, lon, "", "", "", 0).is_err());
        }
    }

    #[test]
    fn location_bubble_rejects_escaped_params_exceeding_16384_bytes() {
        let overflow_desc = format!("a{}b", "\u{0001}".repeat(4_094));
        assert_eq!(overflow_desc.len(), 4_096);
        assert!(
            build_location_bubble_body(true, 1, "", 10.772, 106.698, "T", &overflow_desc, "", 0)
                .is_err()
        );
        let ok_desc = format!("a{}b", "\u{0001}".repeat(2_000));
        let body =
            build_location_bubble_body(true, 1, "", 10.772, 106.698, "T", &ok_desc, "", 0)
                .unwrap();
        let decoded = parse_location_bubble_body(&body).unwrap();
        assert_eq!(decoded["params"]["address"], ok_desc);
    }
}
