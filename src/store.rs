//! Schema và khóa chống trùng tương thích message_store.py (Python).
use std::{collections::{HashMap, HashSet}, fs::{self, OpenOptions}, path::{Path, PathBuf}, sync::{Arc, Mutex}, time::{Duration, Instant}};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use crate::{auth, zalo::{contacts::{ContactBook, ContactMeta, PLACEHOLDER_GROUP_MEMBER, classify_contact_meta, is_placeholder_name, is_valid_display_name, placeholder_for}, cursor::text}};

const SCHEMA: &str = "CREATE TABLE IF NOT EXISTS meta (key TEXT PRIMARY KEY, value TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS messages (
 thread_type TEXT NOT NULL, thread_id TEXT NOT NULL, dedup_key TEXT NOT NULL,
 sender_id TEXT NOT NULL DEFAULT '', msg_id TEXT NOT NULL DEFAULT '', global_msg_id TEXT NOT NULL DEFAULT '',
 msg_type TEXT NOT NULL DEFAULT '', content TEXT NOT NULL DEFAULT '', ts REAL NOT NULL DEFAULT 0,
 raw_json TEXT NOT NULL DEFAULT '{}', PRIMARY KEY (thread_type, thread_id, dedup_key));
CREATE INDEX IF NOT EXISTS idx_messages_thread_ts ON messages (thread_type, thread_id, ts DESC);
CREATE INDEX IF NOT EXISTS idx_messages_thread_msgid ON messages (thread_type, thread_id, msg_id) WHERE msg_id <> '';
CREATE INDEX IF NOT EXISTS idx_messages_thread_gmsgid ON messages (thread_type, thread_id, global_msg_id) WHERE global_msg_id <> '';
CREATE TABLE IF NOT EXISTS reads (thread_type TEXT NOT NULL, thread_id TEXT NOT NULL, ts REAL NOT NULL DEFAULT 0,
 PRIMARY KEY (thread_type, thread_id));
CREATE TABLE IF NOT EXISTS left_groups (thread_id TEXT PRIMARY KEY, left_at REAL NOT NULL DEFAULT 0);
CREATE TABLE IF NOT EXISTS notifications (id TEXT PRIMARY KEY, kind TEXT NOT NULL, title TEXT NOT NULL DEFAULT '', body TEXT NOT NULL DEFAULT '', thread_type TEXT NOT NULL DEFAULT '', thread_id TEXT NOT NULL DEFAULT '', msg_id TEXT NOT NULL DEFAULT '', ts REAL NOT NULL DEFAULT 0, read_at REAL NOT NULL DEFAULT 0);
CREATE INDEX IF NOT EXISTS idx_notifications_ts ON notifications (ts DESC);";

/// Chống lưu trùng theo client id (cliMsgId) — đo 06/12: bản quét cả thread bằng json_extract mất ~35 ms/tin ở 10k hàng,
/// ~183 ms ở 50k (giữ khóa conn). Nhánh msg_id dùng idx_messages_thread_msgid; nhánh client id chỉ xét các hàng trong
/// ±600 s quanh ts của tin (?6, giây) để đi theo idx_messages_thread_ts. ts<=0 (tin thiếu giờ) thì xét 500 hàng mới nhất của thread.
const CLIENT_ID_DEDUP_SQL: &str = "SELECT dedup_key FROM messages WHERE thread_type=?1 AND thread_id=?2 AND msg_id=?3 AND msg_id<>'' AND (global_msg_id='' OR ?4='' OR sender_id=?5) \
UNION ALL SELECT dedup_key FROM messages WHERE thread_type=?1 AND thread_id=?2 AND ?5<>'' AND sender_id=?5 \
AND ts BETWEEN (CASE WHEN ?6>0 THEN ?6-600.0 ELSE (SELECT COALESCE(MIN(ts),0.0) FROM (SELECT ts FROM messages WHERE thread_type=?1 AND thread_id=?2 ORDER BY ts DESC LIMIT 500)) END) \
AND (CASE WHEN ?6>0 THEN ?6+600.0 ELSE 1e300 END) \
AND (CAST(json_extract(raw_json,'$.client_id') AS TEXT)=?3 OR CAST(json_extract(raw_json,'$.raw.cliMsgId') AS TEXT)=?3 OR CAST(json_extract(raw_json,'$.raw.cliMsgID') AS TEXT)=?3) LIMIT 1";

const MAX_MESSAGE: usize = 256 * 1024;
/// Số dòng mỗi lô khi quét tìm lịch sử (pha 1: chỉ đọc `content`) và khi nạp `raw_json` của tin khớp (pha 2).
const SEARCH_SCAN_BATCH: usize = 1000;
const SEARCH_FETCH_BATCH: usize = 100;

pub fn first(value: &Value, keys: &[&str]) -> String {
    keys.iter().map(|key| text(&value[key])).find(|v| !v.is_empty() && v != "0").unwrap_or_default()
}

fn first_text(value: &Value, keys: &[&str]) -> String {
    keys.iter().map(|key| text(&value[key])).find(|v| !v.is_empty()).unwrap_or_default()
}

/// Chuẩn hoá chuỗi để tìm kiếm: tách dấu tổ hợp (NFD), bỏ dấu, đ→d, chữ thường.
/// Cùng quy tắc với `plain()` ở `static/zalo/app.js` để tìm trong chat và tìm
/// toàn cục cho cùng một kết quả với cùng một từ khoá.
pub fn fold_search_text(s: &str) -> String {
    use unicode_normalization::UnicodeNormalization;
    let folded = s.nfd()
        .filter(|c| !('\u{0300}'..='\u{036f}').contains(c))
        .collect::<String>()
        .replace('đ', "d")
        .replace('Đ', "d")
        .to_lowercase();
    // Gấp giống plain() ở webui: gom khoảng trắng thừa để "ha  noi" vẫn khớp "Hà Nội".
    folded.split_whitespace().collect::<Vec<_>>().join(" ")
}

pub fn dedup_key(message: &Value) -> String {
    let id = first(&message["raw"], &["msgId","msgID","cliMsgId","cliMsgID"]);
    let id = if id.is_empty() { first(message, &["id","client_id"]) } else { id };
    let sender = text(&message["sender_id"]);
    if !id.is_empty() { format!("id:{id}:{sender}") } else {
        let time = if message["time"].as_f64().unwrap_or(0.0) == 0.0 { String::new() } else { text(&message["time"]) };
        format!("ct:{sender}:{time}:{}", text(&message["text"]))
    }
}

fn utc_date_ymd(unix_secs: u64) -> String {
    let days: i64 = (unix_secs / 86_400u64) as i64;
    let z: i64 = days + 719_468i64;
    let era: i64 = if z >= 0i64 { z } else { z - 146_096i64 } / 146_097i64;
    let doe: u64 = (z - era * 146_097i64) as u64;
    let yoe: u64 = (doe - doe / 1_460u64 + doe / 36_524u64 - doe / 146_096u64) / 365u64;
    let y: i64 = (yoe as i64) + era * 400i64;
    let doy: u64 = doe - (365u64 * yoe + yoe / 4u64 - yoe / 100u64);
    let mp: u64 = (5u64 * doy + 2u64) / 153u64;
    let d: u64 = doy - (153u64 * mp + 2u64) / 5u64 + 1u64;
    let m: u64 = if mp < 10u64 { mp + 3u64 } else { mp - 9u64 };
    let year: i64 = y + if m <= 2u64 { 1i64 } else { 0i64 };
    format!("{year:04}-{m:02}-{d:02}")
}

fn is_placeholder_sender_name(s: &str) -> bool {
    matches!(s.trim(), "" | "Thành viên nhóm" | "Người lạ")
}

pub(crate) fn is_phone_local_media_ref(s: &str) -> bool {
    let t = s.trim();
    let starts_ascii = |prefix: &str| {
        t.get(..prefix.len())
            .is_some_and(|p| p.eq_ignore_ascii_case(prefix))
    };
    if starts_ascii("content://") || starts_ascii("file://") {
        return true;
    }
    const ANDROID_PREFIXES: [&str; 5] = [
        "/storage/",
        "/sdcard/",
        "/mnt/sdcard/",
        "/data/user/",
        "/data/data/",
    ];
    ANDROID_PREFIXES.iter().any(|p| t.starts_with(p))
}

fn is_placeholder_media_text(s: &str) -> bool {
    let t = s.trim();
    if t.is_empty() || t == "sendBubbleMessage" || is_phone_local_media_ref(t) {
        return true;
    }
    const PREFIXES: [&str; 6] = [
        "[Hình ảnh]",
        "[Video]",
        "[Tập tin]",
        "[Tin nhắn thoại]",
        "[Liên kết]",
        "[Sticker]",
    ];
    PREFIXES.iter().any(|p| {
        t.strip_prefix(p)
            .is_some_and(|rest| rest.is_empty() || rest.starts_with(' '))
    })
}

fn is_missing_or_empty(v: Option<&Value>) -> bool {
    match v {
        None | Some(Value::Null) => true,
        Some(Value::String(s)) => s.is_empty(),
        _ => false,
    }
}

fn merge_missing_keys(
    old_obj: &mut serde_json::Map<String, Value>,
    new_obj: &serde_json::Map<String, Value>,
    keys: Option<&[&str]>,
) -> bool {
    let mut changed = false;
    match keys {
        Some(list) => {
            for &k in list {
                if let Some(nv) = new_obj.get(k)
                    && !is_missing_or_empty(Some(nv))
                    && is_missing_or_empty(old_obj.get(k))
                {
                    old_obj.insert(k.to_string(), nv.clone());
                    changed = true;
                }
            }
        }
        None => {
            for (k, nv) in new_obj {
                if !is_missing_or_empty(Some(nv)) && is_missing_or_empty(old_obj.get(k)) {
                    old_obj.insert(k.clone(), nv.clone());
                    changed = true;
                }
            }
        }
    }
    changed
}

fn message_richness(v: &Value, sender_id: &str, own_uid: &str, own_uin: Option<&str>, raw_len: usize) -> (u32, usize) {
    let mut score: u32 = 0;
    if v["recalled"] == true {
        score += 120;
    }
    if !text(&v["file_url"]).is_empty() || !text(&v["raw"]["content"]["href"]).is_empty() {
        score += 100;
    }
    if !text(&v["thumb_url"]).is_empty() || !text(&v["raw"]["content"]["thumb"]).is_empty() {
        score += 40;
    }
    let has_sticker_field = v.get("sticker").is_some_and(|st| {
        st.is_object() && !first(st, &["id", "stickerId", "sticker_id"]).is_empty()
    });
    let has_sticker_meta = has_sticker_field
        || (first(&v["raw"], &["msgType", "type"]) == "chat.sticker"
            && crate::ingress::sticker_info("chat.sticker", &v["raw"]["content"]).is_some());
    if has_sticker_meta {
        score += 60;
    }
    if has_sticker_field {
        score += 10;
    }
    if v["raw"]["content"].is_object() {
        score += 30;
    }
    if !v["raw"]["extraData"].is_null() || !v["raw"]["actionId"].is_null() || !v["raw"]["cmd"].is_null() {
        score += 20;
    }
    if v["mentions"].as_array().is_some_and(|a| !a.is_empty()) {
        score += 25;
    }
    if v["reply_to"].is_object() || v["raw"]["quote"].is_object() {
        score += 20;
    }
    if !v["file_size"].is_null() {
        score += 5;
    }
    if v["call_record"].is_object() || v["theme"].is_object() || !text(&v["poll_id"]).is_empty() {
        score += 15;
    }
    if v["ttl"].as_i64().is_some_and(|t| t > 0) {
        score += 5;
    }
    if sender_id == own_uid {
        score += 15;
    }
    if own_uin.is_none_or(|u| sender_id != u) {
        score += 10;
    }
    let txt = v["text"].as_str().unwrap_or("").trim();
    if !txt.is_empty()
        && !matches!(
            txt,
            "[Sticker]" | "[Hình ảnh]" | "[Video]" | "[Tin nhắn thoại]" | "[Liên kết]" | "[Tập tin]"
        )
    {
        score += 10;
    }
    (score, raw_len)
}

fn has_enrichable_fields(message: &Value) -> bool {
    let has_str = |k: &str| message.get(k).and_then(Value::as_str).is_some_and(|s| !s.is_empty());
    let has_obj = |k: &str| message.get(k).is_some_and(Value::is_object);
    let has_non_null = |k: &str| message.get(k).is_some_and(|v| !v.is_null());
    let raw = message.get("raw");
    let new_content = raw.and_then(|r| r.get("content")).filter(|v| !v.is_null());
    let incoming_is_sticker = first(&message["raw"], &["msgType", "type"]) == "chat.sticker"
        || message["kind"].as_str() == Some("sticker");
    let new_content_rich = new_content.is_some_and(|c| {
        c.is_object() || (incoming_is_sticker && crate::ingress::sticker_info("chat.sticker", c).is_some())
    });
    has_str("file_url")
        || has_str("thumb_url")
        || message["e2ee"] == true
        || has_obj("sticker")
        || message.get("mentions").and_then(Value::as_array).is_some_and(|a| !a.is_empty())
        || has_obj("reply_to")
        || raw.and_then(|r| r.get("quote")).is_some_and(Value::is_object)
        || raw.and_then(|r| r.get("extraData")).is_some_and(|v| !v.is_null())
        || raw.and_then(|r| r.get("propertyExt")).is_some_and(|v| !v.is_null())
        || new_content_rich
        || has_str("file_name")
        || has_non_null("file_size")
        || has_str("file_ext")
        || has_non_null("file_checksum")
        || has_non_null("f_type")
        || has_obj("call_record")
        || has_str("poll_id")
        || has_obj("theme")
        || message.get("ttl").and_then(Value::as_i64).is_some_and(|t| t > 0)
        || (message["kind"].as_str().is_some_and(|k| k != "text")
            && message
                .get("sender_name")
                .and_then(Value::as_str)
                .is_some_and(|s| !is_placeholder_sender_name(s)))
}

fn merge_duplicate_message(old_json: &mut Value, message: &Value) -> bool {
    if old_json["recalled"] == true {
        return false;
    }
    let has_file_url = message.get("file_url").and_then(Value::as_str).is_some_and(|s| !s.is_empty());
    let has_thumb_url = message.get("thumb_url").and_then(Value::as_str).is_some_and(|s| !s.is_empty());
    let has_sticker = message.get("sticker").is_some_and(Value::is_object);
    let new_content = message.get("raw").and_then(|r| r.get("content")).filter(|v| !v.is_null());
    let new_extra = message.get("raw").and_then(|r| r.get("extraData")).filter(|v| !v.is_null() && v.as_str() != Some(""));
    let new_prop = message.get("raw").and_then(|r| r.get("propertyExt")).filter(|v| !v.is_null() && v.as_str() != Some(""));
    let mut changed = false;
    let old_has_media_url = !text(&old_json["file_url"]).is_empty() || !text(&old_json["thumb_url"]).is_empty();
    let mut got_media_url = false;
    if has_file_url && old_json.get("file_url").and_then(Value::as_str).unwrap_or("").is_empty() {
        old_json["file_url"] = message["file_url"].clone();
        changed = true;
        got_media_url = true;
    }
    if has_thumb_url && old_json.get("thumb_url").and_then(Value::as_str).unwrap_or("").is_empty() {
        old_json["thumb_url"] = message["thumb_url"].clone();
        changed = true;
        got_media_url = true;
    }
    if got_media_url && let Some(obj) = old_json.as_object_mut() {
        obj.remove("local_only");
        obj.remove("e2ee");
    }
    if !old_has_media_url && !got_media_url && message["e2ee"] == true {
        if old_json["e2ee"] != true {
            old_json["e2ee"] = json!(true);
            changed = true;
        }
        if let Some(obj) = old_json.as_object_mut()
            && obj.remove("local_only").is_some()
        {
            changed = true;
        }
        let old_txt = text(&old_json["text"]);
        let new_txt = text(&message["text"]);
        if is_placeholder_media_text(&old_txt) && !new_txt.is_empty() {
            old_json["text"] = message["text"].clone();
            changed = true;
        }
    }

    let old_fn = text(&old_json["file_name"]);
    let new_fn = text(&message["file_name"]);
    if !new_fn.is_empty()
        && !is_phone_local_media_ref(&new_fn)
        && (old_fn.is_empty() || is_phone_local_media_ref(&old_fn))
    {
        old_json["file_name"] = json!(new_fn);
        changed = true;
    } else if got_media_url && is_phone_local_media_ref(&old_fn) {
        old_json["file_name"] = json!("");
        changed = true;
    }
    let new_ext = text(&message["file_ext"]);
    if !new_ext.is_empty() && text(&old_json["file_ext"]).is_empty() {
        old_json["file_ext"] = json!(new_ext);
        changed = true;
    }
    for key in ["file_size", "file_checksum", "f_type"] {
        if let Some(v) = message.get(key).filter(|v| !v.is_null() && v.as_str() != Some(""))
            && old_json.get(key).is_none_or(|o| o.is_null() || o.as_str() == Some(""))
        {
            old_json[key] = v.clone();
            changed = true;
        }
    }

    if let Some(new_mentions) = message.get("mentions").filter(|v| v.as_array().is_some_and(|a| !a.is_empty()))
        && old_json.get("mentions").and_then(Value::as_array).is_none_or(Vec::is_empty)
    {
        old_json["mentions"] = new_mentions.clone();
        changed = true;
    }

    if old_json.get("reply_to").is_none_or(Value::is_null) {
        if message.get("reply_to").is_some_and(Value::is_object) {
            old_json["reply_to"] = message["reply_to"].clone();
            changed = true;
        }
    } else if let Some(new_rt) = message.get("reply_to").and_then(Value::as_object)
        && let Some(old_rt) = old_json.get_mut("reply_to").and_then(Value::as_object_mut)
    {
        const REPLY_KEYS: [&str; 9] = [
            "owner",
            "text",
            "global_msg_id",
            "client_id",
            "thumb",
            "attach_kind",
            "attach_name",
            "sticker_id",
            "sticker_cat_id",
        ];
        if merge_missing_keys(old_rt, new_rt, Some(&REPLY_KEYS)) {
            changed = true;
        }
    }

    let new_gmid = first(message, &["global_msg_id"]);
    if !new_gmid.is_empty() && first(old_json, &["global_msg_id"]).is_empty() {
        old_json["global_msg_id"] = json!(new_gmid);
        changed = true;
    }
    let new_cid = first(message, &["client_id"]);
    if !new_cid.is_empty() && first(old_json, &["client_id"]).is_empty() {
        old_json["client_id"] = json!(new_cid);
        changed = true;
    }

    if let Some(raw_obj) = old_json.get_mut("raw").and_then(Value::as_object_mut) {
        if let Some(new_raw_mentions) = message
            .get("raw")
            .and_then(|r| r.get("mentions"))
            .filter(|v| v.as_array().is_some_and(|a| !a.is_empty()))
            && raw_obj.get("mentions").and_then(Value::as_array).is_none_or(Vec::is_empty)
        {
            raw_obj.insert("mentions".to_string(), new_raw_mentions.clone());
            changed = true;
        }

        if let Some(new_quote) = message.get("raw").and_then(|r| r.get("quote")).filter(|v| v.is_object()) {
            if raw_obj.get("quote").is_none_or(Value::is_null) {
                raw_obj.insert("quote".to_string(), new_quote.clone());
                changed = true;
            } else if let Some(new_q_obj) = new_quote.as_object()
                && let Some(old_q_obj) = raw_obj.get_mut("quote").and_then(Value::as_object_mut)
                && merge_missing_keys(old_q_obj, new_q_obj, None)
            {
                changed = true;
            }
        }

        if let Some(content) = new_content {
            let incoming_is_sticker = first(&message["raw"], &["msgType", "type"]) == "chat.sticker"
                || message["kind"].as_str() == Some("sticker");
            let incoming_has_sticker = incoming_is_sticker
                && crate::ingress::sticker_info("chat.sticker", content).is_some();
            if raw_obj.get("content").is_some_and(Value::is_object) {
                if let Some(new_c_obj) = content.as_object()
                    && let Some(old_c_obj) = raw_obj.get_mut("content").and_then(Value::as_object_mut)
                {
                    const CONTENT_KEYS: &[&str] = &[
                        "href",
                        "thumb",
                        "thumbUrl",
                        "oriUrl",
                        "normalUrl",
                        "hd",
                        "fileUrl",
                        "url",
                        "title",
                        "description",
                        "params",
                        "action",
                        "id",
                        "catId",
                        "type",
                        "stickerWebpUrl",
                        "stickerSpriteUrl",
                        "stickerGifUrl",
                        "stickerUrl",
                        "totalFrames",
                        "duration",
                        "ext",
                        "fkey",
                        "source",
                        "checksum",
                        "version",
                        "data",
                        "backgroundUrl",
                        "actionBarColor",
                        "msg",
                    ];
                    if merge_missing_keys(old_c_obj, new_c_obj, Some(CONTENT_KEYS)) {
                        changed = true;
                    }
                    for k in ["title", "description", "msg"] {
                        if old_c_obj
                            .get(k)
                            .and_then(Value::as_str)
                            .is_some_and(is_phone_local_media_ref)
                        {
                            let repl = new_c_obj
                                .get(k)
                                .and_then(Value::as_str)
                                .filter(|s| !s.trim().is_empty() && !is_phone_local_media_ref(s));
                            if let Some(v) = repl {
                                old_c_obj.insert(k.to_string(), json!(v));
                                changed = true;
                            } else if got_media_url {
                                old_c_obj.insert(k.to_string(), json!(""));
                                changed = true;
                            }
                        }
                    }
                }
            } else {
                let old_is_replaceable = match raw_obj.get("content") {
                    None | Some(Value::Null) => true,
                    Some(v) if v.is_string() => {
                        content.is_object()
                            || (incoming_has_sticker
                                && crate::ingress::sticker_info("chat.sticker", v).is_none())
                    }
                    _ => false,
                };
                if old_is_replaceable && (content.is_object() || incoming_has_sticker) {
                    raw_obj.insert("content".to_string(), content.clone());
                    changed = true;
                }
            }
        }
        if let Some(extra) = new_extra
            && is_missing_or_empty(raw_obj.get("extraData"))
        {
            raw_obj.insert("extraData".to_string(), extra.clone());
            changed = true;
        }
        if let Some(prop) = new_prop
            && is_missing_or_empty(raw_obj.get("propertyExt"))
        {
            raw_obj.insert("propertyExt".to_string(), prop.clone());
            changed = true;
        }
        let new_dname = text(&message["raw"]["dName"]);
        if !new_dname.is_empty() && is_missing_or_empty(raw_obj.get("dName")) {
            raw_obj.insert("dName".to_string(), json!(new_dname));
            changed = true;
        }
        let new_msg_type = text(&message["raw"]["msgType"]);
        let old_msg_type = raw_obj.get("msgType").map(text).unwrap_or_default();
        if !new_msg_type.is_empty()
            && new_msg_type != "webchat"
            && (old_msg_type.is_empty() || old_msg_type == "webchat")
        {
            raw_obj.insert("msgType".to_string(), json!(new_msg_type));
            changed = true;
        }
        let new_raw_gmid = first(&message["raw"], &["globalMsgId"]);
        let old_raw_gmid = raw_obj.get("globalMsgId").map(text).unwrap_or_default();
        if !new_raw_gmid.is_empty() && (old_raw_gmid.is_empty() || old_raw_gmid == "0") {
            raw_obj.insert("globalMsgId".to_string(), message["raw"]["globalMsgId"].clone());
            changed = true;
        }
        let new_raw_cid = first(&message["raw"], &["cliMsgId", "cliMsgID"]);
        let old_raw_cid = raw_obj.get("cliMsgId").map(text).unwrap_or_default();
        if !new_raw_cid.is_empty() && (old_raw_cid.is_empty() || old_raw_cid == "0") {
            let val = message["raw"]
                .get("cliMsgId")
                .filter(|v| !text(v).is_empty() && text(v) != "0")
                .cloned()
                .unwrap_or_else(|| json!(new_raw_cid));
            raw_obj.insert("cliMsgId".to_string(), val);
            changed = true;
        }
    }

    let old_sender_name = text(&old_json["sender_name"]);
    if is_placeholder_sender_name(&old_sender_name) {
        let candidate = [first(message, &["sender_name"]), text(&message["raw"]["dName"])]
            .into_iter()
            .find(|s| !is_placeholder_sender_name(s));
        if let Some(name) = candidate {
            old_json["sender_name"] = json!(name);
            changed = true;
        }
    }

    if has_sticker && old_json.get("sticker").is_none_or(Value::is_null) {
        old_json["sticker"] = message["sticker"].clone();
        old_json["kind"] = json!("sticker");
        let cur_t = text(&old_json["text"]);
        if cur_t.is_empty() || cur_t == "sendBubbleMessage" || cur_t.trim_start().starts_with('{') {
            old_json["text"] = json!("[Sticker]");
        }
        changed = true;
    }

    let old_kind = old_json["kind"].as_str().unwrap_or("");
    let new_kind = message["kind"].as_str().unwrap_or("");
    if !new_kind.is_empty()
        && new_kind != "text"
        && (old_kind.is_empty()
            || old_kind == "text"
            || (old_kind == "file" && matches!(new_kind, "photo" | "video" | "voice" | "sticker")))
    {
        old_json["kind"] = json!(new_kind);
        changed = true;
    }

    let old_t = text(&old_json["text"]);
    let new_t = text(&message["text"]);
    if !new_t.is_empty()
        && !(old_has_media_url && message["e2ee"] == true && !has_file_url && !has_thumb_url)
        && (is_placeholder_media_text(&old_t)
            || (old_json["kind"] == "sticker" && old_t.trim_start().starts_with('{')))
        && (!is_placeholder_media_text(&new_t) || old_t.is_empty())
    {
        old_json["text"] = json!(new_t);
        changed = true;
    } else if is_phone_local_media_ref(&old_t) && old_json["kind"].as_str() != Some("text") {
        if !new_t.is_empty() && !is_phone_local_media_ref(&new_t) {
            old_json["text"] = json!(new_t);
            changed = true;
        } else if got_media_url {
            old_json["text"] = json!("");
            changed = true;
        }
    }

    if message.get("call_record").is_some_and(Value::is_object)
        && old_json.get("call_record").is_none_or(Value::is_null)
    {
        old_json["call_record"] = message["call_record"].clone();
        changed = true;
    }
    let new_poll_id = text(&message["poll_id"]);
    if !new_poll_id.is_empty() && text(&old_json["poll_id"]).is_empty() {
        old_json["poll_id"] = json!(new_poll_id);
        changed = true;
    }
    let new_pq = text(&message["poll_question"]);
    if !new_pq.is_empty() && text(&old_json["poll_question"]).is_empty() {
        old_json["poll_question"] = json!(new_pq);
        changed = true;
    }
    if message.get("theme").is_some_and(Value::is_object)
        && old_json.get("theme").is_none_or(Value::is_null)
    {
        old_json["theme"] = message["theme"].clone();
        changed = true;
    }
    if let Some(new_ttl) = message.get("ttl").and_then(Value::as_i64).filter(|t| *t > 0)
        && old_json.get("ttl").and_then(Value::as_i64).is_none_or(|t| t <= 0)
    {
        old_json["ttl"] = json!(new_ttl);
        changed = true;
    }

    changed
}

#[derive(Debug, PartialEq, Eq)]
pub enum Error { Io, Database, Account, TooLarge }
impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self { Self::Io => "khong_mo_duoc_kho_tin", Self::Database => "loi_kho_tin", Self::Account => "kho_tin_khac_tai_khoan", Self::TooLarge => "tin_nhan_qua_lon" })
    }
}
impl From<rusqlite::Error> for Error { fn from(_: rusqlite::Error) -> Self { Self::Database } }

#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SyncCheckpoint {
    #[serde(default)]
    pub last_seq_id: i64,
    #[serde(default)]
    pub last_sync_at: i64,
    #[serde(default)]
    pub full_completed: bool,
    #[serde(default)]
    pub thread_watermarks: HashMap<String, (u64, i64)>,
}

#[derive(Debug, Default, Clone, Copy, PartialEq)]
pub struct ThreadStats {
    pub count: u64,
    pub max_ts: f64,
    pub min_ts: f64,
}

#[derive(Debug, Default, Clone)]
pub struct HistoryBatchResult {
    pub added: usize,
    pub enriched: usize,
    pub dups: usize,
    pub skipped_too_large: usize,
    pub threads: HashSet<(String, String)>,
    pub read_points: usize,
    pub dedup_us: u64,
    pub insert_us: u64,
    pub trim_us: u64,
    pub mark_read_us: u64,
}

#[cfg(all(target_os = "linux", target_env = "gnu"))]
pub fn trim_allocator_memory() -> bool {
    unsafe extern "C" {
        fn malloc_trim(pad: usize) -> std::ffi::c_int;
    }
    // SAFETY: `malloc_trim(0)` của glibc an toàn đa luồng, chỉ trả các trang rảnh về OS.
    unsafe { malloc_trim(0) != 0 }
}

#[cfg(not(all(target_os = "linux", target_env = "gnu")))]
pub fn trim_allocator_memory() -> bool {
    false
}

#[cfg(target_os = "linux")]
pub fn process_rss_kib() -> Option<u64> {
    let status = fs::read_to_string("/proc/self/status").ok()?;
    for line in status.lines() {
        if let Some(rest) = line.strip_prefix("VmRSS:") {
            if let Some(tok) = rest.split_whitespace().next()
                && let Ok(kb) = tok.parse::<u64>()
            {
                return Some(kb);
            }
        }
    }
    None
}

#[cfg(not(target_os = "linux"))]
pub fn process_rss_kib() -> Option<u64> {
    None
}

struct DedupCandidates {
    msg_id_col: String,
    global_id_col: String,
    candidate_ids: Vec<String>,
    client_ids: Vec<String>,
}

fn collect_dedup_candidates(message: &Value) -> DedupCandidates {
    let raw_msg_id = first(&message["raw"], &["msgId", "msgID"]);
    let raw_global_id = first(&message["raw"], &["globalMsgId"]);
    let msg_id_col = {
        let m = first(message, &["id", "client_id"]);
        if m.is_empty() { raw_msg_id.clone() } else { m }
    };
    let global_id_col = text(&message["global_msg_id"]);
    let mut candidate_ids: Vec<String> = Vec::new();
    for s in [&msg_id_col, &global_id_col, &raw_msg_id, &raw_global_id] {
        if !s.is_empty() && s != "0" && !candidate_ids.contains(s) {
            candidate_ids.push(s.clone());
        }
    }
    let top_client_id = first(message, &["client_id"]);
    let raw_client_id = first(&message["raw"], &["cliMsgId", "cliMsgID"]);
    let mut client_ids: Vec<String> = Vec::new();
    for s in [&top_client_id, &raw_client_id] {
        if !s.is_empty() && s != "0" && !client_ids.contains(s) {
            client_ids.push(s.clone());
        }
    }
    DedupCandidates {
        msg_id_col,
        global_id_col,
        candidate_ids,
        client_ids,
    }
}

pub struct Store { conn: Mutex<Connection>, path: PathBuf, uid: String, dir: PathBuf, contacts: Mutex<Option<Arc<ContactBook>>> }

const RETENTION_NUMBERS: [(&str,u64);8] = [("messages_days",3650),("max_per_thread",500000),("files_days",3650),("sync_days",365),("stream_ttl_s",86400),("max_cache_mb",1_048_576),("keep_user_days",3650),("keep_group_days",3650)];

#[derive(Debug, Clone)]
pub enum RecordOutcome {
    Inserted,
    Enriched(Value),
    Duplicate,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PoorMessageRef {
    pub thread_type: String,
    pub thread_id: String,
    pub msg_id: String,
    pub global_msg_id: String,
    pub kind: String,
}

impl Store {
    pub fn set_contacts(&self, book: Arc<ContactBook>) { *self.contacts.lock().unwrap() = Some(book); }
    pub fn dir(&self) -> &Path { &self.dir }
    pub fn uid(&self) -> &str { &self.uid }
    pub fn open(dir: &Path, uid: &str) -> Result<Self, Error> {
        Self::open_with_uin(dir, uid, None)
    }

    pub fn open_with_uin(dir: &Path, uid: &str, own_uin: Option<&str>) -> Result<Self, Error> {
        let path = dir.join("messages.db");
        match Self::at(dir, path, uid, own_uin) {
            // Bảo toàn DB tài khoản cũ thay vì DELETE như Python. Không để lẫn lịch sử.
            Err(Error::Account) => Self::at(dir, dir.join(format!("messages-{}.db", auth::digest(uid))), uid, own_uin),
            other => other,
        }
    }

    fn at(dir: &Path, path: PathBuf, uid: &str, own_uin: Option<&str>) -> Result<Self, Error> {
        let mut options = OpenOptions::new(); options.read(true).write(true).create(true).truncate(false);
        #[cfg(unix)] { use std::os::unix::fs::OpenOptionsExt; options.mode(0o600); }
        let file = options.open(&path).map_err(|_| Error::Io)?;
        #[cfg(unix)] { use std::os::unix::fs::PermissionsExt; file.set_permissions(fs::Permissions::from_mode(0o600)).map_err(|_| Error::Io)?; }
        let mut conn = Connection::open(&path)?;
        conn.busy_timeout(Duration::from_secs(3))?;
        // Lỗi kiểm schema/DB không bao giờ xóa hoặc tạo đè tệp cũ.
        let has_meta: bool = conn.query_row("SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='meta')",[],|r| r.get(0))?;
        if has_meta {
            let saved: Option<String> = conn.query_row("SELECT value FROM meta WHERE key='account_uid'",[],|r| r.get(0)).optional()?;
            if saved.is_some_and(|saved| !saved.is_empty() && saved != uid) { return Err(Error::Account); }
        }
        let had_reads: bool = conn.query_row("SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='reads')",[],|r| r.get(0))?;
        conn.execute_batch("PRAGMA journal_mode=WAL; PRAGMA synchronous=NORMAL; PRAGMA journal_size_limit=16777216; PRAGMA cache_size=-8000; PRAGMA temp_store=FILE;")?;
        let page_size: u64 = conn.query_row("PRAGMA page_size",[],|r|r.get(0))?;
        conn.pragma_update(None,"max_page_count",(1024 * 1024 * 1024u64) / page_size)?;
        conn.execute_batch(SCHEMA)?;
        // Tệp tạm `.zrs-*.tmp` của lần ghi nguyên tử bị ngắt giữa chừng (mất điện/kill) không nằm lại vô hạn trong thư mục tài khoản.
        let _ = crate::storage::remove_stale_tmp(dir, crate::storage::STALE_TMP);
        if !had_reads { conn.execute("INSERT OR REPLACE INTO reads SELECT thread_type,thread_id,MAX(ts) FROM messages GROUP BY thread_type,thread_id",[])?; }
        conn.execute("INSERT OR REPLACE INTO meta(key,value) VALUES('account_uid',?)",[uid])?;
        Self::migrate_dedup_and_own_uin(&mut conn, &path, uid, own_uin)?;
        Ok(Self { conn: Mutex::new(conn), path, uid: uid.into(), dir: dir.into(), contacts: Mutex::new(None) })
    }

    fn migrate_dedup_and_own_uin(conn: &mut Connection, path: &Path, uid: &str, own_uin: Option<&str>) -> Result<(), Error> {
        let dedup_done: Option<String> = conn.query_row("SELECT value FROM meta WHERE key='migration_dedup_v1'", [], |r| r.get(0)).optional()?;
        let uin_done: Option<String> = conn.query_row("SELECT value FROM meta WHERE key='migration_own_uin_v1'", [], |r| r.get(0)).optional()?;
        let need_dedup = dedup_done.as_deref() != Some("1");
        let target_uin: Option<&str> = own_uin.map(str::trim).filter(|u| !u.is_empty() && *u != uid);
        let need_uin = target_uin.is_some_and(|u| uin_done.as_deref() != Some(u));
        if !need_dedup && !need_uin {
            return Ok(());
        }

        let has_dups: bool = if need_dedup {
            conn.query_row(
                "SELECT EXISTS(SELECT 1 FROM messages WHERE (CASE WHEN global_msg_id <> '' AND global_msg_id <> '0' THEN global_msg_id ELSE msg_id END) NOT IN ('','0') GROUP BY thread_type, thread_id, (CASE WHEN global_msg_id <> '' AND global_msg_id <> '0' THEN global_msg_id ELSE msg_id END) HAVING COUNT(*) > 1)",
                [],
                |r| r.get::<_, bool>(0),
            )?
        } else {
            false
        };
        let has_uin_rows: bool = if let Some(u) = target_uin.filter(|_| need_uin) {
            conn.query_row("SELECT EXISTS(SELECT 1 FROM messages WHERE sender_id=?)", params![u], |r| r.get::<_, bool>(0))?
        } else {
            false
        };

        if has_dups || has_uin_rows {
            let _ = conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE);");
            let now_s: u64 = auth::now().max(0.0) as u64;
            let date = utc_date_ymd(now_s);
            let mut backup_path = PathBuf::from(format!("{}.truoc-don-trung-{date}", path.display()));
            if backup_path.exists() {
                backup_path = PathBuf::from(format!("{}.truoc-don-trung-{date}-{now_s}", path.display()));
            }
            // Không chép được bản sao lưu (đĩa đầy, ổ chỉ đọc…) ⇒ BỎ QUA di trú lần này, KHÔNG làm hỏng việc mở kho — tài khoản vẫn nhận tin;
            // lần khởi động sau còn chỗ thì làm tiếp (soát 29/11: ENOSPC từng làm cả tài khoản không chạy).
            if let Err(e) = fs::copy(path, &backup_path) {
                eprintln!("[kho] bo_qua_don_trung: khong_sao_luu_duoc loi={}", e.kind());
                let _ = fs::remove_file(&backup_path);
                return Ok(());
            }
            #[cfg(unix)] {
                use std::os::unix::fs::PermissionsExt;
                let _ = fs::set_permissions(&backup_path, fs::Permissions::from_mode(0o600));
            }
        }

        let tx = conn.transaction()?;
        if has_dups {
            let dup_groups: Vec<(String, String, String)> = {
                let mut stmt = tx.prepare(
                    "SELECT thread_type, thread_id, (CASE WHEN global_msg_id <> '' AND global_msg_id <> '0' THEN global_msg_id ELSE msg_id END) AS canon_id FROM messages WHERE (CASE WHEN global_msg_id <> '' AND global_msg_id <> '0' THEN global_msg_id ELSE msg_id END) NOT IN ('','0') GROUP BY thread_type, thread_id, canon_id HAVING COUNT(*) > 1",
                )?;
                let rows = stmt
                    .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?)))?
                    .collect::<Result<Vec<_>, _>>()?;
                rows
            };
            for (kind, thread, canon_id) in dup_groups {
                let candidates: Vec<(i64, String, String)> = {
                    let mut stmt = tx.prepare(
                        "SELECT rowid, sender_id, raw_json FROM messages WHERE thread_type=? AND thread_id=? AND (CASE WHEN global_msg_id <> '' AND global_msg_id <> '0' THEN global_msg_id ELSE msg_id END)=? ORDER BY rowid ASC",
                    )?;
                    let rows = stmt
                        .query_map(params![kind, thread, canon_id], |r| {
                            Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?))
                        })?
                        .collect::<Result<Vec<_>, _>>()?;
                    rows
                };
                if candidates.len() <= 1 {
                    continue;
                }
                let mut best_rowid: i64 = candidates[0].0;
                let mut best_score: (u32, usize) = (0u32, 0usize);
                let mut has_best = false;
                for (rowid, sender_id, raw_s) in &candidates {
                    let parsed = serde_json::from_str::<Value>(raw_s).unwrap_or_else(|_| json!({}));
                    let score = message_richness(&parsed, sender_id, uid, target_uin, raw_s.len());
                    if !has_best || score > best_score {
                        best_score = score;
                        best_rowid = *rowid;
                        has_best = true;
                    }
                }
                for (rowid, _, _) in candidates {
                    if rowid != best_rowid {
                        tx.execute("DELETE FROM messages WHERE rowid=?", params![rowid])?;
                    }
                }
            }
        }

        if has_uin_rows && let Some(u) = target_uin {
            let uin_rows: Vec<(i64, String, String, String)> = {
                let mut stmt = tx.prepare("SELECT rowid, thread_type, thread_id, raw_json FROM messages WHERE sender_id=?")?;
                let rows = stmt
                    .query_map(params![u], |r| {
                        Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?, r.get::<_, String>(3)?))
                    })?
                    .collect::<Result<Vec<_>, _>>()?;
                rows
            };
            for (rowid, kind, thread, raw_s) in uin_rows {
                let mut v: Value = serde_json::from_str::<Value>(&raw_s).unwrap_or_else(|_| json!({}));
                if !v.is_object() {
                    v = json!({});
                }
                v["sender_id"] = json!(uid);
                v["is_self"] = json!(true);
                v["direction"] = json!("out");
                if v["sender_name"].as_str().is_none_or(|s| s == u || is_placeholder_name(s)) {
                    v["sender_name"] = json!("");
                }
                if let Some(raw_obj) = v.get_mut("raw").and_then(Value::as_object_mut) {
                    raw_obj.insert("uidFrom".into(), json!(uid));
                    if kind == "user"
                        && raw_obj.get("idTo").is_none_or(|x| {
                            let t = text(x);
                            t.is_empty() || t == "0" || t == uid || t == u
                        })
                    {
                        raw_obj.insert("idTo".into(), json!(thread));
                    }
                }
                let new_key = dedup_key(&v);
                let new_raw = serde_json::to_string(&v).map_err(|_| Error::Database)?;
                let other: Option<(i64, String, String)> = tx
                    .query_row(
                        "SELECT rowid, sender_id, raw_json FROM messages WHERE thread_type=? AND thread_id=? AND dedup_key=? AND rowid<>? LIMIT 1",
                        params![kind, thread, new_key, rowid],
                        |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?)),
                    )
                    .optional()?;
                if let Some((other_rowid, other_sender, other_raw)) = other {
                    let cur_score = message_richness(&v, uid, uid, target_uin, new_raw.len());
                    let other_v = serde_json::from_str::<Value>(&other_raw).unwrap_or_else(|_| json!({}));
                    let other_score = message_richness(&other_v, &other_sender, uid, target_uin, other_raw.len());
                    if other_score >= cur_score {
                        tx.execute("DELETE FROM messages WHERE rowid=?", params![rowid])?;
                    } else {
                        tx.execute("DELETE FROM messages WHERE rowid=?", params![other_rowid])?;
                        tx.execute(
                            "UPDATE messages SET dedup_key=?, sender_id=?, raw_json=? WHERE rowid=?",
                            params![new_key, uid, new_raw, rowid],
                        )?;
                    }
                } else {
                    tx.execute(
                        "UPDATE messages SET dedup_key=?, sender_id=?, raw_json=? WHERE rowid=?",
                        params![new_key, uid, new_raw, rowid],
                    )?;
                }
            }
        }

        if need_dedup {
            tx.execute("INSERT OR REPLACE INTO meta(key,value) VALUES('migration_dedup_v1','1')", [])?;
        }
        if need_uin && let Some(u) = target_uin {
            tx.execute("INSERT OR REPLACE INTO meta(key,value) VALUES('migration_own_uin_v1',?)", params![u])?;
        }
        tx.commit()?;
        Ok(())
    }

    pub fn record(&self, kind: &str, thread: &str, message: &Value) -> Result<bool, Error> {
        Ok(matches!(self.record_with_outcome(kind, thread, message)?, RecordOutcome::Inserted))
    }

    pub fn record_with_outcome(&self, kind: &str, thread: &str, message: &Value) -> Result<RecordOutcome, Error> {
        let raw = serde_json::to_string(message).map_err(|_| Error::Database)?;
        if raw.len() > MAX_MESSAGE { return Err(Error::TooLarge); }
        let settings = self.retention();
        let max = settings["max_per_thread"].as_u64().unwrap_or(20000);
        let exempt = settings["exceptions"].as_array().into_iter().flatten().any(|e| {
            e["thread_type"].as_str() == Some(kind) && e["thread_id"].as_str() == Some(thread)
        });
        let key = dedup_key(message);
        let cands = collect_dedup_candidates(message);
        let sender_col = text(&message["sender_id"]);
        let mut conn = self.conn.lock().unwrap();
        let tx = conn.transaction()?;
        let mut existing_key: Option<String> = None;
        for cid in &cands.candidate_ids {
            existing_key = tx.query_row(
                "SELECT dedup_key FROM messages WHERE thread_type=? AND thread_id=? AND msg_id=? AND msg_id <> '' LIMIT 1",
                params![kind, thread, cid],
                |r| r.get(0),
            ).optional()?;
            if existing_key.is_none() {
                existing_key = tx.query_row(
                    "SELECT dedup_key FROM messages WHERE thread_type=? AND thread_id=? AND global_msg_id=? AND global_msg_id <> '' LIMIT 1",
                    params![kind, thread, cid],
                    |r| r.get(0),
                ).optional()?;
            }
            if existing_key.is_some() {
                break;
            }
        }
        if existing_key.is_none() {
            for cid in &cands.client_ids {
                existing_key = tx.query_row(
                    CLIENT_ID_DEDUP_SQL,
                    params![kind, thread, cid, &sender_col, &sender_col, message["time"].as_f64().unwrap_or(0.0)],
                    |r| r.get(0),
                ).optional()?;
                if existing_key.is_some() {
                    break;
                }
            }
        }
        let (inserted, target_key): (usize, String) = if let Some(found_key) = existing_key {
            (0usize, found_key)
        } else {
            let n = tx.execute(
                "INSERT OR IGNORE INTO messages(thread_type,thread_id,dedup_key,sender_id,msg_id,global_msg_id,msg_type,content,ts,raw_json) VALUES(?,?,?,?,?,?,?,?,?,?)",
                params![kind, thread, &key, &sender_col, &cands.msg_id_col, &cands.global_id_col, first(message, &["msg_type", "kind"]), first_text(message, &["text", "file_name"]), message["time"].as_f64().unwrap_or(0.0), raw],
            )?;
            (n, key)
        };
        let mut enriched_value: Option<Value> = None;
        if inserted == 0 && has_enrichable_fields(message) {
            let old_raw: Option<String> = tx.query_row(
                "SELECT raw_json FROM messages WHERE thread_type=? AND thread_id=? AND dedup_key=?",
                params![kind, thread, &target_key],
                |r| r.get(0),
            ).optional()?;
            if let Some(old_s) = old_raw
                && let Ok(mut old_json) = serde_json::from_str::<Value>(&old_s)
                && merge_duplicate_message(&mut old_json, message)
                && let Ok(updated_raw) = serde_json::to_string(&old_json)
                && updated_raw.len() <= MAX_MESSAGE
            {
                let updated_rows = tx.execute(
                    "UPDATE messages SET msg_type=?, content=?, global_msg_id=CASE WHEN global_msg_id='' THEN ? ELSE global_msg_id END, raw_json=? WHERE thread_type=? AND thread_id=? AND dedup_key=?",
                    params![
                        first(&old_json, &["msg_type", "kind"]),
                        first_text(&old_json, &["text", "file_name"]),
                        text(&old_json["global_msg_id"]),
                        updated_raw,
                        kind,
                        thread,
                        &target_key,
                    ],
                )?;
                if updated_rows > 0 {
                    enriched_value = Some(crate::ingress::heal(&old_json, &self.uid));
                }
            }
        }
        if inserted > 0 && max > 0 && !exempt {
            let count: u64 = tx.query_row(
                "SELECT COUNT(*) FROM messages WHERE thread_type=? AND thread_id=?",
                params![kind, thread],
                |r| r.get(0),
            )?;
            if count > max {
                tx.execute("DELETE FROM messages WHERE rowid IN (SELECT rowid FROM messages WHERE thread_type=? AND thread_id=? ORDER BY ts DESC,rowid DESC LIMIT -1 OFFSET ?)", params![kind,thread,max])?;
            }
        }
        tx.commit()?;
        if inserted > 0 {
            Ok(RecordOutcome::Inserted)
        } else if let Some(val) = enriched_value {
            Ok(RecordOutcome::Enriched(val))
        } else {
            Ok(RecordOutcome::Duplicate)
        }
    }

    pub fn has_message_id(&self, kind: &str, thread: &str, msg_id: &str) -> Result<bool, Error> {
        let mid = msg_id.trim();
        if mid.is_empty() || mid == "0" {
            return Ok(false);
        }
        let conn = self.conn.lock().unwrap();
        let found: bool = conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM messages WHERE thread_type=? AND thread_id=? AND (msg_id=? OR global_msg_id=?))",
            params![kind, thread, mid, mid],
            |r| r.get(0),
        )?;
        Ok(found)
    }

    const POOR_MESSAGE_WHERE: &'static str = "COALESCE(json_extract(raw_json, '$.recalled'), 0) != 1 \
       AND ( \
         ( \
           (msg_type IN ('sticker','chat.sticker') OR json_extract(raw_json,'$.kind')='sticker' OR json_extract(raw_json,'$.raw.msgType')='chat.sticker') \
           AND COALESCE(CAST(json_extract(raw_json,'$.sticker.id') AS TEXT),'')='' \
         ) \
         OR ( \
           (msg_type IN ('photo','video','voice','file','chat.photo','chat.video.msg','chat.voice','share.file','chat.gif') OR json_extract(raw_json,'$.kind') IN ('photo','video','voice','file')) \
           AND COALESCE(json_extract(raw_json,'$.file_url'),'')='' \
           AND COALESCE(json_extract(raw_json,'$.thumb_url'),'')='' \
           AND COALESCE(json_extract(raw_json,'$.e2ee'),0)!=1 \
         ) \
       )";

    fn map_poor_message_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<PoorMessageRef> {
        let thread_type: String = r.get(0)?;
        let thread_id: String = r.get(1)?;
        let msg_id: String = r.get(2)?;
        let global_msg_id: String = r.get(3)?;
        let msg_type: String = r.get(4)?;
        let raw_kind: String = r.get(5)?;
        let kind = if !raw_kind.trim().is_empty() {
            raw_kind
        } else {
            match msg_type.as_str() {
                "sticker" | "chat.sticker" => "sticker".to_owned(),
                "photo" | "chat.photo" | "chat.gif" => "photo".to_owned(),
                "video" | "chat.video.msg" => "video".to_owned(),
                "voice" | "chat.voice" => "voice".to_owned(),
                "file" | "share.file" => "file".to_owned(),
                other => other.to_owned(),
            }
        };
        Ok(PoorMessageRef {
            thread_type,
            thread_id,
            msg_id,
            global_msg_id,
            kind,
        })
    }

    pub fn find_poor_messages(&self, limit: usize) -> Result<Vec<PoorMessageRef>, Error> {
        if limit == 0 {
            return Ok(Vec::new());
        }
        let limit_i64: i64 = i64::try_from(limit).unwrap_or(i64::MAX);
        let conn = self.conn.lock().unwrap();
        let sql = format!(
            "SELECT thread_type, thread_id, msg_id, global_msg_id, msg_type, CAST(COALESCE(json_extract(raw_json, '$.kind'), '') AS TEXT) \
             FROM messages \
             WHERE {} \
             ORDER BY ts DESC, rowid DESC LIMIT ?",
            Self::POOR_MESSAGE_WHERE
        );
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt
            .query_map(params![limit_i64], Self::map_poor_message_row)?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    pub fn find_poor_group_messages(
        &self,
        limit: usize,
        per_group_cap: usize,
    ) -> Result<Vec<PoorMessageRef>, Error> {
        if limit == 0 || per_group_cap == 0 {
            return Ok(Vec::new());
        }
        let limit_i64: i64 = i64::try_from(limit).unwrap_or(i64::MAX);
        let cap_i64: i64 = i64::try_from(per_group_cap).unwrap_or(i64::MAX);
        let conn = self.conn.lock().unwrap();
        let sql = format!(
            "SELECT thread_type, thread_id, msg_id, global_msg_id, msg_type, raw_kind \
             FROM ( \
               SELECT thread_type, thread_id, msg_id, global_msg_id, msg_type, \
                      CAST(COALESCE(json_extract(raw_json, '$.kind'), '') AS TEXT) AS raw_kind, \
                      ts, rowid AS rid, \
                      ROW_NUMBER() OVER (PARTITION BY thread_id ORDER BY ts DESC, rowid DESC) AS rn \
               FROM messages \
               WHERE thread_type = 'group' AND ({}) \
             ) \
             WHERE rn <= ? \
             ORDER BY ts DESC, rid DESC LIMIT ?",
            Self::POOR_MESSAGE_WHERE
        );
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt
            .query_map(params![cap_i64, limit_i64], Self::map_poor_message_row)?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    pub fn history(&self, kind: &str, thread: &str, count: usize, offset: usize, after: Option<f64>) -> Result<(Vec<Value>,bool), Error> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare("SELECT raw_json FROM messages WHERE thread_type=? AND thread_id=? AND (? IS NULL OR ts>?) ORDER BY ts DESC,rowid DESC LIMIT ? OFFSET ?")?;
        let raw = stmt.query_map(params![kind,thread,after,after,count + 1,offset], |r| r.get::<_,String>(0))?.collect::<Result<Vec<_>,_>>()?;
        let more = raw.len() > count;
        let mut out: Vec<Value> = raw.into_iter().take(count).filter_map(|s| serde_json::from_str(&s).ok()).filter(Value::is_object).map(|m| crate::ingress::heal(&m, &self.uid)).collect();
        out.reverse();
        Ok((out,more))
    }

    /// Tìm trong lịch sử đã lưu trên máy này (cột `content` = text/file_name).
    /// Khớp không phân biệt hoa-thường và không dấu, giống `plain()` ở webui
    /// (SQLite LIKE chỉ gấp ASCII nên không gấp được À/à — phải gấp bằng Rust).
    /// Trả `(tin đã heal, mới nhất trước, tổng số khớp, số dòng đã quét)`.
    /// Không bao giờ tìm trên server: chỉ dữ liệu local của tài khoản này.
    pub fn search_history(&self, query: &str, kind: Option<&str>, thread: Option<&str>, count: usize, offset: usize) -> Result<(Vec<Value>, usize, usize), Error> {
        self.search_history_batched(query, kind, thread, count, offset, SEARCH_SCAN_BATCH)
    }

    /// Cách quét: KHÔNG nạp cả bảng vào RAM và KHÔNG giữ khoá `conn` suốt lúc quét.
    /// Pha 1 quét theo lô `rowid` (mỗi lô một lần khoá), chỉ đọc `content`, giữ lại `(ts, rowid)` của tin khớp.
    /// Pha 2 sắp các tin khớp theo `ts` giảm dần rồi `rowid` giảm dần (đúng thứ tự `ORDER BY ts DESC, rowid DESC` cũ), đọc `raw_json`
    /// theo lô nhỏ (lại nhả khoá giữa các lô), lọc tin thu hồi/hệ thống, đếm `total` và chỉ dựng đủ `[offset, offset+count)`.
    fn search_history_batched(&self, query: &str, kind: Option<&str>, thread: Option<&str>, count: usize, offset: usize, batch: usize) -> Result<(Vec<Value>, usize, usize), Error> {
        let needle = fold_search_text(query.trim());
        if needle.is_empty() || count == 0 {
            return Ok((Vec::new(), 0, 0));
        }
        let batch = batch.max(1);
        // NOT INDEXED: ép quét theo khoá chính rowid, không để SQLite chọn chỉ mục (thread_type, thread_id, ts) rồi phải sắp lại cả hội thoại ở MỖI lô.
        let mut scan_sql = String::from("SELECT rowid, ts, content FROM messages NOT INDEXED WHERE rowid > ?1 AND msg_type <> 'system'");
        let mut args: Vec<String> = Vec::new();
        if let Some(k) = kind {
            args.push(k.to_owned());
            scan_sql.push_str(&format!(" AND thread_type = ?{}", args.len() + 1));
        }
        if let Some(t) = thread {
            args.push(t.to_owned());
            scan_sql.push_str(&format!(" AND thread_id = ?{}", args.len() + 1));
        }
        scan_sql.push_str(&format!(" ORDER BY rowid LIMIT {batch}"));

        let mut matched: Vec<(f64, i64)> = Vec::new();
        let mut scanned = 0usize;
        let mut last_rowid = i64::MIN;
        loop {
            let rows: Vec<(i64, f64, String)> = {
                let conn = self.conn.lock().unwrap();
                let mut stmt = conn.prepare_cached(&scan_sql)?;
                let mut bound: Vec<&dyn rusqlite::ToSql> = Vec::with_capacity(args.len() + 1);
                bound.push(&last_rowid);
                for a in &args { bound.push(a); }
                stmt.query_map(bound.as_slice(), |r| Ok((r.get::<_, i64>(0)?, r.get::<_, f64>(1)?, r.get::<_, String>(2)?)))?
                    .collect::<Result<Vec<_>, _>>()?
            };
            let Some(&(newest, _, _)) = rows.last() else { break };
            scanned += rows.len();
            for (rowid, ts, content) in &rows {
                if fold_search_text(content).contains(&needle) {
                    matched.push((*ts, *rowid));
                }
            }
            last_rowid = newest;
            if rows.len() < batch { break; }
        }
        matched.sort_by(|a, b| b.0.total_cmp(&a.0).then(b.1.cmp(&a.1)));

        let mut out: Vec<Value> = Vec::new();
        let mut total = 0usize;
        for chunk in matched.chunks(SEARCH_FETCH_BATCH) {
            let fetched: Vec<Option<(String, String, String)>> = {
                let conn = self.conn.lock().unwrap();
                let mut stmt = conn.prepare_cached("SELECT thread_type, thread_id, raw_json FROM messages WHERE rowid = ?1")?;
                let mut part = Vec::with_capacity(chunk.len());
                for (_, rowid) in chunk {
                    part.push(stmt.query_row([rowid], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?))).optional()?);
                }
                part
            };
            // Lọc tin đã thu hồi/hệ thống TRƯỚC khi đếm tổng, để total khớp với số tin thật sự trả được (không lệch trang cuối như khi lọc sau).
            for row in fetched {
                let Some((k, t, raw)) = row else { continue }; // tin vừa bị xoá giữa hai pha
                let Ok(m) = serde_json::from_str::<Value>(&raw) else { continue };
                if !m.is_object() {
                    continue;
                }
                let mut m = crate::ingress::heal(&m, &self.uid);
                if m["recalled"] == true || m["kind"].as_str() == Some("system") {
                    continue;
                }
                if total >= offset && out.len() < count {
                    m["thread_type"] = json!(k);
                    m["thread_id"] = json!(t);
                    out.push(m);
                }
                total += 1;
            }
        }
        Ok((out, total, scanned))
    }

    pub fn mark_read(&self, kind: &str, thread: &str) -> Result<bool, Error> {
        let conn = self.conn.lock().unwrap();
        let had_unread: bool = conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM messages WHERE thread_type=? AND thread_id=? AND ts>COALESCE((SELECT ts FROM reads WHERE thread_type=? AND thread_id=?),0) AND ((?='group' AND sender_id NOT IN (?,'me','')) OR (?='user' AND sender_id=?)))",
            params![kind,thread,kind,thread,kind,self.uid,kind,thread],
            |r| r.get(0),
        )?;
        conn.execute("INSERT OR REPLACE INTO reads(thread_type,thread_id,ts) VALUES(?,?,MAX(?,COALESCE((SELECT MAX(ts) FROM messages WHERE thread_type=? AND thread_id=?),0)))",params![kind,thread,auth::now(),kind,thread])?;
        Ok(had_unread)
    }

    /// Cập nhật bảng `reads` theo mốc thời gian/msg_id đọc từ thiết bị khác; không bao giờ lùi mốc `reads.ts`. Trả `(đã_giảm_số_chưa_đọc, số_chưa_đọc_còn_lại)`.
    pub fn mark_read_up_to(&self, kind: &str, thread: &str, up_to_ts: Option<f64>, msg_id: Option<&str>) -> Result<(bool, u64), Error> {
        let conn = self.conn.lock().unwrap();
        let count_unread = |conn: &Connection| -> Result<u64, rusqlite::Error> {
            conn.query_row(
                "SELECT COALESCE(SUM(ts>COALESCE((SELECT ts FROM reads WHERE thread_type=? AND thread_id=?),0)),0) FROM messages WHERE thread_type=? AND thread_id=? AND ((?='group' AND sender_id NOT IN (?,'me','')) OR (?='user' AND sender_id=?))",
                params![kind, thread, kind, thread, kind, self.uid, kind, thread],
                |r| r.get(0),
            )
        };
        let before = count_unread(&conn)?;
        let by_ts = up_to_ts
            .filter(|t| t.is_finite() && *t > 0.0)
            .map(|t| if t > 1e12 { t / 1000.0 } else { t });
        let has_msg_id = msg_id.is_some_and(|s| !s.is_empty());
        let by_msg = if by_ts.is_none() && has_msg_id {
            let mid = msg_id.unwrap();
            conn.query_row(
                "SELECT MAX(ts) FROM messages WHERE thread_type=? AND thread_id=? AND (msg_id=? OR global_msg_id=? OR CAST(json_extract(raw_json,'$.raw.msgId') AS TEXT)=?)",
                params![kind, thread, mid, mid, mid],
                |r| r.get::<_, Option<f64>>(0),
            ).optional()?.flatten().filter(|t| t.is_finite() && *t > 0.0)
        } else {
            None
        };
        if by_ts.is_none() && by_msg.is_none() && has_msg_id {
            return Ok((false, before));
        }
        let target_ts = by_ts.or(by_msg).unwrap_or_else(|| {
            let max_msg: f64 = conn.query_row(
                "SELECT COALESCE(MAX(ts),0) FROM messages WHERE thread_type=? AND thread_id=?",
                params![kind, thread],
                |r| r.get(0),
            ).unwrap_or(0.0);
            auth::now().max(max_msg)
        });
        conn.execute(
            "INSERT INTO reads(thread_type,thread_id,ts) VALUES(?,?,?) ON CONFLICT(thread_type,thread_id) DO UPDATE SET ts = MAX(reads.ts, excluded.ts)",
            params![kind, thread, target_ts],
        )?;
        let after = count_unread(&conn)?;
        Ok((after < before, after))
    }

    pub fn mark_group_left(&self, thread_id: &str) -> Result<bool, Error> {
        let conn = self.conn.lock().unwrap();
        let already: bool = conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM left_groups WHERE thread_id=?)",
            params![thread_id],
            |r| r.get(0),
        )?;
        conn.execute(
            "INSERT OR REPLACE INTO left_groups(thread_id,left_at) VALUES(?,?)",
            params![thread_id, auth::now()],
        )?;
        Ok(!already)
    }

    pub fn unmark_group_left(&self, thread_id: &str) -> Result<bool, Error> {
        let conn = self.conn.lock().unwrap();
        let deleted = conn.execute("DELETE FROM left_groups WHERE thread_id=?", params![thread_id])?;
        Ok(deleted > 0)
    }

    pub fn is_group_left(&self, thread_id: &str) -> Result<bool, Error> {
        let conn = self.conn.lock().unwrap();
        Ok(conn.query_row("SELECT EXISTS(SELECT 1 FROM left_groups WHERE thread_id=?)", params![thread_id], |r| r.get(0))?)
    }

    pub fn sync_active_groups(&self, active_ids: &std::collections::HashSet<String>, grace_seconds: f64) -> Result<usize, Error> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare("SELECT thread_id, left_at FROM left_groups")?;
        let rows = stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, f64>(1)?)))?
            .collect::<Result<Vec<_>, _>>()?;
        drop(stmt);
        let cutoff = auth::now() - grace_seconds;
        let mut removed = 0;
        for (tid, left_at) in rows {
            if active_ids.contains(&tid) && left_at < cutoff {
                removed += conn.execute("DELETE FROM left_groups WHERE thread_id=?", params![tid])?;
            }
        }
        Ok(removed)
    }

    /// Thời điểm tin mới nhất đang có trong hội thoại (None nếu chưa có tin nào).
    pub fn latest_ts(&self, kind: &str, thread: &str) -> Result<Option<f64>, Error> {
        let conn = self.conn.lock().unwrap();
        Ok(conn.query_row("SELECT MAX(ts) FROM messages WHERE thread_type=? AND thread_id=?", params![kind, thread], |r| r.get::<_, Option<f64>>(0))?)
    }

    pub fn change_message(&self, kind: &str, thread: &str, content: &Value, delete: bool) -> Result<Vec<String>, Error> {
        let items = content.as_array().cloned().unwrap_or_else(||vec![content.clone()]);
        let mut conn=self.conn.lock().unwrap();let tx=conn.transaction()?;let mut changed=Vec::new();
        for item in items {
            let gid=first(&item,&["globalDelMsgId","globalMsgId","msgId"]); let cid=first(&item,&["clientDelMsgId","cliMsgId"]);
            if gid.is_empty() && cid.is_empty(){continue;}
            let mut stmt=tx.prepare("SELECT dedup_key,raw_json FROM messages WHERE thread_type=? AND thread_id=? AND ((?<>'' AND (msg_id=? OR global_msg_id=? OR CAST(json_extract(raw_json,'$.raw.msgId') AS TEXT)=?)) OR (?<>'' AND (CAST(json_extract(raw_json,'$.raw.cliMsgId') AS TEXT)=? OR CAST(json_extract(raw_json,'$.client_id') AS TEXT)=?)))")?;
            let rows=stmt.query_map(params![kind,thread,gid,gid,gid,gid,cid,cid,cid],|r|Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?)))?.collect::<Result<Vec<_>,_>>()?;
            drop(stmt);
            for (key,raw) in rows {
                let old:Value=serde_json::from_str(&raw).map_err(|_|Error::Database)?;
                if delete { tx.execute("DELETE FROM messages WHERE thread_type=? AND thread_id=? AND dedup_key=?",params![kind,thread,key])?; }
                else {
                    if old["recalled"]==true {continue;}
                    let new=json!({"id":old["id"],"client_id":old["client_id"],"sender_id":old["sender_id"],"sender_name":old["sender_name"],"text":"Tin nhắn đã được thu hồi","time":old["time"],"kind":"system","direction":old["direction"],"is_self":old["is_self"],"recalled":true,"raw":{"msgId":old["raw"]["msgId"],"cliMsgId":old["raw"]["cliMsgId"],"uidFrom":old["raw"]["uidFrom"],"ts":old["raw"]["ts"]}});
                    tx.execute("UPDATE messages SET content='Tin nhắn đã được thu hồi',msg_type='system',raw_json=? WHERE thread_type=? AND thread_id=? AND dedup_key=?",params![new.to_string(),kind,thread,key])?;
                }
                changed.push(text(&old["id"]));
            }
        }
        tx.commit()?; Ok(changed)
    }

    pub fn resolve_msg_id(&self, kind: &str, thread: &str, cli_msg_id: &str) -> Result<Option<String>, Error> {
        let cid = cli_msg_id.trim();
        if cid.is_empty() || cid == "0" {
            return Ok(None);
        }
        let conn = self.conn.lock().unwrap();
        let row: Option<(Option<String>, Option<String>, Option<String>)> = conn
            .query_row(
                "SELECT msg_id, global_msg_id, CAST(json_extract(raw_json,'$.raw.msgId') AS TEXT) FROM messages WHERE thread_type=? AND thread_id=? AND (CAST(json_extract(raw_json,'$.raw.cliMsgId') AS TEXT)=? OR CAST(json_extract(raw_json,'$.client_id') AS TEXT)=?) ORDER BY ts DESC, rowid DESC LIMIT 1",
                params![kind, thread, cid, cid],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()?;
        Ok(row.and_then(|(msg_id, global_msg_id, raw_msg_id)| {
            [raw_msg_id, msg_id, global_msg_id]
                .into_iter()
                .flatten()
                .find(|s| !s.is_empty() && s != "0")
        }))
    }

    pub fn thread_message_count(&self, kind: &str, thread: &str) -> Result<u64, Error> {
        let conn = self.conn.lock().unwrap();
        let count: u64 = conn.query_row(
            "SELECT COUNT(*) FROM messages WHERE thread_type=? AND thread_id=?",
            params![kind, thread],
            |r| r.get(0),
        )?;
        Ok(count)
    }

    pub fn oldest_global_msg_id(&self, kind: &str, thread: &str) -> Result<Option<String>, Error> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT global_msg_id, CAST(json_extract(raw_json,'$.raw.msgId') AS TEXT) FROM messages WHERE thread_type=? AND thread_id=? ORDER BY ts ASC, rowid ASC LIMIT 20",
        )?;
        let mut rows = stmt.query(params![kind, thread])?;
        let is_valid = |s: &str| {
            let t = s.trim();
            !t.is_empty() && t != "0" && t.bytes().all(|b| b.is_ascii_digit())
        };
        let mut fallback: Option<String> = None;
        while let Some(row) = rows.next()? {
            let g_id: Option<String> = row.get(0)?;
            let raw_id: Option<String> = row.get(1)?;
            if let Some(id) = g_id.filter(|s| is_valid(s)) {
                return Ok(Some(id.trim().to_owned()));
            }
            if fallback.is_none()
                && let Some(id) = raw_id.filter(|s| is_valid(s))
            {
                fallback = Some(id.trim().to_owned());
            }
        }
        Ok(fallback)
    }

    pub fn thread_is_oa_or_bot(&self, kind: &str, thread: &str) -> Result<bool, Error> {
        if kind != "user" || thread.is_empty() {
            return Ok(false);
        }
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT raw_json FROM messages WHERE thread_type=? AND thread_id=? ORDER BY ts DESC, rowid DESC LIMIT 5",
        )?;
        let mut rows = stmt.query(params![kind, thread])?;
        while let Some(row) = rows.next()? {
            let raw_str: String = row.get(0)?;
            if let Ok(val) = serde_json::from_str::<Value>(&raw_str) {
                let meta = crate::zalo::contacts::classify_contact_meta(&val, false, false);
                if meta.is_oa || meta.is_bot {
                    return Ok(true);
                }
            }
        }
        Ok(false)
    }

    pub fn threads(&self) -> Result<Vec<Value>, Error> {
        let book = self.contacts.lock().unwrap().clone();
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare("SELECT thread_type,thread_id,COUNT(*),MIN(ts),MAX(ts) FROM messages WHERE thread_id NOT IN ('','0') AND NOT (thread_type='group' AND thread_id IN (SELECT thread_id FROM left_groups)) GROUP BY thread_type,thread_id ORDER BY MAX(ts) DESC LIMIT 300")?;
        let mut rows = stmt.query([])?;
        let mut out = Vec::new();
        while let Some(row) = rows.next()? {
            let kind: String = row.get(0)?; let thread: String = row.get(1)?;
            let is_cloud = kind == "user" && book.as_ref().is_some_and(|b| b.is_send2me(&thread));
            let (mut incoming, mut unread): (u64,u64) = conn.query_row("SELECT COUNT(*),COALESCE(SUM(ts>COALESCE((SELECT ts FROM reads WHERE thread_type=? AND thread_id=?),0)),0) FROM messages WHERE thread_type=? AND thread_id=? AND ((?='group' AND sender_id NOT IN (?,'me','')) OR (?='user' AND sender_id=?))",params![kind,thread,kind,thread,kind,self.uid,kind,thread],|r|Ok((r.get(0)?,r.get(1)?)))?;
            let latest: String = conn.query_row("SELECT raw_json FROM messages WHERE thread_type=? AND thread_id=? ORDER BY ts DESC,rowid DESC LIMIT 1",params![kind,thread],|r|r.get(0))?;
            let last: Value = crate::ingress::heal(&serde_json::from_str(&latest).unwrap_or(json!({})), &self.uid);
            let contact_name = book.as_ref().and_then(|b| b.name(&kind, &thread));
            let latest_incoming: Option<Value> = if kind == "user" {
                conn.query_row(
                    "SELECT raw_json FROM messages WHERE thread_type=? AND thread_id=? AND sender_id=? ORDER BY ts DESC,rowid DESC LIMIT 1",
                    params![kind, thread, thread], |r| r.get::<_, String>(0),
                ).optional()?.and_then(|s| serde_json::from_str::<Value>(&s).ok())
            } else {
                None
            };
            let incoming_name = if contact_name.is_none() && kind == "user" {
                latest_incoming.as_ref().and_then(|v| {
                    let name = first(v, &["sender_name"]);
                    let name = if name.is_empty() { first(&v["raw"], &["dName", "displayName", "zaloName"]) } else { name };
                    is_valid_display_name(&name, &thread).then_some(name)
                })
            } else {
                None
            };
            let meta = if kind == "user" {
                let mut m = classify_contact_meta(&last, is_cloud, false);
                if let Some(v) = &latest_incoming {
                    m.merge(&classify_contact_meta(v, is_cloud, false));
                }
                if let Some(bm) = book.as_ref().and_then(|b| b.meta(&thread)) {
                    m.merge(&bm);
                }
                if is_cloud {
                    m.merge(&ContactMeta::cloud());
                }
                m
            } else {
                ContactMeta::default()
            };
            if is_cloud || meta.is_cloud {
                incoming = 0;
                unread = 0;
            }
            let raw_sender = text(&last["sender_name"]);
            let last_out = last["is_self"].as_bool().unwrap_or(false);
            let sid = text(&last["sender_id"]);
            let resolved_sender = if !last_out && !sid.is_empty() && !is_valid_display_name(&raw_sender, &sid) {
                if kind == "group" {
                    book.as_ref()
                        .and_then(|b| b.name("user", &sid))
                        .unwrap_or_else(|| PLACEHOLDER_GROUP_MEMBER.to_owned())
                } else {
                    let status = book.as_ref().map_or("unknown", |b| b.contact_status("user", &sid, &self.uid));
                    book.as_ref()
                        .and_then(|b| b.name("user", &sid))
                        .unwrap_or_else(|| placeholder_for("user", status).to_owned())
                }
            } else {
                raw_sender
            };
            let last_fallback = if kind == "user" && !last_out && is_valid_display_name(&resolved_sender, &thread) {
                Some(resolved_sender.clone())
            } else {
                None
            };
            let status = book.as_ref().map_or("unknown", |b| b.contact_status(&kind, &thread, &self.uid));
            let display_name = contact_name
                .or(incoming_name)
                .or(last_fallback)
                .unwrap_or_else(|| placeholder_for(&kind, status).to_owned());
            let mut entry = json!({"thread_type":kind,"thread_id":thread,"count":row.get::<_,u64>(2)?,"incoming_count":incoming,"unread":unread,
                "first_ts":row.get::<_,f64>(3)?,"last_ts":row.get::<_,f64>(4)?,"last_text":first_text(&last,&["text","file_name"]),
                "last_out":last_out,"last_sender_name":resolved_sender,"name":display_name});
            meta.attach_to_value(&mut entry);
            out.push(entry);
        }
        Ok(out)
    }

    /// Liệt kê các hội thoại `(thread_type, thread_id)` còn tin chưa đọc (sắp xếp mới nhất trước, bỏ nhóm đã rời và Cloud).
    pub fn unread_threads(&self) -> Result<Vec<(String, String)>, Error> {
        let book = self.contacts.lock().unwrap().clone();
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT m.thread_type, m.thread_id
             FROM messages m
             LEFT JOIN reads r
               ON r.thread_type = m.thread_type AND r.thread_id = m.thread_id
             WHERE m.thread_id NOT IN ('', '0')
               AND NOT (m.thread_type = 'group' AND m.thread_id IN (SELECT thread_id FROM left_groups))
               AND m.ts > COALESCE(r.ts, 0)
               AND ((m.thread_type = 'group' AND m.sender_id NOT IN (?1, 'me', ''))
                    OR (m.thread_type = 'user' AND m.sender_id = m.thread_id))
             GROUP BY m.thread_type, m.thread_id
             ORDER BY MAX(m.ts) DESC
             LIMIT 200",
        )?;
        let mut rows = stmt.query(params![self.uid])?;
        let mut out = Vec::new();
        while let Some(row) = rows.next()? {
            let kind: String = row.get(0)?;
            let thread: String = row.get(1)?;
            if kind == "user" && book.as_ref().is_some_and(|b| b.is_send2me(&thread)) {
                continue;
            }
            out.push((kind, thread));
        }
        Ok(out)
    }

    pub fn unread_total(&self) -> Result<u64, Error> {
        let book = self.contacts.lock().unwrap().clone();
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT m.thread_type, m.thread_id, COUNT(*)
             FROM messages m
             LEFT JOIN reads r
               ON r.thread_type = m.thread_type AND r.thread_id = m.thread_id
             WHERE m.thread_id NOT IN ('', '0')
               AND NOT (m.thread_type = 'group' AND m.thread_id IN (SELECT thread_id FROM left_groups))
               AND m.ts > COALESCE(r.ts, 0)
               AND ((m.thread_type = 'group' AND m.sender_id NOT IN (?1, 'me', ''))
                    OR (m.thread_type = 'user' AND m.sender_id = m.thread_id))
             GROUP BY m.thread_type, m.thread_id",
        )?;
        let mut rows = stmt.query(params![self.uid])?;
        let mut total = 0_u64;
        while let Some(row) = rows.next()? {
            let kind: String = row.get(0)?;
            let thread: String = row.get(1)?;
            let count: u64 = row.get(2)?;
            if kind == "user" && book.as_ref().is_some_and(|b| b.is_send2me(&thread)) {
                continue;
            }
            total = total.saturating_add(count);
        }
        Ok(total)
    }

    pub fn backup_into(&self, dest: &Path) -> Result<(), Error> {
        let dest_str = dest.to_str().ok_or(Error::Io)?;
        let conn = self.conn.lock().unwrap();
        conn.execute("VACUUM INTO ?1", params![dest_str])?;
        Ok(())
    }

    pub fn export_messages(
        &self,
        kind: &str,
        thread: &str,
        from_ts: Option<f64>,
        to_ts: Option<f64>,
        limit: usize,
    ) -> Result<(Vec<Value>, bool), Error> {
        if limit == 0 {
            return Ok((Vec::new(), false));
        }
        let mut sql = String::from(
            "SELECT raw_json FROM messages WHERE thread_type = ?1 AND thread_id = ?2",
        );
        let mut args: Vec<rusqlite::types::Value> = vec![
            rusqlite::types::Value::Text(kind.to_owned()),
            rusqlite::types::Value::Text(thread.to_owned()),
        ];
        if let Some(from) = from_ts.filter(|t| t.is_finite()) {
            args.push(rusqlite::types::Value::Real(from));
            sql.push_str(&format!(" AND ts >= ?{}", args.len()));
        }
        if let Some(to) = to_ts.filter(|t| t.is_finite()) {
            args.push(rusqlite::types::Value::Real(to));
            sql.push_str(&format!(" AND ts <= ?{}", args.len()));
        }
        let fetch_limit = i64::try_from(limit.saturating_add(1)).unwrap_or(i64::MAX);
        args.push(rusqlite::types::Value::Integer(fetch_limit));
        sql.push_str(&format!(" ORDER BY ts ASC, rowid ASC LIMIT ?{}", args.len()));

        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(&sql)?;
        let raw = stmt
            .query_map(rusqlite::params_from_iter(args), |r| r.get::<_, String>(0))?
            .collect::<Result<Vec<_>, _>>()?;
        let truncated = raw.len() > limit;
        let rows: Vec<Value> = raw
            .into_iter()
            .take(limit)
            .filter_map(|s| serde_json::from_str::<Value>(&s).ok())
            .filter(Value::is_object)
            .map(|v| crate::ingress::heal(&v, &self.uid))
            .collect();
        Ok((rows, truncated))
    }

    pub fn record_notification(
        &self,
        id: &str,
        kind: &str,
        title: &str,
        body: &str,
        thread_type: &str,
        thread_id: &str,
        msg_id: &str,
        ts: f64,
    ) -> Result<bool, Error> {
        if id.is_empty() || kind.is_empty() {
            return Ok(false);
        }
        let ts = if ts.is_finite() { ts } else { 0.0 };
        let mut conn = self.conn.lock().unwrap();
        let tx = conn.transaction()?;
        let inserted = tx.execute(
            "INSERT OR IGNORE INTO notifications(id, kind, title, body, thread_type, thread_id, msg_id, ts, read_at) VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, 0)",
            params![id, kind, title, body, thread_type, thread_id, msg_id, ts],
        )?;
        if inserted > 0 {
            tx.execute(
                "DELETE FROM notifications WHERE rowid IN (SELECT rowid FROM notifications ORDER BY ts DESC, rowid DESC LIMIT -1 OFFSET 300)",
                [],
            )?;
        }
        tx.commit()?;
        Ok(inserted > 0)
    }

    pub fn record_notifications_batch(
        &self,
        items: &[(String, String, String, String, String, String, String, f64)],
    ) -> Result<usize, Error> {
        if items.is_empty() {
            return Ok(0_usize);
        }
        let mut conn = self.conn.lock().unwrap();
        let tx = conn.transaction()?;
        let mut total_inserted = 0_usize;
        {
            let mut stmt = tx.prepare(
                "INSERT OR IGNORE INTO notifications(id, kind, title, body, thread_type, thread_id, msg_id, ts, read_at) VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, 0)",
            )?;
            for (id, kind, title, body, thread_type, thread_id, msg_id, ts) in items {
                if id.is_empty() || kind.is_empty() {
                    continue;
                }
                let clean_ts = if ts.is_finite() { *ts } else { 0.0 };
                total_inserted += stmt.execute(params![
                    id,
                    kind,
                    title,
                    body,
                    thread_type,
                    thread_id,
                    msg_id,
                    clean_ts
                ])?;
            }
        }
        if total_inserted > 0_usize {
            tx.execute(
                "DELETE FROM notifications WHERE rowid IN (SELECT rowid FROM notifications ORDER BY ts DESC, rowid DESC LIMIT -1 OFFSET 300)",
                [],
            )?;
        }
        tx.commit()?;
        Ok(total_inserted)
    }

    pub fn scan_recent_notification_candidates(
        &self,
        limit: usize,
    ) -> Result<Vec<(String, String, String, Value)>, Error> {
        if limit == 0 {
            return Ok(Vec::new());
        }
        let limit_i64 = i64::try_from(limit).unwrap_or(i64::MAX);
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT thread_type, thread_id, dedup_key, raw_json
             FROM messages
             WHERE sender_id NOT IN (?1, 'me', '')
             ORDER BY ts DESC, rowid DESC
             LIMIT ?2",
        )?;
        let rows = stmt
            .query_map(params![self.uid, limit_i64], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                ))
            })?
            .collect::<Result<Vec<_>, _>>()?;
        let mut out = Vec::with_capacity(rows.len());
        for (kind, thread, dedup_key, raw_str) in rows {
            let Ok(v) = serde_json::from_str::<Value>(&raw_str) else {
                continue;
            };
            if !v.is_object() {
                continue;
            }
            let healed = crate::ingress::heal(&v, &self.uid);
            if healed["recalled"] == true {
                continue;
            }
            out.push((kind, thread, dedup_key, healed));
        }
        Ok(out)
    }

    pub fn list_notifications(
        &self,
        kind: Option<&str>,
        unread_only: bool,
        limit: usize,
    ) -> Result<(Vec<Value>, Value, u64), Error> {
        let conn = self.conn.lock().unwrap();
        let (all_count, unread_count, mention_count, missed_call_count, friend_request_count, sync_error_count): (
            u64,
            u64,
            u64,
            u64,
            u64,
            u64,
        ) = conn.query_row(
            "SELECT
                COUNT(*),
                COALESCE(SUM(CASE WHEN read_at <= 0 THEN 1 ELSE 0 END), 0),
                COALESCE(SUM(CASE WHEN kind = 'mention' THEN 1 ELSE 0 END), 0),
                COALESCE(SUM(CASE WHEN kind = 'missed_call' THEN 1 ELSE 0 END), 0),
                COALESCE(SUM(CASE WHEN kind = 'friend_request' THEN 1 ELSE 0 END), 0),
                COALESCE(SUM(CASE WHEN kind = 'sync_error' THEN 1 ELSE 0 END), 0)
             FROM notifications",
            [],
            |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get(4)?,
                    r.get(5)?,
                ))
            },
        )?;
        let counts_json = json!({
            "all": all_count,
            "unread": unread_count,
            "mention": mention_count,
            "missed_call": missed_call_count,
            "friend_request": friend_request_count,
            "sync_error": sync_error_count,
        });
        if limit == 0 {
            return Ok((Vec::new(), counts_json, unread_count));
        }
        let mut sql = String::from(
            "SELECT id, kind, title, body, thread_type, thread_id, msg_id, ts, read_at FROM notifications WHERE 1=1",
        );
        let mut args: Vec<rusqlite::types::Value> = Vec::new();
        if let Some(k) = kind.map(str::trim).filter(|s| !s.is_empty() && *s != "all") {
            args.push(rusqlite::types::Value::Text(k.to_owned()));
            sql.push_str(&format!(" AND kind = ?{}", args.len()));
        }
        if unread_only {
            sql.push_str(" AND read_at <= 0");
        }
        let limit_i64 = i64::try_from(limit).unwrap_or(i64::MAX);
        args.push(rusqlite::types::Value::Integer(limit_i64));
        sql.push_str(&format!(" ORDER BY ts DESC, rowid DESC LIMIT ?{}", args.len()));
        let mut stmt = conn.prepare(&sql)?;
        let items = stmt
            .query_map(rusqlite::params_from_iter(args), |r| {
                let id: String = r.get(0)?;
                let kind: String = r.get(1)?;
                let title: String = r.get(2)?;
                let body: String = r.get(3)?;
                let thread_type: String = r.get(4)?;
                let thread_id: String = r.get(5)?;
                let msg_id: String = r.get(6)?;
                let ts: f64 = r.get(7)?;
                let read_at: f64 = r.get(8)?;
                Ok(json!({
                    "id": id,
                    "kind": kind,
                    "title": title,
                    "body": body,
                    "thread_type": thread_type,
                    "thread_id": thread_id,
                    "msg_id": msg_id,
                    "ts": ts,
                    "read_at": read_at,
                    "unread": read_at <= 0.0,
                    "read": read_at > 0.0,
                }))
            })?
            .collect::<Result<Vec<_>, _>>()?;
        Ok((items, counts_json, unread_count))
    }

    pub fn mark_notifications_read(
        &self,
        id: Option<&str>,
        all: bool,
        kind: Option<&str>,
        now: f64,
    ) -> Result<(usize, u64), Error> {
        let read_ts = if now.is_finite() && now > 0.0 {
            now
        } else {
            auth::now()
        };
        let conn = self.conn.lock().unwrap();
        let updated = if all {
            if let Some(k) = kind.map(str::trim).filter(|s| !s.is_empty() && *s != "all") {
                conn.execute(
                    "UPDATE notifications SET read_at = ?1 WHERE read_at <= 0 AND kind = ?2",
                    params![read_ts, k],
                )?
            } else {
                conn.execute(
                    "UPDATE notifications SET read_at = ?1 WHERE read_at <= 0",
                    params![read_ts],
                )?
            }
        } else if let Some(nid) = id.map(str::trim).filter(|s| !s.is_empty()) {
            conn.execute(
                "UPDATE notifications SET read_at = ?1 WHERE id = ?2 AND read_at <= 0",
                params![read_ts, nid],
            )?
        } else {
            0_usize
        };
        let remaining_unread: u64 = conn.query_row(
            "SELECT COUNT(*) FROM notifications WHERE read_at <= 0",
            [],
            |r| r.get(0),
        )?;
        Ok((updated, remaining_unread))
    }

    /// Tải tự động theo loại tệp: {file|photo|video|voice: {on:bool, max_mb:1..=2048}}; loại thiếu giữ giá trị hiện có, loại lạ bị từ chối.
    fn auto_checked(current: &Value, patch: &Value) -> Result<Value, &'static str> {
        let object = patch.as_object().ok_or("tai_tu_dong_khong_hop_le")?;
        let mut out = current.clone();
        for (kind, cfg) in object {
            if !matches!(kind.as_str(), "file"|"photo"|"video"|"voice") { return Err("tai_tu_dong_khong_hop_le"); }
            let cfg = cfg.as_object().ok_or("tai_tu_dong_khong_hop_le")?;
            for (k, v) in cfg {
                match k.as_str() {
                    "on" => out[kind]["on"] = json!(v.as_bool().ok_or("tai_tu_dong_khong_hop_le")?),
                    "max_mb" => out[kind]["max_mb"] = json!(v.as_u64().filter(|n| (1..=2048).contains(n)).ok_or("tai_tu_dong_khong_hop_le")?),
                    _ => return Err("tai_tu_dong_khong_hop_le"),
                }
            }
        }
        Ok(out)
    }

    /// Ngoại lệ giữ tin theo từng hội thoại: [{thread_type:"user"|"group", thread_id, days}] (days 0 = không bao giờ xóa); tối đa 200, không trùng.
    fn exceptions_checked(value: &Value) -> Result<Value, &'static str> {
        if value.is_null() { return Ok(json!([])); }
        let list = value.as_array().filter(|l| l.len() <= 200).ok_or("ngoai_le_khong_hop_le")?;
        let mut seen = std::collections::HashSet::new(); let mut out = Vec::new();
        for item in list {
            let kind = item["thread_type"].as_str().filter(|k| matches!(*k,"user"|"group")).ok_or("ngoai_le_khong_hop_le")?;
            let id = item["thread_id"].as_str().filter(|s| !s.is_empty() && s.len() <= 64 && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')).ok_or("ngoai_le_khong_hop_le")?;
            let days = item["days"].as_u64().filter(|d| *d <= 3650).ok_or("ngoai_le_khong_hop_le")?;
            if seen.insert((kind, id)) { out.push(json!({"thread_type":kind,"thread_id":id,"days":days})); }
        }
        Ok(json!(out))
    }

    /// Chuẩn hóa và kiểm tra tên miền công khai (chỉ hostname thuần, không giao thức/cổng/đường dẫn/IP).
    pub fn normalize_public_domain(raw: &str) -> Option<String> {
        let s = raw.trim().to_ascii_lowercase();
        if s.is_empty() || s.len() > 253_usize {
            return None;
        }
        if !s.bytes().all(|b| matches!(b, b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.')) {
            return None;
        }
        let labels: Vec<&str> = s.split('.').collect();
        if labels.len() < 2_usize {
            return None;
        }
        for label in &labels {
            let bytes = label.as_bytes();
            if bytes.is_empty() || bytes.len() > 63_usize || bytes[0] == b'-' || bytes[bytes.len() - 1] == b'-' {
                return None;
            }
        }
        let tld = labels[labels.len() - 1];
        let valid_tld = (tld.len() >= 2_usize && tld.bytes().all(|b| b.is_ascii_lowercase()))
            || (tld.starts_with("xn--") && tld.len() >= 6_usize);
        if !valid_tld {
            return None;
        }
        Some(s)
    }

    pub fn public_domain(&self) -> Option<String> {
        self.appearance()
            .get("ten_mien_cong_khai")
            .and_then(Value::as_str)
            .and_then(Self::normalize_public_domain)
    }

    /// Giao diện theo tài khoản (đồng bộ giữa các trình duyệt, như Tele). Mọi trường đều tùy chọn; giá trị lạ bị từ chối.
    pub fn appearance(&self) -> Value {
        fs::read(self.dir.join("appearance.json")).ok().and_then(|raw| serde_json::from_slice::<Value>(&raw).ok())
            .and_then(|v| Self::appearance_checked(&v).ok()).unwrap_or_else(|| json!({}))
    }

    pub fn update_appearance(&self, value: &Value) -> Result<Value, &'static str> {
        let mut settings = Self::appearance_checked(value)?;
        if let Some(obj) = settings.as_object_mut() {
            if !obj.contains_key("ten_mien_cong_khai") {
                if let Some(existing) = self.public_domain() {
                    obj.insert("ten_mien_cong_khai".to_owned(), json!(existing));
                }
            }
        }
        crate::storage::write_private_atomic(&self.dir.join("appearance.json"), &serde_json::to_vec(&settings).unwrap()).map_err(|_| "khong_luu_duoc_giao_dien")?;
        Ok(settings)
    }

    fn is_hex_color(s: &str) -> bool {
        let b = s.as_bytes();
        b.len() == 7 && b[0] == b'#' && b[1..].iter().all(u8::is_ascii_hexdigit)
    }

    fn appearance_checked(value: &Value) -> Result<Value, &'static str> {
        const CHOICES: [(&str, &[&str]); 8] = [
            ("theme", &["auto","light","dark","midnight","contrast","sepia","forest","amoled","rose","ocean","workspace"]), ("font", &["zalo","system","sans","serif","mono","arial","times","georgia","verdana","tahoma","trebuchet","segoe","roboto","calibri","cambria","palatino","garamond","couriernew","consolas","comic","dejavu","noto","liberation"]), ("fscope", &["chat","all"]), ("fsize", &["auto","sm","md","lg","xl"]),
            ("accent", &["ralo","blue","green","purple","orange","pink","teal","indigo"]), ("bubble", &["classic","rounded","compact"]),
            ("lh", &["compact","normal","relaxed"]), ("bg", &["plain","pattern","gradient"]),
        ];
        const COLOR_KEYS: [&str; 8] = ["c_text", "c_text_out", "c_mention", "c_link", "c_quote", "c_meta", "c_bubble_in", "c_bubble_out"];
        let object = value.as_object().ok_or("giao_dien_phai_la_object")?;
        let mut out = serde_json::Map::new();
        for (key, v) in object {
            if let Some((_, allowed)) = CHOICES.iter().find(|(k, _)| k == key) {
                out.insert(key.clone(), json!(v.as_str().filter(|s| allowed.contains(s)).ok_or("giao_dien_khong_hop_le")?));
            } else if key == "rv" {
                // Phiên bản lược đồ giao diện (1 = đã chuyển sang màu nhấn Ralo, 27/11) — để «blue» chọn lại sau đó không bị đổi nữa.
                out.insert(key.clone(), json!(v.as_u64().filter(|n| *n == 1).ok_or("giao_dien_khong_hop_le")?));
            } else if key == "size" {
                out.insert(key.clone(), json!(v.as_u64().filter(|n| *n == 0 || (12..=22).contains(n)).ok_or("giao_dien_khong_hop_le")?));
            } else if key == "bubble_style" {
                out.insert(key.clone(), json!(v.as_str().filter(|s| matches!(*s, "solid" | "glass" | "clear")).ok_or("giao_dien_khong_hop_le")?));
            } else if key == "bubble_alpha" {
                out.insert(key.clone(), json!(v.as_u64().filter(|n| *n <= 100).ok_or("giao_dien_khong_hop_le")?));
            } else if key == "text_shadow" {
                out.insert(key.clone(), json!(v.as_bool().ok_or("giao_dien_khong_hop_le")?));
            } else if COLOR_KEYS.contains(&key.as_str()) {
                out.insert(key.clone(), json!(v.as_str().filter(|s| s.is_empty() || Self::is_hex_color(s)).ok_or("giao_dien_khong_hop_le")?));
            } else if key == "ten_mien_cong_khai" {
                let raw = v.as_str().ok_or("ten_mien_khong_hop_le")?;
                let trimmed = raw.trim();
                if trimmed.is_empty() {
                    out.insert(key.clone(), json!(""));
                } else {
                    let norm = Self::normalize_public_domain(trimmed).ok_or("ten_mien_khong_hop_le")?;
                    out.insert(key.clone(), json!(norm));
                }
            } else { return Err("giao_dien_khong_hop_le"); }
        }
        Ok(serde_json::Value::Object(out))
    }

    fn photos_env_default() -> bool {
        std::env::var("ZALO_PC_SAVE_PHOTOS").is_ok_and(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "1"|"true"|"yes"|"on"))
    }

    pub fn retention(&self) -> Value {
        // `mode`: "local" = tự tải tệp về máy chủ và giữ theo `files_days`; "stream" = chỉ xem trực tuyến (không tự tải; tệp tải tay chỉ giữ `stream_ttl_s` giây).
        let mut settings = json!({"messages_days":365,"max_per_thread":20000,"files_days":30,"sync_days":7,
            "mode":"local","stream_ttl_s":600,"max_cache_mb":0,
            "auto_download":{"file":{"on":true,"max_mb":50},"photo":{"on":Self::photos_env_default(),"max_mb":20},"video":{"on":false,"max_mb":50},"voice":{"on":false,"max_mb":10}},
            "keep_user_days":0,"keep_group_days":0,"exceptions":[]});
        if let Ok(raw) = fs::read(self.dir.join("retention.json")) {
            if let Ok(value) = serde_json::from_slice::<Value>(&raw) {
                for (key,max) in RETENTION_NUMBERS {
                    if let Some(n) = value[key].as_u64() { settings[key] = json!(n.min(max)); }
                }
                if matches!(value["mode"].as_str(),Some("local"|"stream")) { settings["mode"] = value["mode"].clone(); }
                if let Ok(a) = Self::auto_checked(&settings["auto_download"], &value["auto_download"]) { settings["auto_download"] = a; }
                else if let Some(b) = value["auto_photo"].as_bool() { settings["auto_download"]["photo"]["on"] = json!(b); }      // tệp cũ (bản trước có auto_photo)
                if let Ok(list) = Self::exceptions_checked(&value["exceptions"]) { settings["exceptions"] = list; }
            }
        }
        settings
    }

    pub fn update_retention(&self, value: &Value) -> Result<Value, &'static str> {
        if !value.is_object() { return Err("cai_dat_phai_la_object"); }
        let mut settings = self.retention();
        for (key,max) in RETENTION_NUMBERS {
            if let Some(v) = value.get(key) { settings[key] = json!(v.as_u64().filter(|n| *n <= max).ok_or("cai_dat_retention_khong_hop_le")?); }
        }
        if let Some(v) = value.get("mode") { settings["mode"] = json!(v.as_str().filter(|m| matches!(*m,"local"|"stream")).ok_or("che_do_luu_tru_khong_hop_le")?); }
        if let Some(v) = value.get("exceptions") { settings["exceptions"] = Self::exceptions_checked(v)?; }
        if let Some(v) = value.get("auto_download") { settings["auto_download"] = Self::auto_checked(&settings["auto_download"], v)?; }
        if settings["stream_ttl_s"].as_u64().is_some_and(|n| n < 10) { return Err("stream_ttl_s_toi_thieu_10"); }
        crate::storage::write_private_atomic(&self.dir.join("retention.json"),&serde_json::to_vec(&settings).unwrap()).map_err(|_|"khong_luu_duoc_retention")?;
        Ok(settings)
    }

    /// Xóa tin theo chính sách: hạn riêng cho hội thoại 1-1 / nhóm (0 = dùng `messages_days`), trần số tin mỗi hội thoại, và NGOẠI LỆ theo từng hội thoại
    /// (days=0 ⇒ không bao giờ xóa; days>0 ⇒ hạn riêng). Hội thoại có ngoại lệ không bị áp hạn chung.
    pub fn prune(&self, now: f64) -> Result<usize, Error> { self.prune_run(now, true) }

    /// Xem trước «Dọn ngay»: chạy ĐÚNG các lệnh xóa của `prune` trong một giao dịch rồi hủy giao dịch ⇒ số tin sẽ bị xóa, không xóa gì thật.
    pub fn prune_preview(&self, now: f64) -> Result<usize, Error> { self.prune_run(now, false) }

    fn prune_run(&self, now: f64, apply: bool) -> Result<usize, Error> {
        let settings = self.retention(); let days = settings["messages_days"].as_u64().unwrap(); let max = settings["max_per_thread"].as_u64().unwrap();
        let per = |key: &str| settings[key].as_u64().filter(|d| *d > 0).unwrap_or(days);
        let (user_days, group_days) = (per("keep_user_days"), per("keep_group_days"));
        let exceptions: Vec<(String, String, u64)> = settings["exceptions"].as_array().into_iter().flatten()
            .map(|e| (e["thread_type"].as_str().unwrap_or("").to_owned(), e["thread_id"].as_str().unwrap_or("").to_owned(), e["days"].as_u64().unwrap_or(0))).collect();
        let skip = exceptions.iter().map(|_| " AND NOT (thread_type=? AND thread_id=?)").collect::<String>();
        let mut conn = self.conn.lock().unwrap(); let tx = conn.transaction()?; let mut deleted = 0;
        let exc_params = || exceptions.iter().flat_map(|(k, t, _)| [rusqlite::types::Value::from(k.clone()), rusqlite::types::Value::from(t.clone())]).collect::<Vec<_>>();
        for (kind, d) in [("user", user_days), ("group", group_days)] {
            if d == 0 { continue; }
            let mut params = vec![rusqlite::types::Value::from(kind.to_owned()), rusqlite::types::Value::from(now - d as f64 * 86400.0)];
            params.extend(exc_params());
            deleted += tx.execute(&format!("DELETE FROM messages WHERE ts>0 AND thread_type=? AND ts<?{skip}"), rusqlite::params_from_iter(params))?;
        }
        for (kind, thread, d) in &exceptions {
            if *d > 0 { deleted += tx.execute("DELETE FROM messages WHERE ts>0 AND thread_type=? AND thread_id=? AND ts<?", rusqlite::params![kind, thread, now - *d as f64 * 86400.0])?; }
        }
        if max > 0 {
            let mut params = vec![rusqlite::types::Value::from(max as i64)]; params.extend(exc_params());
            deleted += tx.execute(&format!("DELETE FROM messages WHERE rowid IN (SELECT rowid FROM (SELECT rowid, thread_type, thread_id, ROW_NUMBER() OVER (PARTITION BY thread_type,thread_id ORDER BY ts DESC,rowid DESC) AS n FROM messages) WHERE n>?{skip})"), rusqlite::params_from_iter(params))?;
        }
        if apply { tx.commit()?; }      // không apply: tx bị bỏ ⇒ hoàn tác
        Ok(deleted)
    }

    pub fn usage(&self) -> Result<Value, Error> {
        let conn = self.conn.lock().unwrap();
        let (rows, threads, oldest): (u64,u64,f64) = conn.query_row("SELECT COUNT(*),COUNT(DISTINCT thread_type || '|' || thread_id),COALESCE(MIN(CASE WHEN ts>0 THEN ts END),0) FROM messages",[],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?)))?;
        let bytes: u64 = ["","-wal","-shm"].iter().map(|suffix|fs::metadata(format!("{}{suffix}",self.path.display())).map(|m|m.len()).unwrap_or(0)).sum();
        Ok(json!({"messages":rows,"threads":threads,"messages_bytes":bytes,"files_bytes":0,"sync_bytes":0,"oldest_ts":oldest}))
    }

    pub fn get_sync_checkpoint(&self) -> Result<SyncCheckpoint, Error> {
        let conn = self.conn.lock().unwrap();
        let raw: Option<String> = conn
            .query_row(
                "SELECT value FROM meta WHERE key='phone_sync_checkpoint_v1'",
                [],
                |r| r.get(0),
            )
            .optional()?;
        match raw {
            Some(s) if !s.trim().is_empty() => {
                Ok(serde_json::from_str::<SyncCheckpoint>(&s).unwrap_or_default())
            }
            _ => Ok(SyncCheckpoint::default()),
        }
    }

    pub fn save_sync_checkpoint(&self, cp: &SyncCheckpoint) -> Result<(), Error> {
        let raw = serde_json::to_string(cp).map_err(|_| Error::Database)?;
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "INSERT OR REPLACE INTO meta(key,value) VALUES('phone_sync_checkpoint_v1',?)",
            params![raw],
        )?;
        Ok(())
    }

    pub fn reset_sync_checkpoint(&self) -> Result<(), Error> {
        let conn = self.conn.lock().unwrap();
        conn.execute("DELETE FROM meta WHERE key='phone_sync_checkpoint_v1'", [])?;
        Ok(())
    }

    pub fn thread_stats(&self) -> Result<HashMap<(String, String), ThreadStats>, Error> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT thread_type, thread_id, COUNT(*), COALESCE(MAX(ts), 0.0), COALESCE(MIN(ts), 0.0) FROM messages GROUP BY thread_type, thread_id",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                ThreadStats {
                    count: r.get::<_, u64>(2)?,
                    max_ts: r.get::<_, f64>(3)?,
                    min_ts: r.get::<_, f64>(4)?,
                },
            ))
        })?;
        let mut out = HashMap::new();
        for row in rows {
            let (kind, thread, stats) = row?;
            out.insert((kind, thread), stats);
        }
        Ok(out)
    }

    pub fn record_history_batch(
        &self,
        items: &[(String, String, Value)],
        read_upto: &HashMap<(String, String), f64>,
        read_to_latest: &HashSet<(String, String)>,
        seen_events: &[(String, String, Option<f64>, Option<String>)],
    ) -> Result<HistoryBatchResult, Error> {
        let settings = self.retention();
        let max: u64 = settings["max_per_thread"].as_u64().unwrap_or(20000);
        let exempt_set: HashSet<(String, String)> = settings["exceptions"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|e| {
                let kind = e["thread_type"].as_str()?;
                let thread = e["thread_id"].as_str()?;
                Some((kind.to_owned(), thread.to_owned()))
            })
            .collect();

        let mut res = HistoryBatchResult::default();
        let mut inserted_threads: HashSet<(String, String)> = HashSet::new();
        let mut conn = self.conn.lock().unwrap();
        let tx = conn.transaction()?;
        {
            let mut stmt_find_msgid = tx.prepare(
                "SELECT dedup_key FROM messages WHERE thread_type=? AND thread_id=? AND msg_id=? AND msg_id <> '' LIMIT 1",
            )?;
            let mut stmt_find_gmsgid = tx.prepare(
                "SELECT dedup_key FROM messages WHERE thread_type=? AND thread_id=? AND global_msg_id=? AND global_msg_id <> '' LIMIT 1",
            )?;
            let mut stmt_find_client_msgid = tx.prepare(
                CLIENT_ID_DEDUP_SQL,
            )?;
            let mut stmt_insert = tx.prepare(
                "INSERT OR IGNORE INTO messages(thread_type,thread_id,dedup_key,sender_id,msg_id,global_msg_id,msg_type,content,ts,raw_json) VALUES(?,?,?,?,?,?,?,?,?,?)",
            )?;
            let mut stmt_select_raw = tx.prepare(
                "SELECT raw_json FROM messages WHERE thread_type=? AND thread_id=? AND dedup_key=?",
            )?;
            let mut stmt_update_raw = tx.prepare(
                "UPDATE messages SET msg_type=?, content=?, global_msg_id=CASE WHEN global_msg_id='' THEN ? ELSE global_msg_id END, raw_json=? WHERE thread_type=? AND thread_id=? AND dedup_key=?",
            )?;
            let mut stmt_count_thread = tx.prepare(
                "SELECT COUNT(*) FROM messages WHERE thread_type=? AND thread_id=?",
            )?;
            let mut stmt_trim_thread = tx.prepare(
                "DELETE FROM messages WHERE rowid IN (SELECT rowid FROM messages WHERE thread_type=? AND thread_id=? ORDER BY ts DESC,rowid DESC LIMIT -1 OFFSET ?)",
            )?;
            let mut stmt_max_ts = tx.prepare(
                "SELECT COALESCE(MAX(ts), 0.0) FROM messages WHERE thread_type=? AND thread_id=?",
            )?;
            let mut stmt_find_ts_msgid = tx.prepare(
                "SELECT MAX(ts) FROM messages WHERE thread_type=? AND thread_id=? AND msg_id=? AND msg_id <> ''",
            )?;
            let mut stmt_find_ts_gmsgid = tx.prepare(
                "SELECT MAX(ts) FROM messages WHERE thread_type=? AND thread_id=? AND global_msg_id=? AND global_msg_id <> ''",
            )?;
            let mut stmt_find_ts_raw = tx.prepare(
                "SELECT MAX(ts) FROM messages WHERE thread_type=? AND thread_id=? AND CAST(json_extract(raw_json,'$.raw.msgId') AS TEXT)=?",
            )?;
            let mut stmt_upsert_read = tx.prepare(
                "INSERT INTO reads(thread_type,thread_id,ts) VALUES(?,?,?) ON CONFLICT(thread_type,thread_id) DO UPDATE SET ts = MAX(reads.ts, excluded.ts)",
            )?;

            for (kind, thread, message) in items {
                let raw = serde_json::to_string(message).map_err(|_| Error::Database)?;
                if raw.len() > MAX_MESSAGE {
                    res.skipped_too_large += 1;
                    continue;
                }
                let key = dedup_key(message);
                let cands = collect_dedup_candidates(message);
                let sender_col = text(&message["sender_id"]);

                let t_dedup = Instant::now();
                let mut existing_key: Option<String> = None;
                for cid in &cands.candidate_ids {
                    for stmt in [&mut stmt_find_msgid, &mut stmt_find_gmsgid] {
                        existing_key = stmt
                            .query_row(params![kind, thread, cid], |r| r.get::<_, String>(0))
                            .optional()?;
                        if existing_key.is_some() {
                            break;
                        }
                    }
                    if existing_key.is_some() {
                        break;
                    }
                }
                if existing_key.is_none() {
                    for cid in &cands.client_ids {
                        existing_key = stmt_find_client_msgid
                            .query_row(
                                params![kind, thread, cid, &sender_col, &sender_col, message["time"].as_f64().unwrap_or(0.0)],
                                |r| r.get::<_, String>(0),
                            )
                            .optional()?;
                        if existing_key.is_some() {
                            break;
                        }
                    }
                }
                res.dedup_us += t_dedup.elapsed().as_micros() as u64;

                let t_ins = Instant::now();
                let (inserted, target_key): (usize, String) = if let Some(found_key) = existing_key {
                    (0usize, found_key)
                } else {
                    let n = stmt_insert.execute(params![
                        kind,
                        thread,
                        &key,
                        &sender_col,
                        &cands.msg_id_col,
                        &cands.global_id_col,
                        first(message, &["msg_type", "kind"]),
                        first_text(message, &["text", "file_name"]),
                        message["time"].as_f64().unwrap_or(0.0),
                        raw,
                    ])?;
                    (n, key)
                };
                if inserted > 0 {
                    res.added += 1;
                    res.threads.insert((kind.clone(), thread.clone()));
                    inserted_threads.insert((kind.clone(), thread.clone()));
                } else {
                    res.dups += 1;
                    if has_enrichable_fields(message) {
                        let old_raw: Option<String> = stmt_select_raw
                            .query_row(params![kind, thread, &target_key], |r| r.get::<_, String>(0))
                            .optional()?;
                        if let Some(old_s) = old_raw
                            && let Ok(mut old_json) = serde_json::from_str::<Value>(&old_s)
                            && merge_duplicate_message(&mut old_json, message)
                            && let Ok(updated_raw) = serde_json::to_string(&old_json)
                            && updated_raw.len() <= MAX_MESSAGE
                        {
                            if stmt_update_raw
                                .execute(params![
                                    first(&old_json, &["msg_type", "kind"]),
                                    first_text(&old_json, &["text", "file_name"]),
                                    text(&old_json["global_msg_id"]),
                                    updated_raw,
                                    kind,
                                    thread,
                                    &target_key,
                                ])
                                .is_ok()
                            {
                                res.enriched += 1;
                                res.threads.insert((kind.clone(), thread.clone()));
                            }
                        }
                    }
                }
                res.insert_us += t_ins.elapsed().as_micros() as u64;
            }

            if max > 0 {
                let t_trim = Instant::now();
                for pair in &inserted_threads {
                    if exempt_set.contains(pair) {
                        continue;
                    }
                    let count: u64 = stmt_count_thread
                        .query_row(params![&pair.0, &pair.1], |r| r.get::<_, u64>(0))?;
                    if count > max {
                        stmt_trim_thread.execute(params![&pair.0, &pair.1, max])?;
                    }
                }
                res.trim_us += t_trim.elapsed().as_micros() as u64;
            }

            let t_read = Instant::now();
            let mut final_reads: HashMap<(String, String), f64> = HashMap::new();
            let mut push_read = |kind: &str, thread: &str, ts: f64| {
                if !ts.is_finite() || ts <= 0.0 {
                    return;
                }
                final_reads
                    .entry((kind.to_owned(), thread.to_owned()))
                    .and_modify(|prev| {
                        if ts > *prev {
                            *prev = ts;
                        }
                    })
                    .or_insert(ts);
            };

            for ((kind, thread), &raw_ts) in read_upto {
                if raw_ts.is_finite() && raw_ts > 0.0 {
                    let ts = if raw_ts > 1e12 { raw_ts / 1000.0 } else { raw_ts };
                    push_read(kind, thread, ts);
                }
            }

            let now = auth::now();
            for (kind, thread) in read_to_latest {
                let max_msg: f64 = stmt_max_ts
                    .query_row(params![kind, thread], |r| r.get::<_, f64>(0))
                    .unwrap_or(0.0);
                push_read(kind, thread, now.max(max_msg));
            }

            for (kind, thread, up_to_ts, msg_id) in seen_events {
                let by_ts = up_to_ts
                    .filter(|t| t.is_finite() && *t > 0.0)
                    .map(|t| if t > 1e12 { t / 1000.0 } else { t });
                let mid_opt = msg_id.as_deref().filter(|s| !s.is_empty());
                let target_ts = if let Some(ts) = by_ts {
                    ts
                } else if let Some(mid) = mid_opt {
                    let mut best_ts: Option<f64> = None;
                    for stmt in [&mut stmt_find_ts_msgid, &mut stmt_find_ts_gmsgid] {
                        if let Some(t) = stmt
                            .query_row(params![kind, thread, mid], |r| r.get::<_, Option<f64>>(0))
                            .optional()?
                            .flatten()
                            .filter(|t| t.is_finite() && *t > 0.0)
                        {
                            best_ts = Some(best_ts.map_or(t, |prev| prev.max(t)));
                        }
                    }
                    if best_ts.is_none() {
                        best_ts = stmt_find_ts_raw
                            .query_row(params![kind, thread, mid], |r| r.get::<_, Option<f64>>(0))
                            .optional()?
                            .flatten()
                            .filter(|t| t.is_finite() && *t > 0.0);
                    }
                    let Some(ts) = best_ts else {
                        continue;
                    };
                    ts
                } else {
                    let max_msg: f64 = stmt_max_ts
                        .query_row(params![kind, thread], |r| r.get::<_, f64>(0))
                        .unwrap_or(0.0);
                    now.max(max_msg)
                };
                push_read(kind, thread, target_ts);
            }

            for ((kind, thread), ts) in &final_reads {
                stmt_upsert_read.execute(params![kind, thread, ts])?;
            }
            res.read_points = final_reads.len();
            res.mark_read_us += t_read.elapsed().as_micros() as u64;
        }
        tx.commit()?;
        Ok(res)
    }

    /// Xả WAL, thu hồi page cache SQLite và trả trang heap rảnh của glibc về OS sau nhập hàng loạt / dọn tin.
    pub fn release_memory(&self) -> bool {
        {
            let conn = self.conn.lock().unwrap();
            let _ = conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE); PRAGMA shrink_memory;");
        }
        trim_allocator_memory()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::Fixture;
    fn message(id: usize, at: f64) -> Value { json!({"id":id.to_string(),"sender_id":"fake-peer","text":"fake-message","time":at,"raw":{"msgId":id.to_string()}}) }
    /// Giữ tin theo loại hội thoại + ngoại lệ theo từng hội thoại; hội thoại có ngoại lệ không bị áp hạn chung hay trần số tin.
    #[test]
    fn prune_keeps_per_chat_kind_and_per_thread_exceptions() {
        let root = Fixture::new();
        let store = Store::open(&root.0, "fake-own").unwrap();
        let day = 86400.0; let now = 1_000_000.0 * day;
        for (kind, thread) in [("user","u-old"),("user","u-keep"),("user","u-short"),("group","g-old"),("group","g-forever")] {
            for (n, age_days) in [(1, 100.0), (2, 20.0), (3, 1.0)] {
                store.record(kind, thread, &json!({"id":format!("{thread}-{n}"),"sender_id":"fake-peer","text":"x","time":now - age_days * day,"raw":{"msgId":format!("{thread}-{n}")}})).unwrap();
            }
        }
        store.update_retention(&json!({"messages_days":365,"max_per_thread":0,"keep_user_days":30,"keep_group_days":10,
            "exceptions":[{"thread_type":"user","thread_id":"u-keep","days":0},{"thread_type":"group","thread_id":"g-forever","days":0},{"thread_type":"user","thread_id":"u-short","days":5}]})).unwrap();
        let removed = store.prune(now).unwrap();
        let count = |kind: &str, thread: &str| store.history(kind, thread, 50, 0, None).unwrap().0.len();
        assert_eq!(count("user","u-old"), 2, "1-1: hạn 30 ngày ⇒ mất tin 100 ngày tuổi");
        assert_eq!(count("group","g-old"), 1, "nhóm: hạn 10 ngày ⇒ chỉ còn tin 1 ngày tuổi");
        assert_eq!(count("user","u-keep"), 3, "ngoại lệ days=0 ⇒ không bao giờ xóa");
        assert_eq!(count("group","g-forever"), 3);
        assert_eq!(count("user","u-short"), 1, "ngoại lệ days=5 ⇒ hạn riêng 5 ngày");
        assert_eq!(removed, 1 + 2 + 2, "u-old 1 + g-old 2 + u-short 2");
        // Ngoại lệ không trùng, sai kiểu bị từ chối, giá trị sai không làm hỏng cài đặt.
        assert!(store.update_retention(&json!({"exceptions":[{"thread_type":"channel","thread_id":"x","days":1}]})).is_err());
        assert!(store.update_retention(&json!({"exceptions":[{"thread_type":"user","thread_id":"a b","days":1}]})).is_err());
        assert!(store.update_retention(&json!({"exceptions":[{"thread_type":"user","thread_id":"a","days":99999}]})).is_err());
        let dup = store.update_retention(&json!({"exceptions":[{"thread_type":"user","thread_id":"a","days":1},{"thread_type":"user","thread_id":"a","days":2}]})).unwrap();
        assert_eq!(dup["exceptions"].as_array().unwrap().len(), 1);
    }

    /// Xem trước «Dọn ngay»: số tin sẽ xóa đúng bằng số `prune` xóa thật, và xem trước không làm mất tin nào.
    #[test]
    fn prune_preview_reports_the_real_count_and_deletes_nothing() {
        let root = Fixture::new();
        let store = Store::open(&root.0, "fake-own").unwrap();
        let day = 86400.0; let now = 1_000_000.0 * day;
        for (n, age_days) in [(1, 100.0), (2, 50.0), (3, 1.0)] {
            store.record("user", "u1", &json!({"id":format!("m{n}"),"sender_id":"fake-peer","text":"x","time":now - age_days * day,"raw":{"msgId":format!("m{n}")}})).unwrap();
        }
        store.update_retention(&json!({"messages_days":30,"max_per_thread":0})).unwrap();
        let count = || store.history("user", "u1", 50, 0, None).unwrap().0.len();
        assert_eq!(store.prune_preview(now).unwrap(), 2);
        assert_eq!(count(), 3, "xem trước không xóa");
        assert_eq!(store.prune_preview(now).unwrap(), 2, "xem lại vẫn cùng số");
        assert_eq!(store.prune(now).unwrap(), 2, "dọn thật xóa đúng số đã xem trước");
        assert_eq!(count(), 1);
        assert_eq!(store.prune_preview(now).unwrap(), 0);
    }

    #[test]
    fn workspace_indigo_is_persisted() {
        let root = Fixture::new();
        let store = Store::open(&root.0, "fake-own").unwrap();
        let settings = json!({"theme":"workspace","accent":"indigo","rv":1});
        assert_eq!(store.update_appearance(&settings).unwrap(), settings);
        assert_eq!(Store::open(&root.0, "fake-own").unwrap().appearance(), settings);
    }

    #[test]
    fn appearance_is_validated_persisted_per_account_and_rejects_unknown_values() {
        let root = Fixture::new();
        let store = Store::open(&root.0, "fake-own").unwrap();
        assert_eq!(store.appearance(), json!({}), "chưa lưu ⇒ rỗng (trình duyệt dùng bản cục bộ)");
        let saved = store.update_appearance(&json!({"theme":"midnight","font":"times","fscope":"all","size":17,"accent":"teal","bubble":"rounded","lh":"relaxed","bg":"gradient"})).unwrap();
        assert_eq!((saved["theme"].as_str(), saved["font"].as_str(), saved["fscope"].as_str()), (Some("midnight"), Some("times"), Some("all")));
        assert_eq!(Store::open(&root.0, "fake-own").unwrap().appearance()["size"], 17, "lưu bền qua khởi động lại");
        for theme in ["sepia","forest","amoled","rose","ocean","workspace"] { assert_eq!(store.update_appearance(&json!({"theme":theme})).unwrap()["theme"], theme, "chủ đề mới phải lưu được"); }
        store.update_appearance(&json!({"theme":"midnight"})).unwrap();
        for bad in [json!({"font":"wingdings"}), json!({"fscope":"world"}), json!({"theme":"neon"}), json!({"size":99}), json!({"size":"15"}), json!({"font":3}), json!({"extra":1}), json!([1])] {
            assert!(store.update_appearance(&bad).is_err(), "{bad}");
        }
        assert_eq!(store.appearance()["theme"], "midnight", "giá trị sai không làm hỏng bản đang lưu");
        assert_eq!(store.update_appearance(&json!({"accent":"pink"})).unwrap(), json!({"accent":"pink"}), "một phần cũng được lưu");
        // Màu nhấn Ralo + khoá phiên bản rv=1 (giao diện gửi kèm toàn bộ cài đặt) phải lưu được; rv khác 1 bị từ chối.
        assert_eq!(store.update_appearance(&json!({"accent":"ralo","rv":1})).unwrap(), json!({"accent":"ralo","rv":1}));
        assert!(store.update_appearance(&json!({"rv":2})).is_err());
        for fsize in ["auto", "sm", "md", "lg", "xl"] {
            assert_eq!(store.update_appearance(&json!({"fsize": fsize})).unwrap()["fsize"], fsize, "cỡ chữ hợp lệ phải lưu được");
        }
        assert!(store.update_appearance(&json!({"fsize": "huge"})).is_err());
        assert!(store.update_appearance(&json!({"fsize": 18})).is_err());
    }

    #[test]
    fn appearance_validates_bubble_style_alpha_text_shadow_and_hex_colors() {
        let root = Fixture::new();
        let store = Store::open(&root.0, "fake-own").unwrap();
        let color_keys = ["c_text", "c_text_out", "c_mention", "c_link", "c_quote", "c_meta", "c_bubble_in", "c_bubble_out"];

        for style in ["solid", "glass", "clear"] {
            let saved = store.update_appearance(&json!({"bubble_style": style})).unwrap();
            assert_eq!(saved["bubble_style"], style);
            assert_eq!(Store::open(&root.0, "fake-own").unwrap().appearance()["bubble_style"], style);
        }
        for alpha in [0_u64, 55, 100] {
            let saved = store.update_appearance(&json!({"bubble_alpha": alpha})).unwrap();
            assert_eq!(saved["bubble_alpha"], alpha);
            assert_eq!(Store::open(&root.0, "fake-own").unwrap().appearance()["bubble_alpha"], alpha);
        }
        for shadow in [true, false] {
            let saved = store.update_appearance(&json!({"text_shadow": shadow})).unwrap();
            assert_eq!(saved["text_shadow"], shadow);
            assert_eq!(Store::open(&root.0, "fake-own").unwrap().appearance()["text_shadow"], shadow);
        }

        for key in color_keys {
            for valid_color in ["#a1b2c3", "#ABCDEF", "#000000", ""] {
                let mut obj = serde_json::Map::new();
                obj.insert(key.to_owned(), json!(valid_color));
                let saved = store.update_appearance(&Value::Object(obj)).unwrap();
                assert_eq!(saved[key], valid_color);
                assert_eq!(Store::open(&root.0, "fake-own").unwrap().appearance()[key], valid_color);
            }
        }

        let baseline = json!({
            "bubble_style": "glass",
            "bubble_alpha": 72,
            "text_shadow": true,
            "c_text": "#a1b2c3",
            "c_text_out": "#ABCDEF",
            "c_mention": "#000000",
            "c_link": "#112233",
            "c_quote": "#445566",
            "c_meta": "#778899",
            "c_bubble_in": "#102030",
            "c_bubble_out": ""
        });
        assert_eq!(store.update_appearance(&baseline).unwrap(), baseline);
        assert_eq!(Store::open(&root.0, "fake-own").unwrap().appearance(), baseline);

        for bad_style in [json!("transparent"), json!(""), json!(123)] {
            assert!(store.update_appearance(&json!({"bubble_style": bad_style})).is_err(), "{bad_style}");
        }
        for bad_alpha in [json!(-1), json!(101), json!(55.5), json!("55"), json!(true)] {
            assert!(store.update_appearance(&json!({"bubble_alpha": bad_alpha})).is_err(), "{bad_alpha}");
        }
        for bad_shadow in [json!("true"), json!(1), json!(null)] {
            assert!(store.update_appearance(&json!({"text_shadow": bad_shadow})).is_err(), "{bad_shadow}");
        }
        let bad_colors = [
            json!("#fff"),
            json!("#12345"),
            json!("#1234567"),
            json!("123456"),
            json!("#gggggg"),
            json!("red"),
            json!("rgba(0,0,0,0.5)"),
            json!("#112233;background:red"),
            json!("url(https://x)"),
            json!("url(javascript:alert(1))"),
            json!(" #112233"),
            json!(123),
            json!(null),
        ];
        for key in color_keys {
            for bad_color in &bad_colors {
                let mut obj = serde_json::Map::new();
                obj.insert(key.to_owned(), bad_color.clone());
                assert!(store.update_appearance(&Value::Object(obj)).is_err(), "{key}: {bad_color}");
            }
        }
        assert!(store.update_appearance(&json!({"c_unknown": "#112233"})).is_err());

        assert_eq!(store.appearance(), baseline, "invalid writes must not corrupt previously saved appearance");
        assert_eq!(Store::open(&root.0, "fake-own").unwrap().appearance(), baseline);
    }

    #[test]
    fn appearance_validates_and_preserves_public_domain() {
        let root = Fixture::new();
        let store = Store::open(&root.0, "fake-own").unwrap();
        assert_eq!(store.public_domain(), None);
        assert_eq!(store.appearance(), json!({}));

        for (raw, expected) in [
            ("  Ralo.Home-Labs.IO.VN ", "ralo.home-labs.io.vn"),
            ("sub.domain.co.uk", "sub.domain.co.uk"),
            ("xn--bcher-kva.example", "xn--bcher-kva.example"),
            ("a1-b2.my-host.vn", "a1-b2.my-host.vn"),
        ] {
            let saved = store.update_appearance(&json!({"ten_mien_cong_khai": raw})).unwrap();
            assert_eq!(saved["ten_mien_cong_khai"], expected);
            assert_eq!(store.public_domain().as_deref(), Some(expected));
            let reopened = Store::open(&root.0, "fake-own").unwrap();
            assert_eq!(reopened.public_domain().as_deref(), Some(expected));
            assert_eq!(reopened.appearance()["ten_mien_cong_khai"], expected);
        }

        let partial = store.update_appearance(&json!({"theme": "dark"})).unwrap();
        assert_eq!(partial["theme"], "dark");
        assert_eq!(partial["ten_mien_cong_khai"], "a1-b2.my-host.vn");
        assert_eq!(store.public_domain().as_deref(), Some("a1-b2.my-host.vn"));

        let over_253 = format!(
            "{}.{}.{}.{}.{}.com",
            "a".repeat(60),
            "b".repeat(60),
            "c".repeat(60),
            "d".repeat(60),
            "e".repeat(10)
        );
        let over_63_label = format!("{}.com", "a".repeat(64));
        let invalid_inputs = [
            json!("http://ralo.home-labs.io.vn"),
            json!("https://ralo.home-labs.io.vn"),
            json!("ralo.home-labs.io.vn/path"),
            json!("ralo.home-labs.io.vn:8095"),
            json!("ralo.home-labs.io.vn?a=1"),
            json!("ralo.home-labs.io.vn#frag"),
            json!("user@ralo.home-labs.io.vn"),
            json!("172.16.10.200"),
            json!("127.0.0.1"),
            json!("localhost"),
            json!("-bad.example.com"),
            json!("bad-.example.com"),
            json!("a..b.com"),
            json!("a b.com"),
            json!("<script>.com"),
            json!(123),
            json!(true),
            json!(over_253),
            json!(over_63_label),
        ];
        for bad in &invalid_inputs {
            assert_eq!(
                store.update_appearance(&json!({"ten_mien_cong_khai": bad})),
                Err("ten_mien_khong_hop_le"),
                "expected invalid for {bad}"
            );
        }
        assert_eq!(store.public_domain().as_deref(), Some("a1-b2.my-host.vn"));
        assert_eq!(store.appearance()["theme"], "dark");

        let cleared = store.update_appearance(&json!({"ten_mien_cong_khai": ""})).unwrap();
        assert_eq!(cleared["ten_mien_cong_khai"], "");
        assert_eq!(store.public_domain(), None);
        assert_eq!(Store::open(&root.0, "fake-own").unwrap().public_domain(), None);

        store.update_appearance(&json!({"ten_mien_cong_khai": "ralo.home-labs.io.vn"})).unwrap();
        let cleared_ws = store.update_appearance(&json!({"ten_mien_cong_khai": "   "})).unwrap();
        assert_eq!(cleared_ws["ten_mien_cong_khai"], "");
        assert_eq!(store.public_domain(), None);
    }

    #[test]
    fn storage_mode_settings_validate_persist_and_default_to_local() {
        let root = Fixture::new();
        let store = Store::open(&root.0, "fake-own").unwrap();
        let d = store.retention();
        assert_eq!((d["mode"].as_str(), d["stream_ttl_s"].as_u64(), d["max_cache_mb"].as_u64()), (Some("local"), Some(600), Some(0)), "mặc định giữ nguyên 0 (không trần do người dùng đặt); trần cứng 16 GiB nằm ở FileInbox");
        let saved = store.update_retention(&json!({"mode":"stream","stream_ttl_s":120,"auto_download":{"photo":{"on":true,"max_mb":5}},"max_cache_mb":500})).unwrap();
        assert_eq!((saved["mode"].as_str(), saved["auto_download"]["photo"]["on"].as_bool(), saved["auto_download"]["photo"]["max_mb"].as_u64(), saved["auto_download"]["file"]["on"].as_bool()), (Some("stream"), Some(true), Some(5), Some(true)));
        assert_eq!(Store::open(&root.0, "fake-own").unwrap().retention()["stream_ttl_s"], 120, "lưu bền qua khởi động lại");
        assert_eq!(store.update_retention(&json!({"mode":"cloud"})), Err("che_do_luu_tru_khong_hop_le"));
        assert_eq!(store.update_retention(&json!({"auto_download":{"photo":{"on":"yes"}}})), Err("tai_tu_dong_khong_hop_le"));
        assert_eq!(store.update_retention(&json!({"auto_download":{"gif":{"on":true}}})), Err("tai_tu_dong_khong_hop_le"));
        assert_eq!(store.update_retention(&json!({"auto_download":{"video":{"max_mb":0}}})), Err("tai_tu_dong_khong_hop_le"));
        assert_eq!(store.update_retention(&json!({"stream_ttl_s":3})), Err("stream_ttl_s_toi_thieu_10"));
        assert_eq!(store.update_retention(&json!({"max_cache_mb":2_000_000})), Err("cai_dat_retention_khong_hop_le"));
        assert_eq!(store.retention()["mode"], "stream", "giá trị sai không làm hỏng cài đặt đang có");
    }

    #[test]
    fn python_schema_restart_dedup_retention_and_account_isolation() {
        let root = Fixture::new();
        // Tạo bằng SQL schema Python, không dùng schema hoặc INSERT của Store.
        let path = root.0.join("messages.db"); let conn = Connection::open(&path).unwrap();
        conn.execute_batch("CREATE TABLE meta(key TEXT PRIMARY KEY,value TEXT NOT NULL); INSERT INTO meta VALUES('account_uid','fake-own'); CREATE TABLE messages(thread_type TEXT NOT NULL,thread_id TEXT NOT NULL,dedup_key TEXT NOT NULL,sender_id TEXT NOT NULL DEFAULT '',msg_id TEXT NOT NULL DEFAULT '',global_msg_id TEXT NOT NULL DEFAULT '',msg_type TEXT NOT NULL DEFAULT '',content TEXT NOT NULL DEFAULT '',ts REAL NOT NULL DEFAULT 0,raw_json TEXT NOT NULL DEFAULT '{}',PRIMARY KEY(thread_type,thread_id,dedup_key));").unwrap();
        conn.execute("INSERT INTO messages(thread_type,thread_id,dedup_key,raw_json,ts) VALUES('user','fake-peer','id:1:fake-peer',?,1)",[message(1,1.0).to_string()]).unwrap(); drop(conn);
        let store = Store::open(&root.0,"fake-own").unwrap();
        assert!(!store.record("user","fake-peer",&message(1,1.0)).unwrap());
        assert!(store.record("user","fake-peer",&message(2,2.0)).unwrap());
        drop(store); let store = Store::open(&root.0,"fake-own").unwrap();
        assert_eq!(store.usage().unwrap()["messages"],2);
        assert!(!store.record("user","fake-peer",&message(2,2.0)).unwrap());
        let (history,more) = store.history("user","fake-peer",1,0,None).unwrap(); assert_eq!(history[0]["id"],"2"); assert!(more);
        assert_eq!(store.history("user","fake-peer",1,1,None).unwrap().0[0]["id"],"1");
        store.update_retention(&json!({"messages_days":0,"max_per_thread":1})).unwrap(); assert_eq!(store.prune(10.0).unwrap(),1);
        store.update_retention(&json!({"messages_days":1,"max_per_thread":0})).unwrap(); assert_eq!(store.prune(1000000.0).unwrap(),1);
        store.record("user","fake-peer",&message(3,3.0)).unwrap();
        let other = Store::open(&root.0,"fake-other").unwrap(); assert_eq!(other.usage().unwrap()["messages"],0); assert_eq!(store.usage().unwrap()["messages"],1);
        #[cfg(unix)] { use std::os::unix::fs::PermissionsExt; assert_eq!(fs::metadata(path).unwrap().permissions().mode() & 0o777,0o600); }
    }

    #[test]
    fn search_history_matches_text_case_and_diacritics_with_scope_and_pagination() {
        // Gấp chuỗi giống plain() ở webui: "ha noi" khớp "Hà Nội", "da xong" khớp "đã xong".
        assert_eq!(fold_search_text("Hà Nội ĐÃ Xong"), "ha noi da xong");
        assert_eq!(fold_search_text("  "), "");
        let root = Fixture::new();
        let store = Store::open(&root.0, "fake-own").unwrap();
        let seed = |kind: &str, thread: &str, id: &str, text: &str, at: f64| {
            store.record(kind, thread, &json!({"id":id,"sender_id":"fake-peer","text":text,"time":at,"raw":{"msgId":id}})).unwrap()
        };
        seed("user", "peer-a", "m1", "Hà Nội họp lúc 9h", 1.0);
        seed("user", "peer-a", "m2", "đã xong báo cáo", 2.0);
        seed("user", "peer-b", "m3", "hà nội mưa to", 3.0);
        seed("group", "grp-1", "m4", "Hà Nội đi chơi", 4.0);
        seed("user", "peer-a", "m5", "không liên quan", 5.0);
        // Tin hệ thống (msg_type system) không lọt vào kết quả tìm.
        store.record("user", "peer-a", &json!({"id":"m6","sender_id":"fake-peer","msg_type":"system","text":"Hà Nội hệ thống","time":6.0,"raw":{"msgId":"m6"}})).unwrap();
        // Không dấu + không phân biệt hoa-thường, mới nhất trước.
        let (hits, total, scanned) = store.search_history("ha noi", None, None, 10, 0).unwrap();
        assert_eq!((total, scanned), (3, 5));
        assert_eq!(hits.iter().map(|m| m["id"].as_str().unwrap()).collect::<Vec<_>>(), vec!["m4", "m3", "m1"]);
        assert_eq!(hits[0]["thread_type"], "group");
        assert_eq!(hits[0]["thread_id"], "grp-1");
        // đ → d.
        let (hits, total, _) = store.search_history("da xong", None, None, 10, 0).unwrap();
        assert_eq!(total, 1);
        assert_eq!(hits[0]["id"], "m2");
        // Phạm vi theo loại hội thoại + theo hội thoại.
        assert_eq!(store.search_history("ha noi", Some("user"), None, 10, 0).unwrap().1, 2);
        assert_eq!(store.search_history("ha noi", Some("group"), None, 10, 0).unwrap().1, 1);
        assert_eq!(store.search_history("ha noi", Some("user"), Some("peer-a"), 10, 0).unwrap().1, 1);
        assert_eq!(store.search_history("ha noi", Some("user"), Some("peer-b"), 10, 0).unwrap().1, 1);
        // Phân trang: tổng vẫn đủ, trang sau lấy đúng phần còn lại.
        let (page1, total, _) = store.search_history("ha noi", None, None, 2, 0).unwrap();
        assert_eq!(total, 3);
        assert_eq!(page1.len(), 2);
        assert_eq!(page1[0]["id"], "m4");
        let (page2, total, _) = store.search_history("ha noi", None, None, 2, 2).unwrap();
        assert_eq!(total, 3);
        assert_eq!(page2.iter().map(|m| m["id"].as_str().unwrap()).collect::<Vec<_>>(), vec!["m1"]);
        assert_eq!(store.search_history("ha noi", None, None, 2, 3).unwrap().0.len(), 0);
        // Không khớp / từ khoá rỗng.
        assert_eq!(store.search_history("khong co", None, None, 10, 0).unwrap(), (Vec::new(), 0, 5));
        assert_eq!(store.search_history("   ", None, None, 10, 0).unwrap(), (Vec::new(), 0, 0));
        assert_eq!(store.search_history("ha noi", None, None, 0, 0).unwrap(), (Vec::new(), 0, 0));
    }
    /// Bảo vệ tương đương: kho lớn hơn một lô quét, ts KHÔNG đơn điệu theo rowid, có tin hệ thống và nhiều hội thoại.
    /// Thứ tự (mới nhất trước, hoà thì rowid lớn trước), `total`, `scanned` và các trang phải đúng bất kể cách quét nội bộ.
    #[test]
    fn search_history_order_total_and_pages_hold_on_a_store_larger_than_one_scan_batch() {
        let root = Fixture::new();
        let store = Store::open(&root.0, "fake-own").unwrap();
        let n = 2500usize;
        // (rowid, ts, id) của các tin phải khớp; dựng song song với dữ liệu để đối chiếu độc lập.
        let mut expected: Vec<(i64, f64, String)> = Vec::new();
        {
            let mut conn = store.conn.lock().unwrap();
            let tx = conn.transaction().unwrap();
            for i in 0..n {
                let kind = if i % 3 == 0 { "group" } else { "user" };
                let thread = format!("t{}", i % 7);
                // ts hoán vị + nhiều tin trùng ts để kiểm tra phép hoà.
                let ts = ((i * 7919) % 1000) as f64;
                let text = if i % 2 == 0 { format!("Hà Nội tin {i}") } else { format!("mưa to tin {i}") };
                let system = i % 11 == 0;
                let raw = json!({"id": format!("m{i}"), "sender_id": "fake-peer", "text": text, "time": ts, "raw": {"msgId": format!("m{i}")}}).to_string();
                tx.execute(
                    "INSERT INTO messages(thread_type,thread_id,dedup_key,sender_id,msg_id,msg_type,content,ts,raw_json) VALUES(?,?,?,?,?,?,?,?,?)",
                    params![kind, thread, format!("id:m{i}"), "fake-peer", format!("m{i}"), if system { "system" } else { "" }, text, ts, raw],
                ).unwrap();
                let rowid = tx.last_insert_rowid();
                if !system && i % 2 == 0 { expected.push((rowid, ts, format!("m{i}"))); }
            }
            tx.commit().unwrap();
        }
        let sorted = |mut v: Vec<(i64, f64, String)>| { v.sort_by(|a, b| b.1.total_cmp(&a.1).then(b.0.cmp(&a.0))); v };
        let all = sorted(expected.clone());
        let ids = |hits: &[Value]| hits.iter().map(|m| m["id"].as_str().unwrap().to_owned()).collect::<Vec<_>>();
        let non_system = (0..n).filter(|i| i % 11 != 0).count();

        let (hits, total, scanned) = store.search_history("ha noi", None, None, 50, 0).unwrap();
        assert_eq!((total, scanned), (all.len(), non_system));
        assert_eq!(ids(&hits), all.iter().take(50).map(|e| e.2.clone()).collect::<Vec<_>>());
        // Trang giữa, đi qua ranh giới lô quét, và trang cuối ngắn hơn count.
        for offset in [37usize, 999, 1000, 1001, all.len() - 7] {
            let (page, total, _) = store.search_history("ha noi", None, None, 50, offset).unwrap();
            assert_eq!(total, all.len(), "offset {offset}");
            assert_eq!(ids(&page), all.iter().skip(offset).take(50).map(|e| e.2.clone()).collect::<Vec<_>>(), "offset {offset}");
        }
        assert!(store.search_history("ha noi", None, None, 50, all.len()).unwrap().0.is_empty());
        // Phạm vi loại + hội thoại.
        let scoped = sorted(expected.iter().filter(|e| {
            let i: usize = e.2[1..].parse().unwrap();
            i % 3 != 0 && i % 7 == 2
        }).cloned().collect());
        let (hits, total, _) = store.search_history("ha noi", Some("user"), Some("t2"), 50, 0).unwrap();
        assert_eq!(total, scoped.len());
        assert_eq!(ids(&hits), scoped.iter().take(50).map(|e| e.2.clone()).collect::<Vec<_>>());
    }
    /// Mọi cỡ lô quét (kể cả 1 dòng/lô) cho đúng cùng kết quả, và kho không bị giữ khoá giữa các lô.
    #[test]
    fn search_history_result_does_not_depend_on_scan_batch_size() {
        let root = Fixture::new();
        let store = Store::open(&root.0, "fake-own").unwrap();
        for i in 0..40usize {
            let text = if i % 3 == 0 { format!("Hà Nội {i}") } else { format!("khác {i}") };
            let ts = ((i * 13) % 9) as f64;
            store.record(if i % 2 == 0 { "user" } else { "group" }, &format!("t{}", i % 4),
                &json!({"id":format!("m{i}"),"sender_id":"fake-peer","text":text,"time":ts,"raw":{"msgId":format!("m{i}")}})).unwrap();
        }
        let reference = store.search_history("ha noi", None, None, 5, 3).unwrap();
        assert_eq!(reference.1, 14);
        for batch in [1usize, 2, 3, 7, 13, 40, 41, 1000] {
            assert_eq!(store.search_history_batched("ha noi", None, None, 5, 3, batch).unwrap(), reference, "batch {batch}");
            let scoped = store.search_history_batched("ha noi", Some("user"), Some("t0"), 50, 0, batch).unwrap();
            assert_eq!(scoped, store.search_history("ha noi", Some("user"), Some("t0"), 50, 0).unwrap(), "batch {batch}");
        }
        // Nhả khoá: một luồng khác ghi được trong lúc luồng này đang tìm lặp lại nhiều lần.
        let store = std::sync::Arc::new(store);
        let searcher = { let store = store.clone(); std::thread::spawn(move || { for _ in 0..50 { store.search_history_batched("ha noi", None, None, 5, 0, 1).unwrap(); } }) };
        for i in 100..140usize {
            store.record("user", "t0", &json!({"id":format!("w{i}"),"sender_id":"fake-peer","text":"ghi song song","time":i as f64,"raw":{"msgId":format!("w{i}")}})).unwrap();
        }
        searcher.join().unwrap();
    }
    #[test]
    fn corrupt_database_and_oversized_message_preserve_old_bytes_and_rows() {
        let root = Fixture::new(); let store = Store::open(&root.0,"fake-own").unwrap();
        store.record("user","fake-peer",&message(1,1.0)).unwrap();
        let mut big = message(2,2.0); big["text"] = json!("x".repeat(MAX_MESSAGE));
        assert_eq!(store.record("user","fake-peer",&big),Err(Error::TooLarge)); assert_eq!(store.usage().unwrap()["messages"],1); drop(store);
        let corrupt = root.0.join("messages.db"); fs::write(&corrupt,b"fake-corrupt-db-keep-me").unwrap();
        assert!(Store::open(&root.0,"fake-own").is_err()); assert_eq!(fs::read(corrupt).unwrap(),b"fake-corrupt-db-keep-me");
    }

    #[test]
    fn threads_uses_contact_name_or_latest_incoming_never_self_or_thread_id() {
        let root = Fixture::new();
        let store = Store::open(&root.0, "fake-own").unwrap();
        store.record("user", "fake-peer-a", &json!({"id":"1","sender_id":"fake-peer-a","sender_name":"Tran Van A","text":"chao","time":1.0,"is_self":false})).unwrap();
        store.record("user", "fake-peer-a", &json!({"id":"2","sender_id":"fake-own","sender_name":"Tôi","text":"ok","time":2.0,"is_self":true})).unwrap();
        store.record("user", "fake-peer-b", &json!({"id":"3","sender_id":"fake-own","sender_name":"Tôi","text":"hi","time":3.0,"is_self":true})).unwrap();
        store.record("group", "fake-grp-1", &json!({"id":"4","sender_id":"fake-peer-a","sender_name":"Tran Van A","text":"hello group","time":4.0,"is_self":false})).unwrap();
        store.record("user", "fake-stranger-1", &json!({"id":"5","sender_id":"fake-stranger-1","sender_name":"","text":"xin chao","time":5.0,"is_self":false})).unwrap();
        store.record("user", "fake-stranger-2", &json!({"id":"6","sender_id":"fake-stranger-2","sender_name":"","text":"hi2","time":6.0,"is_self":false})).unwrap();

        let rows = store.threads().unwrap();
        let find = |id: &str| rows.iter().find(|r| r["thread_id"] == id).unwrap().clone();
        assert_eq!(find("fake-peer-a")["name"], "Tran Van A");
        assert_eq!(find("fake-peer-b")["name"], "Người dùng Ralo");
        assert_eq!(find("fake-grp-1")["name"], "Nhóm Ralo");
        assert_eq!(find("fake-stranger-1")["name"], "Người dùng Ralo");

        let book = Arc::new(ContactBook::default());
        book.update_contacts(&json!({
            "friends": {"rows": [{"id": "fake-peer-b", "name": "Le Thi B"}]},
            "groups": {"rows": [{"id": "fake-grp-1", "name": "Nhom Du An"}]}
        }));
        book.remember_profile("fake-stranger-2", "Khach La");
        store.set_contacts(book);
        let rows = store.threads().unwrap();
        let find = |id: &str| rows.iter().find(|r| r["thread_id"] == id).unwrap().clone();
        assert_eq!(find("fake-peer-a")["name"], "Tran Van A");
        assert_eq!(find("fake-peer-b")["name"], "Le Thi B");
        assert_eq!(find("fake-grp-1")["name"], "Nhom Du An");
        assert_eq!(find("fake-stranger-1")["name"], "Người lạ");
        assert_eq!(find("fake-stranger-2")["name"], "Khach La");
    }

    #[test]
    fn mark_read_reports_whether_unread_changed() {
        let root = Fixture::new();
        let store = Store::open(&root.0, "fake-own").unwrap();
        assert!(!store.mark_read("user", "empty-peer").unwrap());
        store.record("user", "self-only", &json!({"id":"s1","sender_id":"fake-own","text":"out","time":100.0,"is_self":true})).unwrap();
        assert!(!store.mark_read("user", "self-only").unwrap());
        store.record("user", "fake-peer", &json!({"id":"m1","sender_id":"fake-peer","text":"hi","time":100.0,"is_self":false})).unwrap();
        assert!(store.mark_read("user", "fake-peer").unwrap());
        assert!(!store.mark_read("user", "fake-peer").unwrap());
        store.record("user", "fake-peer", &json!({"id":"m2","sender_id":"fake-peer","text":"hi2","time":auth::now() + 10.0,"is_self":false})).unwrap();
        assert!(store.mark_read("user", "fake-peer").unwrap());
        assert!(!store.mark_read("user", "fake-peer").unwrap());
        store.record("group", "fake-group", &json!({"id":"g1","sender_id":"fake-peer","text":"grp","time":100.0,"is_self":false})).unwrap();
        assert!(store.mark_read("group", "fake-group").unwrap());
        assert!(!store.mark_read("group", "fake-group").unwrap());
    }

    #[test]
    fn record_enriches_self_sent_photo_with_album_metadata_from_ws_echo() {
        let root = Fixture::new();
        let store = Store::open(&root.0, "fake-own").unwrap();
        let sent = json!({
            "id": "8534329628475",
            "client_id": "1795753504091",
            "sender_id": "fake-own",
            "sender_name": "Tôi",
            "text": "",
            "time": 1795753504,
            "kind": "photo",
            "direction": "out",
            "is_self": true,
            "file_name": "",
            "file_url": "https://photo-stal-14.zdn.vn/no/fake/photo1.jpg",
            "raw": {"msgId": "8534329628475", "cliMsgId": "1795753504091", "uidFrom": "fake-own", "ts": 1795753504091u64}
        });
        assert!(store.record("user", "fake-peer", &sent).unwrap());

        let echo = json!({
            "id": "8534329628475",
            "client_id": "1795753504091",
            "sender_id": "fake-own",
            "sender_name": "Nguyễn Việt",
            "text": "",
            "time": 1795753504,
            "kind": "photo",
            "direction": "out",
            "is_self": true,
            "file_name": "",
            "file_url": "https://photo-stal-14.zdn.vn/no/fake/photo1.jpg",
            "thumb_url": "https://photo-stal-14.zdn.vn/no/fake/photo1.jpg",
            "raw": {
                "msgId": "8534329628475",
                "cliMsgId": "1795753504091",
                "uidFrom": "fake-own",
                "content": {
                    "href": "https://photo-stal-14.zdn.vn/no/fake/photo1.jpg",
                    "params": "{\"group_layout_id\":1795753504835,\"id_in_group\":0,\"total_item_in_group\":2,\"is_group_layout\":1}",
                    "thumb": "https://photo-stal-14.zdn.vn/no/fake/photo1.jpg"
                },
                "extraData": "{\"groupMediaMsg\":{\"groupLayoutId\":1795753504835}}"
            }
        });
        assert!(!store.record("user", "fake-peer", &echo).unwrap());
        let (history, _) = store.history("user", "fake-peer", 10, 0, None).unwrap();
        assert_eq!(history.len(), 1);
        assert!(history[0]["raw"]["content"]["params"].as_str().unwrap().contains("1795753504835"));
        assert!(history[0]["raw"]["extraData"].as_str().unwrap().contains("1795753504835"));
        assert_eq!(history[0]["thumb_url"], "https://photo-stal-14.zdn.vn/no/fake/photo1.jpg");

        store.change_message("user", "fake-peer", &json!({"globalMsgId": "8534329628475"}), false).unwrap();
        assert!(!store.record("user", "fake-peer", &echo).unwrap());
        let (after_recall, _) = store.history("user", "fake-peer", 10, 0, None).unwrap();
        assert_eq!(after_recall[0]["recalled"], true);
        assert!(after_recall[0].get("file_url").is_none());
    }

    #[test]
    fn m7_attachment_finds_group_video_by_msg_id_and_client_id() {
        let root = Fixture::new();
        let store = Store::open(&root.0, "fake-own").unwrap();
        let video = json!({
            "id": "8533300531212",
            "client_id": "1795735224819",
            "global_msg_id": "",
            "sender_id": "49900021776",
            "sender_name": "Botmitbap",
            "text": "🔔 Phát hiện chuyển động!",
            "time": 1795735224,
            "kind": "video",
            "direction": "in",
            "is_self": false,
            "file_name": "🔔 Phát hiện chuyển động!",
            "file_ext": "",
            "file_size": 1526026,
            "file_url": "https://fg41.dlfl.vn/fake/video.mp4",
            "thumb_url": "https://fg40.dlfl.vn/fake/thumb.jpg",
            "raw": {
                "msgId": "8533300531212",
                "cliMsgId": "1795735224819",
                "msgType": "chat.video.msg",
                "content": {
                    "href": "https://fg41.dlfl.vn/fake/video.mp4",
                    "thumb": "https://fg40.dlfl.vn/fake/thumb.jpg"
                }
            }
        });
        assert!(store.record("group", "7953696368991176113", &video).unwrap());
        assert_eq!(store.m7_attachment("group", "7953696368991176113", "8533300531212").unwrap().unwrap()["id"], "8533300531212");
        assert_eq!(store.m7_attachment("group", "7953696368991176113", "1795735224819").unwrap().unwrap()["id"], "8533300531212");
        assert!(store.m7_attachment("group", "7953696368991176113", "").unwrap().is_none());
    }

    #[test]
    fn mark_read_up_to_never_rewinds_and_left_groups_hide_thread_without_deleting_messages() {
        let root = Fixture::new();
        let store = Store::open(&root.0, "fake-own").unwrap();
        store.record("user", "peer-a", &json!({"id":"m1","sender_id":"peer-a","text":"1","time":100.0,"is_self":false})).unwrap();
        store.record("user", "peer-a", &json!({"id":"m2","sender_id":"peer-a","text":"2","time":200.0,"is_self":false})).unwrap();
        store.record("user", "peer-a", &json!({"id":"m3","sender_id":"peer-a","text":"3","time":300.0,"is_self":false})).unwrap();
        assert_eq!(store.mark_read_up_to("user", "peer-a", Some(200.0), None).unwrap(), (true, 1));
        assert_eq!(store.mark_read_up_to("user", "peer-a", Some(100.0), None).unwrap(), (false, 1));
        assert_eq!(store.mark_read_up_to("user", "peer-a", None, Some("m3")).unwrap(), (true, 0));

        store.record("group", "7207174697869896661", &json!({"id":"gm1","sender_id":"peer-a","text":"old","time":400.0,"is_self":false})).unwrap();
        assert!(store.threads().unwrap().iter().any(|t| t["thread_id"] == "7207174697869896661"));
        assert!(store.mark_group_left("7207174697869896661").unwrap());
        assert!(!store.mark_group_left("7207174697869896661").unwrap());
        assert!(!store.threads().unwrap().iter().any(|t| t["thread_id"] == "7207174697869896661"));
        assert_eq!(store.history("group", "7207174697869896661", 10, 0, None).unwrap().0.len(), 1);
        assert!(store.unmark_group_left("7207174697869896661").unwrap());
        assert!(store.threads().unwrap().iter().any(|t| t["thread_id"] == "7207174697869896661"));
    }

    #[test]
    fn record_respects_retention_exceptions_for_max_per_thread() {
        let root = Fixture::new();
        let store = Store::open(&root.0, "fake-own").unwrap();
        store
            .update_retention(&json!({
                "max_per_thread": 2,
                "exceptions": [{"thread_type": "user", "thread_id": "u-keep", "days": 0}]
            }))
            .unwrap();
        for i in 1..=4 {
            assert!(store.record("user", "u-keep", &message(i, i as f64)).unwrap());
            assert!(store.record("user", "u-cap", &message(10 + i, i as f64)).unwrap());
        }
        assert_eq!(store.history("user", "u-keep", 50, 0, None).unwrap().0.len(), 4);
        assert_eq!(store.history("user", "u-cap", 50, 0, None).unwrap().0.len(), 2);
    }

    #[test]
    fn change_message_and_mark_read_up_to_handle_numeric_ids_and_unknown_msg_id() {
        let root = Fixture::new();
        let store = Store::open(&root.0, "fake-own").unwrap();
        assert!(
            store
                .record(
                    "user",
                    "peer-num",
                    &json!({
                        "id": "9001",
                        "sender_id": "peer-num",
                        "text": "0",
                        "time": 100.0,
                        "is_self": false,
                        "raw": {"msgId": 9001, "cliMsgId": 777888}
                    })
                )
                .unwrap()
        );
        let thread = store
            .threads()
            .unwrap()
            .into_iter()
            .find(|t| t["thread_id"] == "peer-num")
            .unwrap();
        assert_eq!(thread["last_text"], "0");

        assert_eq!(
            store.mark_read_up_to("user", "peer-num", None, Some("missing-id")).unwrap(),
            (false, 1)
        );
        assert_eq!(
            store.mark_read_up_to("user", "peer-num", None, Some("9001")).unwrap(),
            (true, 0)
        );

        let changed = store
            .change_message("user", "peer-num", &json!({"clientDelMsgId": "777888"}), false)
            .unwrap();
        assert_eq!(changed, vec!["9001"]);
        let (history, _) = store.history("user", "peer-num", 10, 0, None).unwrap();
        assert_eq!(history[0]["recalled"], true);
    }

    #[test]
    fn record_blocks_same_msg_id_or_global_msg_id_with_different_sender_and_keeps_existing() {
        let root = Fixture::new();
        let store = Store::open(&root.0, "fake-own").unwrap();
        let original = json!({
            "id": "8534000111222",
            "global_msg_id": "999000111",
            "sender_id": "fake-own",
            "sender_name": "Tôi",
            "text": "tin ban dau",
            "time": 100.0,
            "is_self": true,
            "raw": {"msgId": "8534000111222", "globalMsgId": "999000111"}
        });
        assert!(store.record("user", "fake-peer", &original).unwrap());

        let dup_same_msg_id = json!({
            "id": "8534000111222",
            "sender_id": "fake-uin",
            "sender_name": "Nguoi khac",
            "text": "ban trung msg_id",
            "time": 101.0,
            "is_self": false,
            "raw": {"msgId": "8534000111222"}
        });
        assert!(!store.record("user", "fake-peer", &dup_same_msg_id).unwrap());

        let dup_same_global_id = json!({
            "id": "8534000111999",
            "global_msg_id": "999000111",
            "sender_id": "fake-uin",
            "sender_name": "Nguoi khac",
            "text": "ban trung global_msg_id",
            "time": 102.0,
            "is_self": false,
            "raw": {"msgId": "8534000111999", "globalMsgId": "999000111"}
        });
        assert!(!store.record("user", "fake-peer", &dup_same_global_id).unwrap());

        let dup_raw_global_matches_msg_id = json!({
            "id": "8534000111888",
            "sender_id": "other-sender",
            "text": "ban trung raw.globalMsgId",
            "time": 103.0,
            "raw": {"msgId": "8534000111888", "globalMsgId": "8534000111222"}
        });
        assert!(!store.record("user", "fake-peer", &dup_raw_global_matches_msg_id).unwrap());

        let (history, _) = store.history("user", "fake-peer", 10, 0, None).unwrap();
        assert_eq!(history.len(), 1);
        assert_eq!(history[0]["sender_id"], "fake-own");
        assert_eq!(history[0]["text"], "tin ban dau");

        // Hội thoại khác có thể ghi cùng msgId; id="0" không chặn tin khác.
        assert!(store.record("user", "other-peer", &dup_same_msg_id).unwrap());
        assert!(store.record("user", "fake-peer", &json!({"id":"0","sender_id":"fake-peer","text":"tin 0 a","time":104.0})).unwrap());
        assert!(store.record("user", "fake-peer", &json!({"id":"0","sender_id":"fake-peer","text":"tin 0 b","time":105.0})).unwrap());
    }

    #[test]
    fn migration_dedups_keeps_richest_rewrites_own_uin_backs_up_and_is_idempotent() {
        let root = Fixture::new();
        let db_path = root.0.join("messages.db");
        let conn = Connection::open(&db_path).unwrap();
        conn.execute_batch(SCHEMA).unwrap();
        conn.execute("INSERT OR REPLACE INTO meta(key,value) VALUES('account_uid','uid-real')", []).unwrap();

        // 1) Trùng cùng msg_id trong peer-1: bản sau (rowid lớn hơn) giàu hơn bản đầu -> giữ bản sau.
        let poor_dup = json!({
            "id": "m-dup-1",
            "sender_id": "uin-old",
            "sender_name": "uin-old",
            "text": "[Hình ảnh]",
            "time": 10.0,
            "raw": {"msgId": "m-dup-1"}
        });
        let rich_dup = json!({
            "id": "m-dup-1",
            "sender_id": "uid-real",
            "sender_name": "",
            "text": "",
            "time": 10.0,
            "is_self": true,
            "direction": "out",
            "file_url": "https://example.com/a.jpg",
            "thumb_url": "https://example.com/t.jpg",
            "raw": {"msgId": "m-dup-1", "content": {"href": "https://example.com/a.jpg"}}
        });
        conn.execute(
            "INSERT INTO messages(thread_type,thread_id,dedup_key,sender_id,msg_id,global_msg_id,ts,raw_json) VALUES('user','peer-1','id:m-dup-1:uin-old','uin-old','m-dup-1','',10.0,?)",
            params![poor_dup.to_string()],
        ).unwrap();
        conn.execute(
            "INSERT INTO messages(thread_type,thread_id,dedup_key,sender_id,msg_id,global_msg_id,ts,raw_json) VALUES('user','peer-1','id:m-dup-1:uid-real','uid-real','m-dup-1','',10.0,?)",
            params![rich_dup.to_string()],
        ).unwrap();

        // 2) Trùng cùng global_msg_id trong grp-1 với điểm hoà nhau -> giữ rowid nhỏ hơn (c1).
        let tie_1 = json!({"id": "c1", "global_msg_id": "g-tie-1", "sender_id": "peer-x", "text": "chao", "time": 20.0, "raw": {"msgId": "c1"}});
        let tie_2 = json!({"id": "c2", "global_msg_id": "g-tie-1", "sender_id": "peer-x", "text": "chao", "time": 20.0, "raw": {"msgId": "c2"}});
        conn.execute(
            "INSERT INTO messages(thread_type,thread_id,dedup_key,sender_id,msg_id,global_msg_id,ts,raw_json) VALUES('group','grp-1','id:c1:peer-x','peer-x','c1','g-tie-1',20.0,?)",
            params![tie_1.to_string()],
        ).unwrap();
        conn.execute(
            "INSERT INTO messages(thread_type,thread_id,dedup_key,sender_id,msg_id,global_msg_id,ts,raw_json) VALUES('group','grp-1','id:c2:peer-x','peer-x','c2','g-tie-1',20.0,?)",
            params![tie_2.to_string()],
        ).unwrap();

        // 3) Tin của chính mình lưu dưới own_uin trong peer-2 -> viết lại sang uid-real.
        let own_uin_msg = json!({
            "id": "m-uin-1",
            "sender_id": "uin-old",
            "sender_name": "uin-old",
            "is_self": false,
            "direction": "in",
            "text": "tu thiet bi khac",
            "time": 30.0,
            "raw": {"msgId": "m-uin-1", "uidFrom": "uin-old", "idTo": "uid-real"}
        });
        conn.execute(
            "INSERT INTO messages(thread_type,thread_id,dedup_key,sender_id,msg_id,global_msg_id,ts,raw_json) VALUES('user','peer-2','id:m-uin-1:uin-old','uin-old','m-uin-1','',30.0,?)",
            params![own_uin_msg.to_string()],
        ).unwrap();

        // 4) Va chạm dedup_key khi đổi sender_id uin-old -> uid-real trong peer-3: giữ bản giàu hơn.
        let col_poor = json!({
            "id": "m-col-1",
            "sender_id": "uin-old",
            "text": "[Hình ảnh]",
            "time": 40.0,
            "raw": {"msgId": "m-col-1"}
        });
        let col_rich = json!({
            "id": "m-col-1",
            "sender_id": "uid-real",
            "is_self": true,
            "direction": "out",
            "text": "",
            "time": 40.0,
            "file_url": "https://example.com/col.jpg",
            "raw": {"msgId": "m-col-1", "content": {"href": "https://example.com/col.jpg"}}
        });
        conn.execute(
            "INSERT INTO messages(thread_type,thread_id,dedup_key,sender_id,msg_id,global_msg_id,ts,raw_json) VALUES('user','peer-3','id:m-col-1:uin-old','uin-old','m-col-1','',40.0,?)",
            params![col_poor.to_string()],
        ).unwrap();
        conn.execute(
            "INSERT INTO messages(thread_type,thread_id,dedup_key,sender_id,msg_id,global_msg_id,ts,raw_json) VALUES('user','peer-3','id:m-col-1:uid-real','uid-real','m-col-2','',40.0,?)",
            params![col_rich.to_string()],
        ).unwrap();
        drop(conn);

        let store = Store::open_with_uin(&root.0, "uid-real", Some("uin-old")).unwrap();
        let backups_after_first: Vec<PathBuf> = fs::read_dir(&root.0)
            .unwrap()
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with("messages.db.truoc-don-trung-")))
            .collect();
        assert_eq!(backups_after_first.len(), 1);
        assert_eq!(store.usage().unwrap()["messages"], 4);

        let (p1, _) = store.history("user", "peer-1", 10, 0, None).unwrap();
        assert_eq!(p1.len(), 1);
        assert_eq!(p1[0]["file_url"], "https://example.com/a.jpg");

        let (g1, _) = store.history("group", "grp-1", 10, 0, None).unwrap();
        assert_eq!(g1.len(), 1);
        assert_eq!(g1[0]["id"], "c1");

        let (p2, _) = store.history("user", "peer-2", 10, 0, None).unwrap();
        assert_eq!(p2.len(), 1);
        assert_eq!(p2[0]["sender_id"], "uid-real");
        assert_eq!(p2[0]["is_self"], true);
        assert_eq!(p2[0]["direction"], "out");
        assert_eq!(p2[0]["sender_name"], "");
        assert_eq!(p2[0]["raw"]["uidFrom"], "uid-real");
        assert_eq!(p2[0]["raw"]["idTo"], "peer-2");

        let (p3, _) = store.history("user", "peer-3", 10, 0, None).unwrap();
        assert_eq!(p3.len(), 1);
        assert_eq!(p3[0]["file_url"], "https://example.com/col.jpg");
        drop(store);

        // Mở lại cùng (uid, own_uin) -> idempotent, không tạo thêm bản sao lưu.
        let store2 = Store::open_with_uin(&root.0, "uid-real", Some("uin-old")).unwrap();
        assert_eq!(store2.usage().unwrap()["messages"], 4);
        let backups_after_second: usize = fs::read_dir(&root.0)
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| e.file_name().to_str().is_some_and(|n| n.starts_with("messages.db.truoc-don-trung-")))
            .count();
        assert_eq!(backups_after_second, 1);
    }

    #[test]
    fn sticker_dedup_prefers_richer_sticker_in_record_and_migration() {
        // 1) Store::record: bản sticker nghèo lưu trước -> bản giàu đến sau (cùng dedup_key và khác dedup_key/cùng msg_id)
        // đều trả Ok(false) (không tạo dòng trùng) và làm giàu bản đã lưu.
        let root = Fixture::new();
        let store = Store::open(&root.0, "uid-real").unwrap();
        let poor_same_key = json!({
            "id": "stk-1",
            "sender_id": "peer-1",
            "kind": "system",
            "text": "[Sticker]",
            "time": 100.0,
            "sticker": null,
            "raw": {"msgId": "stk-1", "msgType": "chat.sticker", "content": "[Sticker]"}
        });
        assert!(store.record("user", "peer-1", &poor_same_key).unwrap());

        let rich_same_key = json!({
            "id": "stk-1",
            "sender_id": "peer-1",
            "kind": "sticker",
            "text": "[Sticker]",
            "time": 100.0,
            "sticker": {"id": "54321", "cat_id": "100", "type": 1},
            "raw": {"msgId": "stk-1", "msgType": "chat.sticker", "content": {"catId": 100, "id": 54321, "type": 1}}
        });
        assert!(!store.record("user", "peer-1", &rich_same_key).unwrap());

        let (hist1, _) = store.history("user", "peer-1", 10, 0, None).unwrap();
        assert_eq!(hist1.len(), 1);
        assert_eq!(hist1[0]["kind"], "sticker");
        assert_eq!(hist1[0]["sticker"], json!({"id": "54321", "cat_id": "100", "type": 1}));
        assert_eq!(hist1[0]["raw"]["content"], json!({"catId": 100, "id": 54321, "type": 1}));

        // Bản nghèo lưu trước với sender khác (dedup_key khác), bản giàu cùng msg_id đến sau -> vẫn làm giàu.
        let poor_diff_key = json!({
            "id": "stk-2",
            "sender_id": "uin-old",
            "kind": "system",
            "text": "[Sticker]",
            "time": 101.0,
            "sticker": null,
            "raw": {"msgId": "stk-2", "msgType": "chat.sticker", "content": "[Sticker]"}
        });
        assert!(store.record("user", "peer-2", &poor_diff_key).unwrap());

        let rich_diff_key = json!({
            "id": "stk-2",
            "sender_id": "uid-real",
            "kind": "sticker",
            "text": "[Sticker]",
            "time": 101.0,
            "sticker": {"id": "54321", "cat_id": "100", "type": 1},
            "raw": {"msgId": "stk-2", "msgType": "chat.sticker", "content": {"catId": 100, "id": 54321, "type": 1}}
        });
        assert!(!store.record("user", "peer-2", &rich_diff_key).unwrap());

        let (hist2, _) = store.history("user", "peer-2", 10, 0, None).unwrap();
        assert_eq!(hist2.len(), 1);
        assert_eq!(hist2[0]["kind"], "sticker");
        assert_eq!(hist2[0]["sticker"], json!({"id": "54321", "cat_id": "100", "type": 1}));
        assert_eq!(hist2[0]["raw"]["content"], json!({"catId": 100, "id": 54321, "type": 1}));

        // 2) Store::record: bản sticker giàu lưu trước -> bản nghèo đến sau KHÔNG được làm nghèo đi.
        let rich_first = json!({
            "id": "stk-3",
            "sender_id": "peer-3",
            "kind": "sticker",
            "text": "[Sticker]",
            "time": 102.0,
            "sticker": {"id": "54321", "cat_id": "100", "type": 1},
            "raw": {"msgId": "stk-3", "msgType": "chat.sticker", "content": {"catId": 100, "id": 54321, "type": 1}}
        });
        assert!(store.record("user", "peer-3", &rich_first).unwrap());

        let poor_later = json!({
            "id": "stk-3",
            "sender_id": "peer-3",
            "kind": "system",
            "text": "[Sticker]",
            "time": 102.0,
            "sticker": null,
            "raw": {"msgId": "stk-3", "msgType": "chat.sticker", "content": "[Sticker]"}
        });
        assert!(!store.record("user", "peer-3", &poor_later).unwrap());

        let (hist3, _) = store.history("user", "peer-3", 10, 0, None).unwrap();
        assert_eq!(hist3.len(), 1);
        assert_eq!(hist3[0]["kind"], "sticker");
        assert_eq!(hist3[0]["sticker"], json!({"id": "54321", "cat_id": "100", "type": 1}));
        assert_eq!(hist3[0]["raw"]["content"], json!({"catId": 100, "id": 54321, "type": 1}));
        drop(store);

        // 3) Store::open_with_uin migration: bản nghèo mang sender_id="uid-real", bản giàu mang sender_id="uin-old"
        // -> giữ bản giàu và viết lại sender_id thành "uid-real".
        let mig_root = Fixture::new();
        let db_path = mig_root.0.join("messages.db");
        let conn = Connection::open(&db_path).unwrap();
        conn.execute_batch(SCHEMA).unwrap();
        conn.execute("INSERT OR REPLACE INTO meta(key,value) VALUES('account_uid','uid-real')", []).unwrap();
        let mig_poor = json!({
            "id": "m-stk-mig",
            "sender_id": "uid-real",
            "kind": "system",
            "text": "[Sticker]",
            "time": 50.0,
            "sticker": null,
            "raw": {"msgId": "m-stk-mig", "uidFrom": "uid-real", "msgType": "chat.sticker", "content": "[Sticker]"}
        });
        let mig_rich = json!({
            "id": "m-stk-mig",
            "sender_id": "uin-old",
            "kind": "sticker",
            "text": "[Sticker]",
            "time": 50.0,
            "sticker": {"id": "54321", "cat_id": "100", "type": 1},
            "raw": {"msgId": "m-stk-mig", "uidFrom": "uin-old", "msgType": "chat.sticker", "content": {"catId": 100, "id": 54321, "type": 1}}
        });
        conn.execute(
            "INSERT INTO messages(thread_type,thread_id,dedup_key,sender_id,msg_id,global_msg_id,ts,raw_json) VALUES('user','peer-mig','id:m-stk-mig:uid-real','uid-real','m-stk-mig','',50.0,?)",
            params![mig_poor.to_string()],
        ).unwrap();
        conn.execute(
            "INSERT INTO messages(thread_type,thread_id,dedup_key,sender_id,msg_id,global_msg_id,ts,raw_json) VALUES('user','peer-mig','id:m-stk-mig:uin-old','uin-old','m-stk-mig','',50.0,?)",
            params![mig_rich.to_string()],
        ).unwrap();
        drop(conn);

        let mig_store = Store::open_with_uin(&mig_root.0, "uid-real", Some("uin-old")).unwrap();
        let (mig_hist, _) = mig_store.history("user", "peer-mig", 10, 0, None).unwrap();
        assert_eq!(mig_hist.len(), 1);
        assert_eq!(mig_hist[0]["sender_id"], "uid-real");
        assert_eq!(mig_hist[0]["kind"], "sticker");
        assert_eq!(mig_hist[0]["sticker"], json!({"id": "54321", "cat_id": "100", "type": 1}));
        assert_eq!(mig_hist[0]["raw"]["content"], json!({"catId": 100, "id": 54321, "type": 1}));

        // 4) message_richness: sticker đã thu hồi vẫn thắng sticker giàu chưa thu hồi.
        let recalled_stk = json!({
            "id": "stk-rec",
            "sender_id": "peer-1",
            "kind": "system",
            "text": "Tin nhắn đã được thu hồi",
            "recalled": true,
            "raw": {"msgId": "stk-rec"}
        });
        let rich_stk = json!({
            "id": "stk-rec",
            "sender_id": "peer-1",
            "kind": "sticker",
            "text": "[Sticker]",
            "sticker": {"id": "54321", "cat_id": "100", "type": 1},
            "raw": {"msgId": "stk-rec", "msgType": "chat.sticker", "content": {"catId": 100, "id": 54321, "type": 1}}
        });
        let recalled_s = recalled_stk.to_string();
        let rich_s = rich_stk.to_string();
        assert!(
            message_richness(&recalled_stk, "peer-1", "uid-real", None, recalled_s.len())
                > message_richness(&rich_stk, "peer-1", "uid-real", None, rich_s.len())
        );
    }

    #[test]
    fn sync_checkpoint_persists_across_reopen() {
        let root = Fixture::new();
        let store = Store::open(&root.0, "fake-own").unwrap();
        assert_eq!(store.get_sync_checkpoint().unwrap(), SyncCheckpoint::default());

        let mut watermarks = HashMap::new();
        watermarks.insert("user:peer-1".to_string(), (42u64, 1_700_000_123i64));
        watermarks.insert("group:grp-9".to_string(), (100u64, 1_700_000_456i64));
        let cp = SyncCheckpoint {
            last_seq_id: 987_654i64,
            last_sync_at: 1_700_000_999i64,
            full_completed: true,
            thread_watermarks: watermarks,
        };
        store.save_sync_checkpoint(&cp).unwrap();
        assert_eq!(store.get_sync_checkpoint().unwrap(), cp);
        drop(store);

        let reopened = Store::open(&root.0, "fake-own").unwrap();
        assert_eq!(reopened.get_sync_checkpoint().unwrap(), cp);
    }

    #[test]
    fn duplicate_with_mentions_enriches_poor_record_live_and_batch() {
        // 29/11: tin từ sao lưu điện thoại / bản lưu tự gửi cũ thiếu mentions ⇒ bản đầy đủ cùng msg_id phải bổ sung, không bị bỏ vì trùng.
        let root = crate::test_support::Fixture::new();
        let store = Store::open(&root.0, "fake-own").unwrap();
        let poor = |id: &str| json!({"id":id,"sender_id":"peer","text":"@Tên chào","time":100.0,"kind":"text","raw":{"msgId":id,"content":"@Tên chào"}});
        let rich = |id: &str| json!({"id":id,"sender_id":"peer","text":"@Tên chào","time":100.0,"kind":"text",
            "mentions":[{"uid":"fake-peer","pos":0,"len":4,"type":0}],"raw":{"msgId":id,"content":"@Tên chào"}});
        assert!(store.record("group", "g-1", &poor("m-1")).unwrap());
        assert!(!store.record("group", "g-1", &rich("m-1")).unwrap());
        assert!(store.record("group", "g-1", &poor("m-2")).unwrap());
        let items = vec![("group".to_string(), "g-1".to_string(), rich("m-2"))];
        store.record_history_batch(&items, &HashMap::new(), &HashSet::new(), &[]).unwrap();
        let (h, _) = store.history("group", "g-1", 5, 0, None).unwrap();
        assert_eq!(h.len(), 2, "không được nhân đôi tin");
        for m in &h {
            assert_eq!(m["mentions"][0]["uid"], "fake-peer", "{m}");
        }
    }

    #[test]
    fn record_history_batch_dedup_enrichment_reads_and_20k_perf() {
        let root = Fixture::new();
        let store = Store::open(&root.0, "uid-own").unwrap();
        store
            .update_retention(&json!({
                "max_per_thread": 20000,
                "exceptions": [{"thread_type": "user", "thread_id": "u-exempt", "days": 0}]
            }))
            .unwrap();

        let poor_stk = json!({
            "id": "stk-b1",
            "global_msg_id": "g-stk-b1",
            "sender_id": "u1",
            "kind": "system",
            "text": "[Sticker]",
            "time": 1_700_000_100.0,
            "sticker": null,
            "raw": {"msgId": "stk-b1", "globalMsgId": "g-stk-b1", "msgType": "chat.sticker", "content": "[Sticker]"}
        });
        let rich_stk_dup = json!({
            "id": "stk-b1-alt",
            "global_msg_id": "g-stk-b1",
            "sender_id": "u1",
            "kind": "sticker",
            "text": "[Sticker]",
            "time": 1_700_000_100.0,
            "sticker": {"id": "777", "cat_id": "12", "type": 1},
            "raw": {"msgId": "stk-b1-alt", "globalMsgId": "g-stk-b1", "msgType": "chat.sticker", "content": {"catId": 12, "id": 777, "type": 1}}
        });
        let plain_1 = json!({
            "id": "txt-1",
            "sender_id": "u1",
            "text": "hello",
            "time": 1_700_000_110.0,
            "raw": {"msgId": "txt-1", "content": "hello"}
        });
        let plain_dup = json!({
            "id": "txt-1",
            "sender_id": "u1-alt",
            "text": "hello dup",
            "time": 1_700_000_110.0,
            "raw": {"msgId": "txt-1", "content": "hello dup"}
        });
        let u2_msg1 = json!({
            "id": "u2-m1",
            "global_msg_id": "u2-g1",
            "sender_id": "u2",
            "text": "m1",
            "time": 200.0,
            "raw": {"msgId": "u2-m1", "globalMsgId": "u2-g1"}
        });
        let u2_msg2 = json!({
            "id": "u2-m2",
            "sender_id": "u2",
            "text": "m2",
            "time": 250.0,
            "raw": {"msgId": "u2-m2"}
        });
        let mut oversized = json!({
            "id": "big-1",
            "sender_id": "u1",
            "time": 300.0,
            "raw": {"msgId": "big-1"}
        });
        oversized["text"] = json!("x".repeat(MAX_MESSAGE));

        let items = vec![
            ("user".to_string(), "u1".to_string(), poor_stk),
            ("user".to_string(), "u1".to_string(), rich_stk_dup),
            ("user".to_string(), "u1".to_string(), plain_1),
            ("user".to_string(), "u1".to_string(), plain_dup),
            ("user".to_string(), "u2".to_string(), u2_msg1),
            ("user".to_string(), "u2".to_string(), u2_msg2),
            ("user".to_string(), "u1".to_string(), oversized),
        ];

        let mut read_upto = HashMap::new();
        read_upto.insert(("user".to_string(), "u1".to_string()), 1_700_000_105_000.0f64); // ms -> 1_700_000_105.0s
        let mut read_to_latest = HashSet::new();
        read_to_latest.insert(("user".to_string(), "u-exempt".to_string()));
        let seen_events = vec![
            ("user".to_string(), "u2".to_string(), None, Some("u2-g1".to_string())),
            ("user".to_string(), "u2".to_string(), None, Some("missing-msg-id".to_string())),
        ];

        let res = store
            .record_history_batch(&items, &read_upto, &read_to_latest, &seen_events)
            .unwrap();
        assert_eq!(res.added, 4);
        assert_eq!(res.dups, 2);
        assert_eq!(res.skipped_too_large, 1);
        assert_eq!(res.read_points, 3);
        assert!(res.threads.contains(&("user".to_string(), "u1".to_string())));
        assert!(res.threads.contains(&("user".to_string(), "u2".to_string())));

        let (u1_hist, _) = store.history("user", "u1", 10, 0, None).unwrap();
        assert_eq!(u1_hist.len(), 2);
        assert_eq!(u1_hist[0]["kind"], "sticker");
        assert_eq!(u1_hist[0]["sticker"], json!({"id": "777", "cat_id": "12", "type": 1}));
        assert_eq!(u1_hist[1]["text"], "hello");

        let stats = store.thread_stats().unwrap();
        let u1_stats = stats.get(&("user".to_string(), "u1".to_string())).unwrap();
        assert_eq!(u1_stats.count, 2);
        assert_eq!(u1_stats.min_ts, 1_700_000_100.0);
        assert_eq!(u1_stats.max_ts, 1_700_000_110.0);

        let u2_stats = stats.get(&("user".to_string(), "u2".to_string())).unwrap();
        assert_eq!(u2_stats.count, 2);
        assert_eq!(u2_stats.min_ts, 200.0);
        assert_eq!(u2_stats.max_ts, 250.0);

        // u1 has reads.ts=1_700_000_105.0 (only txt-1 at 1_700_000_110.0 unread -> 1); u2 has reads.ts=200.0 (only m2 at 250.0 unread -> 1).
        let (changed_u1, left_u1) = store.mark_read_up_to("user", "u1", Some(1_700_000_105.0), None).unwrap();
        assert!(!changed_u1);
        assert_eq!(left_u1, 1);
        let (changed_u2, left_u2) = store.mark_read_up_to("user", "u2", Some(200.0), None).unwrap();
        assert!(!changed_u2);
        assert_eq!(left_u2, 1);

        // 20,000-message batch benchmark
        let total_20k: usize = 20_000usize;
        let mut batch_20k = Vec::with_capacity(total_20k);
        for i in 0usize..total_20k {
            let thread = format!("perf-t-{}", i % 50usize);
            let ts = 1_700_000_000.0f64 + (i as f64);
            let mid = format!("perf-m-{i}");
            batch_20k.push((
                "group".to_string(),
                thread,
                json!({
                    "id": mid,
                    "global_msg_id": format!("perf-g-{i}"),
                    "sender_id": "peer-perf",
                    "text": "tin nhan dong bo nhanh",
                    "time": ts,
                    "raw": {"msgId": format!("perf-m-{i}")}
                }),
            ));
        }
        let empty_upto = HashMap::new();
        let empty_latest = HashSet::new();
        let t0 = Instant::now();
        let perf_res = store
            .record_history_batch(&batch_20k, &empty_upto, &empty_latest, &[])
            .unwrap();
        let secs = t0.elapsed().as_secs_f64().max(1e-6f64);
        let msgs_per_min = (perf_res.added as f64 / secs) * 60.0f64;
        assert_eq!(perf_res.added, total_20k);
        assert!(
            msgs_per_min >= 10_000.0f64,
            "expected >= 10000 msgs/min, got {msgs_per_min:.1}"
        );
    }

    #[test]
    fn release_memory_truncates_wal_and_reclaims_rss_after_bulk_import() {
        let root = Fixture::new();
        let store = Store::open(&root.0, "fake-own").unwrap();
        let rss_before = process_rss_kib();

        let padding = "x".repeat(1450usize);
        for batch_idx in 0usize..10usize {
            let mut batch: Vec<(String, String, Value)> = Vec::with_capacity(2_000usize);
            for item_idx in 0usize..2_000usize {
                let idx = batch_idx * 2_000usize + item_idx;
                let thread = format!("rss-t-{}", idx % 40usize);
                let ts = 1_700_000_000.0f64 + (idx as f64);
                let mid = format!("rss-m-{idx}");
                batch.push((
                    "group".to_string(),
                    thread,
                    json!({
                        "id": mid,
                        "global_msg_id": format!("rss-g-{idx}"),
                        "sender_id": "peer-rss",
                        "text": format!("tin nhan dong bo {idx}"),
                        "time": ts,
                        "raw": {
                            "msgId": format!("rss-m-{idx}"),
                            "payload": padding,
                        }
                    }),
                ));
            }
            let res = store
                .record_history_batch(&batch, &HashMap::new(), &HashSet::new(), &[])
                .unwrap();
            assert_eq!(res.added, 2_000usize);
            drop(batch);
        }
        drop(padding);

        let rss_after_import = process_rss_kib();
        let trimmed = store.release_memory();
        let rss_after_release = process_rss_kib();
        eprintln!(
            "[test_rss] before={rss_before:?} after_import={rss_after_import:?} after_release={rss_after_release:?} trimmed={trimmed}"
        );

        assert_eq!(store.usage().unwrap()["messages"].as_u64(), Some(20_000u64));
        let wal_path = root.0.join("messages.db-wal");
        if wal_path.exists() {
            assert_eq!(fs::metadata(&wal_path).unwrap().len(), 0u64);
        }
        #[cfg(all(target_os = "linux", target_env = "gnu"))]
        assert!(trimmed);
        #[cfg(all(target_os = "linux", target_env = "gnu"))]
        assert!(rss_after_release.unwrap() < rss_after_import.unwrap());
    }

    #[test]
    fn poor_backup_messages_enrich_media_mentions_quote_caption_without_duplicating() {
        let root = Fixture::new();
        let store = Store::open(&root.0, "uid-own").unwrap();

        // 1) Store::record: poor photo from backup ("[Hình ảnh] chú thích", missing file_url/thumb_url/mentions/reply_to, string raw.content)
        let poor_rec = json!({
            "id": "m-photo-rec-1",
            "sender_id": "peer-1",
            "kind": "text",
            "text": "[Hình ảnh] chú thích",
            "time": 100.0,
            "local_only": true,
            "raw": {
                "msgId": "m-photo-rec-1",
                "msgType": "webchat",
                "content": "[Hình ảnh] chú thích"
            }
        });
        assert!(store.record("group", "grp-enrich", &poor_rec).unwrap());

        let rich_rec = json!({
            "id": "m-photo-rec-1",
            "global_msg_id": "g-rec-1",
            "sender_id": "peer-1",
            "kind": "photo",
            "text": "chú thích",
            "time": 100.0,
            "file_name": "pic.jpg",
            "file_ext": "jpg",
            "file_size": 4096,
            "file_url": "https://cdn.example/pic.jpg",
            "thumb_url": "https://cdn.example/pic_t.jpg",
            "mentions": [{"uid": "u2", "pos": 0, "len": 3, "type": 0}],
            "reply_to": {"owner": "u3", "text": "tin gốc", "global_msg_id": "g0", "client_id": "c0", "thumb": "https://cdn.example/q.jpg", "attach_kind": "photo"},
            "raw": {
                "msgId": "m-photo-rec-1",
                "globalMsgId": "g-rec-1",
                "msgType": "chat.photo",
                "mentions": [{"uid": "u2", "pos": 0, "len": 3, "type": 0}],
                "quote": {"ownerId": "u3", "msg": "tin gốc", "globalMsgId": "g0", "cliMsgId": "c0", "cliMsgType": 32},
                "content": {"href": "https://cdn.example/pic.jpg", "thumb": "https://cdn.example/pic_t.jpg", "description": "chú thích"}
            }
        });
        assert!(!store.record("group", "grp-enrich", &rich_rec).unwrap());

        let (hist_rec, _) = store.history("group", "grp-enrich", 10, 0, None).unwrap();
        assert_eq!(hist_rec.len(), 1);
        assert_eq!(hist_rec[0]["kind"], "photo");
        assert_eq!(hist_rec[0]["text"], "chú thích");
        assert_eq!(hist_rec[0]["file_url"], "https://cdn.example/pic.jpg");
        assert_eq!(hist_rec[0]["thumb_url"], "https://cdn.example/pic_t.jpg");
        assert!(hist_rec[0].get("local_only").is_none());
        assert_eq!(hist_rec[0]["mentions"], json!([{"uid": "u2", "pos": 0, "len": 3, "type": 0}]));
        assert_eq!(hist_rec[0]["reply_to"]["global_msg_id"], "g0");
        assert!(hist_rec[0]["raw"]["content"].is_object());
        assert_eq!(hist_rec[0]["raw"]["content"]["href"], "https://cdn.example/pic.jpg");

        // 2) Store::record_history_batch: poor backup row enriched via batch
        let poor_batch = json!({
            "id": "m-photo-batch-1",
            "sender_id": "peer-2",
            "kind": "text",
            "text": "[Hình ảnh] ảnh batch",
            "time": 200.0,
            "local_only": true,
            "raw": {
                "msgId": "m-photo-batch-1",
                "msgType": "webchat",
                "content": "[Hình ảnh] ảnh batch"
            }
        });
        let empty_upto = HashMap::new();
        let empty_latest = HashSet::new();
        let res1 = store
            .record_history_batch(
                &[("user".to_string(), "u-batch".to_string(), poor_batch)],
                &empty_upto,
                &empty_latest,
                &[],
            )
            .unwrap();
        assert_eq!(res1.added, 1);
        assert_eq!(res1.enriched, 0);

        let rich_batch = json!({
            "id": "m-photo-batch-1",
            "global_msg_id": "g-batch-1",
            "sender_id": "peer-2",
            "kind": "photo",
            "text": "ảnh batch",
            "time": 200.0,
            "file_name": "batch.jpg",
            "file_ext": "jpg",
            "file_size": 8192,
            "file_url": "https://cdn.example/batch.jpg",
            "thumb_url": "https://cdn.example/batch_t.jpg",
            "mentions": [{"uid": "u9", "pos": 0, "len": 4, "type": 0}],
            "reply_to": {"owner": "u8", "text": "gốc", "global_msg_id": "gb0", "client_id": "cb0"},
            "raw": {
                "msgId": "m-photo-batch-1",
                "globalMsgId": "g-batch-1",
                "msgType": "chat.photo",
                "mentions": [{"uid": "u9", "pos": 0, "len": 4, "type": 0}],
                "quote": {"ownerId": "u8", "msg": "gốc", "globalMsgId": "gb0", "cliMsgId": "cb0"},
                "content": {"href": "https://cdn.example/batch.jpg", "thumb": "https://cdn.example/batch_t.jpg", "description": "ảnh batch"}
            }
        });
        let res2 = store
            .record_history_batch(
                &[("user".to_string(), "u-batch".to_string(), rich_batch)],
                &empty_upto,
                &empty_latest,
                &[],
            )
            .unwrap();
        assert_eq!(res2.added, 0);
        assert!(res2.enriched > 0);
        assert!(res2.threads.contains(&("user".to_string(), "u-batch".to_string())));

        let (hist_batch, _) = store.history("user", "u-batch", 10, 0, None).unwrap();
        assert_eq!(hist_batch.len(), 1);
        assert_eq!(hist_batch[0]["kind"], "photo");
        assert_eq!(hist_batch[0]["text"], "ảnh batch");
        assert_eq!(hist_batch[0]["file_url"], "https://cdn.example/batch.jpg");
        assert!(hist_batch[0].get("local_only").is_none());
        assert!(hist_batch[0]["raw"]["content"].is_object());
        assert_eq!(hist_batch[0]["mentions"], json!([{"uid": "u9", "pos": 0, "len": 4, "type": 0}]));
        assert_eq!(hist_batch[0]["reply_to"]["global_msg_id"], "gb0");

        // Verify SQLite columns msg_type, content, global_msg_id updated for both rows
        let conn = store.conn.lock().unwrap();
        let (col_type_1, col_content_1, col_gmid_1): (String, String, String) = conn
            .query_row(
                "SELECT msg_type, content, global_msg_id FROM messages WHERE thread_type='group' AND thread_id='grp-enrich' AND msg_id='m-photo-rec-1'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .unwrap();
        assert_eq!(col_type_1, "photo");
        assert_eq!(col_content_1, "chú thích");
        assert_eq!(col_gmid_1, "g-rec-1");

        let (col_type_2, col_content_2, col_gmid_2): (String, String, String) = conn
            .query_row(
                "SELECT msg_type, content, global_msg_id FROM messages WHERE thread_type='user' AND thread_id='u-batch' AND msg_id='m-photo-batch-1'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .unwrap();
        assert_eq!(col_type_2, "photo");
        assert_eq!(col_content_2, "ảnh batch");
        assert_eq!(col_gmid_2, "g-batch-1");
        drop(conn);

        // 3) Old row stored only with cliMsgId (id="cli-999", global_msg_id="", sender_name="")
        //    followed by rich row with id="g-999", global_msg_id="g-999", client_id="cli-999", sender_name="An"
        //    -> must match via client_ids and enrich sender_name, global_msg_id, media, etc. without duplicating.
        let poor_cli_rec = json!({
            "id": "cli-999",
            "global_msg_id": "",
            "sender_id": "peer-cli",
            "sender_name": "",
            "kind": "text",
            "text": "[Hình ảnh]",
            "time": 300.0,
            "raw": {
                "msgId": "cli-999",
                "cliMsgId": "cli-999",
                "msgType": "webchat",
                "content": {"href": "https://cdn.example/base.jpg"}
            }
        });
        assert!(store.record("user", "u-cli-rec", &poor_cli_rec).unwrap());

        let rich_cli_rec = json!({
            "id": "g-999",
            "global_msg_id": "g-999",
            "client_id": "cli-999",
            "sender_id": "peer-cli",
            "sender_name": "An",
            "kind": "photo",
            "text": "ảnh cli",
            "time": 300.0,
            "file_url": "https://cdn.example/cli999.jpg",
            "thumb_url": "https://cdn.example/cli999_t.jpg",
            "raw": {
                "msgId": "g-999",
                "globalMsgId": "g-999",
                "cliMsgId": "cli-999",
                "dName": "An",
                "msgType": "chat.photo",
                "content": {
                    "oriUrl": "https://cdn.example/cli999_ori.jpg",
                    "thumbUrl": "https://cdn.example/cli999_t.jpg"
                }
            }
        });
        assert!(!store.record("user", "u-cli-rec", &rich_cli_rec).unwrap());

        let (hist_cli_rec, _) = store.history("user", "u-cli-rec", 10, 0, None).unwrap();
        assert_eq!(hist_cli_rec.len(), 1);
        assert_eq!(hist_cli_rec[0]["sender_name"], "An");
        assert_eq!(hist_cli_rec[0]["global_msg_id"], "g-999");
        assert_eq!(hist_cli_rec[0]["kind"], "photo");
        assert_eq!(hist_cli_rec[0]["text"], "ảnh cli");
        assert_eq!(hist_cli_rec[0]["file_url"], "https://cdn.example/cli999.jpg");
        assert_eq!(hist_cli_rec[0]["raw"]["content"]["oriUrl"], "https://cdn.example/cli999_ori.jpg");

        // Same client_ids matching via record_history_batch
        let poor_cli_batch = json!({
            "id": "cli-998",
            "global_msg_id": "",
            "sender_id": "peer-cli-b",
            "sender_name": "Thành viên nhóm",
            "kind": "text",
            "text": "[Hình ảnh]",
            "time": 310.0,
            "raw": {
                "msgId": "cli-998",
                "cliMsgId": "cli-998",
                "msgType": "webchat",
                "content": "[Hình ảnh]"
            }
        });
        let res_cli_1 = store
            .record_history_batch(
                &[("group".to_string(), "g-cli-batch".to_string(), poor_cli_batch)],
                &empty_upto,
                &empty_latest,
                &[],
            )
            .unwrap();
        assert_eq!(res_cli_1.added, 1);

        let rich_cli_batch = json!({
            "id": "g-998",
            "global_msg_id": "g-998",
            "client_id": "cli-998",
            "sender_id": "peer-cli-b",
            "sender_name": "An",
            "kind": "photo",
            "text": "ảnh cli batch",
            "time": 310.0,
            "file_url": "https://cdn.example/cli998.jpg",
            "raw": {
                "msgId": "g-998",
                "globalMsgId": "g-998",
                "cliMsgId": "cli-998",
                "dName": "An",
                "msgType": "chat.photo",
                "content": {"href": "https://cdn.example/cli998.jpg"}
            }
        });
        let res_cli_2 = store
            .record_history_batch(
                &[("group".to_string(), "g-cli-batch".to_string(), rich_cli_batch)],
                &empty_upto,
                &empty_latest,
                &[],
            )
            .unwrap();
        assert_eq!(res_cli_2.added, 0);
        assert_eq!(res_cli_2.enriched, 1);

        let (hist_cli_batch, _) = store.history("group", "g-cli-batch", 10, 0, None).unwrap();
        assert_eq!(hist_cli_batch.len(), 1);
        assert_eq!(hist_cli_batch[0]["sender_name"], "An");
        assert_eq!(hist_cli_batch[0]["global_msg_id"], "g-998");
        assert_eq!(hist_cli_batch[0]["kind"], "photo");
    }

    #[test]
    fn reset_sync_checkpoint_clears_checkpoint_and_keeps_messages() {
        let root = Fixture::new();
        let store = Store::open(&root.0, "fake-own").unwrap();
        assert!(store.record("user", "peer-1", &message(1, 100.0)).unwrap());
        let cp = SyncCheckpoint {
            last_seq_id: 123i64,
            last_sync_at: 456i64,
            full_completed: true,
            thread_watermarks: HashMap::new(),
        };
        store.save_sync_checkpoint(&cp).unwrap();
        assert_eq!(store.get_sync_checkpoint().unwrap(), cp);

        store.reset_sync_checkpoint().unwrap();
        assert_eq!(store.get_sync_checkpoint().unwrap(), SyncCheckpoint::default());
        assert_eq!(store.history("user", "peer-1", 10, 0, None).unwrap().0.len(), 1);
    }

    #[test]
    fn unread_threads_lists_only_threads_with_unread_and_excludes_left_groups_and_cloud() {
        let root = Fixture::new();
        let store = Store::open(&root.0, "fake-own").unwrap();
        store
            .record(
                "user",
                "peer-unread",
                &json!({"id": "m-u1", "sender_id": "peer-unread", "text": "hello", "time": 200.0, "raw": {"msgId": "m-u1"}}),
            )
            .unwrap();
        store
            .record(
                "group",
                "grp-unread",
                &json!({"id": "m-g1", "sender_id": "member-1", "text": "hi", "time": 300.0, "raw": {"msgId": "m-g1"}}),
            )
            .unwrap();
        store
            .record(
                "user",
                "peer-read",
                &json!({"id": "m-u2", "sender_id": "peer-read", "text": "seen", "time": 150.0, "raw": {"msgId": "m-u2"}}),
            )
            .unwrap();
        store.mark_read_up_to("user", "peer-read", Some(150.0), None).unwrap();
        store
            .record(
                "group",
                "grp-left",
                &json!({"id": "m-g2", "sender_id": "member-1", "text": "bye", "time": 400.0, "raw": {"msgId": "m-g2"}}),
            )
            .unwrap();
        store.mark_group_left("grp-left").unwrap();
        store
            .record(
                "user",
                "s2m-cloud",
                &json!({"id": "m-c1", "sender_id": "s2m-cloud", "text": "note", "time": 500.0, "raw": {"msgId": "m-c1"}}),
            )
            .unwrap();
        let book = Arc::new(crate::zalo::contacts::ContactBook::default());
        book.set_send2me_id("s2m-cloud");
        store.set_contacts(book);

        assert_eq!(
            store.unread_threads().unwrap(),
            vec![
                ("group".into(), "grp-unread".into()),
                ("user".into(), "peer-unread".into()),
            ]
        );
        store.mark_read_up_to("group", "grp-unread", Some(300.0), None).unwrap();
        assert_eq!(
            store.unread_threads().unwrap(),
            vec![("user".into(), "peer-unread".into())]
        );
    }

    #[test]
    fn duplicate_merge_handles_e2ee_flag_and_media_urls() {
        let root = Fixture::new();
        let store = Store::open(&root.0, "fake-own").unwrap();

        // 1) Tin cũ thiếu URL được bổ sung e2ee: true + text E2EE, đồng thời bỏ local_only.
        let old_missing_url = json!({
            "id": "m-e2ee-1",
            "global_msg_id": "g-e2ee-1",
            "sender_id": "peer-1",
            "kind": "photo",
            "text": "[Hình ảnh]",
            "local_only": true,
            "time": 100.0,
            "raw": {"msgId": "m-e2ee-1", "globalMsgId": "g-e2ee-1", "msgType": "chat.photo"}
        });
        assert!(store.record("user", "peer-1", &old_missing_url).unwrap());

        let incoming_e2ee = json!({
            "id": "m-e2ee-1",
            "global_msg_id": "g-e2ee-1",
            "sender_id": "peer-1",
            "kind": "photo",
            "text": crate::ingress::E2EE_PHOTO_TEXT,
            "e2ee": true,
            "time": 100.0,
            "raw": {"msgId": "m-e2ee-1", "globalMsgId": "g-e2ee-1", "msgType": "chat.photo", "isE2EE": 1}
        });
        assert!(!store.record("user", "peer-1", &incoming_e2ee).unwrap());

        let (hist1, _) = store.history("user", "peer-1", 10, 0, None).unwrap();
        assert_eq!(hist1.len(), 1);
        assert_eq!(hist1[0]["e2ee"], true);
        assert!(hist1[0].get("local_only").is_none());
        assert_eq!(hist1[0]["text"], crate::ingress::E2EE_PHOTO_TEXT);

        // 2) Tin cũ đã có file_url KHÔNG bị ghi đè e2ee: true (và không bị ghi đè text).
        let old_with_url = json!({
            "id": "m-e2ee-2",
            "global_msg_id": "g-e2ee-2",
            "sender_id": "peer-2",
            "kind": "photo",
            "text": "",
            "file_url": "https://cdn.example/already.jpg",
            "time": 200.0,
            "raw": {"msgId": "m-e2ee-2", "globalMsgId": "g-e2ee-2", "msgType": "chat.photo"}
        });
        assert!(store.record("user", "peer-2", &old_with_url).unwrap());

        let incoming_e2ee_dup = json!({
            "id": "m-e2ee-2",
            "global_msg_id": "g-e2ee-2",
            "sender_id": "peer-2",
            "kind": "photo",
            "text": crate::ingress::E2EE_PHOTO_TEXT,
            "e2ee": true,
            "time": 200.0,
            "raw": {"msgId": "m-e2ee-2", "globalMsgId": "g-e2ee-2", "msgType": "chat.photo", "isE2EE": 1}
        });
        assert!(!store.record("user", "peer-2", &incoming_e2ee_dup).unwrap());

        let (hist2, _) = store.history("user", "peer-2", 10, 0, None).unwrap();
        assert_eq!(hist2.len(), 1);
        assert_eq!(hist2[0]["file_url"], "https://cdn.example/already.jpg");
        assert!(hist2[0].get("e2ee").is_none());
        assert_eq!(hist2[0]["text"], "");

        // 3) Tin cũ có e2ee: true sau đó nhận bản mới có file_url -> xoá e2ee.
        let old_e2ee = json!({
            "id": "m-e2ee-3",
            "global_msg_id": "g-e2ee-3",
            "sender_id": "peer-3",
            "kind": "photo",
            "text": crate::ingress::E2EE_PHOTO_TEXT,
            "e2ee": true,
            "time": 300.0,
            "raw": {"msgId": "m-e2ee-3", "globalMsgId": "g-e2ee-3", "msgType": "chat.photo", "isE2EE": 1}
        });
        assert!(store.record("user", "peer-3", &old_e2ee).unwrap());

        let incoming_with_url = json!({
            "id": "m-e2ee-3",
            "global_msg_id": "g-e2ee-3",
            "sender_id": "peer-3",
            "kind": "photo",
            "text": "ảnh rõ",
            "file_url": "https://cdn.example/clear.jpg",
            "thumb_url": "https://cdn.example/clear_t.jpg",
            "time": 300.0,
            "raw": {"msgId": "m-e2ee-3", "globalMsgId": "g-e2ee-3", "msgType": "chat.photo"}
        });
        assert!(!store.record("user", "peer-3", &incoming_with_url).unwrap());

        let (hist3, _) = store.history("user", "peer-3", 10, 0, None).unwrap();
        assert_eq!(hist3.len(), 1);
        assert_eq!(hist3[0]["file_url"], "https://cdn.example/clear.jpg");
        assert_eq!(hist3[0]["thumb_url"], "https://cdn.example/clear_t.jpg");
        assert!(hist3[0].get("e2ee").is_none());
    }

    #[test]
    fn backup_poor_sticker_and_content_uri_video_enriched_without_duplicates() {
        assert!(is_phone_local_media_ref("content://media/external/video/media/16648"));
        assert!(is_phone_local_media_ref(" CONTENT://media/external/images/media/1 "));
        assert!(is_phone_local_media_ref("FILE:///storage/emulated/0/a.mp4"));
        assert!(is_phone_local_media_ref("/storage/emulated/0/DCIM/a.mp4"));
        assert!(is_phone_local_media_ref("/sdcard/Download/a.pdf"));
        assert!(is_phone_local_media_ref("/mnt/sdcard/a.jpg"));
        assert!(is_phone_local_media_ref("/data/user/0/com.zing.zalo/cache/a.mp4"));
        assert!(is_phone_local_media_ref("/data/data/com.zing.zalo/files/a.mp4"));
        assert!(!is_phone_local_media_ref("/help"));
        assert!(!is_phone_local_media_ref("/start"));
        assert!(!is_phone_local_media_ref("video.mp4"));

        let root = Fixture::new();
        let store = Store::open(&root.0, "uid-own").unwrap();

        let poor_stk_live = json!({
            "id": "stk-live-1",
            "global_msg_id": "g-stk-live-1",
            "sender_id": "peer-1",
            "kind": "sticker",
            "text": "[Sticker]",
            "time": 100.0,
            "sticker": null,
            "raw": {"msgId": "stk-live-1", "globalMsgId": "g-stk-live-1", "msgType": "chat.sticker", "content": "[Sticker]"}
        });
        let poor_vid_live = json!({
            "id": "vid-live-1",
            "global_msg_id": "g-vid-live-1",
            "sender_id": "peer-1",
            "kind": "video",
            "text": "content://media/external/video/media/16648",
            "file_name": "content://media/external/video/media/16648",
            "time": 200.0,
            "local_only": true,
            "raw": {
                "msgId": "vid-live-1",
                "globalMsgId": "g-vid-live-1",
                "msgType": "chat.video.msg",
                "content": "content://media/external/video/media/16648"
            }
        });
        assert!(matches!(
            store.record_with_outcome("user", "peer-1", &poor_stk_live).unwrap(),
            RecordOutcome::Inserted
        ));
        assert!(matches!(
            store.record_with_outcome("user", "peer-1", &poor_vid_live).unwrap(),
            RecordOutcome::Inserted
        ));

        let poor_stk_batch = json!({
            "id": "stk-batch-1",
            "global_msg_id": "g-stk-batch-1",
            "sender_id": "peer-2",
            "msg_type": "chat.sticker",
            "kind": "",
            "text": "[Sticker]",
            "time": 300.0,
            "sticker": null,
            "raw": {"msgId": "stk-batch-1", "globalMsgId": "g-stk-batch-1", "msgType": "chat.sticker", "content": "[Sticker]"}
        });
        let poor_vid_batch = json!({
            "id": "vid-batch-1",
            "global_msg_id": "g-vid-batch-1",
            "sender_id": "peer-2",
            "kind": "video",
            "text": "content://media/external/video/media/16648",
            "file_name": "content://media/external/video/media/16648",
            "time": 400.0,
            "local_only": true,
            "raw": {
                "msgId": "vid-batch-1",
                "globalMsgId": "g-vid-batch-1",
                "msgType": "chat.video.msg",
                "content": "content://media/external/video/media/16648"
            }
        });
        let batch_add = store
            .record_history_batch(
                &[
                    ("group".to_string(), "grp-1".to_string(), poor_stk_batch),
                    ("group".to_string(), "grp-1".to_string(), poor_vid_batch),
                ],
                &HashMap::new(),
                &HashSet::new(),
                &[],
            )
            .unwrap();
        assert_eq!(batch_add.added, 2);

        assert!(store.find_poor_messages(0).unwrap().is_empty());
        let poor_found = store.find_poor_messages(10).unwrap();
        assert_eq!(poor_found.len(), 4);
        assert_eq!(
            poor_found[0],
            PoorMessageRef {
                thread_type: "group".to_string(),
                thread_id: "grp-1".to_string(),
                msg_id: "vid-batch-1".to_string(),
                global_msg_id: "g-vid-batch-1".to_string(),
                kind: "video".to_string(),
            }
        );
        assert_eq!(
            poor_found[1],
            PoorMessageRef {
                thread_type: "group".to_string(),
                thread_id: "grp-1".to_string(),
                msg_id: "stk-batch-1".to_string(),
                global_msg_id: "g-stk-batch-1".to_string(),
                kind: "sticker".to_string(),
            }
        );
        assert_eq!(store.find_poor_messages(2).unwrap().len(), 2);

        // Làm giàu 2 tin live qua record_with_outcome
        let rich_stk_live = json!({
            "id": "stk-live-1",
            "global_msg_id": "g-stk-live-1",
            "sender_id": "peer-1",
            "kind": "sticker",
            "text": "[Sticker]",
            "time": 100.0,
            "sticker": {"id": "54321", "cat_id": "100", "type": 1},
            "raw": {"msgId": "stk-live-1", "globalMsgId": "g-stk-live-1", "msgType": "chat.sticker", "content": {"catId": 100, "id": 54321, "type": 1}}
        });
        match store.record_with_outcome("user", "peer-1", &rich_stk_live).unwrap() {
            RecordOutcome::Enriched(v) => {
                assert_eq!(v["sticker"]["id"], "54321");
            }
            other => panic!("expected Enriched for sticker, got {other:?}"),
        }
        assert!(matches!(
            store.record_with_outcome("user", "peer-1", &rich_stk_live).unwrap(),
            RecordOutcome::Duplicate
        ));

        let rich_vid_live = json!({
            "id": "vid-live-1",
            "global_msg_id": "g-vid-live-1",
            "sender_id": "peer-1",
            "kind": "video",
            "text": "[Video]",
            "file_name": "clip.mp4",
            "file_url": "https://cdn.example/v1.mp4",
            "thumb_url": "https://cdn.example/v1.jpg",
            "time": 200.0,
            "raw": {
                "msgId": "vid-live-1",
                "globalMsgId": "g-vid-live-1",
                "msgType": "chat.video.msg",
                "content": {"href": "https://cdn.example/v1.mp4", "thumb": "https://cdn.example/v1.jpg"}
            }
        });
        match store.record_with_outcome("user", "peer-1", &rich_vid_live).unwrap() {
            RecordOutcome::Enriched(v) => {
                assert_eq!(v["file_url"], "https://cdn.example/v1.mp4");
                assert_eq!(v["file_name"], "clip.mp4");
                assert_eq!(v["text"], "[Video]");
                assert!(v.get("local_only").is_none());
            }
            other => panic!("expected Enriched for video, got {other:?}"),
        }

        // Làm giàu 2 tin batch qua record_history_batch (video mới không gửi file_name/text vẫn phải xóa content://)
        let rich_stk_batch = json!({
            "id": "stk-batch-1",
            "global_msg_id": "g-stk-batch-1",
            "sender_id": "peer-2",
            "kind": "sticker",
            "text": "[Sticker]",
            "time": 300.0,
            "sticker": {"id": "99999", "cat_id": "200", "type": 1},
            "raw": {"msgId": "stk-batch-1", "globalMsgId": "g-stk-batch-1", "msgType": "chat.sticker", "content": {"catId": 200, "id": 99999, "type": 1}}
        });
        let rich_vid_batch = json!({
            "id": "vid-batch-1",
            "global_msg_id": "g-vid-batch-1",
            "sender_id": "peer-2",
            "kind": "video",
            "text": "",
            "file_name": "",
            "file_url": "https://cdn.example/v2.mp4",
            "thumb_url": "https://cdn.example/v2.jpg",
            "time": 400.0,
            "raw": {
                "msgId": "vid-batch-1",
                "globalMsgId": "g-vid-batch-1",
                "msgType": "chat.video.msg",
                "content": {"href": "https://cdn.example/v2.mp4", "thumb": "https://cdn.example/v2.jpg"}
            }
        });
        let batch_enrich = store
            .record_history_batch(
                &[
                    ("group".to_string(), "grp-1".to_string(), rich_stk_batch),
                    ("group".to_string(), "grp-1".to_string(), rich_vid_batch),
                ],
                &HashMap::new(),
                &HashSet::new(),
                &[],
            )
            .unwrap();
        assert_eq!(batch_enrich.added, 0);
        assert_eq!(batch_enrich.enriched, 2);

        let (hist_live, _) = store.history("user", "peer-1", 10, 0, None).unwrap();
        assert_eq!(hist_live.len(), 2);
        assert_eq!(hist_live[0]["sticker"]["id"], "54321");
        assert_eq!(hist_live[1]["file_url"], "https://cdn.example/v1.mp4");
        assert_eq!(hist_live[1]["file_name"], "clip.mp4");
        assert!(hist_live[1].get("local_only").is_none());
        assert!(!hist_live[1].to_string().contains("content://"));

        let (hist_batch, _) = store.history("group", "grp-1", 10, 0, None).unwrap();
        assert_eq!(hist_batch.len(), 2);
        assert_eq!(hist_batch[0]["sticker"]["id"], "99999");
        assert_eq!(hist_batch[1]["file_url"], "https://cdn.example/v2.mp4");
        assert_eq!(hist_batch[1]["file_name"], "");
        assert!(hist_batch[1].get("local_only").is_none());
        assert!(!hist_batch[1].to_string().contains("content://"));

        assert!(store.find_poor_messages(10).unwrap().is_empty());
    }

    #[test]
    fn has_message_id_matches_msg_id_and_global_msg_id() {
        let root = Fixture::new();
        let store = Store::open(&root.0, "uid-own").unwrap();
        let msg = json!({
            "id": "m-100",
            "global_msg_id": "g-200",
            "sender_id": "peer-1",
            "text": "hello",
            "time": 100.0,
            "raw": {"msgId": "m-100", "globalMsgId": "g-200"}
        });
        assert!(store.record("user", "peer-1", &msg).unwrap());

        assert!(store.has_message_id("user", "peer-1", "m-100").unwrap());
        assert!(store.has_message_id("user", "peer-1", "g-200").unwrap());
        assert!(store.has_message_id("user", "peer-1", " g-200 ").unwrap());
        assert!(!store.has_message_id("user", "peer-1", "other").unwrap());
        assert!(!store.has_message_id("user", "peer-2", "m-100").unwrap());
        assert!(!store.has_message_id("group", "peer-1", "m-100").unwrap());
        assert!(!store.has_message_id("user", "peer-1", "").unwrap());
        assert!(!store.has_message_id("user", "peer-1", "   ").unwrap());
        assert!(!store.has_message_id("user", "peer-1", "0").unwrap());
    }

    #[test]
    fn find_poor_group_messages_ignores_users_and_caps_per_group() {
        let root = Fixture::new();
        let store = Store::open(&root.0, "uid-own").unwrap();

        let mk_poor_file = |id: &str, ts: f64| {
            json!({
                "id": id,
                "global_msg_id": format!("g-{id}"),
                "sender_id": "peer-1",
                "kind": "file",
                "text": "[Tập tin]",
                "time": ts,
                "raw": {"msgId": id, "globalMsgId": format!("g-{id}"), "msgType": "share.file", "content": "[Tập tin]"}
            })
        };

        assert!(store.record("user", "peer-1", &mk_poor_file("u-1", 999.0)).unwrap());
        assert!(store.record("group", "grp-a", &mk_poor_file("a-1", 100.0)).unwrap());
        assert!(store.record("group", "grp-a", &mk_poor_file("a-2", 700.0)).unwrap());
        assert!(store.record("group", "grp-a", &mk_poor_file("a-3", 800.0)).unwrap());
        assert!(store.record("group", "grp-a", &mk_poor_file("a-4", 900.0)).unwrap());
        assert!(store.record("group", "grp-b", &mk_poor_file("b-1", 200.0)).unwrap());
        assert!(store.record("group", "grp-b", &mk_poor_file("b-2", 300.0)).unwrap());

        assert!(store.find_poor_group_messages(0, 2).unwrap().is_empty());
        assert!(store.find_poor_group_messages(10, 0).unwrap().is_empty());

        let found = store.find_poor_group_messages(4, 2).unwrap();
        let ids: Vec<(&str, &str)> = found
            .iter()
            .map(|r| (r.thread_id.as_str(), r.msg_id.as_str()))
            .collect();
        assert_eq!(
            ids,
            vec![
                ("grp-a", "a-4"),
                ("grp-a", "a-3"),
                ("grp-b", "b-2"),
                ("grp-b", "b-1"),
            ]
        );
        assert!(found.iter().all(|r| r.thread_type == "group"));
    }

    #[test]
    fn merge_duplicate_message_clears_local_content_title_and_keeps_text_kind() {
        let mut old_media = json!({
            "id": "f-1",
            "kind": "file",
            "file_name": "content://media/external/file/42",
            "text": "content://media/external/file/42",
            "raw": {
                "msgId": "f-1",
                "msgType": "share.file",
                "content": {
                    "title": "content://media/external/file/42",
                    "description": "/storage/emulated/0/doc.pdf",
                    "msg": "file:///sdcard/doc.pdf"
                }
            }
        });
        let incoming_media = json!({
            "id": "f-1",
            "kind": "file",
            "file_url": "https://cdn.example/doc.pdf",
            "file_name": "content://media/external/file/42",
            "text": "",
            "raw": {
                "msgId": "f-1",
                "msgType": "share.file",
                "content": {
                    "href": "https://cdn.example/doc.pdf",
                    "title": ""
                }
            }
        });

        assert!(merge_duplicate_message(&mut old_media, &incoming_media));
        assert_eq!(old_media["file_url"], "https://cdn.example/doc.pdf");
        assert_eq!(old_media["file_name"], "");
        assert_eq!(old_media["text"], "");
        assert_eq!(old_media["raw"]["content"]["title"], "");
        assert_eq!(old_media["raw"]["content"]["description"], "");
        assert_eq!(old_media["raw"]["content"]["msg"], "");

        let mut old_text = json!({
            "id": "t-1",
            "kind": "text",
            "text": "content://shared/note",
            "raw": {"msgId": "t-1", "msgType": "webchat"}
        });
        let incoming_text = json!({
            "id": "t-1",
            "kind": "text",
            "file_url": "https://cdn.example/extra.png",
            "text": "",
            "raw": {"msgId": "t-1", "msgType": "webchat"}
        });
        assert!(merge_duplicate_message(&mut old_text, &incoming_text));
        assert_eq!(old_text["text"], "content://shared/note");
    }
}

// M7: exact attachment lookup on the already account-bound database.
impl Store {
    pub(crate) fn m7_attachment(&self, kind: &str, thread: &str, id: &str) -> Result<Option<Value>, Error> {
        if id.is_empty() { return Ok(None); }
        let raw: Option<String> = self.conn.lock().unwrap().query_row(
            "SELECT raw_json FROM messages WHERE thread_type=? AND thread_id=? AND (msg_id=? OR global_msg_id=? OR CAST(json_extract(raw_json,'$.id') AS TEXT)=? OR CAST(json_extract(raw_json,'$.client_id') AS TEXT)=? OR CAST(json_extract(raw_json,'$.raw.msgId') AS TEXT)=? OR CAST(json_extract(raw_json,'$.raw.cliMsgId') AS TEXT)=?) ORDER BY ts DESC,rowid DESC LIMIT 1",
            params![kind,thread,id,id,id,id,id,id], |row| row.get(0)).optional()?;
        raw.map(|raw| serde_json::from_str(&raw).map_err(|_| Error::Database)).transpose()
    }

    pub(crate) fn m7_attachments(&self, kind: &str, thread: &str) -> Result<Vec<(String,Value)>, Error> {
        let conn = self.conn.lock().unwrap();
        let mut statement = conn.prepare("SELECT msg_id,raw_json FROM messages WHERE thread_type=? AND thread_id=? AND msg_type IN ('file','photo','video','voice') ORDER BY ts DESC,rowid DESC LIMIT 2000")?;
        let mut rows = statement.query(params![kind,thread])?;
        let mut out = Vec::new();
        let mut bytes = 0;
        while let Some(row) = rows.next()? {
            let raw: String = row.get(1)?;
            bytes += raw.len();
            if bytes > 8 * 1024 * 1024 { break; }
            out.push((row.get(0)?, serde_json::from_str(&raw).map_err(|_| Error::Database)?));
        }
        Ok(out)
    }
}
