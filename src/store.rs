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
CREATE TABLE IF NOT EXISTS conversation_ttl(thread_type TEXT NOT NULL, thread_id TEXT NOT NULL, ttl_ms INTEGER NOT NULL DEFAULT 0, updated_at REAL NOT NULL DEFAULT 0, PRIMARY KEY(thread_type, thread_id));
CREATE TABLE IF NOT EXISTS ralo_auto_delete_keep (thread_type TEXT NOT NULL, thread_id TEXT NOT NULL, keep INTEGER NOT NULL DEFAULT 0, updated_at REAL NOT NULL DEFAULT 0, PRIMARY KEY(thread_type, thread_id));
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
const TTL_CANDIDATE_SQL: &str = "(instr(raw_json, '\"ttl\"') > 0 OR instr(raw_json, '\"msgTtl\"') > 0)";
const HIDDEN_CANDIDATE_SQL: &str = "(instr(raw_json, '\"ttl\"') > 0 OR instr(raw_json, '\"msgTtl\"') > 0 OR instr(raw_json, '\"ralo_deleted_at\"') > 0 OR instr(raw_json, '\"ralo_deleted\"') > 0)";
/// Tin chưa đọc theo TỪNG hội thoại: lấy danh sách hội thoại từ index phủ rồi chỉ quét phần
/// `ts > mốc đã đọc` qua idx_messages_thread_ts. Bản cũ (LEFT JOIN reads trên cả bảng) quét mọi
/// tin: 116 nghìn tin ⇒ ~300 ms mỗi lần mở danh sách tài khoản; bản này ~40 ms, cùng kết quả.
const UNREAD_FROM_SQL: &str = "FROM (SELECT DISTINCT thread_type, thread_id FROM messages WHERE thread_id NOT IN ('', '0')) t
             CROSS JOIN messages m
               ON m.thread_type = t.thread_type AND m.thread_id = t.thread_id
              AND m.ts > COALESCE((SELECT r.ts FROM reads r WHERE r.thread_type = t.thread_type AND r.thread_id = t.thread_id), 0)
             WHERE NOT (t.thread_type = 'group' AND t.thread_id IN (SELECT thread_id FROM left_groups))
               AND ((m.thread_type = 'group' AND m.sender_id NOT IN (?1, 'me', ''))
                    OR (m.thread_type = 'user' AND m.sender_id = m.thread_id))";
const HIDDEN_CANDIDATE_M_SQL: &str = "(instr(m.raw_json, '\"ttl\"') > 0 OR instr(m.raw_json, '\"msgTtl\"') > 0 OR instr(m.raw_json, '\"ralo_deleted_at\"') > 0 OR instr(m.raw_json, '\"ralo_deleted\"') > 0)";

fn parse_positive_f64(v: Option<&Value>) -> Option<f64> {
    let n = match v? {
        Value::Number(n) => n.as_f64()?,
        Value::String(s) => s.trim().parse::<f64>().ok()?,
        _ => return None,
    };
    (n.is_finite() && n > 0.0).then_some(n)
}

pub fn zalo_ttl_ms(msg: &Value) -> Option<f64> {
    parse_positive_f64(msg.get("ttl"))
        .or_else(|| parse_positive_f64(msg.get("raw").and_then(|r| r.get("ttl"))))
        .or_else(|| parse_positive_f64(msg.get("raw").and_then(|r| r.get("msgTtl"))))
}

fn msg_time_secs(msg: &Value) -> Option<f64> {
    let raw = msg.get("raw");
    let n = parse_positive_f64(msg.get("time"))
        .or_else(|| parse_positive_f64(raw.and_then(|r| r.get("ts"))))
        .or_else(|| parse_positive_f64(raw.and_then(|r| r.get("timestamp"))))
        .or_else(|| parse_positive_f64(raw.and_then(|r| r.get("createdAt"))))
        .or_else(|| parse_positive_f64(raw.and_then(|r| r.get("sentAt"))))
        .or_else(|| parse_positive_f64(raw.and_then(|r| r.get("time"))))?;
    Some(if n > 1e12 { n / 1000.0 } else { n })
}

pub fn is_zalo_ttl_expired(msg: &Value, now: f64) -> bool {
    if !now.is_finite() || now <= 0.0 {
        return false;
    }
    if crate::system_events::is_ttl_setting_notice(msg) || msg["recalled"].as_bool() == Some(true) {
        return false;
    }
    let Some(ttl_ms) = zalo_ttl_ms(msg) else {
        return false;
    };
    let Some(sent_sec) = msg_time_secs(msg) else {
        return false;
    };
    sent_sec + (ttl_ms / 1000.0) <= now
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ExpiredVisibility {
    pub include_server_ttl: bool,
    pub include_ralo_deleted: bool,
}

impl ExpiredVisibility {
    pub fn from_bool(include_expired: bool) -> Self {
        Self {
            include_server_ttl: include_expired,
            include_ralo_deleted: include_expired,
        }
    }

    pub fn includes_all(self) -> bool {
        self.include_server_ttl && self.include_ralo_deleted
    }
}

pub fn is_ralo_auto_deleted(msg: &Value) -> bool {
    msg["ralo_deleted"].as_bool() == Some(true)
        || parse_positive_f64(msg.get("ralo_deleted_at")).is_some()
}

const ZALO_TTL_EXPIRED_POLICY_FILE: &str = "zalo_ttl_expired.json";
pub const ZALO_TTL_PURGE_BATCH_SIZE: usize = 200;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ZaloTtlExpiredPolicy {
    Keep,
    Delete,
}

impl ZaloTtlExpiredPolicy {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Keep => "keep",
            Self::Delete => "delete",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "keep" => Some(Self::Keep),
            "delete" => Some(Self::Delete),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ZaloTtlPurgeReport {
    pub messages_deleted: usize,
    pub files_deleted: usize,
    pub freed_bytes: u64,
    pub batches: usize,
}

fn expired_attachment_cache_keys(
    kind: &str,
    thread: &str,
    msg_id_col: &str,
    global_msg_id_col: &str,
    healed: &Value,
) -> Vec<String> {
    if !matches!(healed["kind"].as_str(), Some("file" | "photo" | "video" | "voice")) {
        return Vec::new();
    }
    let ids: Vec<String> = [
        msg_id_col.to_owned(),
        global_msg_id_col.to_owned(),
        text(&healed["id"]),
        text(&healed["client_id"]),
        text(&healed["raw"]["msgId"]),
        text(&healed["raw"]["cliMsgId"]),
        text(&healed["raw"]["cliMsgID"]),
    ]
    .into_iter()
    .filter(|s| !s.is_empty())
    .collect();
    let urls: Vec<String> = [
        healed["file_url"].as_str(),
        healed["raw"]["content"]["href"].as_str(),
    ]
    .into_iter()
    .flatten()
    .filter(|s| !s.is_empty())
    .map(str::to_owned)
    .collect();
    crate::zalo::file_inbox::attachment_cache_keys(kind, thread, &ids, &urls)
}

fn inspect_expired_ttl_row(
    row: &rusqlite::Row<'_>,
    uid: &str,
    now: f64,
) -> rusqlite::Result<(i64, Option<Vec<String>>)> {
    let rowid: i64 = row.get(0)?;
    let thread_type: String = row.get(1)?;
    let thread_id: String = row.get(2)?;
    let msg_id_col: String = row.get(3)?;
    let global_msg_id_col: String = row.get(4)?;
    let raw_json: String = row.get(5)?;
    let Ok(val) = serde_json::from_str::<Value>(&raw_json) else {
        return Ok((rowid, None));
    };
    let healed = crate::ingress::heal(&val, uid);
    if !is_zalo_ttl_expired(&healed, now) {
        return Ok((rowid, None));
    }
    Ok((
        rowid,
        Some(expired_attachment_cache_keys(
            &thread_type,
            &thread_id,
            &msg_id_col,
            &global_msg_id_col,
            &healed,
        )),
    ))
}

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
    is_placeholder_name(s)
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

fn is_empty_collection_replaceable(old_val: &Value, new_val: &Value) -> bool {
    (old_val.as_array().is_some_and(Vec::is_empty)
        && new_val.as_array().is_some_and(|a| !a.is_empty()))
        || (old_val.as_object().is_some_and(|o| o.is_empty())
            && new_val.as_object().is_some_and(|o| !o.is_empty()))
}

/// Parses a JSON object directly or from a JSON-encoded object string.
fn parse_json_object(v: &Value) -> Option<(serde_json::Map<String, Value>, bool)> {
    match v {
        Value::Object(m) => Some((m.clone(), false)),
        Value::String(s) => {
            let trimmed = s.trim();
            if !trimmed.starts_with('{') {
                return None;
            }
            serde_json::from_str::<Value>(trimmed)
                .ok()
                .and_then(|parsed| match parsed {
                    Value::Object(m) => Some((m, true)),
                    _ => None,
                })
        }
        _ => None,
    }
}

/// Recursively merges missing or empty-collection keys from `new_val` into `old_val`.
fn merge_nested_json_objects(old_val: &mut Value, new_val: &Value, depth: u8) -> bool {
    if depth == 0_u8 {
        return false;
    }
    let Some((mut old_map, was_string)) = parse_json_object(old_val) else {
        return false;
    };
    let Some((new_map, _)) = parse_json_object(new_val) else {
        return false;
    };
    let mut changed = false;
    for (k, nv) in &new_map {
        if is_missing_or_empty(Some(nv)) {
            continue;
        }
        match old_map.get_mut(k) {
            None => {
                old_map.insert(k.clone(), nv.clone());
                changed = true;
            }
            Some(ov)
                if is_missing_or_empty(Some(ov))
                    || is_empty_collection_replaceable(ov, nv) =>
            {
                *ov = nv.clone();
                changed = true;
            }
            Some(ov) => {
                if merge_nested_json_objects(ov, nv, depth - 1_u8) {
                    changed = true;
                }
            }
        }
    }
    if changed {
        if was_string {
            if let Ok(serialized) = serde_json::to_string(&Value::Object(old_map)) {
                *old_val = Value::String(serialized);
            }
        } else {
            *old_val = Value::Object(old_map);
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
    if v.get("items").and_then(Value::as_array).is_some_and(|a| !a.is_empty()) {
        score += 3;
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
        || message.get("items").and_then(Value::as_array).is_some_and(|a| !a.is_empty())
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
        || message["kind"].as_str() == Some("system")
        || has_obj("system_event")
        || raw.and_then(|r| r.get("layoutType")).is_some_and(|v| !v.is_null())
        || message.get("ttl").and_then(Value::as_i64).is_some_and(|t| t > 0)
        || (message["kind"].as_str().is_some_and(|k| k != "text")
            && message
                .get("sender_name")
                .and_then(Value::as_str)
                .is_some_and(|s| !is_placeholder_sender_name(s)))
}

fn rebuild_merged_system_event(old_json: &mut Value, own: &str, book: Option<&ContactBook>) {
    if old_json["kind"].as_str() != Some("system")
        || !old_json["call_record"].is_null()
        || !old_json["raw"].is_object()
    {
        return;
    }
    if let Some(b) = book {
        crate::system_events::remember_event_member_profiles_from_raw(&old_json["raw"], b);
    }
    let mut raw_for_rebuild = old_json["raw"].clone();
    let msg_type = first(&raw_for_rebuild, &["msgType", "type"]);
    if msg_type.is_empty() {
        return;
    }
    let preserved_actor = text(&old_json["system_event"]["actor_id"]);
    let preserved_targets: Vec<String> = old_json["system_event"]["target_ids"]
        .as_array()
        .into_iter()
        .flatten()
        .map(text)
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty() && s != "0")
        .collect();

    const ACTOR_KEYS: [&str; 5] = ["senderId", "sourceId", "actorId", "uidFrom", "fromU"];
    let has_non_empty_actor = |obj: &Value| -> bool {
        ACTOR_KEYS.iter().any(|k| {
            let s = text(&obj[k]);
            let t = s.trim();
            !t.is_empty() && t != "0"
        })
    };
    let parsed_content = raw_for_rebuild
        .get("content")
        .and_then(Value::as_str)
        .and_then(|s| serde_json::from_str::<Value>(s).ok());
    let raw_has_actor = has_non_empty_actor(&raw_for_rebuild)
        || raw_for_rebuild
            .get("content")
            .is_some_and(|c| c.is_object() && has_non_empty_actor(c))
        || parsed_content
            .as_ref()
            .is_some_and(|c| c.is_object() && has_non_empty_actor(c));
    let trimmed_actor = preserved_actor.trim();
    if !raw_has_actor && !trimmed_actor.is_empty() && trimmed_actor != "0" {
        raw_for_rebuild["senderId"] = json!(trimmed_actor);
    }

    if !preserved_targets.is_empty() && !crate::system_events::raw_has_group_targets(&raw_for_rebuild) {
        if !raw_for_rebuild["content"].is_object() {
            let parsed = raw_for_rebuild
                .get("content")
                .and_then(Value::as_str)
                .and_then(|s| serde_json::from_str::<Value>(s).ok())
                .filter(Value::is_object)
                .unwrap_or_else(|| json!({}));
            raw_for_rebuild["content"] = parsed;
        }
        raw_for_rebuild["content"]["updateMems"] = Value::Array(
            preserved_targets
                .iter()
                .map(|id| json!({ "id": id }))
                .collect(),
        );
    }

    let content_val = raw_for_rebuild["content"].clone();
    let group_thread_id_owned: Option<String> = (old_json["thread_type"].as_str() == Some("group"))
        .then(|| old_json["thread_id"].as_str())
        .flatten()
        .map(str::to_owned);
    if let Some(ev) = crate::system_events::normalize_system_event_with_thread(
        &msg_type,
        &raw_for_rebuild,
        &content_val,
        own,
        book,
        group_thread_id_owned.as_deref(),
    ) {
        old_json["text"] = json!(ev.text);
        old_json["system_event"] = ev.meta;
    }
}

fn merge_duplicate_message(old_json: &mut Value, message: &Value) -> bool {
    merge_duplicate_message_inner(old_json, message, "", None)
}

fn merge_duplicate_message_inner(
    old_json: &mut Value,
    message: &Value,
    own: &str,
    book: Option<&ContactBook>,
) -> bool {
    if old_json["recalled"] == true {
        return false;
    }
    let has_file_url = message.get("file_url").and_then(Value::as_str).is_some_and(|s| !s.is_empty());
    let has_thumb_url = message.get("thumb_url").and_then(Value::as_str).is_some_and(|s| !s.is_empty());
    let has_sticker = message.get("sticker").is_some_and(Value::is_object);
    let new_content = message.get("raw").and_then(|r| r.get("content")).filter(|v| !v.is_null());
    let mut changed = false;
    let mut sys_needs_rebuild = false;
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
        let mut raw_changed = false;
        if let Some(new_raw_mentions) = message
            .get("raw")
            .and_then(|r| r.get("mentions"))
            .filter(|v| v.as_array().is_some_and(|a| !a.is_empty()))
            && raw_obj.get("mentions").and_then(Value::as_array).is_none_or(Vec::is_empty)
        {
            raw_obj.insert("mentions".to_string(), new_raw_mentions.clone());
            raw_changed = true;
        }

        if let Some(new_quote) = message.get("raw").and_then(|r| r.get("quote")).filter(|v| v.is_object()) {
            if raw_obj.get("quote").is_none_or(Value::is_null) {
                raw_obj.insert("quote".to_string(), new_quote.clone());
                raw_changed = true;
            } else if let Some(new_q_obj) = new_quote.as_object()
                && let Some(old_q_obj) = raw_obj.get_mut("quote").and_then(Value::as_object_mut)
                && merge_missing_keys(old_q_obj, new_q_obj, None)
            {
                raw_changed = true;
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
                        "desc",
                        "avt",
                        "fullAvt",
                        "visibility",
                        "totalMembers",
                        "subType",
                        "updateType",
                        "block",
                        "isBlock",
                        "setting",
                        "extraInfo",
                        "updateMems",
                        "updateMembers",
                        "currentMems",
                        "members",
                        "hideMsgInfo",
                        "ttl",
                        "ts",
                        "ttl_section",
                        "iconType",
                        "highLightsV2",
                        "actions",
                        "simpleInfos",
                    ];
                    if merge_missing_keys(old_c_obj, new_c_obj, Some(CONTENT_KEYS)) {
                        raw_changed = true;
                    }
                    for &k in CONTENT_KEYS {
                        if let Some(nv) = new_c_obj.get(k)
                            && old_c_obj
                                .get(k)
                                .is_some_and(|ov| is_empty_collection_replaceable(ov, nv))
                        {
                            old_c_obj.insert(k.to_string(), nv.clone());
                            raw_changed = true;
                        }
                    }
                    for k in ["params", "data", "extraInfo"] {
                        if let Some(nv) = new_c_obj.get(k)
                            && !is_missing_or_empty(Some(nv))
                            && let Some(ov) = old_c_obj.get_mut(k)
                            && merge_nested_json_objects(ov, nv, 3_u8)
                        {
                            raw_changed = true;
                        }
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
                                raw_changed = true;
                            } else if got_media_url {
                                old_c_obj.insert(k.to_string(), json!(""));
                                raw_changed = true;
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
                    raw_changed = true;
                }
            }
        }
        for k in ["extraData", "propertyExt", "paramsExt", "params", "data", "extraInfo"] {
            if let Some(val) = message
                .get("raw")
                .and_then(|r| r.get(k))
                .filter(|v| !is_missing_or_empty(Some(v)))
            {
                if is_missing_or_empty(raw_obj.get(k))
                    || raw_obj
                        .get(k)
                        .is_some_and(|ov| is_empty_collection_replaceable(ov, val))
                {
                    raw_obj.insert(k.to_string(), val.clone());
                    raw_changed = true;
                } else if let Some(ov) = raw_obj.get_mut(k)
                    && merge_nested_json_objects(ov, val, 3_u8)
                {
                    raw_changed = true;
                }
            }
        }
        let new_dname = text(&message["raw"]["dName"]);
        if !new_dname.is_empty() && is_missing_or_empty(raw_obj.get("dName")) {
            raw_obj.insert("dName".to_string(), json!(new_dname));
            raw_changed = true;
        }
        let new_msg_type = text(&message["raw"]["msgType"]);
        let old_msg_type = raw_obj.get("msgType").map(text).unwrap_or_default();
        if !new_msg_type.is_empty()
            && new_msg_type != "webchat"
            && (old_msg_type.is_empty() || old_msg_type == "webchat")
        {
            raw_obj.insert("msgType".to_string(), json!(new_msg_type));
            raw_changed = true;
        }
        let new_raw_gmid = first(&message["raw"], &["globalMsgId"]);
        let old_raw_gmid = raw_obj.get("globalMsgId").map(text).unwrap_or_default();
        if !new_raw_gmid.is_empty() && (old_raw_gmid.is_empty() || old_raw_gmid == "0") {
            raw_obj.insert("globalMsgId".to_string(), message["raw"]["globalMsgId"].clone());
            raw_changed = true;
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
            raw_changed = true;
        }
        if is_missing_or_empty(raw_obj.get("layoutType"))
            && let Some(val) = message
                .get("raw")
                .and_then(|r| r.get("layoutType"))
                .filter(|v| !is_missing_or_empty(Some(v)))
        {
            raw_obj.insert("layoutType".to_string(), val.clone());
            raw_changed = true;
        }
        for k in ["uidFrom", "senderId", "sourceId", "actorId"] {
            let old_missing = raw_obj
                .get(k)
                .map(text)
                .is_none_or(|s| s.trim().is_empty() || s.trim() == "0");
            if old_missing
                && let Some(val) = message.get("raw").and_then(|r| r.get(k)).filter(|v| {
                    let s = text(v);
                    let t = s.trim();
                    !t.is_empty() && t != "0"
                })
            {
                raw_obj.insert(k.to_string(), val.clone());
                raw_changed = true;
            }
        }
        if let Some(val) = message
            .get("raw")
            .and_then(|r| r.get("text"))
            .filter(|v| !is_missing_or_empty(Some(v)))
        {
            if is_missing_or_empty(raw_obj.get("text"))
                || raw_obj
                    .get("text")
                    .is_some_and(|ov| is_empty_collection_replaceable(ov, val))
            {
                raw_obj.insert("text".to_string(), val.clone());
                raw_changed = true;
            } else if let Some(ov) = raw_obj.get_mut("text")
                && merge_nested_json_objects(ov, val, 3_u8)
            {
                raw_changed = true;
            }
        }
        if raw_changed {
            changed = true;
            sys_needs_rebuild = true;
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

    let old_kind = old_json["kind"].as_str().unwrap_or("").to_owned();
    let new_kind = message["kind"].as_str().unwrap_or("");
    if !new_kind.is_empty()
        && new_kind != "text"
        && new_kind != "unknown"
        && (old_kind.is_empty()
            || old_kind == "text"
            || old_kind == "unknown"
            || (old_kind == "file" && matches!(new_kind, "photo" | "video" | "voice" | "sticker")))
    {
        old_json["kind"] = json!(new_kind);
        changed = true;
        if new_kind == "system" && old_kind != "system" {
            sys_needs_rebuild = true;
        }
    }
    let old_targets_empty = old_json["system_event"]["target_ids"]
        .as_array()
        .is_none_or(Vec::is_empty);
    let new_targets_non_empty = message["system_event"]["target_ids"]
        .as_array()
        .is_some_and(|a| !a.is_empty());
    let old_actor_missing = text(&old_json["system_event"]["actor_id"]).is_empty();
    let new_actor_present = !text(&message["system_event"]["actor_id"]).is_empty();
    let incoming_drops_actor = !old_actor_missing && !new_actor_present;
    let new_t_check = text(&message["text"]);
    let incoming_text_resolved = !new_t_check.is_empty()
        && new_t_check != "sendBubbleMessage"
        && new_t_check != "Thông báo hệ thống"
        && !new_t_check.starts_with("[Loại tin chưa hỗ trợ");
    let incoming_has_full_sys = message["kind"].as_str() == Some("system")
        && message["system_event"].is_object()
        && new_actor_present
        && new_targets_non_empty
        && incoming_text_resolved;
    let old_highlights_empty = old_json["system_event"]["highlights"]
        .as_array()
        .is_none_or(Vec::is_empty);
    let new_highlights_non_empty = message["system_event"]["highlights"]
        .as_array()
        .is_some_and(|a| !a.is_empty());
    if message["system_event"].is_object()
        && (old_json["system_event"].is_null()
            || old_kind != "system"
            || (old_targets_empty && new_targets_non_empty)
            || (old_actor_missing && new_actor_present)
            || (incoming_has_full_sys && old_highlights_empty && new_highlights_non_empty))
    {
        if incoming_drops_actor && old_kind == "system" && old_json["system_event"].is_object() {
            if old_targets_empty
                && new_targets_non_empty
                && let Some(old_sys_obj) = old_json["system_event"].as_object_mut()
            {
                old_sys_obj.insert(
                    "target_ids".to_string(),
                    message["system_event"]["target_ids"].clone(),
                );
                changed = true;
                sys_needs_rebuild = true;
            }
        } else {
            let mut merged_sys = message["system_event"].clone();
            if let Some(merged_obj) = merged_sys.as_object_mut() {
                if !old_actor_missing
                    && merged_obj
                        .get("actor_id")
                        .map(text)
                        .is_none_or(|s| s.is_empty())
                {
                    merged_obj.insert(
                        "actor_id".to_string(),
                        old_json["system_event"]["actor_id"].clone(),
                    );
                }
                if !old_targets_empty
                    && merged_obj
                        .get("target_ids")
                        .and_then(Value::as_array)
                        .is_none_or(Vec::is_empty)
                {
                    merged_obj.insert(
                        "target_ids".to_string(),
                        old_json["system_event"]["target_ids"].clone(),
                    );
                }
            }
            old_json["system_event"] = merged_sys;
            changed = true;
            sys_needs_rebuild = true;
        }
    }
    if message
        .get("items")
        .and_then(Value::as_array)
        .is_some_and(|a| !a.is_empty())
        && old_json
            .get("items")
            .and_then(Value::as_array)
            .is_none_or(Vec::is_empty)
    {
        old_json["items"] = message["items"].clone();
        changed = true;
    }
    if message["is_oa"] == true && old_json["is_oa"] != true {
        for k in ["account_kind", "is_oa", "verified"] {
            if !message[k].is_null() {
                old_json[k] = message[k].clone();
                changed = true;
            }
        }
    }

    let old_t = text(&old_json["text"]);
    let old_t_trim = old_t.trim_start();
    let new_t = text(&message["text"]);
    if message["auto_delete_notice"].is_object() && !old_json["auto_delete_notice"].is_object() {
        old_json["auto_delete_notice"] = message["auto_delete_notice"].clone();
        changed = true;
    }
    if old_json["kind"].as_str() == Some("system") {
        if !new_t.is_empty()
            && (old_kind != "system"
                || old_t.is_empty()
                || old_t == "sendBubbleMessage"
                || old_t == "Thông báo hệ thống"
                || old_t.starts_with("[Loại tin chưa hỗ trợ")
                || (!incoming_drops_actor
                    && ((old_targets_empty && new_targets_non_empty)
                        || (old_actor_missing && new_actor_present)))
                || (incoming_has_full_sys
                    && old_highlights_empty
                    && new_highlights_non_empty
                    && new_t != old_t))
        {
            old_json["text"] = json!(new_t);
            changed = true;
        }
        let is_ttl_notice = crate::system_events::is_ttl_setting_notice(old_json);
        if is_ttl_notice
            && old_json
                .as_object_mut()
                .and_then(|o| o.remove("ttl"))
                .is_some()
        {
            changed = true;
        }
        if old_kind != "system" && message["sender_name"].as_str() == Some("") {
            old_json["sender_name"] = json!("");
            changed = true;
        }
    } else if !new_t.is_empty()
        && !(old_has_media_url && message["e2ee"] == true && !has_file_url && !has_thumb_url)
        && (is_placeholder_media_text(&old_t)
            || (old_json["kind"] == "sticker" && old_t_trim.starts_with('{'))
            || (old_json["kind"] == "link_list"
                && (old_t_trim.starts_with('[') || old_t_trim.starts_with('{'))))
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

    if sys_needs_rebuild
        && !incoming_has_full_sys
        && old_json["kind"].as_str() == Some("system")
    {
        let prev_text = old_json["text"].clone();
        let prev_sys = old_json["system_event"].clone();
        rebuild_merged_system_event(old_json, own, book);
        if old_json["text"] != prev_text || old_json["system_event"] != prev_sys {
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
    if !crate::system_events::is_ttl_setting_notice(old_json)
        && let Some(new_ttl) = message.get("ttl").and_then(Value::as_i64).filter(|t| *t > 0)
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

pub struct Store {
    conn: Mutex<Connection>,
    path: PathBuf,
    uid: String,
    dir: PathBuf,
    contacts: Mutex<Option<Arc<ContactBook>>>,
    ttl_policy_lock: Mutex<()>,
}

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

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct DeletionCandidateCounts {
    pub total: u64,
    pub own_within_24h: u64,
    pub own_over_24h: u64,
    pub other: u64,
}

#[derive(Clone, Debug, Default)]
pub struct RawPcSenderHint {
    pub sender_id: String,
    pub names: Vec<String>,
    pub avatars: Vec<String>,
    pub global_ids: Vec<String>,
}

#[derive(Clone, Debug, Default)]
pub struct RawPcThreadEvidence {
    pub kind: String,
    pub thread_id: String,
    pub is_cloud: bool,
    pub names: Vec<String>,
    pub avatars: Vec<String>,
    pub phones: Vec<String>,
    pub global_ids: Vec<String>,
    pub msg_ids: Vec<String>,
    pub sender_ids: Vec<String>,
    pub sender_hints: Vec<RawPcSenderHint>,
}

fn normalize_global_msg_id(raw: &str) -> Option<String> {
    let t = raw.trim();
    (!t.is_empty() && t.bytes().all(|b| b.is_ascii_digit()) && t.parse::<u64>().is_ok_and(|n| n > 0))
        .then(|| t.to_owned())
}

fn extract_msg_ids_from_row(
    msg_id_col: &str,
    global_id_col: &str,
    raw_str: &str,
    out: &mut Vec<String>,
    seen: &mut HashSet<String>,
    cap: usize,
) {
    if out.len() >= cap {
        return;
    }
    let val = serde_json::from_str::<Value>(raw_str)
        .ok()
        .filter(Value::is_object);
    let raw = val.as_ref().and_then(|v| parse_json_obj_or_str(&v["raw"]));

    let mut try_push = |candidate: &str| {
        if out.len() >= cap {
            return;
        }
        if let Some(id) = normalize_global_msg_id(candidate)
            && seen.insert(id.clone())
        {
            out.push(id);
        }
    };

    try_push(global_id_col);
    if let Some(ref r) = raw {
        try_push(&text(&r["globalMsgId"]));
    }
    if let Some(ref v) = val {
        try_push(&text(&v["global_msg_id"]));
    }

    let client_ids: [String; 3] = [
        val.as_ref().map(|v| text(&v["client_id"])).unwrap_or_default(),
        raw.as_ref().map(|r| text(&r["cliMsgId"])).unwrap_or_default(),
        raw.as_ref().map(|r| text(&r["cliMsgID"])).unwrap_or_default(),
    ];
    let is_client_id = |id: &str| {
        let t = id.trim();
        !t.is_empty() && client_ids.iter().any(|c| c.trim() == t)
    };

    if !is_client_id(msg_id_col) {
        try_push(msg_id_col);
    }
    if let Some(ref r) = raw {
        for key in ["msgId", "msgID"] {
            let candidate = text(&r[key]);
            if !is_client_id(&candidate) {
                try_push(&candidate);
            }
        }
    }
}

fn push_unique_non_empty(dst: &mut Vec<String>, raw: &str) {
    let s = raw.trim();
    if !s.is_empty() && s != "0" && !dst.iter().any(|x| x == s) {
        dst.push(s.to_owned());
    }
}

fn dedup_threads(threads: &[String], cap: Option<usize>) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for t in threads {
        let s = t.trim();
        if s.is_empty() || out.iter().any(|x| x == s) {
            continue;
        }
        out.push(s.to_owned());
        if cap.is_some_and(|max| out.len() >= max) {
            break;
        }
    }
    out
}

fn thread_in_args(kind: &str, uniq: &[String]) -> (Vec<rusqlite::types::Value>, String) {
    let mut args: Vec<rusqlite::types::Value> = Vec::with_capacity(uniq.len() + 2);
    args.push(rusqlite::types::Value::Text(kind.to_owned()));
    let placeholders: Vec<String> = uniq
        .iter()
        .map(|t| {
            args.push(rusqlite::types::Value::Text(t.clone()));
            format!("?{}", args.len())
        })
        .collect();
    (args, placeholders.join(","))
}

fn parse_i64_min(opt: Option<String>, min: i64) -> Option<i64> {
    opt.and_then(|s| s.trim().parse::<i64>().ok())
        .filter(|&n| n >= min)
}

fn message_dedup_ids(msg: &Value) -> (String, String) {
    let mid = first(msg, &["id"]);
    let gmid = {
        let g = first(msg, &["global_msg_id"]);
        if g.is_empty() {
            first(&msg["raw"], &["globalMsgId"])
        } else {
            g
        }
    };
    (mid, gmid)
}

fn collect_user_evidence_from_row(val: &Value, ev: &mut RawPcThreadEvidence, is_peer_row: bool) {
    let is_cloud = classify_contact_meta(val, false, false).is_cloud;
    if is_cloud {
        ev.is_cloud = true;
    }
    if is_peer_row || is_cloud {
        for candidate in [
            text(&val["sender_name"]),
            text(&val["raw"]["dName"]),
            text(&val["raw"]["displayName"]),
            text(&val["raw"]["zaloName"]),
            text(&val["raw"]["name"]),
        ] {
            push_unique_non_empty(&mut ev.names, &candidate);
        }
    }
    if is_peer_row {
        for candidate in [
            text(&val["raw"]["avatar"]),
            text(&val["raw"]["avt"]),
            text(&val["raw"]["fullAvt"]),
            text(&val["avatar"]),
        ] {
            push_unique_non_empty(&mut ev.avatars, &candidate);
        }
        for candidate in [text(&val["raw"]["phoneNumber"]), text(&val["raw"]["phone"])] {
            push_unique_non_empty(&mut ev.phones, &candidate);
        }
        push_unique_non_empty(&mut ev.global_ids, &text(&val["raw"]["globalId"]));
    }
    push_unique_non_empty(&mut ev.global_ids, &text(&val["raw"]["gOwnerId"]));
}

fn parse_json_obj_or_str(v: &Value) -> Option<Value> {
    match v {
        Value::Object(_) => Some(v.clone()),
        Value::String(s) => {
            let trimmed = s.trim();
            if trimmed.starts_with('{') {
                serde_json::from_str::<Value>(trimmed).ok().filter(Value::is_object)
            } else {
                None
            }
        }
        _ => None,
    }
}

fn collect_group_evidence_from_row(val: &Value, ev: &mut RawPcThreadEvidence) {
    let raw = parse_json_obj_or_str(&val["raw"]);
    let content = raw.as_ref().and_then(|r| r.get("content")).and_then(parse_json_obj_or_str);
    let content_params = content
        .as_ref()
        .and_then(|c| c.get("params"))
        .and_then(parse_json_obj_or_str);
    let raw_params = raw.as_ref().and_then(|r| r.get("params")).and_then(parse_json_obj_or_str);
    let raw_data = raw.as_ref().and_then(|r| r.get("data")).and_then(parse_json_obj_or_str);
    let extra_info = raw
        .as_ref()
        .and_then(|r| r.get("extraInfo"))
        .and_then(parse_json_obj_or_str);

    // Tên nhóm: top-level
    push_unique_non_empty(&mut ev.names, &text(&val["group_name"]));
    if let Some(ref r) = raw {
        for key in ["groupName", "gName", "name", "title", "group_name"] {
            push_unique_non_empty(&mut ev.names, &text(&r[key]));
        }
    }
    // Tên nhóm: khóa tường minh trong object lồng nhau
    let nested_objs = [
        content.as_ref(),
        content_params.as_ref(),
        raw_params.as_ref(),
        raw_data.as_ref(),
        extra_info.as_ref(),
    ];
    for obj in nested_objs.iter().flatten() {
        for key in ["groupName", "gName", "newGroupName", "group_name"] {
            push_unique_non_empty(&mut ev.names, &text(&obj[key]));
        }
    }
    // params["title"]/params["name"] chỉ trích cho sự kiện group.* không phải poll/note/reminder/pin
    let msg_types: Vec<String> = [
        first(val, &["msg_type"]),
        raw.as_ref().map(|r| first(r, &["msgType"])).unwrap_or_default(),
        first(val, &["kind"]),
    ]
    .into_iter()
    .map(|s| s.trim().to_ascii_lowercase())
    .filter(|s| !s.is_empty())
    .collect();
    let is_group_event = msg_types.iter().any(|mt| mt.starts_with("group."));
    let allow_params_title = is_group_event
        && !msg_types.iter().any(|mt| {
            mt.contains("poll") || mt.contains("note") || mt.contains("reminder") || mt.contains("pin")
        });
    if allow_params_title {
        for params in [content_params.as_ref(), raw_params.as_ref()].into_iter().flatten() {
            if params.get("question").is_none() {
                push_unique_non_empty(&mut ev.names, &text(&params["title"]));
                push_unique_non_empty(&mut ev.names, &text(&params["name"]));
            }
        }
    }

    // Ảnh nhóm: top-level + object lồng nhau (không lấy "avatar" trong mảng thành viên)
    push_unique_non_empty(&mut ev.avatars, &text(&val["group_avatar"]));
    if let Some(ref r) = raw {
        for key in ["groupAvt", "group_avatar", "avt", "avatar", "fullAvt"] {
            push_unique_non_empty(&mut ev.avatars, &text(&r[key]));
        }
    }
    for obj in nested_objs.iter().flatten() {
        for key in ["groupAvt", "group_avatar", "newAvt"] {
            push_unique_non_empty(&mut ev.avatars, &text(&obj[key]));
        }
        if is_group_event {
            for key in ["avt", "fullAvt"] {
                push_unique_non_empty(&mut ev.avatars, &text(&obj[key]));
            }
        }
    }

    // GlobalId nhóm
    if let Some(ref r) = raw {
        push_unique_non_empty(&mut ev.global_ids, &text(&r["globalId"]));
        push_unique_non_empty(&mut ev.global_ids, &text(&r["grpGlobalId"]));
    }
    for obj in nested_objs.iter().flatten() {
        push_unique_non_empty(&mut ev.global_ids, &text(&obj["grpGlobalId"]));
    }
}

fn push_group_sender_hint(
    ev: &mut RawPcThreadEvidence,
    raw_id: &str,
    self_uid: &str,
    is_pc_id: fn(&str) -> bool,
    names: &[&str],
    avatars: &[&str],
    global_ids: &[&str],
) {
    let sid = raw_id.trim();
    if sid.is_empty()
        || sid == "0"
        || sid == "-1"
        || sid == "me"
        || sid == self_uid
        || sid == ev.thread_id.trim()
        || !is_pc_id(sid)
    {
        return;
    }
    push_unique_non_empty(&mut ev.sender_ids, sid);
    let hint = if let Some(h) = ev.sender_hints.iter_mut().find(|h| h.sender_id == sid) {
        h
    } else {
        ev.sender_hints.push(RawPcSenderHint {
            sender_id: sid.to_owned(),
            ..Default::default()
        });
        ev.sender_hints.last_mut().unwrap()
    };
    for &n in names {
        push_unique_non_empty(&mut hint.names, n);
    }
    for &a in avatars {
        push_unique_non_empty(&mut hint.avatars, a);
    }
    for &g in global_ids {
        push_unique_non_empty(&mut hint.global_ids, g);
    }
}

fn collect_group_sender_hints_from_row(
    val: &Value,
    row_sender_id: &str,
    self_uid: &str,
    is_pc_id: fn(&str) -> bool,
    ev: &mut RawPcThreadEvidence,
) {
    let raw = parse_json_obj_or_str(&val["raw"]);

    // 1. Người gửi chính (bỏ qua nếu là tin tự gửi để tránh tự nhận nhầm PC self UID cũ là thành viên nhóm)
    if !(val["is_self"] == true || val["direction"].as_str() == Some("out")) {
        let main_sid = {
            let r = row_sender_id.trim();
            if !r.is_empty() {
                r.to_owned()
            } else {
                let s = text(&val["sender_id"]);
                let s = s.trim();
                if !s.is_empty() {
                    s.to_owned()
                } else {
                    raw.as_ref().map(|rv| text(&rv["uidFrom"])).unwrap_or_default()
                }
            }
        };
        let s_name = text(&val["sender_name"]);
        let raw_dname = raw.as_ref().map(|r| text(&r["dName"])).unwrap_or_default();
        let raw_disp = raw.as_ref().map(|r| text(&r["displayName"])).unwrap_or_default();
        let raw_zname = raw.as_ref().map(|r| text(&r["zaloName"])).unwrap_or_default();
        push_group_sender_hint(
            ev,
            &main_sid,
            self_uid,
            is_pc_id,
            &[&s_name, &raw_dname, &raw_disp, &raw_zname],
            &[],
            &[],
        );
    }

    // 2. Trích dẫn (reply_to / raw["quote"])
    for q_opt in [
        val.get("reply_to").and_then(parse_json_obj_or_str),
        raw.as_ref().and_then(|r| r.get("quote")).and_then(parse_json_obj_or_str),
    ]
    .into_iter()
    .flatten()
    {
        let qid = first(&q_opt, &["ownerId", "owner", "uid", "userId"]);
        let qname1 = first(&q_opt, &["owner_name", "fromD", "dName", "ownerName"]);
        let qname2 = first(&q_opt, &["displayName", "zaloName", "name"]);
        let qavt = first(&q_opt, &["avatar", "avt", "fullAvt", "ownerAvt"]);
        let qgid = first(&q_opt, &["globalId", "global_id"]);
        push_group_sender_hint(
            ev,
            &qid,
            self_uid,
            is_pc_id,
            &[&qname1, &qname2],
            &[&qavt],
            &[&qgid],
        );
    }

    // 3. Mentions (mentions / raw["mentions"])
    for m_arr in [
        val.get("mentions").and_then(Value::as_array),
        raw.as_ref().and_then(|r| r.get("mentions")).and_then(Value::as_array),
    ]
    .into_iter()
    .flatten()
    {
        for m in m_arr {
            if m.is_object() {
                let mid = first(m, &["uid", "userId", "id"]);
                let mname = first(m, &["dName", "displayName", "zaloName", "name"]);
                let mavt = first(m, &["avatar", "avt", "fullAvt"]);
                let mgid = first(m, &["globalId", "global_id"]);
                push_group_sender_hint(
                    ev,
                    &mid,
                    self_uid,
                    is_pc_id,
                    &[&mname],
                    &[&mavt],
                    &[&mgid],
                );
            } else {
                let mid = text(m);
                push_group_sender_hint(ev, &mid, self_uid, is_pc_id, &[], &[], &[]);
            }
        }
    }

    // 4. Thành viên trong sự kiện bên trong content / params / data
    let content = raw.as_ref().and_then(|r| r.get("content")).and_then(parse_json_obj_or_str);
    let content_params = content
        .as_ref()
        .and_then(|c| c.get("params"))
        .and_then(parse_json_obj_or_str);
    let raw_params = raw.as_ref().and_then(|r| r.get("params")).and_then(parse_json_obj_or_str);
    let raw_data = raw.as_ref().and_then(|r| r.get("data")).and_then(parse_json_obj_or_str);
    for obj in [
        content.as_ref(),
        content_params.as_ref(),
        raw_params.as_ref(),
        raw_data.as_ref(),
    ]
    .into_iter()
    .flatten()
    {
        for key in ["sourceId", "actorId", "creatorId"] {
            if let Some(v) = obj.get(key) {
                if v.is_object() {
                    let mid = first(v, &["id", "uid", "userId"]);
                    let mname = first(v, &["dName", "displayName", "zaloName", "name", "dpn"]);
                    let mavt = first(v, &["avatar", "avt", "fullAvt"]);
                    let mgid = first(v, &["globalId", "global_id"]);
                    push_group_sender_hint(
                        ev,
                        &mid,
                        self_uid,
                        is_pc_id,
                        &[&mname],
                        &[&mavt],
                        &[&mgid],
                    );
                } else {
                    let mid = text(v);
                    push_group_sender_hint(ev, &mid, self_uid, is_pc_id, &[], &[], &[]);
                }
            }
        }
        for key in ["updateMembers", "members", "memberIds", "uids"] {
            for m in obj.get(key).and_then(Value::as_array).into_iter().flatten() {
                if m.is_object() {
                    let mid = first(m, &["id", "uid", "userId"]);
                    let mname = first(m, &["dName", "displayName", "zaloName", "name", "dpn"]);
                    let mavt = first(m, &["avatar", "avt", "fullAvt"]);
                    let mgid = first(m, &["globalId", "global_id"]);
                    push_group_sender_hint(
                        ev,
                        &mid,
                        self_uid,
                        is_pc_id,
                        &[&mname],
                        &[&mavt],
                        &[&mgid],
                    );
                } else {
                    let mid = text(m);
                    push_group_sender_hint(ev, &mid, self_uid, is_pc_id, &[], &[], &[]);
                }
            }
        }
    }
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
        // Index một phần cho tin có thể bị ẩn (TTL / Ralo tự xoá): danh sách hội thoại đếm và lấy
        // các tin này theo từng hội thoại. Không có index ⇒ mỗi lần mở danh sách phải dò chữ trong
        // raw_json của MỌI tin (116 nghìn tin ⇒ ~3 s) và giữ khoá kho suốt thời gian đó, làm mở một
        // hội thoại cũng phải chờ. Biểu thức phải trùng HIDDEN_CANDIDATE_SQL để SQLite dùng được index.
        conn.execute_batch(&format!("CREATE INDEX IF NOT EXISTS idx_messages_hidden_cand ON messages (thread_type, thread_id) WHERE {HIDDEN_CANDIDATE_SQL};"))?;
        // Stable sequence independent of message timestamp, deletion, VACUUM and rowid reuse.
        conn.execute_batch("CREATE TABLE IF NOT EXISTS drive_changes(seq INTEGER PRIMARY KEY AUTOINCREMENT, thread_type TEXT, thread_id TEXT, dedup_key TEXT);
CREATE INDEX IF NOT EXISTS idx_drive_changes_key ON drive_changes(thread_type,thread_id,dedup_key);
CREATE TRIGGER IF NOT EXISTS drive_insert AFTER INSERT ON messages BEGIN INSERT INTO drive_changes(thread_type,thread_id,dedup_key) VALUES(NEW.thread_type,NEW.thread_id,NEW.dedup_key); END;
CREATE TRIGGER IF NOT EXISTS drive_update AFTER UPDATE ON messages BEGIN INSERT INTO drive_changes(thread_type,thread_id,dedup_key) VALUES(NEW.thread_type,NEW.thread_id,NEW.dedup_key); END;
CREATE TRIGGER IF NOT EXISTS drive_delete AFTER DELETE ON messages BEGIN INSERT INTO drive_changes(thread_type,thread_id,dedup_key) VALUES(OLD.thread_type,OLD.thread_id,OLD.dedup_key); END;")?;

        conn.execute_batch("CREATE TABLE IF NOT EXISTS drive_versions(thread_type TEXT,thread_id TEXT,dedup_key TEXT,stamp REAL,PRIMARY KEY(thread_type,thread_id,dedup_key));
INSERT INTO drive_changes(thread_type,thread_id,dedup_key) SELECT m.thread_type,m.thread_id,m.dedup_key FROM messages m WHERE NOT EXISTS(SELECT 1 FROM drive_changes c WHERE c.thread_type=m.thread_type AND c.thread_id=m.thread_id AND c.dedup_key=m.dedup_key);
CREATE TRIGGER IF NOT EXISTS drive_version_insert AFTER INSERT ON messages BEGIN INSERT OR REPLACE INTO drive_versions VALUES(NEW.thread_type,NEW.thread_id,NEW.dedup_key,(julianday('now')-2440587.5)*86400.0); END;
CREATE TRIGGER IF NOT EXISTS drive_version_update AFTER UPDATE ON messages BEGIN INSERT OR REPLACE INTO drive_versions VALUES(NEW.thread_type,NEW.thread_id,NEW.dedup_key,(julianday('now')-2440587.5)*86400.0); END;
CREATE TRIGGER IF NOT EXISTS drive_version_delete AFTER DELETE ON messages BEGIN INSERT OR REPLACE INTO drive_versions VALUES(OLD.thread_type,OLD.thread_id,OLD.dedup_key,(julianday('now')-2440587.5)*86400.0); END;")?;

        // Identity metadata survives deletion and travels with tombstones.
        conn.execute_batch("CREATE TABLE IF NOT EXISTS drive_identities(thread_type TEXT,thread_id TEXT,dedup_key TEXT,msg_id TEXT,global_msg_id TEXT,client_id TEXT,PRIMARY KEY(thread_type,thread_id,dedup_key));
CREATE TRIGGER IF NOT EXISTS drive_identity_insert AFTER INSERT ON messages BEGIN INSERT OR REPLACE INTO drive_identities VALUES(NEW.thread_type,NEW.thread_id,NEW.dedup_key,NEW.msg_id,NEW.global_msg_id,COALESCE(CAST(json_extract(NEW.raw_json,'$.raw.cliMsgId') AS TEXT),CAST(json_extract(NEW.raw_json,'$.raw.cliMsgID') AS TEXT),'')); END;
CREATE TRIGGER IF NOT EXISTS drive_identity_update AFTER UPDATE ON messages BEGIN INSERT OR REPLACE INTO drive_identities VALUES(NEW.thread_type,NEW.thread_id,NEW.dedup_key,NEW.msg_id,NEW.global_msg_id,COALESCE(CAST(json_extract(NEW.raw_json,'$.raw.cliMsgId') AS TEXT),CAST(json_extract(NEW.raw_json,'$.raw.cliMsgID') AS TEXT),'')); END;
CREATE TRIGGER IF NOT EXISTS drive_identity_delete AFTER DELETE ON messages BEGIN INSERT OR IGNORE INTO drive_identities VALUES(OLD.thread_type,OLD.thread_id,OLD.dedup_key,OLD.msg_id,OLD.global_msg_id,COALESCE(CAST(json_extract(OLD.raw_json,'$.raw.cliMsgId') AS TEXT),CAST(json_extract(OLD.raw_json,'$.raw.cliMsgID') AS TEXT),'')); END;
INSERT OR IGNORE INTO drive_identities SELECT thread_type,thread_id,dedup_key,msg_id,global_msg_id,COALESCE(CAST(json_extract(raw_json,'$.raw.cliMsgId') AS TEXT),CAST(json_extract(raw_json,'$.raw.cliMsgID') AS TEXT),'') FROM messages;")?;

        // Append-only aliases retain every ID learned from accepted or stale segments.
        conn.execute_batch("CREATE TABLE IF NOT EXISTS drive_aliases(thread_type TEXT,thread_id TEXT,alias TEXT,dedup_key TEXT,PRIMARY KEY(thread_type,thread_id,alias,dedup_key));")?;

        // Tệp tạm `.zrs-*.tmp` của lần ghi nguyên tử bị ngắt giữa chừng (mất điện/kill) không nằm lại vô hạn trong thư mục tài khoản.
        let _ = crate::storage::remove_stale_tmp(dir, crate::storage::STALE_TMP);
        if !had_reads { conn.execute("INSERT OR REPLACE INTO reads SELECT thread_type,thread_id,MAX(ts) FROM messages GROUP BY thread_type,thread_id",[])?; }
        conn.execute("INSERT OR REPLACE INTO meta(key,value) VALUES('account_uid',?)",[uid])?;
        Self::migrate_dedup_and_own_uin(&mut conn, &path, uid, own_uin)?;
        Ok(Self {
            conn: Mutex::new(conn),
            path,
            uid: uid.into(),
            dir: dir.into(),
            contacts: Mutex::new(None),
            ttl_policy_lock: Mutex::new(()),
        })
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
        let book = self.contacts.lock().unwrap().clone();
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
                && merge_duplicate_message_inner(&mut old_json, message, &self.uid, book.as_deref())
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
                    enriched_value = Some(crate::ingress::heal_with_book(&old_json, &self.uid, book.as_deref()));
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
       AND COALESCE(json_extract(raw_json, '$.ralo_deleted'), 0) != 1 \
       AND COALESCE(json_extract(raw_json, '$.ralo_deleted_at'), 0) <= 0 \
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
        self.history_with_options(kind, thread, count, offset, after, false)
    }

    pub fn history_with_options(&self, kind: &str, thread: &str, count: usize, offset: usize, after: Option<f64>, include_expired: bool) -> Result<(Vec<Value>,bool), Error> {
        self.history_with_visibility(kind, thread, count, offset, after, ExpiredVisibility::from_bool(include_expired))
    }

    pub fn history_with_visibility(&self, kind: &str, thread: &str, count: usize, offset: usize, after: Option<f64>, vis: ExpiredVisibility) -> Result<(Vec<Value>,bool), Error> {
        let book = self.contacts.lock().unwrap().clone();
        let now = auth::now();
        let conn = self.conn.lock().unwrap();
        if vis.includes_all() {
            let fetch_limit = i64::try_from(count.saturating_add(1)).unwrap_or(i64::MAX);
            let fetch_offset = i64::try_from(offset).unwrap_or(i64::MAX);
            let raw: Vec<String> = if let Some(after_ts) = after {
                let mut stmt = conn.prepare("SELECT raw_json FROM messages WHERE thread_type=? AND thread_id=? AND ts>? ORDER BY ts DESC,rowid DESC LIMIT ? OFFSET ?")?;
                stmt.query_map(params![kind, thread, after_ts, fetch_limit, fetch_offset], |r| r.get::<_, String>(0))?.collect::<Result<Vec<_>, _>>()?
            } else {
                let mut stmt = conn.prepare("SELECT raw_json FROM messages WHERE thread_type=? AND thread_id=? ORDER BY ts DESC,rowid DESC LIMIT ? OFFSET ?")?;
                stmt.query_map(params![kind, thread, fetch_limit, fetch_offset], |r| r.get::<_, String>(0))?.collect::<Result<Vec<_>, _>>()?
            };
            let more = raw.len() > count;
            let mut out: Vec<Value> = raw
                .into_iter()
                .take(count)
                .filter_map(|s| serde_json::from_str::<Value>(&s).ok())
                .filter(Value::is_object)
                .map(|m| {
                    let mut healed = crate::ingress::heal_with_book(&m, &self.uid, book.as_deref());
                    if healed["kind"].as_str() == Some("system") && book.is_some() {
                        crate::system_events::resolve_system_event_names(&mut healed, &self.uid, book.as_deref());
                    }
                    if is_zalo_ttl_expired(&healed, now) {
                        healed["expired"] = json!(true);
                    }
                    if is_ralo_auto_deleted(&healed) {
                        healed["ralo_deleted"] = json!(true);
                    }
                    healed
                })
                .collect();
            out.reverse();
            return Ok((out,more));
        }
        let sql = if after.is_some() {
            "SELECT raw_json FROM messages WHERE thread_type=? AND thread_id=? AND ts>? ORDER BY ts DESC,rowid DESC"
        } else {
            "SELECT raw_json FROM messages WHERE thread_type=? AND thread_id=? ORDER BY ts DESC,rowid DESC"
        };
        let mut stmt = conn.prepare(sql)?;
        let mut rows = if let Some(after_ts) = after {
            stmt.query(params![kind, thread, after_ts])?
        } else {
            stmt.query(params![kind, thread])?
        };
        let mut out: Vec<Value> = Vec::with_capacity(count.min(64));
        let mut skipped = 0_usize;
        let mut more = false;
        while let Some(row) = rows.next()? {
            let s: String = row.get(0)?;
            let Some(v) = serde_json::from_str::<Value>(&s).ok().filter(Value::is_object) else {
                continue;
            };
            let mut m = crate::ingress::heal_with_book(&v, &self.uid, book.as_deref());
            if m["kind"].as_str() == Some("system") && book.is_some() {
                crate::system_events::resolve_system_event_names(&mut m, &self.uid, book.as_deref());
            }
            let ttl_expired = is_zalo_ttl_expired(&m, now);
            let ralo_deleted = is_ralo_auto_deleted(&m);
            if (ttl_expired && !vis.include_server_ttl) || (ralo_deleted && !vis.include_ralo_deleted) {
                continue;
            }
            if skipped < offset {
                skipped += 1;
                continue;
            }
            if out.len() < count {
                if ttl_expired {
                    m["expired"] = json!(true);
                }
                if ralo_deleted {
                    m["ralo_deleted"] = json!(true);
                }
                out.push(m);
            } else {
                more = true;
                break;
            }
        }
        out.reverse();
        Ok((out,more))
    }

    pub fn history_many(&self, kind: &str, threads: &[String], count: usize, offset: usize, after: Option<f64>) -> Result<(Vec<Value>, bool), Error> {
        self.history_many_with_options(kind, threads, count, offset, after, false)
    }

    pub fn history_many_with_options(&self, kind: &str, threads: &[String], count: usize, offset: usize, after: Option<f64>, include_expired: bool) -> Result<(Vec<Value>, bool), Error> {
        self.history_many_with_visibility(kind, threads, count, offset, after, ExpiredVisibility::from_bool(include_expired))
    }

    pub fn history_many_with_visibility(&self, kind: &str, threads: &[String], count: usize, offset: usize, after: Option<f64>, vis: ExpiredVisibility) -> Result<(Vec<Value>, bool), Error> {
        let uniq = dedup_threads(threads, Some(16));
        if uniq.is_empty() {
            return Ok((Vec::new(), false));
        }
        if uniq.len() == 1 {
            return self.history_with_visibility(kind, &uniq[0], count, offset, after, vis);
        }
        let mut args: Vec<rusqlite::types::Value> = Vec::with_capacity(uniq.len() + 2);
        args.push(rusqlite::types::Value::Text(kind.to_owned()));
        let placeholders: Vec<String> = uniq
            .iter()
            .map(|t| {
                args.push(rusqlite::types::Value::Text(t.clone()));
                format!("?{}", args.len())
            })
            .collect();
        let sql = if let Some(after_ts) = after {
            args.push(rusqlite::types::Value::Real(after_ts));
            let after_idx = args.len();
            format!(
                "SELECT raw_json FROM messages WHERE thread_type=?1 AND thread_id IN ({}) AND ts>?{after_idx} ORDER BY ts DESC, rowid DESC",
                placeholders.join(",")
            )
        } else {
            format!(
                "SELECT raw_json FROM messages WHERE thread_type=?1 AND thread_id IN ({}) ORDER BY ts DESC, rowid DESC",
                placeholders.join(",")
            )
        };
        let book = self.contacts.lock().unwrap().clone();
        let now = auth::now();
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(&sql)?;
        let mut rows = stmt.query(rusqlite::params_from_iter(args))?;
        let mut seen_ids: HashSet<String> = HashSet::new();
        let mut out: Vec<Value> = Vec::with_capacity(count.min(64));
        let mut skipped = 0_usize;
        let mut more = false;
        while let Some(row) = rows.next()? {
            let s: String = row.get(0)?;
            let Some(v) = serde_json::from_str::<Value>(&s).ok().filter(Value::is_object) else {
                continue;
            };
            let mut m = crate::ingress::heal_with_book(&v, &self.uid, book.as_deref());
            if m["kind"].as_str() == Some("system") && book.is_some() {
                crate::system_events::resolve_system_event_names(&mut m, &self.uid, book.as_deref());
            }
            let ttl_expired = is_zalo_ttl_expired(&m, now);
            let ralo_deleted = is_ralo_auto_deleted(&m);
            if (ttl_expired && !vis.include_server_ttl) || (ralo_deleted && !vis.include_ralo_deleted) {
                continue;
            }
            let (mid, gmid) = message_dedup_ids(&m);
            let already_seen = (!mid.is_empty() && seen_ids.contains(&mid))
                || (!gmid.is_empty() && seen_ids.contains(&gmid));
            if already_seen {
                continue;
            }
            if !mid.is_empty() {
                seen_ids.insert(mid);
            }
            if !gmid.is_empty() {
                seen_ids.insert(gmid);
            }
            if skipped < offset {
                skipped += 1;
                continue;
            }
            if out.len() < count {
                if ttl_expired {
                    m["expired"] = json!(true);
                }
                if ralo_deleted {
                    m["ralo_deleted"] = json!(true);
                }
                out.push(m);
            } else {
                more = true;
                break;
            }
        }
        out.reverse();
        Ok((out, more))
    }

    /// Đọc một lô lịch sử của một hoặc nhiều `thread_id` (alias cùng hội thoại) theo con trỏ khoá
    /// `(ts, rowid)` giảm dần, tránh trôi `OFFSET` khi có tin mới chèn xen giữa các lượt đọc.
    /// Trả `(tin đã heal theo thứ tự cũ→mới giống history_many, con trỏ (ts, rowid) cho lô cũ hơn nếu còn hàng)`.
    /// `seen_ids` giữ các `id`/`global_msg_id` đã gặp qua các lô khi gộp nhiều alias.
    pub fn history_many_before(
        &self,
        kind: &str,
        threads: &[String],
        batch_size: usize,
        before: Option<(f64, i64)>,
        seen_ids: &mut HashSet<String>,
    ) -> Result<(Vec<Value>, Option<(f64, i64)>), Error> {
        let uniq = dedup_threads(threads, Some(16));
        if uniq.is_empty() || batch_size == 0 {
            return Ok((Vec::new(), None));
        }
        let mut args: Vec<rusqlite::types::Value> = Vec::with_capacity(uniq.len() + 4);
        args.push(rusqlite::types::Value::Text(kind.to_owned()));
        let placeholders: Vec<String> = uniq
            .iter()
            .map(|t| {
                args.push(rusqlite::types::Value::Text(t.clone()));
                format!("?{}", args.len())
            })
            .collect();
        let cursor_clause = if let Some((before_ts, before_rowid)) = before {
            args.push(rusqlite::types::Value::Real(before_ts));
            let ts_idx = args.len();
            args.push(rusqlite::types::Value::Integer(before_rowid));
            let rowid_idx = args.len();
            format!(" AND (ts < ?{ts_idx} OR (ts = ?{ts_idx} AND rowid < ?{rowid_idx}))")
        } else {
            String::new()
        };
        let fetch_limit = i64::try_from(batch_size.saturating_add(1)).unwrap_or(i64::MAX);
        args.push(rusqlite::types::Value::Integer(fetch_limit));
        let limit_idx = args.len();
        let sql = format!(
            "SELECT ts, rowid, raw_json FROM messages WHERE thread_type=?1 AND thread_id IN ({}){} ORDER BY ts DESC, rowid DESC LIMIT ?{limit_idx}",
            placeholders.join(","),
            cursor_clause
        );
        let book = self.contacts.lock().unwrap().clone();
        let now = auth::now();
        let raw_rows: Vec<(f64, i64, String)> = {
            let conn = self.conn.lock().unwrap();
            let mut stmt = conn.prepare(&sql)?;
            let mapped = stmt.query_map(rusqlite::params_from_iter(args), |row| {
                Ok((
                    row.get::<_, f64>(0)?,
                    row.get::<_, i64>(1)?,
                    row.get::<_, String>(2)?,
                ))
            })?;
            let rows = mapped.collect::<Result<Vec<_>, rusqlite::Error>>()?;
            rows
        };
        let has_more_rows = raw_rows.len() > batch_size;
        let dedup_across_aliases = uniq.len() > 1;
        let mut out: Vec<Value> = Vec::with_capacity(batch_size.min(64));
        let mut last_cursor: Option<(f64, i64)> = None;
        for (ts, rowid, s) in raw_rows.into_iter().take(batch_size) {
            last_cursor = Some((ts, rowid));
            let Some(v) = serde_json::from_str::<Value>(&s).ok().filter(Value::is_object) else {
                continue;
            };
            let mut m = crate::ingress::heal_with_book(&v, &self.uid, book.as_deref());
            if m["kind"].as_str() == Some("system") && book.is_some() {
                crate::system_events::resolve_system_event_names(&mut m, &self.uid, book.as_deref());
            }
            if is_zalo_ttl_expired(&m, now) || is_ralo_auto_deleted(&m) {
                continue;
            }
            if dedup_across_aliases {
                let (mid, gmid) = message_dedup_ids(&m);
                let already_seen = (!mid.is_empty() && seen_ids.contains(&mid))
                    || (!gmid.is_empty() && seen_ids.contains(&gmid));
                if already_seen {
                    continue;
                }
                if !mid.is_empty() {
                    seen_ids.insert(mid);
                }
                if !gmid.is_empty() {
                    seen_ids.insert(gmid);
                }
            }
            out.push(m);
        }
        out.reverse();
        let next_cursor = if has_more_rows { last_cursor } else { None };
        Ok((out, next_cursor))
    }

    /// Tìm trong lịch sử đã lưu trên máy này (cột `content` = text/file_name).
    /// Khớp không phân biệt hoa-thường và không dấu, giống `plain()` ở webui
    /// (SQLite LIKE chỉ gấp ASCII nên không gấp được À/à — phải gấp bằng Rust).
    /// Trả `(tin đã heal, mới nhất trước, tổng số khớp, số dòng đã quét)`.
    /// Không bao giờ tìm trên server: chỉ dữ liệu local của tài khoản này.
    pub fn search_history(&self, query: &str, kind: Option<&str>, thread: Option<&str>, count: usize, offset: usize) -> Result<(Vec<Value>, usize, usize), Error> {
        self.search_history_with_options(query, kind, thread, count, offset, false)
    }

    pub fn search_history_with_options(&self, query: &str, kind: Option<&str>, thread: Option<&str>, count: usize, offset: usize, include_expired: bool) -> Result<(Vec<Value>, usize, usize), Error> {
        self.search_history_with_visibility(query, kind, thread, count, offset, ExpiredVisibility::from_bool(include_expired))
    }

    pub fn search_history_with_visibility(&self, query: &str, kind: Option<&str>, thread: Option<&str>, count: usize, offset: usize, vis: ExpiredVisibility) -> Result<(Vec<Value>, usize, usize), Error> {
        let single = thread.map(str::to_owned);
        self.search_history_threads_with_visibility(query, kind, single.as_ref().map(std::slice::from_ref), count, offset, vis)
    }

    pub fn search_history_threads(&self, query: &str, kind: Option<&str>, threads: Option<&[String]>, count: usize, offset: usize) -> Result<(Vec<Value>, usize, usize), Error> {
        self.search_history_threads_with_options(query, kind, threads, count, offset, false)
    }

    pub fn search_history_threads_with_options(&self, query: &str, kind: Option<&str>, threads: Option<&[String]>, count: usize, offset: usize, include_expired: bool) -> Result<(Vec<Value>, usize, usize), Error> {
        self.search_history_threads_with_visibility(query, kind, threads, count, offset, ExpiredVisibility::from_bool(include_expired))
    }

    pub fn search_history_threads_with_visibility(&self, query: &str, kind: Option<&str>, threads: Option<&[String]>, count: usize, offset: usize, vis: ExpiredVisibility) -> Result<(Vec<Value>, usize, usize), Error> {
        self.search_history_threads_batched(query, kind, threads, count, offset, SEARCH_SCAN_BATCH, vis)
    }

    fn search_history_batched(&self, query: &str, kind: Option<&str>, thread: Option<&str>, count: usize, offset: usize, batch: usize) -> Result<(Vec<Value>, usize, usize), Error> {
        let single = thread.map(str::to_owned);
        self.search_history_threads_batched(query, kind, single.as_ref().map(std::slice::from_ref), count, offset, batch, ExpiredVisibility::from_bool(false))
    }

    /// Cách quét: KHÔNG nạp cả bảng vào RAM và KHÔNG giữ khoá `conn` suốt lúc quét.
    /// Pha 1 quét theo lô `rowid` (mỗi lô một lần khoá), chỉ đọc `content`, giữ lại `(ts, rowid)` của tin khớp.
    /// Pha 2 sắp các tin khớp theo `ts` giảm dần rồi `rowid` giảm dần (đúng thứ tự `ORDER BY ts DESC, rowid DESC` cũ), đọc `raw_json`
    /// theo lô nhỏ (lại nhả khoá giữa các lô), lọc tin thu hồi/hệ thống, đếm `total` và chỉ dựng đủ `[offset, offset+count)`.
    fn search_history_threads_batched(&self, query: &str, kind: Option<&str>, threads: Option<&[String]>, count: usize, offset: usize, batch: usize, vis: ExpiredVisibility) -> Result<(Vec<Value>, usize, usize), Error> {
        let needle = fold_search_text(query.trim());
        if needle.is_empty() || count == 0 {
            return Ok((Vec::new(), 0, 0));
        }
        let thread_filter = match threads {
            Some(ts) if !ts.is_empty() => {
                let uniq = dedup_threads(ts, None);
                if uniq.is_empty() {
                    return Ok((Vec::new(), 0, 0));
                }
                Some(uniq)
            }
            _ => None,
        };
        let batch = batch.max(1);
        // NOT INDEXED: ép quét theo khoá chính rowid, không để SQLite chọn chỉ mục (thread_type, thread_id, ts) rồi phải sắp lại cả hội thoại ở MỖI lô.
        let mut scan_sql = String::from("SELECT rowid, ts, content FROM messages NOT INDEXED WHERE rowid > ?1 AND msg_type <> 'system'");
        let mut args: Vec<String> = Vec::new();
        if let Some(k) = kind {
            args.push(k.to_owned());
            scan_sql.push_str(&format!(" AND thread_type = ?{}", args.len() + 1));
        }
        if let Some(ts) = thread_filter.as_ref() {
            if ts.len() == 1 {
                args.push(ts[0].clone());
                scan_sql.push_str(&format!(" AND thread_id = ?{}", args.len() + 1));
            } else {
                let mut placeholders = Vec::with_capacity(ts.len());
                for t in ts {
                    args.push(t.clone());
                    placeholders.push(format!("?{}", args.len() + 1));
                }
                scan_sql.push_str(&format!(" AND thread_id IN ({})", placeholders.join(",")));
            }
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

        let dedup_multi = thread_filter.as_ref().is_some_and(|ts| ts.len() > 1);
        let now = auth::now();
        let mut out: Vec<Value> = Vec::new();
        let mut total = 0usize;
        let mut seen_ids: HashSet<String> = HashSet::new();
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
                let ttl_expired = is_zalo_ttl_expired(&m, now);
                let ralo_deleted = is_ralo_auto_deleted(&m);
                if (ttl_expired && !vis.include_server_ttl) || (ralo_deleted && !vis.include_ralo_deleted) {
                    continue;
                }
                if ttl_expired {
                    m["expired"] = json!(true);
                }
                if ralo_deleted {
                    m["ralo_deleted"] = json!(true);
                }
                if dedup_multi {
                    let (mid, gmid) = message_dedup_ids(&m);
                    let already_seen = (!mid.is_empty() && seen_ids.contains(&mid))
                        || (!gmid.is_empty() && seen_ids.contains(&gmid));
                    if already_seen {
                        continue;
                    }
                    if !mid.is_empty() {
                        seen_ids.insert(mid);
                    }
                    if !gmid.is_empty() {
                        seen_ids.insert(gmid);
                    }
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

    fn count_expired_unread_in_thread(
        conn: &Connection,
        own_uid: &str,
        kind: &str,
        thread: &str,
        now: f64,
    ) -> Result<u64, rusqlite::Error> {
        let sql = format!(
            "SELECT raw_json FROM messages \
             WHERE thread_type=?1 AND thread_id=?2 \
               AND ts>COALESCE((SELECT ts FROM reads WHERE thread_type=?1 AND thread_id=?2),0) \
               AND ((?3='group' AND sender_id NOT IN (?4,'me','')) OR (?3='user' AND sender_id=?2)) \
               AND {HIDDEN_CANDIDATE_SQL}"
        );
        let rows: Vec<String> = {
            let mut stmt = conn.prepare_cached(&sql)?;
            stmt.query_map(params![kind, thread, kind, own_uid], |r| r.get::<_, String>(0))?
                .collect::<Result<Vec<_>, _>>()?
        };
        let mut expired = 0_u64;
        for raw_str in rows {
            let Ok(v) = serde_json::from_str::<Value>(&raw_str) else {
                continue;
            };
            if !v.is_object() {
                continue;
            }
            let m = crate::ingress::heal(&v, own_uid);
            if is_zalo_ttl_expired(&m, now) || is_ralo_auto_deleted(&m) {
                expired += 1;
            }
        }
        Ok(expired)
    }

    fn count_unread_for_thread(conn: &Connection, own_uid: &str, kind: &str, thread: &str) -> Result<u64, rusqlite::Error> {
        let sql = format!(
            "SELECT COALESCE(SUM(ts>COALESCE((SELECT ts FROM reads WHERE thread_type=?1 AND thread_id=?2),0)),0), \
                    COALESCE(SUM(CASE WHEN ts>COALESCE((SELECT ts FROM reads WHERE thread_type=?1 AND thread_id=?2),0) AND {HIDDEN_CANDIDATE_SQL} THEN 1 ELSE 0 END), 0) \
             FROM messages \
             WHERE thread_type=?1 AND thread_id=?2 \
               AND ((?3='group' AND sender_id NOT IN (?4,'me','')) OR (?3='user' AND sender_id=?2))"
        );
        let (count, hidden_candidates): (u64, i64) = {
            let mut stmt = conn.prepare_cached(&sql)?;
            stmt.query_row(params![kind, thread, kind, own_uid], |r| Ok((r.get(0)?, r.get(1)?)))?
        };
        if hidden_candidates > 0 {
            let expired = Self::count_expired_unread_in_thread(conn, own_uid, kind, thread, auth::now())?;
            Ok(count.saturating_sub(expired))
        } else {
            Ok(count)
        }
    }

    pub fn mark_read(&self, kind: &str, thread: &str) -> Result<bool, Error> {
        let conn = self.conn.lock().unwrap();
        let had_unread = Self::count_unread_for_thread(&conn, &self.uid, kind, thread)? > 0;
        conn.execute("INSERT OR REPLACE INTO reads(thread_type,thread_id,ts) VALUES(?,?,MAX(?,COALESCE((SELECT MAX(ts) FROM messages WHERE thread_type=? AND thread_id=?),0)))",params![kind,thread,auth::now(),kind,thread])?;
        Ok(had_unread)
    }

    pub fn mark_read_many(&self, kind: &str, threads: &[String]) -> Result<bool, Error> {
        let mut any = false;
        for t in dedup_threads(threads, None) {
            if self.mark_read(kind, &t)? {
                any = true;
            }
        }
        Ok(any)
    }

    pub fn set_conversation_ttl(&self, kind: &str, thread: &str, ttl_ms: i64, ts: f64) -> Result<bool, Error> {
        if kind.is_empty() || thread.is_empty() {
            return Ok(false);
        }
        let normalized_ttl = if ttl_ms <= 0_i64 { 0_i64 } else { ttl_ms };
        let norm_ts = if !ts.is_finite() || ts < 0.0 {
            0.0
        } else if ts > 1e12 {
            ts / 1000.0
        } else {
            ts
        };
        let conn = self.conn.lock().unwrap();
        let existing: Option<(i64, f64)> = conn
            .query_row(
                "SELECT ttl_ms, updated_at FROM conversation_ttl WHERE thread_type=?1 AND thread_id=?2",
                params![kind, thread],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        if let Some((existing_ttl, updated_at)) = existing
            && (norm_ts < updated_at || (existing_ttl == normalized_ttl && norm_ts == updated_at))
        {
            return Ok(false);
        }
        conn.execute(
            "INSERT INTO conversation_ttl(thread_type, thread_id, ttl_ms, updated_at) VALUES(?1, ?2, ?3, ?4) \
             ON CONFLICT(thread_type, thread_id) DO UPDATE SET ttl_ms=excluded.ttl_ms, updated_at=excluded.updated_at",
            params![kind, thread, normalized_ttl, norm_ts],
        )?;
        Ok(true)
    }

    pub fn get_conversation_ttl(&self, kind: &str, thread: &str) -> Result<Option<i64>, Error> {
        let conn = self.conn.lock().unwrap();
        conn.query_row(
            "SELECT ttl_ms FROM conversation_ttl WHERE thread_type=?1 AND thread_id=?2",
            params![kind, thread],
            |r| r.get::<_, i64>(0),
        )
        .optional()
        .map_err(Into::into)
    }

    pub fn all_conversation_ttls(&self) -> Result<HashMap<(String, String), i64>, Error> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare("SELECT thread_type, thread_id, ttl_ms FROM conversation_ttl")?;
        let rows = stmt
            .query_map([], |r| {
                Ok((
                    (r.get::<_, String>(0)?, r.get::<_, String>(1)?),
                    r.get::<_, i64>(2)?,
                ))
            })?
            .collect::<Result<HashMap<(String, String), i64>, _>>()?;
        Ok(rows)
    }

    pub fn ralo_auto_delete_keep(&self, kind: &str, thread: &str) -> Result<bool, Error> {
        let k = kind.trim();
        let t = thread.trim();
        if k.is_empty() || t.is_empty() {
            return Ok(false);
        }
        let conn = self.conn.lock().unwrap();
        let keep: Option<i64> = conn
            .query_row(
                "SELECT keep FROM ralo_auto_delete_keep WHERE thread_type=?1 AND thread_id=?2",
                params![k, t],
                |r| r.get::<_, i64>(0),
            )
            .optional()?;
        Ok(keep.unwrap_or(0) != 0)
    }

    pub fn ralo_auto_delete_keep_many(
        &self,
        kind: &str,
        canonical: &str,
        aliases: &[String],
    ) -> Result<bool, Error> {
        let k = kind.trim();
        let canon = canonical.trim();
        if k.is_empty() {
            return Ok(false);
        }
        let conn = self.conn.lock().unwrap();
        if !canon.is_empty()
            && let Some(keep) = conn
                .query_row(
                    "SELECT keep FROM ralo_auto_delete_keep WHERE thread_type=?1 AND thread_id=?2",
                    params![k, canon],
                    |r| r.get::<_, i64>(0),
                )
                .optional()?
        {
            return Ok(keep != 0);
        }
        let other_aliases: Vec<String> = dedup_threads(aliases, None)
            .into_iter()
            .filter(|a| a != canon)
            .collect();
        if other_aliases.is_empty() {
            return Ok(false);
        }
        let mut args: Vec<rusqlite::types::Value> = Vec::with_capacity(other_aliases.len() + 1);
        args.push(rusqlite::types::Value::Text(k.to_owned()));
        let placeholders: Vec<String> = other_aliases
            .iter()
            .map(|a| {
                args.push(rusqlite::types::Value::Text(a.clone()));
                format!("?{}", args.len())
            })
            .collect();
        let sql = format!(
            "SELECT keep FROM ralo_auto_delete_keep WHERE thread_type=?1 AND thread_id IN ({}) ORDER BY updated_at DESC LIMIT 1",
            placeholders.join(",")
        );
        let keep: Option<i64> = conn
            .query_row(&sql, rusqlite::params_from_iter(args), |r| r.get::<_, i64>(0))
            .optional()?;
        Ok(keep.unwrap_or(0) != 0)
    }

    pub fn set_ralo_auto_delete_keep(
        &self,
        kind: &str,
        thread: &str,
        keep: bool,
        now: f64,
    ) -> Result<bool, Error> {
        self.set_ralo_auto_delete_keep_many(kind, thread, &[], keep, now)
    }

    pub fn set_ralo_auto_delete_keep_many(
        &self,
        kind: &str,
        canonical: &str,
        aliases: &[String],
        keep: bool,
        now: f64,
    ) -> Result<bool, Error> {
        let k = kind.trim();
        let canon = canonical.trim();
        if k.is_empty() || canon.is_empty() {
            return Ok(false);
        }
        let norm_now = if !now.is_finite() || now < 0.0 {
            0.0
        } else if now > 1e12 {
            now / 1000.0
        } else {
            now
        };
        let keep_int: i64 = if keep { 1 } else { 0 };
        let stale_aliases: Vec<String> = dedup_threads(aliases, None)
            .into_iter()
            .filter(|a| a != canon)
            .collect();
        let mut conn = self.conn.lock().unwrap();
        let tx = conn.transaction()?;
        if !stale_aliases.is_empty() {
            let mut args: Vec<rusqlite::types::Value> = Vec::with_capacity(stale_aliases.len() + 2);
            args.push(rusqlite::types::Value::Text(k.to_owned()));
            args.push(rusqlite::types::Value::Text(canon.to_owned()));
            let placeholders: Vec<String> = stale_aliases
                .iter()
                .map(|a| {
                    args.push(rusqlite::types::Value::Text(a.clone()));
                    format!("?{}", args.len())
                })
                .collect();
            let del_sql = format!(
                "DELETE FROM ralo_auto_delete_keep WHERE thread_type=?1 AND thread_id <> ?2 AND thread_id IN ({})",
                placeholders.join(",")
            );
            tx.execute(&del_sql, rusqlite::params_from_iter(args))?;
        }
        tx.execute(
            "INSERT INTO ralo_auto_delete_keep(thread_type, thread_id, keep, updated_at) VALUES(?1, ?2, ?3, ?4) \
             ON CONFLICT(thread_type, thread_id) DO UPDATE SET keep=excluded.keep, updated_at=excluded.updated_at",
            params![k, canon, keep_int, norm_now],
        )?;
        tx.commit()?;
        Ok(true)
    }

    pub fn sync_conversation_ttl_snapshot(
        &self,
        active: &[(&str, String, i64, Option<f64>)],
    ) -> Result<Vec<(String, String, i64)>, Error> {
        let mut active_positive: HashSet<(String, String)> = HashSet::new();
        for (kind, thread, ttl_ms, _) in active {
            if !kind.is_empty() && !thread.is_empty() && *ttl_ms > 0_i64 {
                active_positive.insert(((*kind).to_owned(), thread.clone()));
            }
        }
        let mut conn = self.conn.lock().unwrap();
        let tx = conn.transaction()?;
        let mut existing: HashMap<(String, String), (i64, f64)> = {
            let mut stmt = tx.prepare(
                "SELECT thread_type, thread_id, ttl_ms, updated_at FROM conversation_ttl",
            )?;
            let rows = stmt
                .query_map([], |r| {
                    Ok((
                        (r.get::<_, String>(0)?, r.get::<_, String>(1)?),
                        (r.get::<_, i64>(2)?, r.get::<_, f64>(3)?),
                    ))
                })?
                .collect::<Result<HashMap<(String, String), (i64, f64)>, _>>()?;
            rows
        };
        let mut changed: Vec<(String, String, i64)> = Vec::new();
        for (kind, thread, ttl_ms, opt_ts) in active {
            if kind.is_empty() || thread.is_empty() {
                continue;
            }
            let norm_ttl = if *ttl_ms <= 0_i64 { 0_i64 } else { *ttl_ms };
            let norm_ts = opt_ts
                .map(|t| {
                    if !t.is_finite() || t < 0.0 {
                        0.0
                    } else if t > 1e12 {
                        t / 1000.0
                    } else {
                        t
                    }
                })
                .unwrap_or(0.0);
            let key = ((*kind).to_owned(), thread.clone());
            let prev = existing.get(&key).copied();
            let old_ttl = prev.map(|(ttl, _)| ttl);
            let old_ts = prev.map(|(_, ts)| ts).unwrap_or(0.0);
            if old_ts > 0.0 && norm_ts > 0.0 && norm_ts < old_ts {
                continue;
            }
            if prev.is_none()
                || old_ttl != Some(norm_ttl)
                || (norm_ts > old_ts && norm_ts > 0.0)
            {
                tx.execute(
                    "INSERT INTO conversation_ttl(thread_type, thread_id, ttl_ms, updated_at) VALUES(?1, ?2, ?3, ?4) \
                     ON CONFLICT(thread_type, thread_id) DO UPDATE SET ttl_ms=excluded.ttl_ms, updated_at=excluded.updated_at",
                    params![*kind, thread, norm_ttl, norm_ts],
                )?;
                existing.insert(key, (norm_ttl, norm_ts));
                if old_ttl != Some(norm_ttl) {
                    changed.push(((*kind).to_owned(), thread.clone(), norm_ttl));
                }
            }
        }
        for ((old_kind, old_thread), (old_ttl, _)) in existing {
            if old_ttl > 0_i64 && !active_positive.contains(&(old_kind.clone(), old_thread.clone()))
            {
                tx.execute(
                    "UPDATE conversation_ttl SET ttl_ms=0, updated_at=0.0 WHERE thread_type=?1 AND thread_id=?2",
                    params![&old_kind, &old_thread],
                )?;
                changed.push((old_kind, old_thread, 0_i64));
            }
        }
        tx.commit()?;
        Ok(changed)
    }

    /// Cập nhật bảng `reads` theo mốc thời gian/msg_id đọc từ thiết bị khác; không bao giờ lùi mốc `reads.ts`. Trả `(đã_giảm_số_chưa_đọc, số_chưa_đọc_còn_lại)`.
    pub fn mark_read_up_to(&self, kind: &str, thread: &str, up_to_ts: Option<f64>, msg_id: Option<&str>) -> Result<(bool, u64), Error> {
        let conn = self.conn.lock().unwrap();
        let before = Self::count_unread_for_thread(&conn, &self.uid, kind, thread)?;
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
        let after = Self::count_unread_for_thread(&conn, &self.uid, kind, thread)?;
        Ok((after < before, after))
    }

    pub fn mark_read_up_to_many(&self, kind: &str, threads: &[String], up_to_ts: Option<f64>, msg_id: Option<&str>) -> Result<(bool, u64), Error> {
        let uniq = dedup_threads(threads, None);
        if uniq.is_empty() {
            return Ok((false, 0));
        }
        if uniq.len() == 1 {
            return self.mark_read_up_to(kind, &uniq[0], up_to_ts, msg_id);
        }
        let conn = self.conn.lock().unwrap();
        let count_unread_all = |conn: &Connection| -> Result<u64, rusqlite::Error> {
            let mut sum = 0_u64;
            for t in &uniq {
                sum = sum.saturating_add(Self::count_unread_for_thread(conn, &self.uid, kind, t)?);
            }
            Ok(sum)
        };
        let before = count_unread_all(&conn)?;
        let by_ts = up_to_ts
            .filter(|t| t.is_finite() && *t > 0.0)
            .map(|t| if t > 1e12 { t / 1000.0 } else { t });
        let has_msg_id = msg_id.is_some_and(|s| !s.is_empty());
        let by_msg = if by_ts.is_none() && has_msg_id {
            let mid = msg_id.unwrap();
            let mut best: Option<f64> = None;
            let mut stmt = conn.prepare_cached(
                "SELECT MAX(ts) FROM messages WHERE thread_type=?1 AND thread_id=?2 AND (msg_id=?3 OR global_msg_id=?3 OR CAST(json_extract(raw_json,'$.raw.msgId') AS TEXT)=?3)",
            )?;
            for t in &uniq {
                if let Some(ts) = stmt
                    .query_row(params![kind, t, mid], |r| r.get::<_, Option<f64>>(0))
                    .optional()?
                    .flatten()
                    .filter(|ts| ts.is_finite() && *ts > 0.0)
                {
                    best = Some(best.map_or(ts, |cur| cur.max(ts)));
                }
            }
            best
        } else {
            None
        };
        if by_ts.is_none() && by_msg.is_none() && has_msg_id {
            return Ok((false, before));
        }
        let target_ts = match by_ts.or(by_msg) {
            Some(ts) => ts,
            None => {
                let mut max_msg = 0.0_f64;
                let mut stmt = conn.prepare_cached(
                    "SELECT COALESCE(MAX(ts),0) FROM messages WHERE thread_type=?1 AND thread_id=?2",
                )?;
                for t in &uniq {
                    let ts: f64 = stmt.query_row(params![kind, t], |r| r.get(0)).unwrap_or(0.0);
                    if ts.is_finite() && ts > max_msg {
                        max_msg = ts;
                    }
                }
                auth::now().max(max_msg)
            }
        };
        let mut upsert = conn.prepare_cached(
            "INSERT INTO reads(thread_type,thread_id,ts) VALUES(?1,?2,?3) ON CONFLICT(thread_type,thread_id) DO UPDATE SET ts = MAX(reads.ts, excluded.ts)",
        )?;
        for t in &uniq {
            upsert.execute(params![kind, t, target_ts])?;
        }
        let after = count_unread_all(&conn)?;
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

    pub fn deletion_candidates(&self, kind:&str, thread:&str, before:f64) -> Result<Vec<Value>,Error> {
        let conn=self.conn.lock().unwrap();
        let mut stmt=conn.prepare("SELECT raw_json FROM messages WHERE thread_type=? AND thread_id=? AND ts>0 AND ts<? AND msg_type <> 'system' AND COALESCE(json_extract(raw_json, '$.recalled'), 0) = 0 AND COALESCE(json_extract(raw_json, '$.ralo_deleted'), 0) = 0 AND COALESCE(json_extract(raw_json, '$.ralo_deleted_at'), 0) <= 0 ORDER BY ts LIMIT 100")?;
        let rows=stmt.query_map(params![kind,thread,before],|r|r.get::<_,String>(0))?.collect::<Result<Vec<_>,_>>()?;
        rows.into_iter().map(|s|serde_json::from_str(&s).map_err(|_|Error::Database)).collect()
    }
    pub fn deletion_candidates_after(
        &self,
        kind: &str,
        thread: &str,
        before: f64,
        after_ts: f64,
        after_key: &str,
    ) -> Result<Vec<(f64, String, Value)>, Error> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT ts, dedup_key, raw_json FROM messages WHERE thread_type=? AND thread_id=? AND ts>0 AND ts<? AND (ts>? OR (ts=? AND dedup_key>?)) AND msg_type <> 'system' AND COALESCE(json_extract(raw_json, '$.recalled'), 0) = 0 AND COALESCE(json_extract(raw_json, '$.ralo_deleted'), 0) = 0 AND COALESCE(json_extract(raw_json, '$.ralo_deleted_at'), 0) <= 0 ORDER BY ts ASC, dedup_key ASC LIMIT 100",
        )?;
        let rows = stmt
            .query_map(
                params![kind, thread, before, after_ts, after_ts, after_key],
                |r| {
                    Ok((
                        r.get::<_, f64>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, String>(2)?,
                    ))
                },
            )?
            .collect::<Result<Vec<_>, _>>()?;
        rows.into_iter()
            .map(|(ts, key, s)| {
                let v = serde_json::from_str(&s).map_err(|_| Error::Database)?;
                Ok((ts, key, v))
            })
            .collect()
    }
    pub fn deletion_candidate_counts(
        &self,
        kind: &str,
        thread: &str,
        before: f64,
        own_uid: &str,
        within_24h_since: f64,
    ) -> Result<DeletionCandidateCounts, Error> {
        let conn = self.conn.lock().unwrap();
        let counts = conn.query_row(
            "SELECT \
                COUNT(*), \
                COALESCE(SUM(CASE WHEN (COALESCE(json_extract(raw_json, '$.is_self'), 0) = 1 OR (?4 <> '' AND sender_id = ?4)) AND ts >= ?5 THEN 1 ELSE 0 END), 0), \
                COALESCE(SUM(CASE WHEN (COALESCE(json_extract(raw_json, '$.is_self'), 0) = 1 OR (?4 <> '' AND sender_id = ?4)) AND ts < ?5 THEN 1 ELSE 0 END), 0), \
                COALESCE(SUM(CASE WHEN NOT (COALESCE(json_extract(raw_json, '$.is_self'), 0) = 1 OR (?4 <> '' AND sender_id = ?4)) THEN 1 ELSE 0 END), 0) \
             FROM messages \
             WHERE thread_type=?1 AND thread_id=?2 AND ts>0 AND ts<?3 AND msg_type <> 'system' AND COALESCE(json_extract(raw_json, '$.recalled'), 0) = 0 AND COALESCE(json_extract(raw_json, '$.ralo_deleted'), 0) = 0 AND COALESCE(json_extract(raw_json, '$.ralo_deleted_at'), 0) <= 0",
            params![kind, thread, before, own_uid, within_24h_since],
            |r| {
                Ok(DeletionCandidateCounts {
                    total: r.get::<_, u64>(0)?,
                    own_within_24h: r.get::<_, u64>(1)?,
                    own_over_24h: r.get::<_, u64>(2)?,
                    other: r.get::<_, u64>(3)?,
                })
            },
        )?;
        Ok(counts)
    }
    pub fn deletion_message(&self, kind:&str, thread:&str, id:&str) -> Result<Option<Value>,Error> {
        let id = id.trim();
        if id.is_empty() || id == "0" {
            return Ok(None);
        }
        let conn=self.conn.lock().unwrap();
        let mut stmt=conn.prepare("SELECT raw_json FROM messages WHERE thread_type=? AND thread_id=? AND (msg_id=? OR global_msg_id=? OR CAST(json_extract(raw_json,'$.id') AS TEXT)=? OR CAST(json_extract(raw_json,'$.client_id') AS TEXT)=? OR CAST(json_extract(raw_json,'$.raw.msgId') AS TEXT)=? OR CAST(json_extract(raw_json,'$.raw.cliMsgId') AS TEXT)=?) LIMIT 1")?;
        let mut rows=stmt.query(params![kind,thread,id,id,id,id,id,id])?;
        match rows.next()? { Some(r)=>{let s:String=r.get(0)?; Ok(Some(serde_json::from_str(&s).map_err(|_|Error::Database)?))},None=>Ok(None) }
    }

    fn find_message_rows_by_content_item(
        conn: &Connection,
        kind: &str,
        thread: &str,
        item: &Value,
    ) -> Result<Vec<(String, String)>, Error> {
        let gid = first(item, &["globalDelMsgId", "globalMsgId", "msgId"]);
        let cid = first(item, &["clientDelMsgId", "cliMsgId"]);
        if gid.is_empty() && cid.is_empty() {
            return Ok(Vec::new());
        }
        let mut stmt = conn.prepare_cached(
            "SELECT dedup_key,raw_json FROM messages WHERE thread_type=? AND thread_id=? AND ((?<>'' AND (msg_id=? OR global_msg_id=? OR CAST(json_extract(raw_json,'$.raw.msgId') AS TEXT)=?)) OR (?<>'' AND (CAST(json_extract(raw_json,'$.raw.cliMsgId') AS TEXT)=? OR CAST(json_extract(raw_json,'$.client_id') AS TEXT)=?)))",
        )?;
        let rows = stmt
            .query_map(params![kind, thread, gid, gid, gid, gid, cid, cid, cid], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
            })?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    pub fn change_message(&self, kind: &str, thread: &str, content: &Value, delete: bool) -> Result<Vec<String>, Error> {
        let items = content.as_array().cloned().unwrap_or_else(||vec![content.clone()]);
        let mut conn=self.conn.lock().unwrap();let tx=conn.transaction()?;let mut changed=Vec::new();
        for item in items {
            let rows = Self::find_message_rows_by_content_item(&tx, kind, thread, &item)?;
            for (key,raw) in rows {
                let old:Value=serde_json::from_str(&raw).map_err(|_|Error::Database)?;
                if is_ralo_auto_deleted(&old) {
                    continue;
                }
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

    pub fn change_message_many(&self, kind: &str, threads: &[String], content: &Value, delete: bool) -> Result<Vec<String>, Error> {
        let mut changed: Vec<String> = Vec::new();
        let mut seen: HashSet<String> = HashSet::new();
        for t in dedup_threads(threads, None) {
            for id in self.change_message(kind, &t, content, delete)? {
                if seen.insert(id.clone()) {
                    changed.push(id);
                }
            }
        }
        Ok(changed)
    }

    pub fn mark_ralo_deleted(
        &self,
        kind: &str,
        thread: &str,
        content: &Value,
        deleted_at: f64,
        mode: &str,
        result: &str,
    ) -> Result<Vec<String>, Error> {
        let items = content.as_array().cloned().unwrap_or_else(|| vec![content.clone()]);
        let clean_deleted_at = if deleted_at.is_finite() { deleted_at } else { 0.0 };
        let mut conn = self.conn.lock().unwrap();
        let tx = conn.transaction()?;
        let mut changed = Vec::new();
        for item in &items {
            let rows = Self::find_message_rows_by_content_item(&tx, kind, thread, item)?;
            for (key, raw) in rows {
                let mut old: Value = serde_json::from_str(&raw).map_err(|_| Error::Database)?;
                if !old.is_object() || is_ralo_auto_deleted(&old) {
                    continue;
                }
                old["ralo_deleted"] = json!(true);
                old["ralo_deleted_at"] = json!(clean_deleted_at);
                old["ralo_deleted_mode"] = json!(mode);
                old["ralo_deleted_result"] = json!(result);
                let updated_raw = serde_json::to_string(&old).map_err(|_| Error::Database)?;
                tx.execute(
                    "UPDATE messages SET raw_json=? WHERE thread_type=? AND thread_id=? AND dedup_key=?",
                    params![updated_raw, kind, thread, key],
                )?;
                let mid = text(&old["id"]);
                changed.push(if mid.is_empty() {
                    text(&old["client_id"])
                } else {
                    mid
                });
            }
        }
        tx.commit()?;
        Ok(changed)
    }

    pub fn mark_ralo_deleted_many(
        &self,
        kind: &str,
        threads: &[String],
        content: &Value,
        deleted_at: f64,
        mode: &str,
        result: &str,
    ) -> Result<Vec<String>, Error> {
        let mut changed: Vec<String> = Vec::new();
        let mut seen: HashSet<String> = HashSet::new();
        for t in dedup_threads(threads, None) {
            for id in self.mark_ralo_deleted(kind, &t, content, deleted_at, mode, result)? {
                if seen.insert(id.clone()) {
                    changed.push(id);
                }
            }
        }
        Ok(changed)
    }

    pub fn has_ralo_auto_deleted_match(
        &self,
        kind: &str,
        threads: &[String],
        content: &Value,
    ) -> Result<bool, Error> {
        let uniq = dedup_threads(threads, None);
        if uniq.is_empty() {
            return Ok(false);
        }
        let items = content.as_array().cloned().unwrap_or_else(|| vec![content.clone()]);
        let conn = self.conn.lock().unwrap();
        for t in uniq {
            for item in &items {
                let rows = Self::find_message_rows_by_content_item(&conn, kind, &t, item)?;
                for (_, raw) in rows {
                    let Ok(old) = serde_json::from_str::<Value>(&raw) else {
                        continue;
                    };
                    if is_ralo_auto_deleted(&old) {
                        return Ok(true);
                    }
                }
            }
        }
        Ok(false)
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

    pub fn resolve_msg_id_many(&self, kind: &str, threads: &[String], cli_msg_id: &str) -> Result<Option<String>, Error> {
        for t in dedup_threads(threads, None) {
            if let Some(id) = self.resolve_msg_id(kind, &t, cli_msg_id)? {
                return Ok(Some(id));
            }
        }
        Ok(None)
    }

    pub fn backfill_global_msg_id(
        &self,
        kind: &str,
        thread: &str,
        cli_msg_id: &str,
        global_msg_id: &str,
    ) -> Result<bool, Error> {
        let cid = cli_msg_id.trim();
        let gid = global_msg_id.trim();
        if kind.is_empty()
            || thread.is_empty()
            || cid.is_empty()
            || cid == "0"
            || gid.is_empty()
            || gid == "0"
            || gid == cid
        {
            return Ok(false);
        }
        let conn = self.conn.lock().unwrap();
        let has_gid: bool = conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM messages WHERE thread_type=?1 AND thread_id=?2 AND (msg_id=?3 OR global_msg_id=?3))",
            params![kind, thread, gid],
            |r| r.get(0),
        )?;
        if has_gid {
            return Ok(false);
        }
        let row: Option<(String, String)> = conn
            .query_row(
                "SELECT dedup_key, raw_json FROM ( \
                     SELECT dedup_key, raw_json, global_msg_id, ts, rowid AS rid \
                     FROM messages \
                     WHERE thread_type=?1 AND thread_id=?2 \
                     ORDER BY ts DESC, rowid DESC \
                     LIMIT 200 \
                 ) \
                 WHERE (global_msg_id='' OR global_msg_id='0' OR global_msg_id=?3) \
                   AND (CAST(json_extract(raw_json,'$.client_id') AS TEXT)=?3 \
                     OR CAST(json_extract(raw_json,'$.raw.cliMsgId') AS TEXT)=?3 \
                     OR CAST(json_extract(raw_json,'$.raw.cliMsgID') AS TEXT)=?3) \
                 ORDER BY ts DESC, rid DESC \
                 LIMIT 1",
                params![kind, thread, cid],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        let Some((dedup_key, raw_json)) = row else {
            return Ok(false);
        };
        let mut val: Value = serde_json::from_str(&raw_json).map_err(|_| Error::Database)?;
        val["id"] = json!(gid);
        val["global_msg_id"] = json!(gid);
        if let Some(raw_obj) = val.get_mut("raw").and_then(Value::as_object_mut) {
            raw_obj.insert("msgId".to_owned(), json!(gid));
            raw_obj.insert("globalMsgId".to_owned(), json!(gid));
        }
        let updated_raw = serde_json::to_string(&val).map_err(|_| Error::Database)?;
        let n = conn.execute(
            "UPDATE messages SET msg_id=?1, global_msg_id=?1, raw_json=?2 WHERE thread_type=?3 AND thread_id=?4 AND dedup_key=?5",
            params![gid, updated_raw, kind, thread, dedup_key],
        )?;
        Ok(n > 0)
    }

    pub fn backfill_global_msg_id_many(
        &self,
        kind: &str,
        threads: &[String],
        cli_msg_id: &str,
        global_msg_id: &str,
    ) -> Result<bool, Error> {
        let mut any = false;
        for t in dedup_threads(threads, None) {
            if self.backfill_global_msg_id(kind, &t, cli_msg_id, global_msg_id)? {
                any = true;
            }
        }
        Ok(any)
    }

    pub fn pc_thread_evidence(&self, is_pc_id: fn(&str) -> bool) -> Result<Vec<RawPcThreadEvidence>, Error> {
        let conn = self.conn.lock().unwrap();
        let mut stmt_threads = conn.prepare(
            "SELECT DISTINCT thread_type, thread_id FROM messages WHERE thread_id NOT IN ('', '0') AND thread_id <> ?1 AND NOT (thread_type='group' AND thread_id IN (SELECT thread_id FROM left_groups)) ORDER BY thread_type ASC, thread_id ASC",
        )?;
        let candidates: Vec<(String, String)> = stmt_threads
            .query_map(params![&self.uid], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?
            .collect::<Result<Vec<_>, _>>()?
            .into_iter()
            .filter(|(_, thread_id)| is_pc_id(thread_id))
            .collect();

        let mut stmt_user_incoming = conn.prepare(
            "SELECT raw_json FROM messages WHERE thread_type='user' AND thread_id=?1 AND sender_id=?1 ORDER BY ts DESC, rowid DESC LIMIT 20",
        )?;
        let mut stmt_user_latest = conn.prepare(
            "SELECT sender_id, raw_json FROM messages WHERE thread_type='user' AND thread_id=?1 ORDER BY ts DESC, rowid DESC LIMIT 5",
        )?;
        let mut stmt_group_latest = conn.prepare(
            "SELECT sender_id, raw_json FROM messages WHERE thread_type='group' AND thread_id=?1 ORDER BY ts DESC, rowid DESC LIMIT 40",
        )?;
        let mut stmt_group_oldest = conn.prepare(
            "SELECT sender_id, raw_json FROM messages WHERE thread_type='group' AND thread_id=?1 ORDER BY ts ASC, rowid ASC LIMIT 20",
        )?;
        let mut stmt_group_events = conn.prepare(
            "SELECT sender_id, raw_json FROM messages WHERE thread_type='group' AND thread_id=?1 AND (msg_type NOT IN ('', 'webchat', 'text', 'photo', 'video', 'voice', 'file', 'sticker') OR raw_json LIKE '%groupName%' OR raw_json LIKE '%group_name%' OR raw_json LIKE '%newGroupName%' OR raw_json LIKE '%updateMembers%' OR raw_json LIKE '%groupAvt%' OR raw_json LIKE '%fullAvt%') ORDER BY ts DESC, rowid DESC LIMIT 100",
        )?;
        let mut stmt_group_senders = conn.prepare(
            "SELECT sender_id, raw_json, MAX(ts) AS last_ts FROM messages WHERE thread_type='group' AND thread_id=?2 AND sender_id NOT IN ('', 'me', '0', '-1', ?1, ?2) GROUP BY sender_id ORDER BY last_ts DESC LIMIT 100",
        )?;
        let mut stmt_group_notifs = conn.prepare(
            "SELECT title FROM notifications WHERE thread_type='group' AND thread_id=?1 AND kind='mention' AND title LIKE '% · %' AND title NOT LIKE '%đã nhắc bạn trong%' ORDER BY ts DESC LIMIT 20",
        )?;
        let mut stmt_msg_ids = conn.prepare(
            "SELECT msg_id, global_msg_id, raw_json FROM messages WHERE thread_type=?1 AND thread_id=?2 AND (msg_id <> '' OR global_msg_id <> '') ORDER BY ts DESC, rowid DESC LIMIT 1000",
        )?;

        let mut out = Vec::with_capacity(candidates.len());
        for (kind, thread_id) in candidates {
            let mut ev = RawPcThreadEvidence {
                kind: kind.clone(),
                thread_id: thread_id.clone(),
                ..Default::default()
            };
            if kind == "user" || kind == "group" {
                let mut seen_msg_ids: HashSet<String> = HashSet::new();
                let msg_id_rows = stmt_msg_ids
                    .query_map(params![&kind, &thread_id], |r| {
                        Ok((
                            r.get::<_, String>(0)?,
                            r.get::<_, String>(1)?,
                            r.get::<_, String>(2)?,
                        ))
                    })?
                    .collect::<Result<Vec<_>, _>>()?;
                for (msg_id_col, global_id_col, raw_str) in msg_id_rows {
                    extract_msg_ids_from_row(
                        &msg_id_col,
                        &global_id_col,
                        &raw_str,
                        &mut ev.msg_ids,
                        &mut seen_msg_ids,
                        1000_usize,
                    );
                    if ev.msg_ids.len() >= 1000_usize {
                        break;
                    }
                }
            }
            if kind == "user" {
                let incoming_rows = stmt_user_incoming
                    .query_map(params![&thread_id], |r| r.get::<_, String>(0))?
                    .collect::<Result<Vec<_>, _>>()?;
                for raw_str in incoming_rows {
                    if let Some(val) = serde_json::from_str::<Value>(&raw_str).ok().filter(Value::is_object) {
                        collect_user_evidence_from_row(&val, &mut ev, true);
                    }
                }
                let latest_rows = stmt_user_latest
                    .query_map(params![&thread_id], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?
                    .collect::<Result<Vec<_>, _>>()?;
                for (sender_id, raw_str) in latest_rows {
                    if let Some(val) = serde_json::from_str::<Value>(&raw_str).ok().filter(Value::is_object) {
                        let is_self_row = sender_id == self.uid
                            || sender_id == "me"
                            || val["is_self"] == true
                            || val["direction"].as_str() == Some("out");
                        let is_peer_row = !is_self_row && (sender_id == thread_id || sender_id.is_empty());
                        collect_user_evidence_from_row(&val, &mut ev, is_peer_row);
                    }
                }
            } else if kind == "group" {
                for stmt in [&mut stmt_group_latest, &mut stmt_group_oldest, &mut stmt_group_events] {
                    let group_rows = stmt
                        .query_map(params![&thread_id], |r| {
                            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
                        })?
                        .collect::<Result<Vec<_>, _>>()?;
                    for (row_sid, raw_str) in group_rows {
                        if let Some(val) = serde_json::from_str::<Value>(&raw_str).ok().filter(Value::is_object) {
                            collect_group_evidence_from_row(&val, &mut ev);
                            collect_group_sender_hints_from_row(
                                &val,
                                &row_sid,
                                &self.uid,
                                is_pc_id,
                                &mut ev,
                            );
                        }
                    }
                }
                let senders = stmt_group_senders
                    .query_map(params![&self.uid, &thread_id], |r| {
                        Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
                    })?
                    .collect::<Result<Vec<_>, _>>()?;
                for (sid, raw_str) in senders {
                    let sid_trim = sid.trim();
                    let parsed_val = serde_json::from_str::<Value>(&raw_str)
                        .ok()
                        .filter(Value::is_object);
                    let is_self_row = parsed_val.as_ref().is_some_and(|v| {
                        v["is_self"] == true || v["direction"].as_str() == Some("out")
                    });
                    if !is_self_row && sid_trim != "0" && sid_trim != "-1" && sid_trim != thread_id {
                        push_unique_non_empty(&mut ev.sender_ids, sid_trim);
                    }
                    if let Some(val) = parsed_val {
                        collect_group_sender_hints_from_row(
                            &val,
                            sid_trim,
                            &self.uid,
                            is_pc_id,
                            &mut ev,
                        );
                    }
                }
                let known_sender_names: HashSet<&str> = ev
                    .sender_hints
                    .iter()
                    .flat_map(|h| h.names.iter().map(|n| n.trim()))
                    .filter(|n| !n.is_empty())
                    .collect();
                let notif_titles = stmt_group_notifs
                    .query_map(params![&thread_id], |r| r.get::<_, String>(0))?
                    .collect::<Result<Vec<_>, _>>()?;
                for title in notif_titles {
                    let trimmed = title.trim();
                    if known_sender_names.contains(trimmed) {
                        continue;
                    }
                    let picked = match trimmed.split_once(" · ") {
                        Some((lhs, rhs)) if known_sender_names.contains(lhs.trim()) => Some(rhs),
                        _ => trimmed.rsplit_once(" · ").map(|(_, rhs)| rhs),
                    };
                    if let Some(group_name) = picked {
                        let group_name = group_name.trim();
                        if !group_name.is_empty() && !group_name.contains("đã nhắc bạn trong") {
                            push_unique_non_empty(&mut ev.names, group_name);
                        }
                    }
                }
                // Dùng như tập hợp khi đối soát; SQL không ORDER BY ⇒ sắp xếp để kết quả ổn định.
                ev.sender_ids.sort();
                ev.sender_hints.sort_by(|a, b| a.sender_id.cmp(&b.sender_id));
            }
            out.push(ev);
        }
        Ok(out)
    }

    pub fn mobile_thread_msg_ids(
        &self,
        is_mobile_id: fn(&str) -> bool,
        limit_per_thread: usize,
    ) -> Result<HashMap<(String, String), Vec<String>>, Error> {
        if limit_per_thread == 0 {
            return Ok(HashMap::new());
        }
        let cap = limit_per_thread.min(1000_usize);
        let sql_limit = i64::try_from(cap).unwrap_or(1000_i64);
        let conn = self.conn.lock().unwrap();
        let mut stmt_threads = conn.prepare(
            "SELECT DISTINCT thread_type, thread_id FROM messages WHERE thread_id NOT IN ('', '0') AND thread_id <> ?1 AND NOT (thread_type='group' AND thread_id IN (SELECT thread_id FROM left_groups)) ORDER BY thread_type ASC, thread_id ASC",
        )?;
        let candidates: Vec<(String, String)> = stmt_threads
            .query_map(params![&self.uid], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?
            .collect::<Result<Vec<_>, _>>()?
            .into_iter()
            .filter(|(_, thread_id)| is_mobile_id(thread_id))
            .collect();

        let mut stmt_msgs = conn.prepare(
            "SELECT msg_id, global_msg_id, raw_json FROM messages WHERE thread_type=?1 AND thread_id=?2 ORDER BY ts DESC, rowid DESC LIMIT ?3",
        )?;
        let mut out: HashMap<(String, String), Vec<String>> = HashMap::new();
        for (kind, tid) in candidates {
            let rows = stmt_msgs
                .query_map(params![&kind, &tid, sql_limit], |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, String>(2)?,
                    ))
                })?
                .collect::<Result<Vec<_>, _>>()?;
            let mut msg_ids: Vec<String> = Vec::new();
            let mut seen: HashSet<String> = HashSet::new();
            for (msg_id_col, global_id_col, raw_str) in rows {
                extract_msg_ids_from_row(
                    &msg_id_col,
                    &global_id_col,
                    &raw_str,
                    &mut msg_ids,
                    &mut seen,
                    cap,
                );
                if msg_ids.len() >= cap {
                    break;
                }
            }
            if !msg_ids.is_empty() {
                out.insert((kind, tid), msg_ids);
            }
        }
        Ok(out)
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

    pub fn thread_message_count_many(&self, kind: &str, threads: &[String]) -> Result<u64, Error> {
        let uniq = dedup_threads(threads, Some(16));
        if uniq.is_empty() {
            return Ok(0);
        }
        if uniq.len() == 1 {
            return self.thread_message_count(kind, &uniq[0]);
        }
        let (args, ph) = thread_in_args(kind, &uniq);
        let sql = format!("SELECT COUNT(*) FROM messages WHERE thread_type=?1 AND thread_id IN ({ph})");
        let conn = self.conn.lock().unwrap();
        let count: u64 = conn.query_row(&sql, rusqlite::params_from_iter(args), |r| r.get(0))?;
        Ok(count)
    }

    pub fn recent_group_senders(
        &self,
        thread_id: &str,
        book: Option<&ContactBook>,
        id_map: Option<&crate::mobile::id_map::IdMapStore>,
        limit: usize,
    ) -> Vec<String> {
        let tid = thread_id.trim();
        if limit == 0 || tid.is_empty() {
            return Vec::new();
        }
        let sql_limit = i64::try_from(limit.saturating_mul(4).max(12)).unwrap_or(24);
        let conn = self.conn.lock().unwrap();
        let Ok(mut stmt) = conn.prepare(
            "SELECT sender_id, raw_json, MAX(ts) AS last_ts FROM messages WHERE thread_type='group' AND thread_id=?1 GROUP BY sender_id ORDER BY last_ts DESC LIMIT ?2",
        ) else {
            return Vec::new();
        };
        let Ok(mut rows) = stmt.query(params![tid, sql_limit]) else {
            return Vec::new();
        };
        let mut out: Vec<String> = Vec::new();
        let mut seen: HashSet<String> = HashSet::new();
        let mut saw_self = false;
        while let Ok(Some(row)) = rows.next() {
            let sender_id: String = row.get(0).unwrap_or_default();
            let raw_str: String = row.get(1).unwrap_or_default();
            let val: Value = serde_json::from_str(&raw_str).unwrap_or(Value::Null);
            let sid = sender_id.trim();
            if sid == self.uid
                || sid == "me"
                || val["is_self"] == true
                || val["direction"].as_str() == Some("out")
            {
                saw_self = true;
                continue;
            }
            if sid.is_empty() || sid == "0" || sid == "-1" || sid == tid {
                continue;
            }
            let raw = parse_json_obj_or_str(&val["raw"]);
            let candidates = [
                id_map
                    .map(|m| m.canonical_id(crate::mobile::id_map::IdKind::User, sid))
                    .and_then(|cid| book.and_then(|b| b.name("user", &cid))),
                id_map
                    .and_then(|m| m.to_mobile(crate::mobile::id_map::IdKind::User, sid))
                    .and_then(|mid| book.and_then(|b| b.name("user", &mid))),
                book.and_then(|b| b.name("user", sid)),
                Some(text(&val["sender_name"])),
                raw.as_ref().map(|r| text(&r["dName"])),
                raw.as_ref().map(|r| text(&r["displayName"])),
                raw.as_ref().map(|r| text(&r["zaloName"])),
            ];
            let Some(name) = candidates
                .into_iter()
                .flatten()
                .map(|s| s.trim().to_owned())
                .find(|n| is_valid_display_name(n, sid))
            else {
                continue;
            };
            let key = name.to_lowercase();
            if seen.insert(key) {
                out.push(name);
                if out.len() >= limit {
                    break;
                }
            }
        }
        if out.is_empty() && saw_self {
            return vec!["Bạn".to_owned()];
        }
        out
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

    pub fn oldest_cloud_cursor_many(&self, kind: &str, threads: &[String]) -> Result<Option<(i64, i64)>, Error> {
        let uniq = dedup_threads(threads, Some(16));
        if uniq.is_empty() {
            return Ok(None);
        }
        let (args, ph) = thread_in_args(kind, &uniq);
        let sql = format!(
            "SELECT global_msg_id, CAST(json_extract(raw_json,'$.raw.msgId') AS TEXT), CAST(json_extract(raw_json,'$.client_id') AS TEXT), CAST(json_extract(raw_json,'$.raw.cliMsgId') AS TEXT) FROM messages WHERE thread_type=?1 AND thread_id IN ({ph}) ORDER BY ts ASC, rowid ASC LIMIT 30"
        );
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(&sql)?;
        let mut rows = stmt.query(rusqlite::params_from_iter(args))?;
        while let Some(row) = rows.next()? {
            let g_col: Option<String> = row.get(0)?;
            let raw_g: Option<String> = row.get(1)?;
            let Some(gmi) = parse_i64_min(g_col, 1).or_else(|| parse_i64_min(raw_g, 1)) else {
                continue;
            };
            let cid_col: Option<String> = row.get(2)?;
            let raw_cid: Option<String> = row.get(3)?;
            let cmi = parse_i64_min(cid_col, 0)
                .or_else(|| parse_i64_min(raw_cid, 0))
                .unwrap_or(0_i64);
            return Ok(Some((cmi, gmi)));
        }
        Ok(None)
    }

    pub fn client_msg_id_for_global_many(&self, kind: &str, threads: &[String], global_msg_id: &str) -> Result<Option<i64>, Error> {
        let target = global_msg_id.trim();
        let uniq = dedup_threads(threads, Some(16));
        if target.is_empty() || uniq.is_empty() {
            return Ok(None);
        }
        let (mut args, ph) = thread_in_args(kind, &uniq);
        args.push(rusqlite::types::Value::Text(target.to_owned()));
        let g_idx = args.len();
        let sql = format!(
            "SELECT CAST(json_extract(raw_json,'$.client_id') AS TEXT), CAST(json_extract(raw_json,'$.raw.cliMsgId') AS TEXT) FROM messages WHERE thread_type=?1 AND thread_id IN ({ph}) AND (global_msg_id=?{g_idx} OR msg_id=?{g_idx} OR CAST(json_extract(raw_json,'$.raw.msgId') AS TEXT)=?{g_idx}) LIMIT 1"
        );
        let conn = self.conn.lock().unwrap();
        let row: Option<(Option<String>, Option<String>)> = conn
            .query_row(&sql, rusqlite::params_from_iter(args), |r| Ok((r.get(0)?, r.get(1)?)))
            .optional()?;
        let Some((cid_col, raw_cid)) = row else {
            return Ok(None);
        };
        Ok(parse_i64_min(cid_col, 1).or_else(|| parse_i64_min(raw_cid, 1)))
    }

    pub fn history_offset_after_global_many(&self, kind: &str, threads: &[String], global_msg_id: &str, include_expired: bool) -> Result<Option<usize>, Error> {
        let target = global_msg_id.trim();
        let uniq = dedup_threads(threads, Some(16));
        if target.is_empty() || uniq.is_empty() {
            return Ok(None);
        }
        let (args, ph) = thread_in_args(kind, &uniq);
        let sql = format!(
            "SELECT global_msg_id, raw_json FROM messages WHERE thread_type=?1 AND thread_id IN ({ph}) ORDER BY ts DESC, rowid DESC"
        );
        let book = self.contacts.lock().unwrap().clone();
        let now = auth::now();
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(&sql)?;
        let mut rows = stmt.query(rusqlite::params_from_iter(args))?;
        let mut seen_ids: HashSet<String> = HashSet::new();
        let mut seen_count = 0_usize;
        while let Some(row) = rows.next()? {
            let global_msg_id_col: Option<String> = row.get(0)?;
            let s: String = row.get(1)?;
            let Some(v) = serde_json::from_str::<Value>(&s).ok().filter(Value::is_object) else {
                continue;
            };
            let mut m = crate::ingress::heal(&v, &self.uid);
            if m["kind"].as_str() == Some("system") && book.is_some() {
                crate::system_events::resolve_system_event_names(&mut m, &self.uid, book.as_deref());
            }
            let expired = is_zalo_ttl_expired(&m, now);
            if !include_expired && expired {
                continue;
            }
            let (mid, gmid) = message_dedup_ids(&m);
            let already_seen = (!mid.is_empty() && seen_ids.contains(&mid))
                || (!gmid.is_empty() && seen_ids.contains(&gmid));
            if already_seen {
                continue;
            }
            if !mid.is_empty() {
                seen_ids.insert(mid);
            }
            if !gmid.is_empty() {
                seen_ids.insert(gmid);
            }
            seen_count += 1;
            if global_msg_id_col.as_deref().unwrap_or("").trim() == target
                || text(&m["id"]).trim() == target
                || text(&m["global_msg_id"]).trim() == target
                || text(&m["raw"]["msgId"]).trim() == target
                || text(&m["raw"]["globalMsgId"]).trim() == target
            {
                return Ok(Some(seen_count));
            }
        }
        Ok(None)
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
                if val["kind"].as_str() == Some("link_list")
                    || val["raw"]["msgType"].as_str() == Some("chat.list.action")
                {
                    return Ok(true);
                }
            }
        }
        Ok(false)
    }

    pub fn threads(&self) -> Result<Vec<Value>, Error> {
        self.threads_with_options(false)
    }

    pub fn threads_with_options(&self, include_expired: bool) -> Result<Vec<Value>, Error> {
        self.threads_with_visibility(ExpiredVisibility::from_bool(include_expired))
    }

    pub fn threads_with_visibility(&self, vis: ExpiredVisibility) -> Result<Vec<Value>, Error> {
        let book = self.contacts.lock().unwrap().clone();
        let now = auth::now();
        let conn = self.conn.lock().unwrap();
        let outer_sql = format!(
            "SELECT thread_type,thread_id,COUNT(*),MIN(ts),MAX(ts) \
             FROM messages \
             WHERE thread_id NOT IN ('','0') \
               AND NOT (thread_type='group' AND thread_id IN (SELECT thread_id FROM left_groups)) \
             GROUP BY thread_type,thread_id \
             ORDER BY MAX(ts) DESC \
             LIMIT 1000"
        );
        // Số tin có thể bị ẩn của từng hội thoại: đếm riêng qua idx_messages_hidden_cand thay vì
        // dò chữ trong mọi tin ở truy vấn trên.
        let hidden: HashMap<(String, String), i64> = {
            let mut stmt = conn.prepare(&format!(
                "SELECT thread_type,thread_id,COUNT(*) FROM messages WHERE {HIDDEN_CANDIDATE_SQL} GROUP BY thread_type,thread_id"
            ))?;
            stmt.query_map([], |r| Ok(((r.get::<_, String>(0)?, r.get::<_, String>(1)?), r.get::<_, i64>(2)?)))?
                .collect::<Result<HashMap<_, _>, _>>()?
        };
        let outer_rows: Vec<(String, String, u64, f64, f64, i64)> = {
            let mut stmt = conn.prepare(&outer_sql)?;
            stmt.query_map([], |row| {
                let kind = row.get::<_, String>(0)?;
                let thread = row.get::<_, String>(1)?;
                let candidates = hidden.get(&(kind.clone(), thread.clone())).copied().unwrap_or(0);
                Ok((kind, thread, row.get::<_, u64>(2)?, row.get::<_, f64>(3)?, row.get::<_, f64>(4)?, candidates))
            })?
            .collect::<Result<Vec<_>, _>>()?
        };
        let ttls: HashMap<(String, String), i64> = {
            let mut stmt = conn.prepare("SELECT thread_type, thread_id, ttl_ms FROM conversation_ttl")?;
            stmt.query_map([], |r| {
                Ok((
                    (r.get::<_, String>(0)?, r.get::<_, String>(1)?),
                    r.get::<_, i64>(2)?,
                ))
            })?
            .collect::<Result<HashMap<(String, String), i64>, _>>()?
        };
        let mut out = Vec::new();
        for (kind, thread, mut total_count, mut first_ts, mut last_ts, hidden_candidates) in outer_rows {
            let is_cloud = kind == "user" && book.as_ref().is_some_and(|b| b.is_send2me(&thread));
            let read_ts: f64 = conn.query_row(
                "SELECT COALESCE((SELECT ts FROM reads WHERE thread_type=?1 AND thread_id=?2), 0.0)",
                params![kind, thread],
                |r| r.get(0),
            )?;
            let (mut incoming, mut unread): (u64, u64) = conn.query_row(
                "SELECT COUNT(*),COALESCE(SUM(ts>?5),0) FROM messages WHERE thread_type=?1 AND thread_id=?2 AND ((?1='group' AND sender_id NOT IN (?3,'me','')) OR (?1='user' AND sender_id=?4))",
                params![kind, thread, self.uid, thread, read_ts],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )?;
            let (latest, latest_incoming) = if !vis.includes_all() && hidden_candidates > 0 {
                let cand_sql = format!(
                    "SELECT rowid, sender_id, ts, raw_json FROM messages WHERE thread_type=?1 AND thread_id=?2 AND {HIDDEN_CANDIDATE_SQL}"
                );
                let candidates: Vec<(i64, String, f64, String)> = {
                    let mut stmt = conn.prepare(&cand_sql)?;
                    stmt.query_map(params![kind, thread], |r| {
                        Ok((
                            r.get::<_, i64>(0)?,
                            r.get::<_, String>(1)?,
                            r.get::<_, f64>(2)?,
                            r.get::<_, String>(3)?,
                        ))
                    })?
                    .collect::<Result<Vec<_>, _>>()?
                };
                let mut expired_rowids: HashSet<i64> = HashSet::new();
                let mut expired_total = 0_u64;
                let mut expired_incoming = 0_u64;
                let mut expired_unread = 0_u64;
                for (rowid, sender_id, ts, raw_str) in candidates {
                    let Ok(v) = serde_json::from_str::<Value>(&raw_str) else {
                        continue;
                    };
                    if !v.is_object() {
                        continue;
                    }
                    let healed = crate::ingress::heal(&v, &self.uid);
                    let ttl_expired = is_zalo_ttl_expired(&healed, now);
                    let ralo_deleted = is_ralo_auto_deleted(&healed);
                    if (ttl_expired && !vis.include_server_ttl) || (ralo_deleted && !vis.include_ralo_deleted) {
                        expired_rowids.insert(rowid);
                        expired_total += 1;
                        let is_incoming = (kind == "group" && sender_id != self.uid && sender_id != "me" && !sender_id.is_empty())
                            || (kind == "user" && sender_id == thread);
                        if is_incoming {
                            expired_incoming += 1;
                            if ts > read_ts {
                                expired_unread += 1;
                            }
                        }
                    }
                }
                total_count = total_count.saturating_sub(expired_total);
                incoming = incoming.saturating_sub(expired_incoming);
                unread = unread.saturating_sub(expired_unread);
                if total_count == 0 {
                    continue;
                }
                if expired_rowids.is_empty() {
                    let latest: String = conn.query_row(
                        "SELECT raw_json FROM messages WHERE thread_type=? AND thread_id=? ORDER BY ts DESC,rowid DESC LIMIT 1",
                        params![kind, thread],
                        |r| r.get(0),
                    )?;
                    let latest_incoming: Option<Value> = if kind == "user" {
                        conn.query_row(
                            "SELECT raw_json FROM messages WHERE thread_type=? AND thread_id=? AND sender_id=? ORDER BY ts DESC,rowid DESC LIMIT 1",
                            params![kind, thread, thread],
                            |r| r.get::<_, String>(0),
                        ).optional()?.and_then(|s| serde_json::from_str::<Value>(&s).ok())
                    } else {
                        None
                    };
                    (latest, latest_incoming)
                } else {
                    let mut latest_opt: Option<(f64, String)> = None;
                    {
                        let mut stmt = conn.prepare(
                            "SELECT rowid, ts, raw_json FROM messages WHERE thread_type=?1 AND thread_id=?2 ORDER BY ts DESC, rowid DESC",
                        )?;
                        let mut rows = stmt.query(params![kind, thread])?;
                        while let Some(r) = rows.next()? {
                            let rowid: i64 = r.get(0)?;
                            if expired_rowids.contains(&rowid) {
                                continue;
                            }
                            latest_opt = Some((r.get(1)?, r.get(2)?));
                            break;
                        }
                    }
                    let Some((true_last_ts, latest)) = latest_opt else {
                        continue;
                    };
                    last_ts = true_last_ts;
                    {
                        let mut stmt = conn.prepare(
                            "SELECT rowid, ts FROM messages WHERE thread_type=?1 AND thread_id=?2 ORDER BY ts ASC, rowid ASC",
                        )?;
                        let mut rows = stmt.query(params![kind, thread])?;
                        while let Some(r) = rows.next()? {
                            let rowid: i64 = r.get(0)?;
                            if expired_rowids.contains(&rowid) {
                                continue;
                            }
                            first_ts = r.get(1)?;
                            break;
                        }
                    }
                    let latest_incoming: Option<Value> = if kind == "user" {
                        let mut stmt = conn.prepare(
                            "SELECT rowid, raw_json FROM messages WHERE thread_type=?1 AND thread_id=?2 AND sender_id=?3 ORDER BY ts DESC, rowid DESC",
                        )?;
                        let mut rows = stmt.query(params![kind, thread, thread])?;
                        let mut found = None;
                        while let Some(r) = rows.next()? {
                            let rowid: i64 = r.get(0)?;
                            if expired_rowids.contains(&rowid) {
                                continue;
                            }
                            let s: String = r.get(1)?;
                            found = serde_json::from_str::<Value>(&s).ok();
                            break;
                        }
                        found
                    } else {
                        None
                    };
                    (latest, latest_incoming)
                }
            } else {
                let latest: String = conn.query_row(
                    "SELECT raw_json FROM messages WHERE thread_type=? AND thread_id=? ORDER BY ts DESC,rowid DESC LIMIT 1",
                    params![kind, thread],
                    |r| r.get(0),
                )?;
                let latest_incoming: Option<Value> = if kind == "user" {
                    conn.query_row(
                        "SELECT raw_json FROM messages WHERE thread_type=? AND thread_id=? AND sender_id=? ORDER BY ts DESC,rowid DESC LIMIT 1",
                        params![kind, thread, thread],
                        |r| r.get::<_, String>(0),
                    ).optional()?.and_then(|s| serde_json::from_str::<Value>(&s).ok())
                } else {
                    None
                };
                (latest, latest_incoming)
            };
            let mut last: Value = crate::ingress::heal_with_book(&serde_json::from_str(&latest).unwrap_or(json!({})), &self.uid, book.as_deref());
            if last["kind"].as_str() == Some("system") && book.is_some() {
                crate::system_events::resolve_system_event_names(&mut last, &self.uid, book.as_deref());
            }
            let contact_name = book.as_ref().and_then(|b| b.name(&kind, &thread));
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
                if last["kind"].as_str() == Some("link_list")
                    || last["raw"]["msgType"].as_str() == Some("chat.list.action")
                {
                    m.merge(&ContactMeta::oa());
                }
                if let Some(v) = &latest_incoming {
                    m.merge(&classify_contact_meta(v, is_cloud, false));
                    if v["kind"].as_str() == Some("link_list")
                        || v["raw"]["msgType"].as_str() == Some("chat.list.action")
                    {
                        m.merge(&ContactMeta::oa());
                    }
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
            let resolved_sender = if last["kind"].as_str() == Some("system") {
                if last["system_event"].is_object() {
                    String::new()
                } else if !sid.is_empty() && !is_valid_display_name(&raw_sender, &sid) {
                    book.as_ref()
                        .and_then(|b| b.name("user", &sid))
                        .unwrap_or_default()
                } else if crate::zalo::contacts::is_placeholder_name(&raw_sender) {
                    String::new()
                } else {
                    raw_sender
                }
            } else if !last_out && !sid.is_empty() && !is_valid_display_name(&raw_sender, &sid) {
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
            let mut entry = json!({"thread_type":kind,"thread_id":thread,"count":total_count,"incoming_count":incoming,"unread":unread,
                "first_ts":first_ts,"last_ts":last_ts,"last_text":first_text(&last,&["text","file_name"]),
                "last_out":last_out,"last_sender_name":resolved_sender,"name":display_name});
            if vis.include_server_ttl && is_zalo_ttl_expired(&last, now) {
                entry["last_expired"] = json!(true);
            }
            if vis.include_ralo_deleted && is_ralo_auto_deleted(&last) {
                entry["last_ralo_deleted"] = json!(true);
            }
            if let Some(&ttl_ms) = ttls.get(&(kind.clone(), thread.clone()))
                && ttl_ms > 0_i64
            {
                entry["auto_delete_ttl"] = json!(ttl_ms);
            }
            meta.attach_to_value(&mut entry);
            out.push(entry);
        }
        out.sort_by(|a, b| {
            b["last_ts"]
                .as_f64()
                .unwrap_or(0.0)
                .total_cmp(&a["last_ts"].as_f64().unwrap_or(0.0))
        });
        out.truncate(300);
        Ok(out)
    }

    /// Liệt kê các hội thoại `(thread_type, thread_id)` còn tin chưa đọc (sắp xếp mới nhất trước, bỏ nhóm đã rời và Cloud).
    pub fn unread_threads(&self) -> Result<Vec<(String, String)>, Error> {
        let book = self.contacts.lock().unwrap().clone();
        let now = auth::now();
        let conn = self.conn.lock().unwrap();
        let sql = format!(
            "SELECT m.thread_type, m.thread_id, COUNT(*), SUM(CASE WHEN {HIDDEN_CANDIDATE_M_SQL} THEN 1 ELSE 0 END)
             {UNREAD_FROM_SQL}
             GROUP BY m.thread_type, m.thread_id
             ORDER BY MAX(m.ts) DESC
             LIMIT 500"
        );
        let rows: Vec<(String, String, u64, i64)> = {
            let mut stmt = conn.prepare(&sql)?;
            stmt.query_map(params![self.uid], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, u64>(2)?,
                    row.get::<_, i64>(3)?,
                ))
            })?
            .collect::<Result<Vec<_>, _>>()?
        };
        let mut out = Vec::new();
        for (kind, thread, count, ttl_candidates) in rows {
            if kind == "user" && book.as_ref().is_some_and(|b| b.is_send2me(&thread)) {
                continue;
            }
            let effective = if ttl_candidates > 0 {
                let expired = Self::count_expired_unread_in_thread(&conn, &self.uid, &kind, &thread, now)?;
                count.saturating_sub(expired)
            } else {
                count
            };
            if effective == 0 {
                continue;
            }
            out.push((kind, thread));
            if out.len() >= 200 {
                break;
            }
        }
        Ok(out)
    }

    pub fn unread_total(&self) -> Result<u64, Error> {
        let book = self.contacts.lock().unwrap().clone();
        let now = auth::now();
        let conn = self.conn.lock().unwrap();
        let sql = format!(
            "SELECT m.thread_type, m.thread_id, COUNT(*), SUM(CASE WHEN {HIDDEN_CANDIDATE_M_SQL} THEN 1 ELSE 0 END)
             {UNREAD_FROM_SQL}
             GROUP BY m.thread_type, m.thread_id"
        );
        let rows: Vec<(String, String, u64, i64)> = {
            let mut stmt = conn.prepare(&sql)?;
            stmt.query_map(params![self.uid], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, u64>(2)?,
                    row.get::<_, i64>(3)?,
                ))
            })?
            .collect::<Result<Vec<_>, _>>()?
        };
        let mut total = 0_u64;
        for (kind, thread, count, ttl_candidates) in rows {
            if kind == "user" && book.as_ref().is_some_and(|b| b.is_send2me(&thread)) {
                continue;
            }
            let effective = if ttl_candidates > 0 {
                let expired = Self::count_expired_unread_in_thread(&conn, &self.uid, &kind, &thread, now)?;
                count.saturating_sub(expired)
            } else {
                count
            };
            total = total.saturating_add(effective);
        }
        Ok(total)
    }

    pub fn drive_delta(&self, cursor: i64, dest: &Path) -> Result<i64, Error> {
        use std::io::Write;
        let conn = self.conn.lock().unwrap();
        let next: i64 = conn.query_row("SELECT COALESCE(MAX(seq),0) FROM drive_changes", [], |r|r.get(0))?;
        let mut stmt = conn.prepare("SELECT DISTINCT c.thread_type,c.thread_id,c.dedup_key,CASE WHEN m.dedup_key IS NULL THEN NULL ELSE json_array(m.sender_id,m.msg_id,m.global_msg_id,m.msg_type,m.content,m.ts,m.raw_json) END,COALESCE(v.stamp,0),json_array(i.msg_id,i.global_msg_id,i.client_id) FROM drive_changes c LEFT JOIN drive_versions v ON v.thread_type=c.thread_type AND v.thread_id=c.thread_id AND v.dedup_key=c.dedup_key LEFT JOIN messages m ON m.thread_type=c.thread_type AND m.thread_id=c.thread_id AND m.dedup_key=c.dedup_key LEFT JOIN drive_identities i ON i.thread_type=c.thread_type AND i.thread_id=c.thread_id AND i.dedup_key=c.dedup_key WHERE c.seq>?1 AND c.seq<=?2")?;
        let rows=stmt.query_map(params![cursor,next], |r| Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?,r.get::<_,String>(2)?,r.get::<_,Option<String>>(3)?,r.get::<_,f64>(4)?,r.get::<_,String>(5)?)))?;
        let mut f=fs::File::create(dest).map_err(|_|Error::Io)?;
        for row in rows { let (kind,thread,key,raw,stamp,ids)=row?;
            let line=serde_json::to_vec(&json!({"thread_type":kind,"thread_id":thread,"dedup_key":key,"raw_json":raw,"stamp":stamp,"ids":serde_json::from_str::<Value>(&ids).map_err(|_|Error::Io)?})).map_err(|_|Error::Io)?;
            f.write_all(&line).and_then(|_|f.write_all(b"\n")).map_err(|_|Error::Io)?;
        }
        Ok(next)
    }

    pub fn drive_empty(&self) -> Result<bool, Error> {
        Ok(self.conn.lock().unwrap().query_row("SELECT NOT EXISTS(SELECT 1 FROM messages)",[],|r|r.get(0))?)
    }

    /// Merge an authenticated segment atomically; tombstones survive stale snapshots.
    pub fn drive_merge(&self, path: &Path) -> Result<(), Error> {
        use std::io::BufRead;
        let mut conn=self.conn.lock().unwrap();
        let tx=conn.transaction()?;
        for line in std::io::BufReader::new(fs::File::open(path).map_err(|_|Error::Io)?).lines() {
            let line=line.map_err(|_|Error::Io)?;
            if line.len()>MAX_MESSAGE*2 {return Err(Error::TooLarge);}
            let v:Value=serde_json::from_str(&line).map_err(|_|Error::Io)?;
            let k=v["thread_type"].as_str().ok_or(Error::Io)?;
            let t=v["thread_id"].as_str().ok_or(Error::Io)?;
            let mut key=v["dedup_key"].as_str().ok_or(Error::Io)?.to_owned();
            let stamp=v["stamp"].as_f64().ok_or(Error::Io)?;
            let row:Option<Value>=v["raw_json"].as_str().map(serde_json::from_str).transpose().map_err(|_|Error::Io)?;
            let ids = if let Some(row)=&row {
                let raw:Value=serde_json::from_str(row[6].as_str().ok_or(Error::Io)?).map_err(|_|Error::Io)?;
                json!([row[1],row[2],first(&raw["raw"], &["cliMsgId","cliMsgID"])])
            } else { v["ids"].clone() };
            let mid=ids[0].as_str().unwrap_or("");
            let gid=ids[1].as_str().unwrap_or("");
            let cid=ids[2].as_str().unwrap_or("");
            let found:Option<String>=tx.query_row("SELECT dedup_key FROM drive_identities WHERE thread_type=?1 AND thread_id=?2 AND (dedup_key=?3 OR (msg_id<>'' AND msg_id IN (?4,?5,?6)) OR (global_msg_id<>'' AND global_msg_id IN (?4,?5,?6)) OR (client_id<>'' AND client_id IN (?4,?5,?6)) OR dedup_key IN (SELECT dedup_key FROM drive_aliases WHERE thread_type=?1 AND thread_id=?2 AND alias IN (?4,?5,?6))) ORDER BY dedup_key=?3 DESC LIMIT 1",params![k,t,key,mid,gid,cid],|r|r.get(0)).optional()?;
            if let Some(found)=found {key=found;}
            // Learn aliases before skipping stale content, without losing any known ID.
            tx.execute("INSERT OR IGNORE INTO drive_aliases SELECT ?1,?2,alias,?3 FROM (SELECT ?4 AS alias UNION SELECT ?5 UNION SELECT ?6 UNION SELECT msg_id FROM drive_identities WHERE thread_type=?1 AND thread_id=?2 AND dedup_key=?3 UNION SELECT global_msg_id FROM drive_identities WHERE thread_type=?1 AND thread_id=?2 AND dedup_key=?3 UNION SELECT client_id FROM drive_identities WHERE thread_type=?1 AND thread_id=?2 AND dedup_key=?3) WHERE alias IS NOT NULL AND alias<>''",params![k,t,key,mid,gid,cid])?;
            let old:Option<f64>=tx.query_row("SELECT stamp FROM drive_versions WHERE thread_type=?1 AND thread_id=?2 AND dedup_key=?3",params![k,t,key],|r|r.get(0)).optional()?;
            let exists:bool=tx.query_row("SELECT EXISTS(SELECT 1 FROM messages WHERE thread_type=?1 AND thread_id=?2 AND dedup_key=?3)",params![k,t,key],|r|r.get(0))?;
            if row.is_some() && old.is_some() && !exists {continue;}
            let incoming_recall=row.as_ref().and_then(|r|r[6].as_str()).and_then(|s|serde_json::from_str::<Value>(s).ok()).is_some_and(|v|v["recalled"]==true);
            if row.is_some() && !incoming_recall && old.is_some_and(|old|old>=stamp) {continue;}
            // Recall is irreversible even if another machine has a newer stale copy.
            let recalled:bool=tx.query_row("SELECT COALESCE(json_extract(raw_json,'$.recalled'),0)=1 FROM messages WHERE thread_type=?1 AND thread_id=?2 AND dedup_key=?3",params![k,t,key],|r|r.get(0)).optional()?.unwrap_or(false);
            if recalled && row.is_some(){continue;}
            // Rejected snapshots must not replace the IDs retained by a tombstone.
            tx.execute("INSERT INTO drive_identities VALUES(?1,?2,?3,?4,?5,?6) ON CONFLICT(thread_type,thread_id,dedup_key) DO UPDATE SET msg_id=COALESCE(NULLIF(excluded.msg_id,''),msg_id),global_msg_id=COALESCE(NULLIF(excluded.global_msg_id,''),global_msg_id),client_id=COALESCE(NULLIF(excluded.client_id,''),client_id)",params![k,t,key,mid,gid,cid])?;
            tx.execute("DELETE FROM messages WHERE thread_type=?1 AND thread_id=?2 AND dedup_key=?3",params![k,t,key])?;
            if let Some(row)=row {
                let text=|n:usize|row[n].as_str().unwrap_or("");
                tx.execute("INSERT INTO messages VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10)",params![k,t,key,text(0),text(1),text(2),text(3),text(4),row[5].as_f64().unwrap_or(0.0),text(6)])?;
            }
            tx.execute("INSERT OR REPLACE INTO drive_versions VALUES(?1,?2,?3,?4)",params![k,t,key,stamp])?;
        }
        tx.commit()?;Ok(())
    }

    /// Apply a verified snapshot and ordered deltas in one SQLite transaction.
    pub fn drive_restore(&self, full: &Path, deltas: &[PathBuf]) -> Result<(), Error> {
        use std::io::BufRead;
        let mut conn=self.conn.lock().unwrap();
        conn.execute("ATTACH DATABASE ?1 AS drive_restore",[full.to_str().ok_or(Error::Io)?])?;
        let result=(|| {
            let uid:String=conn.query_row("SELECT value FROM drive_restore.meta WHERE key='account_uid'",[],|r|r.get(0))?;
            if uid!=self.uid{return Err(Error::Account);}
            let tx=conn.transaction()?;
            tx.execute("DELETE FROM messages",[])?;
            tx.execute("INSERT INTO messages SELECT * FROM drive_restore.messages",[])?;
            for path in deltas {
                let f=std::io::BufReader::new(fs::File::open(path).map_err(|_|Error::Io)?);
                for line in f.lines(){
                    let v:Value=serde_json::from_str(&line.map_err(|_|Error::Io)?).map_err(|_|Error::Io)?;
                    let k=v["thread_type"].as_str().ok_or(Error::Io)?;let t=v["thread_id"].as_str().ok_or(Error::Io)?;let d=v["dedup_key"].as_str().ok_or(Error::Io)?;
                    tx.execute("DELETE FROM messages WHERE thread_type=?1 AND thread_id=?2 AND dedup_key=?3",params![k,t,d])?;
                    if let Some(raw)=v["raw_json"].as_str(){
                        let row:Value=serde_json::from_str(raw).map_err(|_|Error::Io)?;
                        let text=|n:usize|row[n].as_str().unwrap_or("");
                        tx.execute("INSERT INTO messages VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10)",params![k,t,d,text(0),text(1),text(2),text(3),text(4),row[5].as_f64().unwrap_or(0.0),text(6)])?;
                    }
                }
            }
            tx.commit()?;Ok(())
        })();
        let detach=conn.execute("DETACH DATABASE drive_restore",[]);
        result?;detach?;Ok(())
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
        self.export_messages_with_options(kind, thread, from_ts, to_ts, limit, false)
    }

    pub fn export_messages_with_options(
        &self,
        kind: &str,
        thread: &str,
        from_ts: Option<f64>,
        to_ts: Option<f64>,
        limit: usize,
        include_expired: bool,
    ) -> Result<(Vec<Value>, bool), Error> {
        self.export_messages_with_visibility(
            kind,
            thread,
            from_ts,
            to_ts,
            limit,
            ExpiredVisibility::from_bool(include_expired),
        )
    }

    pub fn export_messages_with_visibility(
        &self,
        kind: &str,
        thread: &str,
        from_ts: Option<f64>,
        to_ts: Option<f64>,
        limit: usize,
        vis: ExpiredVisibility,
    ) -> Result<(Vec<Value>, bool), Error> {
        self.export_messages_many_with_visibility(
            kind,
            &[thread.to_owned()],
            from_ts,
            to_ts,
            limit,
            vis,
        )
    }

    pub fn export_messages_many(
        &self,
        kind: &str,
        threads: &[String],
        from_ts: Option<f64>,
        to_ts: Option<f64>,
        limit: usize,
    ) -> Result<(Vec<Value>, bool), Error> {
        self.export_messages_many_with_options(kind, threads, from_ts, to_ts, limit, false)
    }

    pub fn export_messages_many_with_options(
        &self,
        kind: &str,
        threads: &[String],
        from_ts: Option<f64>,
        to_ts: Option<f64>,
        limit: usize,
        include_expired: bool,
    ) -> Result<(Vec<Value>, bool), Error> {
        self.export_messages_many_with_visibility(
            kind,
            threads,
            from_ts,
            to_ts,
            limit,
            ExpiredVisibility::from_bool(include_expired),
        )
    }

    pub fn export_messages_many_with_visibility(
        &self,
        kind: &str,
        threads: &[String],
        from_ts: Option<f64>,
        to_ts: Option<f64>,
        limit: usize,
        vis: ExpiredVisibility,
    ) -> Result<(Vec<Value>, bool), Error> {
        if limit == 0 {
            return Ok((Vec::new(), false));
        }
        let uniq = dedup_threads(threads, None);
        if uniq.is_empty() {
            return Ok((Vec::new(), false));
        }
        let mut sql = String::from("SELECT raw_json FROM messages WHERE thread_type = ?1");
        let mut args: Vec<rusqlite::types::Value> =
            vec![rusqlite::types::Value::Text(kind.to_owned())];
        if uniq.len() == 1 {
            args.push(rusqlite::types::Value::Text(uniq[0].clone()));
            sql.push_str(&format!(" AND thread_id = ?{}", args.len()));
        } else {
            let placeholders: Vec<String> = uniq
                .iter()
                .map(|t| {
                    args.push(rusqlite::types::Value::Text(t.clone()));
                    format!("?{}", args.len())
                })
                .collect();
            sql.push_str(&format!(" AND thread_id IN ({})", placeholders.join(",")));
        }
        if let Some(from) = from_ts.filter(|t| t.is_finite()) {
            args.push(rusqlite::types::Value::Real(from));
            sql.push_str(&format!(" AND ts >= ?{}", args.len()));
        }
        if let Some(to) = to_ts.filter(|t| t.is_finite()) {
            args.push(rusqlite::types::Value::Real(to));
            sql.push_str(&format!(" AND ts <= ?{}", args.len()));
        }
        sql.push_str(" ORDER BY ts ASC, rowid ASC");

        let now = auth::now();
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(&sql)?;
        let mut sql_rows = stmt.query(rusqlite::params_from_iter(args))?;
        let dedup_multi = uniq.len() > 1;
        let mut seen_ids: HashSet<String> = HashSet::new();
        let mut rows: Vec<Value> = Vec::with_capacity(limit.min(256));
        let mut truncated = false;
        while let Some(row) = sql_rows.next()? {
            let s: String = row.get(0)?;
            let Some(v) = serde_json::from_str::<Value>(&s).ok().filter(Value::is_object) else {
                continue;
            };
            let mut m = crate::ingress::heal(&v, &self.uid);
            let ttl_expired = is_zalo_ttl_expired(&m, now);
            let ralo_deleted = is_ralo_auto_deleted(&m);
            if (ttl_expired && !vis.include_server_ttl) || (ralo_deleted && !vis.include_ralo_deleted) {
                continue;
            }
            if dedup_multi {
                let (mid, gmid) = message_dedup_ids(&m);
                let already_seen = (!mid.is_empty() && seen_ids.contains(&mid))
                    || (!gmid.is_empty() && seen_ids.contains(&gmid));
                if already_seen {
                    continue;
                }
                if !mid.is_empty() {
                    seen_ids.insert(mid);
                }
                if !gmid.is_empty() {
                    seen_ids.insert(gmid);
                }
            }
            if rows.len() < limit {
                if ttl_expired {
                    m["expired"] = json!(true);
                }
                if ralo_deleted {
                    m["ralo_deleted"] = json!(true);
                }
                rows.push(m);
            } else {
                truncated = true;
                break;
            }
        }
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
        let now = auth::now();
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
            if is_ralo_auto_deleted(&healed) {
                continue;
            }
            if is_zalo_ttl_expired(&healed, now) {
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
        // A shared repository must not broadcast automatic cache pruning as account deletion.
        let drive=crate::drive_backup::Config::load(&self.dir);
        if drive.enabled || !drive.refresh_token.is_empty(){
            for key in ["messages_days","max_per_thread","keep_user_days","keep_group_days"]{settings[key]=json!(0);}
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
        let drive=crate::drive_backup::Config::load(&self.dir);
        if drive.enabled || !drive.refresh_token.is_empty() { return Ok(0); }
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

    pub fn lock_ttl_policy(&self) -> std::sync::MutexGuard<'_, ()> {
        self.ttl_policy_lock.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn zalo_ttl_expired_policy_in(dir: &Path) -> ZaloTtlExpiredPolicy {
        fs::read(dir.join(ZALO_TTL_EXPIRED_POLICY_FILE))
            .ok()
            .and_then(|raw| serde_json::from_slice::<Value>(&raw).ok())
            .and_then(|value| value["policy"].as_str().and_then(ZaloTtlExpiredPolicy::parse))
            .unwrap_or(ZaloTtlExpiredPolicy::Keep)
    }

    pub fn zalo_ttl_expired_policy(&self) -> ZaloTtlExpiredPolicy {
        Self::zalo_ttl_expired_policy_in(&self.dir)
    }

    pub fn set_zalo_ttl_expired_policy(
        &self,
        policy: ZaloTtlExpiredPolicy,
    ) -> Result<ZaloTtlExpiredPolicy, &'static str> {
        let bytes = serde_json::to_vec(&json!({"policy": policy.as_str()}))
            .map_err(|_| "khong_luu_duoc_chinh_sach_tin_het_han")?;
        crate::storage::write_private_atomic(&self.dir.join(ZALO_TTL_EXPIRED_POLICY_FILE), &bytes)
            .map_err(|_| "khong_luu_duoc_chinh_sach_tin_het_han")?;
        Ok(policy)
    }

    pub fn preview_expired_zalo_ttl(&self, now: f64) -> Result<ZaloTtlPurgeReport, Error> {
        if !now.is_finite() || now <= 0.0 {
            return Ok(ZaloTtlPurgeReport::default());
        }
        let mut report = ZaloTtlPurgeReport::default();
        let mut cache_keys: Vec<String> = Vec::new();
        let scan_limit_usize: usize = 500;
        let scan_limit: i64 = scan_limit_usize as i64;
        let sql = format!(
            "SELECT rowid, thread_type, thread_id, msg_id, global_msg_id, raw_json FROM messages WHERE rowid > ?1 AND {TTL_CANDIDATE_SQL} ORDER BY rowid ASC LIMIT ?2"
        );
        let mut last_rowid: i64 = 0;
        loop {
            let conn = self.conn.lock().unwrap();
            let mut stmt = conn.prepare(&sql)?;
            let mut rows = stmt.query(params![last_rowid, scan_limit])?;
            let mut scanned: usize = 0;
            while let Some(row) = rows.next()? {
                scanned += 1;
                let (rowid, expired_keys) = inspect_expired_ttl_row(row, &self.uid, now)?;
                last_rowid = rowid;
                if let Some(keys) = expired_keys {
                    report.messages_deleted += 1;
                    cache_keys.extend(keys);
                }
            }
            if scanned < scan_limit_usize {
                break;
            }
        }
        let (files_deleted, freed_bytes) =
            crate::zalo::file_inbox::remove_cached_keys_in_dir(&self.dir, &self.uid, &cache_keys, false);
        report.files_deleted = files_deleted;
        report.freed_bytes = freed_bytes;
        Ok(report)
    }

    pub fn purge_expired_zalo_ttl(&self, now: f64) -> Result<ZaloTtlPurgeReport, Error> {
        self.purge_expired_zalo_ttl_with_batch(now, ZALO_TTL_PURGE_BATCH_SIZE)
    }

    pub fn purge_expired_zalo_ttl_with_batch(
        &self,
        now: f64,
        batch_size: usize,
    ) -> Result<ZaloTtlPurgeReport, Error> {
        self.purge_expired_zalo_ttl_scope(None, now, batch_size, "account", false)
    }

    pub fn purge_expired_zalo_ttl_if_enabled(&self, now: f64) -> Result<ZaloTtlPurgeReport, Error> {
        let Ok(_policy_guard) = self.ttl_policy_lock.try_lock() else {
            return Ok(ZaloTtlPurgeReport::default());
        };
        if self.zalo_ttl_expired_policy() != ZaloTtlExpiredPolicy::Delete {
            return Ok(ZaloTtlPurgeReport::default());
        }
        self.purge_expired_zalo_ttl_scope(None, now, ZALO_TTL_PURGE_BATCH_SIZE, "account", true)
    }

    pub fn purge_expired_zalo_ttl_in_threads(
        &self,
        kind: &str,
        threads: &[String],
        now: f64,
    ) -> Result<ZaloTtlPurgeReport, Error> {
        let uniq = dedup_threads(threads, Some(16));
        if uniq.is_empty() {
            return Ok(ZaloTtlPurgeReport::default());
        }
        self.purge_expired_zalo_ttl_scope(Some((kind, &uniq)), now, ZALO_TTL_PURGE_BATCH_SIZE, "thread", false)
    }

    pub fn purge_expired_zalo_ttl_in_threads_if_enabled(
        &self,
        kind: &str,
        threads: &[String],
        now: f64,
    ) -> Result<ZaloTtlPurgeReport, Error> {
        let Ok(_policy_guard) = self.ttl_policy_lock.try_lock() else {
            return Ok(ZaloTtlPurgeReport::default());
        };
        if self.zalo_ttl_expired_policy() != ZaloTtlExpiredPolicy::Delete {
            return Ok(ZaloTtlPurgeReport::default());
        }
        let uniq = dedup_threads(threads, Some(16));
        if uniq.is_empty() {
            return Ok(ZaloTtlPurgeReport::default());
        }
        self.purge_expired_zalo_ttl_scope(Some((kind, &uniq)), now, ZALO_TTL_PURGE_BATCH_SIZE, "thread", true)
    }

    fn purge_expired_zalo_ttl_scope(
        &self,
        scope_threads: Option<(&str, &[String])>,
        now: f64,
        batch_size: usize,
        scope_label: &'static str,
        only_if_delete: bool,
    ) -> Result<ZaloTtlPurgeReport, Error> {
        if !now.is_finite() || now <= 0.0 {
            return Ok(ZaloTtlPurgeReport::default());
        }
        let batch_limit: usize = batch_size.max(1);
        let scan_limit_usize: usize = 500;
        let scan_limit: i64 = scan_limit_usize as i64;
        let (thread_filter, thread_args): (String, Vec<rusqlite::types::Value>) = match scope_threads {
            Some((kind, threads)) => {
                if threads.is_empty() {
                    return Ok(ZaloTtlPurgeReport::default());
                }
                let mut args: Vec<rusqlite::types::Value> = Vec::with_capacity(threads.len() + 1);
                args.push(rusqlite::types::Value::Text(kind.to_owned()));
                let placeholders: Vec<String> = threads
                    .iter()
                    .enumerate()
                    .map(|(i, t)| {
                        args.push(rusqlite::types::Value::Text(t.clone()));
                        format!("?{}", i + 4)
                    })
                    .collect();
                (
                    format!(" AND thread_type = ?3 AND thread_id IN ({})", placeholders.join(",")),
                    args,
                )
            }
            None => (String::new(), Vec::new()),
        };
        let select_sql = format!(
            "SELECT rowid, thread_type, thread_id, msg_id, global_msg_id, raw_json FROM messages WHERE rowid > ?1 AND {TTL_CANDIDATE_SQL}{thread_filter} ORDER BY rowid ASC LIMIT ?2"
        );
        let mut report = ZaloTtlPurgeReport::default();
        let mut last_rowid: i64 = 0;
        let mut eof = false;
        while !eof {
            if only_if_delete && self.zalo_ttl_expired_policy() != ZaloTtlExpiredPolicy::Delete {
                break;
            }
            let mut expired_rowids: Vec<i64> = Vec::new();
            let mut batch_keys: Vec<String> = Vec::new();
            while expired_rowids.len() < batch_limit && !eof {
                let conn = self.conn.lock().unwrap();
                let mut stmt = conn.prepare(&select_sql)?;
                let mut args: Vec<rusqlite::types::Value> =
                    Vec::with_capacity(2 + thread_args.len());
                args.push(rusqlite::types::Value::Integer(last_rowid));
                args.push(rusqlite::types::Value::Integer(scan_limit));
                args.extend(thread_args.iter().cloned());
                let mut rows = stmt.query(rusqlite::params_from_iter(args))?;
                let mut scanned_count: usize = 0;
                let mut hit_batch_limit = false;
                while let Some(row) = rows.next()? {
                    scanned_count += 1;
                    let (rowid, expired_keys) = inspect_expired_ttl_row(row, &self.uid, now)?;
                    last_rowid = rowid;
                    if let Some(keys) = expired_keys {
                        expired_rowids.push(rowid);
                        batch_keys.extend(keys);
                        if expired_rowids.len() >= batch_limit {
                            hit_batch_limit = true;
                            break;
                        }
                    }
                }
                if !hit_batch_limit && scanned_count < scan_limit_usize {
                    eof = true;
                }
            }
            if !expired_rowids.is_empty() {
                let mut conn = self.conn.lock().unwrap();
                let tx = conn.transaction()?;
                let mut deleted_in_batch: usize = 0;
                {
                    let mut del_stmt = tx.prepare("DELETE FROM messages WHERE rowid = ?1")?;
                    for rowid in &expired_rowids {
                        deleted_in_batch += del_stmt.execute(params![rowid])?;
                    }
                }
                tx.commit()?;
                report.messages_deleted += deleted_in_batch;
                report.batches += 1;
            }
            if !batch_keys.is_empty() {
                let (files, bytes) = crate::zalo::file_inbox::remove_cached_keys_in_dir(
                    &self.dir,
                    &self.uid,
                    &batch_keys,
                    true,
                );
                report.files_deleted += files;
                report.freed_bytes += bytes;
            }
        }
        if report.messages_deleted > 0 || report.files_deleted > 0 {
            eprintln!(
                "[zalo_ttl_purge] scope={} deleted_messages={} deleted_files={} freed_bytes={} batches={}",
                scope_label,
                report.messages_deleted,
                report.files_deleted,
                report.freed_bytes,
                report.batches
            );
        }
        Ok(report)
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
        let book = self.contacts.lock().unwrap().clone();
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
                            && merge_duplicate_message_inner(&mut old_json, message, &self.uid, book.as_deref())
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

    #[test]
    fn history_after_uses_thread_ts_index_and_returns_expected_rows() {
        let root = Fixture::new();
        let store = Store::open(&root.0, "fake-own").unwrap();
        store.record("group", "g1", &message(1, 100.0)).unwrap();
        store.record("group", "g1", &message(2, 200.0)).unwrap();
        store.record("group", "g1", &message(3, 300.0)).unwrap();
        store.record("group", "g2", &message(4, 250.0)).unwrap();

        {
            let conn = store.conn.lock().unwrap();
            let mut stmt = conn
                .prepare("EXPLAIN QUERY PLAN SELECT raw_json FROM messages WHERE thread_type=? AND thread_id=? AND ts>? ORDER BY ts DESC,rowid DESC")
                .unwrap();
            let details = stmt
                .query_map(params!["group", "g1", 150.0_f64], |r| r.get::<_, String>(3))
                .unwrap()
                .collect::<Result<Vec<_>, _>>()
                .unwrap();
            assert!(
                details.iter().any(|d| d.contains("idx_messages_thread_ts") && d.contains("ts>?")),
                "unexpected query plan: {details:?}"
            );
        }

        for include_expired in [false, true] {
            let vis = ExpiredVisibility::from_bool(include_expired);

            let (rows_after, more_after) = store
                .history_with_visibility("group", "g1", 10_usize, 0_usize, Some(150.0), vis)
                .unwrap();
            let ids_after: Vec<&str> = rows_after.iter().filter_map(|m| m["id"].as_str()).collect();
            assert_eq!(ids_after, vec!["2", "3"]);
            assert!(!more_after);

            let (rows_after_paged, more_after_paged) = store
                .history_with_visibility("group", "g1", 1_usize, 0_usize, Some(150.0), vis)
                .unwrap();
            let ids_after_paged: Vec<&str> = rows_after_paged.iter().filter_map(|m| m["id"].as_str()).collect();
            assert_eq!(ids_after_paged, vec!["3"]);
            assert!(more_after_paged);

            let (rows_all, more_all) = store
                .history_with_visibility("group", "g1", 10_usize, 0_usize, None, vis)
                .unwrap();
            let ids_all: Vec<&str> = rows_all.iter().filter_map(|m| m["id"].as_str()).collect();
            assert_eq!(ids_all, vec!["1", "2", "3"]);
            assert!(!more_all);

            let (rows_all_paged, more_all_paged) = store
                .history_with_visibility("group", "g1", 2_usize, 0_usize, None, vis)
                .unwrap();
            let ids_all_paged: Vec<&str> = rows_all_paged.iter().filter_map(|m| m["id"].as_str()).collect();
            assert_eq!(ids_all_paged, vec!["2", "3"]);
            assert!(more_all_paged);
        }

        let threads = vec!["g1".to_owned(), "g2".to_owned()];
        let (many_rows, many_more) = store
            .history_many_with_visibility(
                "group",
                &threads,
                10_usize,
                0_usize,
                Some(150.0),
                ExpiredVisibility::from_bool(false),
            )
            .unwrap();
        let many_ts: Vec<f64> = many_rows.iter().filter_map(|m| m["time"].as_f64()).collect();
        assert_eq!(many_ts, vec![200.0, 250.0, 300.0]);
        assert!(!many_more);
    }
    #[test]
    fn drive_tombstone_survives_client_then_server_snapshots() {
        for client_only in [false, true] {
            let root = Fixture::new();
            let segment = root.0.join("segment.jsonl");
            let initial = if client_only { ("client-key", "client", "") } else { ("server-key", "server", "client") };
            let stale = if client_only { ("combined-key", "server", "client") } else { ("client-key", "client", "") };
            for (key, mid, cid, stamp, live) in [
                (initial.0, initial.1, initial.2, 30.0, false),
                (stale.0, stale.1, stale.2, 10.0, true),
                ("server-only-key", "server", "", 20.0, true),
            ] {
                // Reopen between segments: deletion and learned aliases must remain durable.
                let store = Store::open(&root.0, "fake-own").unwrap();
                let raw = json!({"raw":{"msgId":mid,"cliMsgId":cid}}).to_string();
                let row = live.then(|| json!(["sender",mid,"","text","stale",1.0,raw]).to_string());
                fs::write(&segment, json!({"thread_type":"user","thread_id":"peer",
                    "dedup_key":key,"stamp":stamp,"raw_json":row,"ids":[mid,"",cid]}).to_string()).unwrap();
                store.drive_merge(&segment).unwrap();
                assert!(store.drive_empty().unwrap(), "snapshot {key} resurrected a deleted message");
                let conn = store.conn.lock().unwrap();
                let ids: (String, String) = conn.query_row(
                    "SELECT msg_id,client_id FROM drive_identities WHERE thread_type='user' AND thread_id='peer' AND dedup_key=?1",
                    [initial.0], |r| Ok((r.get(0)?, r.get(1)?))).unwrap();
                assert_eq!(ids, (initial.1.to_owned(), initial.2.to_owned()));
            }
        }
    }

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
            ("  Ralo.Example.NET ", "ralo.example.net"),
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
            json!("http://ralo.example.net"),
            json!("https://ralo.example.net"),
            json!("ralo.example.net/path"),
            json!("ralo.example.net:8095"),
            json!("ralo.example.net?a=1"),
            json!("ralo.example.net#frag"),
            json!("user@ralo.example.net"),
            json!("192.0.2.200"),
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

        store.update_appearance(&json!({"ten_mien_cong_khai": "ralo.example.net"})).unwrap();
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
            "sender_name": "Nguyễn Thử",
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
        assert!(store.record("group", "7500000000000006113", &video).unwrap());
        assert_eq!(store.m7_attachment("group", "7500000000000006113", "8533300531212").unwrap().unwrap()["id"], "8533300531212");
        assert_eq!(store.m7_attachment("group", "7500000000000006113", "1795735224819").unwrap().unwrap()["id"], "8533300531212");
        assert!(store.m7_attachment("group", "7500000000000006113", "").unwrap().is_none());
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

    fn snapshot_messages(store: &Store) -> Vec<(String, String, String, String)> {
        let conn = store.conn.lock().unwrap();
        let mut stmt = conn
            .prepare("SELECT thread_type, thread_id, dedup_key, raw_json FROM messages ORDER BY rowid ASC")
            .unwrap();
        stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap()
    }

    #[test]
    fn pc_thread_evidence_collects_user_group_and_cloud_without_altering_messages() {
        let root = Fixture::new();
        let store = Store::open(&root.0, "fake-own").unwrap();

        // PC 1-1 peer with incoming + outgoing metadata
        store.record("user", "pc_u_1", &json!({
            "id": "m1",
            "sender_id": "pc_u_1",
            "sender_name": "Nguyen Van A",
            "avatar": "https://cdn.example/a1.jpg",
            "text": "hi",
            "time": 10.0,
            "raw": {
                "msgId": "m1",
                "dName": "Anh A",
                "avt": "https://cdn.example/a2.jpg",
                "phoneNumber": "0901234567",
                "globalId": "gid-u-1"
            }
        })).unwrap();
        store.record("user", "pc_u_1", &json!({
            "id": "m2",
            "sender_id": "fake-own",
            "text": "ok",
            "time": 20.0,
            "raw": {"msgId": "m2", "gOwnerId": "gid-owner-1"}
        })).unwrap();

        // PC cloud thread (outgoing-only)
        store.record("user", "pc_cloud", &json!({
            "id": "mc1",
            "sender_id": "fake-own",
            "text": "note",
            "time": 25.0,
            "is_cloud": true,
            "raw": {"msgId": "mc1", "dName": "My Documents"}
        })).unwrap();

        // Self thread & non-PC thread must be excluded
        store.record("user", "fake-own", &json!({
            "id": "ms1",
            "sender_id": "fake-own",
            "text": "self",
            "time": 30.0,
            "raw": {"msgId": "ms1"}
        })).unwrap();
        store.record("user", "123456", &json!({
            "id": "mw1",
            "sender_id": "123456",
            "sender_name": "Web Peer",
            "text": "web",
            "time": 35.0,
            "raw": {"msgId": "mw1"}
        })).unwrap();

        // PC group thread and left group thread
        store.record("group", "pc_g_1", &json!({
            "id": "mg1",
            "sender_id": "mem-1",
            "group_name": "Nhom Du An",
            "text": "hello",
            "time": 40.0,
            "raw": {
                "msgId": "mg1",
                "groupName": "Du An PC",
                "avt": "https://cdn.example/g1.jpg",
                "globalId": "gid-g-1"
            }
        })).unwrap();
        store.record("group", "pc_g_1", &json!({
            "id": "mg2",
            "sender_id": "fake-own",
            "text": "own",
            "time": 41.0,
            "raw": {"msgId": "mg2"}
        })).unwrap();
        store.record("group", "pc_g_1", &json!({
            "id": "mg3",
            "sender_id": "me",
            "text": "me",
            "time": 42.0,
            "raw": {"msgId": "mg3"}
        })).unwrap();
        store.record("group", "pc_g_1", &json!({
            "id": "mg4",
            "sender_id": "mem-2",
            "text": "hi2",
            "time": 43.0,
            "raw": {"msgId": "mg4"}
        })).unwrap();
        store.record("group", "pc_g_left", &json!({
            "id": "mgl1",
            "sender_id": "mem-9",
            "text": "left",
            "time": 50.0,
            "raw": {"msgId": "mgl1", "groupName": "Old Group"}
        })).unwrap();
        store.mark_group_left("pc_g_left").unwrap();

        let before = snapshot_messages(&store);
        let evs = store.pc_thread_evidence(|id| id.starts_with("pc_")).unwrap();
        assert_eq!(snapshot_messages(&store), before);

        let keys: Vec<(&str, &str)> = evs.iter().map(|e| (e.kind.as_str(), e.thread_id.as_str())).collect();
        assert_eq!(keys, vec![("group", "pc_g_1"), ("user", "pc_cloud"), ("user", "pc_u_1")]);

        let g = &evs[0];
        assert!(!g.is_cloud);
        assert!(g.names.contains(&"Du An PC".to_owned()));
        assert!(g.names.contains(&"Nhom Du An".to_owned()));
        assert_eq!(g.avatars, vec!["https://cdn.example/g1.jpg".to_owned()]);
        assert_eq!(g.global_ids, vec!["gid-g-1".to_owned()]);
        assert_eq!(g.sender_ids, vec!["mem-1".to_owned(), "mem-2".to_owned()]);

        let cloud = &evs[1];
        assert!(cloud.is_cloud);
        assert!(cloud.names.contains(&"My Documents".to_owned()));

        let u = &evs[2];
        assert!(!u.is_cloud);
        assert!(u.names.contains(&"Nguyen Van A".to_owned()));
        assert!(u.names.contains(&"Anh A".to_owned()));
        assert!(u.avatars.contains(&"https://cdn.example/a1.jpg".to_owned()));
        assert!(u.avatars.contains(&"https://cdn.example/a2.jpg".to_owned()));
        assert_eq!(u.phones, vec!["0901234567".to_owned()]);
        assert!(u.global_ids.contains(&"gid-u-1".to_owned()));
        assert!(u.global_ids.contains(&"gid-owner-1".to_owned()));
    }

    #[test]
    fn history_many_merges_deduplicates_paginates_and_preserves_messages() {
        let root = Fixture::new();
        let store = Store::open(&root.0, "fake-own").unwrap();

        store.record("user", "t-pc", &json!({
            "id": "m1", "sender_id": "t-pc", "text": "one", "time": 10.0,
            "raw": {"msgId": "m1"}
        })).unwrap();
        store.record("user", "t-mob", &json!({
            "id": "m2", "sender_id": "t-mob", "text": "two", "time": 20.0,
            "raw": {"msgId": "m2"}
        })).unwrap();
        // Same logical message stored under both threads (shared global_msg_id)
        store.record("user", "t-pc", &json!({
            "id": "pc-dup", "global_msg_id": "g-shared", "sender_id": "t-pc", "text": "shared", "time": 30.0,
            "raw": {"msgId": "pc-dup", "globalMsgId": "g-shared"}
        })).unwrap();
        store.record("user", "t-mob", &json!({
            "id": "g-shared", "global_msg_id": "g-shared", "sender_id": "t-mob", "text": "shared", "time": 30.0,
            "raw": {"msgId": "g-shared", "globalMsgId": "g-shared"}
        })).unwrap();
        store.record("user", "t-pc", &json!({
            "id": "m4", "sender_id": "t-pc", "text": "four", "time": 40.0,
            "raw": {"msgId": "m4"}
        })).unwrap();

        let before = snapshot_messages(&store);

        assert_eq!(store.history_many("user", &[], 10, 0, None).unwrap(), (Vec::new(), false));
        assert_eq!(
            store.history_many("user", &["  ".into()], 10, 0, None).unwrap(),
            (Vec::new(), false)
        );

        let (all, more) = store
            .history_many(
                "user",
                &["t-pc".into(), "".into(), "t-mob".into(), "t-pc".into()],
                10,
                0,
                None,
            )
            .unwrap();
        assert!(!more);
        let texts: Vec<&str> = all.iter().map(|m| m["text"].as_str().unwrap()).collect();
        assert_eq!(texts, vec!["one", "two", "shared", "four"]);

        let (after_20, more_after) = store
            .history_many("user", &["t-pc".into(), "t-mob".into()], 1, 0, Some(20.0))
            .unwrap();
        assert!(more_after);
        assert_eq!(after_20.len(), 1);
        assert_eq!(after_20[0]["id"], "m4");

        assert_eq!(snapshot_messages(&store), before);
    }

    #[test]
    fn history_many_before_avoids_duplicate_when_new_row_inserted_between_pages() {
        let root = Fixture::new();
        let store = Store::open(&root.0, "fake-own").unwrap();

        store.record("group", "g1", &json!({
            "id": "t0", "sender_id": "u1", "text": "t0", "time": 1.0,
            "raw": {"msgId": "t0"}
        })).unwrap();
        store.record("group", "g1", &json!({
            "id": "p1", "kind": "photo", "sender_id": "u1", "text": "", "time": 2.0,
            "raw": {"msgId": "p1"}
        })).unwrap();
        for i in 0..499_usize {
            let id = format!("n{i}");
            store.record("group", "g1", &json!({
                "id": id, "sender_id": "u1", "text": id, "time": 3.0 + i as f64,
                "raw": {"msgId": format!("n{i}")}
            })).unwrap();
        }

        let threads = vec!["g1".to_owned()];
        let mut seen = HashSet::new();
        let (page1, cursor1) = store
            .history_many_before("group", &threads, 500, None, &mut seen)
            .unwrap();
        assert_eq!(page1.len(), 500);
        assert_eq!(page1[0]["id"], "p1");
        assert!(cursor1.is_some());

        store.record("group", "g1", &json!({
            "id": "n_new", "sender_id": "u1", "text": "n_new", "time": 999.0,
            "raw": {"msgId": "n_new"}
        })).unwrap();

        let (page2, cursor2) = store
            .history_many_before("group", &threads, 500, cursor1, &mut seen)
            .unwrap();
        assert!(cursor2.is_none());
        assert_eq!(page2.len(), 1);
        assert_eq!(page2[0]["id"], "t0");
    }

    #[test]
    fn history_many_before_deduplicates_across_aliases_across_pages() {
        let root = Fixture::new();
        let store = Store::open(&root.0, "fake-own").unwrap();

        store.record("user", "alias-a", &json!({
            "id": "shared-old", "global_msg_id": "g-dup", "sender_id": "alias-a", "text": "shared", "time": 1.0,
            "raw": {"msgId": "shared-old", "globalMsgId": "g-dup"}
        })).unwrap();
        store.record("user", "alias-b", &json!({
            "id": "shared-new", "global_msg_id": "g-dup", "sender_id": "alias-b", "text": "shared", "time": 2.0,
            "raw": {"msgId": "shared-new", "globalMsgId": "g-dup"}
        })).unwrap();
        store.record("user", "alias-a", &json!({
            "id": "other", "sender_id": "alias-a", "text": "other", "time": 3.0,
            "raw": {"msgId": "other"}
        })).unwrap();

        let threads = vec!["alias-a".to_owned(), "alias-b".to_owned()];
        let mut seen = HashSet::new();
        let (page1, c1) = store
            .history_many_before("user", &threads, 2, None, &mut seen)
            .unwrap();
        let ids1: Vec<&str> = page1.iter().map(|m| m["id"].as_str().unwrap()).collect();
        assert_eq!(ids1, vec!["shared-new", "other"]);
        assert!(c1.is_some());

        let (page2, c2) = store
            .history_many_before("user", &threads, 2, c1, &mut seen)
            .unwrap();
        assert_eq!(page2.len(), 0);
        assert!(c2.is_none());
    }

    #[test]
    fn mark_read_many_and_mark_read_up_to_many_preserve_messages() {
        let root = Fixture::new();
        let store = Store::open(&root.0, "fake-own").unwrap();

        for (thread, id, ts) in [
            ("t-a", "a1", 10.0),
            ("t-a", "a2", 20.0),
            ("t-a", "a3", 30.0),
            ("t-b", "b1", 15.0),
            ("t-b", "b2", 25.0),
        ] {
            store.record("user", thread, &json!({
                "id": id,
                "sender_id": thread,
                "text": id,
                "time": ts,
                "raw": {"msgId": id}
            })).unwrap();
        }
        let before = snapshot_messages(&store);
        let threads = vec!["t-a".to_owned(), "t-b".to_owned(), "t-a".to_owned(), String::new()];

        assert_eq!(store.mark_read_up_to_many("user", &[], None, None).unwrap(), (false, 0));
        assert_eq!(
            store.mark_read_up_to_many("user", &threads, None, Some("missing")).unwrap(),
            (false, 5)
        );

        // Read up to a2 (ts=20.0): leaves a3 (30.0) and b2 (25.0) unread => 2 remaining
        assert_eq!(
            store.mark_read_up_to_many("user", &threads, None, Some("a2")).unwrap(),
            (true, 2)
        );
        // Earlier timestamp must never regress reads.ts
        assert_eq!(
            store.mark_read_up_to_many("user", &threads, Some(10.0), None).unwrap(),
            (false, 2)
        );

        assert!(store.mark_read_many("user", &threads).unwrap());
        assert!(!store.mark_read_many("user", &threads).unwrap());
        assert_eq!(snapshot_messages(&store), before);
    }

    #[test]
    fn search_history_threads_and_other_many_helpers_preserve_behavior() {
        let root = Fixture::new();
        let store = Store::open(&root.0, "fake-own").unwrap();

        store.record("user", "t-1", &json!({
            "id": "m1", "client_id": "cli-1", "sender_id": "t-1", "text": "Hà Nội sáng", "time": 10.0,
            "raw": {"msgId": "m1", "cliMsgId": "cli-1"}
        })).unwrap();
        store.record("user", "t-2", &json!({
            "id": "m2", "sender_id": "t-2", "text": "Hà Nội trưa", "time": 20.0,
            "raw": {"msgId": "m2"}
        })).unwrap();
        store.record("user", "t-3", &json!({
            "id": "m3", "client_id": "cli-3", "global_msg_id": "g-3", "sender_id": "t-3", "text": "Hà Nội tối", "time": 30.0,
            "raw": {"msgId": "m3", "cliMsgId": "cli-3", "globalMsgId": "g-3"}
        })).unwrap();
        store.record("group", "g-1", &json!({
            "id": "m4", "sender_id": "mem-1", "text": "Hà Nội nhóm", "time": 40.0,
            "raw": {"msgId": "m4"}
        })).unwrap();

        let before = snapshot_messages(&store);

        let scope = vec!["t-1".to_owned(), "t-3".to_owned(), "t-1".to_owned()];
        let (hits, total, _) = store
            .search_history_threads("ha noi", Some("user"), Some(&scope), 10, 0)
            .unwrap();
        assert_eq!(total, 2);
        let hit_ids: Vec<&str> = hits.iter().map(|m| m["id"].as_str().unwrap()).collect();
        assert_eq!(hit_ids, vec!["m3", "m1"]);

        // Empty slice means unfiltered
        let (_, total_all, _) = store
            .search_history_threads("ha noi", None, Some(&[]), 10, 0)
            .unwrap();
        assert_eq!(total_all, 4);

        // Non-empty slice of blank thread ids matches nothing
        assert_eq!(
            store.search_history_threads("ha noi", None, Some(&["  ".to_owned()]), 10, 0).unwrap(),
            (Vec::new(), 0, 0)
        );

        let (exp, truncated) = store
            .export_messages_many("user", &["t-1".into(), "t-3".into()], Some(5.0), Some(35.0), 10)
            .unwrap();
        assert!(!truncated);
        let exp_ids: Vec<&str> = exp.iter().map(|m| m["id"].as_str().unwrap()).collect();
        assert_eq!(exp_ids, vec!["m1", "m3"]);

        assert_eq!(
            store.resolve_msg_id_many("user", &["t-1".into(), "t-3".into()], "cli-3").unwrap(),
            Some("m3".to_owned())
        );
        assert_eq!(
            store.resolve_msg_id_many("user", &["t-1".into(), "t-3".into()], "cli-none").unwrap(),
            None
        );

        // Read-only methods above must never modify or delete messages
        assert_eq!(snapshot_messages(&store), before);

        // change_message_many recalls across specified threads
        let changed = store
            .change_message_many(
                "user",
                &["t-1".into(), "t-3".into()],
                &json!([{"msgId": "m1"}, {"globalMsgId": "g-3"}]),
                false,
            )
            .unwrap();
        assert_eq!(changed, vec!["m1".to_owned(), "m3".to_owned()]);
    }

    #[test]
    fn collect_group_evidence_reads_grp_global_id_and_extra_info() {
        let mut ev = RawPcThreadEvidence {
            kind: "group".into(),
            thread_id: "pc_g_extra".into(),
            ..Default::default()
        };
        collect_group_evidence_from_row(
            &json!({
                "raw": {
                    "grpGlobalId": "gid-direct",
                    "extraInfo": { "grpGlobalId": "gid-extra-obj" }
                }
            }),
            &mut ev,
        );
        collect_group_evidence_from_row(
            &json!({
                "raw": {
                    "extraInfo": serde_json::to_string(&json!({ "grpGlobalId": "gid-extra-str" })).unwrap()
                }
            }),
            &mut ev,
        );
        assert_eq!(
            ev.global_ids,
            vec![
                "gid-direct".to_owned(),
                "gid-extra-obj".to_owned(),
                "gid-extra-str".to_owned(),
            ]
        );
    }

    #[test]
    fn m7_attachment_many_and_attachments_many_dedup_and_span_threads() {
        let root = Fixture::new();
        let store = Store::open(&root.0, "fake-own").unwrap();

        let make_att = |id: &str, ts: f64, name: &str| {
            json!({
                "id": id,
                "client_id": format!("cli-{id}"),
                "sender_id": "peer",
                "text": name,
                "time": ts,
                "kind": "file",
                "direction": "in",
                "is_self": false,
                "file_name": name,
                "file_url": format!("https://cdn.example/{name}"),
                "raw": {
                    "msgId": id,
                    "cliMsgId": format!("cli-{id}"),
                    "msgType": "share.file"
                }
            })
        };

        store.record("user", "t-pc", &make_att("m-pc", 10.0, "pc.pdf")).unwrap();
        store.record("user", "t-pc", &make_att("m-dup", 20.0, "dup_old.pdf")).unwrap();
        store.record("user", "t-mob", &make_att("m-dup", 25.0, "dup_new.pdf")).unwrap();
        store.record("user", "t-mob", &make_att("m-mob", 30.0, "mob.pdf")).unwrap();

        let threads = vec!["t-mob".to_owned(), "t-pc".to_owned(), "t-mob".to_owned()];
        assert_eq!(store.m7_attachment_many("user", &[], "m-pc").unwrap(), None);
        assert_eq!(store.m7_attachment_many("user", &threads, "").unwrap(), None);

        let (matched_tid, matched_val) = store
            .m7_attachment_many("user", &threads, "cli-m-pc")
            .unwrap()
            .unwrap();
        assert_eq!(matched_tid, "t-pc");
        assert_eq!(matched_val["id"], "m-pc");

        let list = store.m7_attachments_many("user", &threads).unwrap();
        assert_eq!(list.len(), 3);
        assert_eq!(list[0].0, "t-mob");
        assert_eq!(list[0].1, "m-mob");
        assert_eq!(list[1].0, "t-mob");
        assert_eq!(list[1].1, "m-dup");
        assert_eq!(list[2].0, "t-pc");
        assert_eq!(list[2].1, "m-pc");
    }

    #[test]
    fn pc_thread_evidence_group_reads_old_events_notifs_group_avt_and_sender_hints() {
        let root = Fixture::new();
        let own_uid = "7000000000000000000";
        let grp_id = "8000000000000000001";
        let sender_a = "7000000000000000101";
        let sender_b = "7000000000000000102";
        let sender_q = "7000000000000000103";
        let gid_a = "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA";
        let store = Store::open(&root.0, own_uid).unwrap();

        // 25 tin cũ hơn + sự kiện group.update_name + group.poll + 45 tin webchat mới hơn
        // để sự kiện cũ nằm ngoài cả 20 tin cũ nhất lẫn 40 tin mới nhất.
        for i in 1_i32..=25_i32 {
            store
                .record(
                    "group",
                    grp_id,
                    &json!({
                        "id": format!("old-{i}"),
                        "sender_id": own_uid,
                        "text": format!("old {i}"),
                        "time": f64::from(i),
                        "raw": { "msgId": format!("old-{i}"), "msgType": "webchat" }
                    }),
                )
                .unwrap();
        }
        store
            .record(
                "group",
                grp_id,
                &json!({
                    "id": "ev-name-old",
                    "sender_id": own_uid,
                    "msg_type": "group.update_name",
                    "text": "Đổi tên nhóm",
                    "time": 50.0_f64,
                    "raw": {
                        "msgId": "ev-name-old",
                        "msgType": "group.update_name",
                        "content": serde_json::to_string(&json!({
                            "params": {
                                "groupName": "Nhóm Sự Kiện Cũ",
                                "groupAvt": "https://cdn.example/grp_ev_avt.jpg",
                                "updateMembers": [
                                    {
                                        "id": sender_a,
                                        "dName": "Thành Viên A",
                                        "avatar": "https://cdn.example/member_a_avt.jpg",
                                        "globalId": gid_a
                                    }
                                ]
                            }
                        })).unwrap()
                    }
                }),
            )
            .unwrap();
        store
            .record(
                "group",
                grp_id,
                &json!({
                    "id": "ev-poll-old",
                    "sender_id": sender_b,
                    "msg_type": "group.poll",
                    "text": "Bình chọn",
                    "time": 55.0_f64,
                    "raw": {
                        "msgId": "ev-poll-old",
                        "msgType": "group.poll",
                        "content": {
                            "params": {
                                "title": "Bình chọn ăn trưa",
                                "question": "Ăn gì?"
                            }
                        }
                    }
                }),
            )
            .unwrap();
        store
            .record(
                "group",
                grp_id,
                &json!({
                    "id": "msg-hints",
                    "sender_id": sender_b,
                    "sender_name": "Thành Viên B",
                    "text": "@All chào",
                    "time": 60.0_f64,
                    "mentions": [{ "uid": "-1", "pos": 0, "len": 4 }],
                    "reply_to": { "owner": sender_q, "owner_name": "Thành Viên Quote" },
                    "raw": { "msgId": "msg-hints", "msgType": "webchat" }
                }),
            )
            .unwrap();
        for i in 100_i32..=145_i32 {
            store
                .record(
                    "group",
                    grp_id,
                    &json!({
                        "id": format!("new-{i}"),
                        "sender_id": own_uid,
                        "text": format!("new {i}"),
                        "time": f64::from(i),
                        "raw": { "msgId": format!("new-{i}"), "msgType": "webchat" }
                    }),
                )
                .unwrap();
        }
        store
            .record_notification(
                "notif-1",
                "mention",
                "Ai đó · Nhóm Từ Thông Báo",
                "Nhắc bạn",
                "group",
                grp_id,
                "new-145",
                150.0_f64,
            )
            .unwrap();

        let evs = store
            .pc_thread_evidence(|id| id.len() >= 18 && id.bytes().all(|b| b.is_ascii_digit()))
            .unwrap();
        assert_eq!(evs.len(), 1);
        let g = &evs[0];
        assert!(g.names.contains(&"Nhóm Sự Kiện Cũ".to_owned()), "{:?}", g.names);
        assert!(g.names.contains(&"Nhóm Từ Thông Báo".to_owned()), "{:?}", g.names);
        assert!(!g.names.contains(&"Bình chọn ăn trưa".to_owned()), "{:?}", g.names);
        assert_eq!(g.avatars, vec!["https://cdn.example/grp_ev_avt.jpg".to_owned()]);
        assert!(g.sender_ids.contains(&sender_a.to_owned()), "{:?}", g.sender_ids);
        assert!(g.sender_ids.contains(&sender_b.to_owned()), "{:?}", g.sender_ids);
        assert!(g.sender_ids.contains(&sender_q.to_owned()), "{:?}", g.sender_ids);
        assert!(!g.sender_ids.contains(&"-1".to_owned()));
        assert!(!g.sender_ids.contains(&own_uid.to_owned()));

        let hint_a = g.sender_hints.iter().find(|h| h.sender_id == sender_a).unwrap();
        assert_eq!(hint_a.names, vec!["Thành Viên A".to_owned()]);
        assert_eq!(hint_a.avatars, vec!["https://cdn.example/member_a_avt.jpg".to_owned()]);
        assert_eq!(hint_a.global_ids, vec![gid_a.to_owned()]);

        let hint_q = g.sender_hints.iter().find(|h| h.sender_id == sender_q).unwrap();
        assert_eq!(hint_q.names, vec!["Thành Viên Quote".to_owned()]);
    }

    #[test]
    fn pc_thread_evidence_group_filters_text_events_avatar_leak_gid_leak_self_group_and_notifs() {
        let root = Fixture::new();
        let own_uid = "7000000000000000000";
        let grp_id = "8000000000000000099";
        let sender_b = "7000000000000000201";
        let sender_dot = "7000000000000000202";
        let grp_gid = "GGGGGGGGGGGGGGGGGGGGGGGGGGGGGGGG";
        let store = Store::open(&root.0, own_uid).unwrap();

        // 25 tin text cũ trước sự kiện
        for i in 1_i32..=25_i32 {
            store
                .record(
                    "group",
                    grp_id,
                    &json!({
                        "id": format!("old-t-{i}"),
                        "sender_id": own_uid,
                        "kind": "text",
                        "text": format!("old {i}"),
                        "time": f64::from(i),
                        "raw": { "msgId": format!("old-t-{i}") }
                    }),
                )
                .unwrap();
        }
        // Sự kiện nhóm cũ không có từ khóa groupName trong JSON nhưng msg_type bắt đầu bằng group.
        store
            .record(
                "group",
                grp_id,
                &json!({
                    "id": "ev-old-grp",
                    "sender_id": own_uid,
                    "msg_type": "group.update_avatar",
                    "text": "Đổi ảnh nhóm",
                    "time": 40.0_f64,
                    "raw": {
                        "msgId": "ev-old-grp",
                        "msgType": "group.update_avatar",
                        "content": {
                            "params": {
                                "gName": "Tên Nhóm Qua Sự Kiện Cũ",
                                "avt": "https://cdn.example/grp_from_event.jpg"
                            }
                        }
                    }
                }),
            )
            .unwrap();
        // Tin chat.recommended có avt/fullAvt lồng nhau -> không được nhiễm vào ev.avatars
        store
            .record(
                "group",
                grp_id,
                &json!({
                    "id": "msg-rec",
                    "sender_id": sender_b,
                    "sender_name": "Thành Viên B",
                    "msg_type": "chat.recommended",
                    "text": "Danh thiếp",
                    "time": 50.0_f64,
                    "raw": {
                        "msgId": "msg-rec",
                        "msgType": "chat.recommended",
                        "globalId": grp_gid,
                        "content": {
                            "params": {
                                "avt": "https://cdn.example/recommended_card_leak.jpg",
                                "fullAvt": "https://cdn.example/recommended_card_full_leak.jpg"
                            }
                        }
                    }
                }),
            )
            .unwrap();
        // Tin có sender_id trùng grp_id, "0", "-1" và người gửi có " · " trong tên
        for (mid, sid, sname, t) in [
            ("msg-self-grp", grp_id, "Chính Nhóm", 51.0_f64),
            ("msg-zero", "0", "Zero", 52.0_f64),
            ("msg-neg", "-1", "Neg", 53.0_f64),
            ("msg-dot", sender_dot, "Lan · Sale", 54.0_f64),
        ] {
            store
                .record(
                    "group",
                    grp_id,
                    &json!({
                        "id": mid,
                        "sender_id": sid,
                        "sender_name": sname,
                        "kind": "text",
                        "text": "hi",
                        "time": t,
                        "raw": { "msgId": mid }
                    }),
                )
                .unwrap();
        }
        // >110 tin thường (text/photo/sticker) mới hơn -> không được đẩy ev-old-grp khỏi stmt_group_events
        for i in 100_i32..=215_i32 {
            let k = match i % 3 {
                0 => "photo",
                1 => "sticker",
                _ => "text",
            };
            store
                .record(
                    "group",
                    grp_id,
                    &json!({
                        "id": format!("new-t-{i}"),
                        "sender_id": own_uid,
                        "kind": k,
                        "text": format!("msg {i}"),
                        "time": f64::from(i),
                        "raw": { "msgId": format!("new-t-{i}") }
                    }),
                )
                .unwrap();
        }
        // Các thông báo mention
        for (nid, title, t) in [
            ("n-fmt2", "Thành Viên B đã nhắc bạn trong Nhóm Bị Loại", 300.0_f64),
            ("n-sender-dot", "Lan · Sale", 301.0_f64),
            ("n-grp-dot", "Thành Viên B · Dự Án · Miền Nam", 302.0_f64),
            ("n-fallback", "Ai đó · Nhóm Fallback", 303.0_f64),
        ] {
            store
                .record_notification(nid, "mention", title, "Nhắc", "group", grp_id, "new-t-215", t)
                .unwrap();
        }

        let evs = store
            .pc_thread_evidence(|id| id.len() >= 18 && id.bytes().all(|b| b.is_ascii_digit()))
            .unwrap();
        assert_eq!(evs.len(), 1);
        let g = &evs[0];
        assert!(g.names.contains(&"Tên Nhóm Qua Sự Kiện Cũ".to_owned()), "{:?}", g.names);
        assert!(g.names.contains(&"Dự Án · Miền Nam".to_owned()), "{:?}", g.names);
        assert!(g.names.contains(&"Nhóm Fallback".to_owned()), "{:?}", g.names);
        assert!(!g.names.contains(&"Nhóm Bị Loại".to_owned()), "{:?}", g.names);
        assert!(!g.names.contains(&"Sale".to_owned()), "{:?}", g.names);
        assert!(!g.names.contains(&"Miền Nam".to_owned()), "{:?}", g.names);

        assert_eq!(g.avatars, vec!["https://cdn.example/grp_from_event.jpg".to_owned()]);
        assert!(!g.sender_ids.contains(&grp_id.to_owned()), "{:?}", g.sender_ids);
        assert!(!g.sender_ids.contains(&"0".to_owned()), "{:?}", g.sender_ids);
        assert!(!g.sender_ids.contains(&"-1".to_owned()), "{:?}", g.sender_ids);
        assert!(!g.sender_hints.iter().any(|h| h.sender_id == grp_id));

        let hint_b = g.sender_hints.iter().find(|h| h.sender_id == sender_b).unwrap();
        assert!(
            hint_b.global_ids.is_empty(),
            "raw.globalId không được lây sang người gửi chính: {:?}",
            hint_b.global_ids
        );
    }

    #[test]
    fn recent_group_senders_resolves_names_dedups_and_falls_back_to_ban() {
        let root = Fixture::new();
        let store = Store::open(&root.0, "100").unwrap();
        let id_map = crate::mobile::id_map::IdMapStore::open(&root.0);
        id_map
            .upsert_manual(
                crate::mobile::id_map::IdKind::User,
                "7000000000000000101",
                "301",
                None,
                100.0,
            )
            .unwrap();

        let book = ContactBook::default();
        book.update_contacts(&json!({
            "friends": {
                "rows": [
                    { "id": "301", "name": "Nguyễn An" },
                    { "id": "7000000000000000102", "name": "Trần Bình" }
                ]
            }
        }));

        let grp = "8000000000000000901";
        // Self-sent message using old 19-digit PC self UID must not count as non-self sender
        store
            .record(
                "group",
                grp,
                &json!({
                    "id": "m1",
                    "sender_id": "7000000000000000999",
                    "sender_name": "Chính Mình PC",
                    "is_self": true,
                    "direction": "out",
                    "text": "out",
                    "time": 500.0,
                    "reply_to": { "ownerId": "7000000000000000104", "owner_name": "Lê Dũng" }
                }),
            )
            .unwrap();
        // Sender 101 resolved via id_map -> 301 -> ContactBook ("Nguyễn An")
        store
            .record(
                "group",
                grp,
                &json!({"id": "m2", "sender_id": "7000000000000000101", "sender_name": "7000000000000000101", "text": "a", "time": 400.0}),
            )
            .unwrap();
        // Duplicate case-insensitive name from another sender ID
        store
            .record(
                "group",
                grp,
                &json!({"id": "m3", "sender_id": "7000000000000000105", "sender_name": "nguyễn an", "text": "b", "time": 350.0}),
            )
            .unwrap();
        // Sender 102 resolved directly via ContactBook ("Trần Bình")
        store
            .record(
                "group",
                grp,
                &json!({"id": "m4", "sender_id": "7000000000000000102", "text": "c", "time": 300.0}),
            )
            .unwrap();
        // Sender 103 resolved via raw_json fallback (raw.dName)
        store
            .record(
                "group",
                grp,
                &json!({"id": "m5", "sender_id": "7000000000000000103", "text": "d", "time": 200.0, "raw": {"dName": "Phạm Cường"}}),
            )
            .unwrap();

        let senders = store.recent_group_senders(grp, Some(&book), Some(&id_map), 3_usize);
        assert_eq!(senders, vec!["Nguyễn An", "Trần Bình", "Phạm Cường"]);

        // Verify pc_thread_evidence ignores self-sent PC sender_id while keeping reply_to hint
        let evs = store
            .pc_thread_evidence(|id| id.len() >= 18 && id.bytes().all(|b| b.is_ascii_digit()))
            .unwrap();
        let ev = evs.iter().find(|e| e.thread_id == grp).unwrap();
        assert!(!ev.sender_ids.contains(&"7000000000000000999".to_owned()));
        assert!(ev.sender_ids.contains(&"7000000000000000104".to_owned()));

        // Self-only group falls back to ["Bạn"]
        let self_grp = "8000000000000000902";
        store
            .record(
                "group",
                self_grp,
                &json!({
                    "id": "s1",
                    "sender_id": "7000000000000000999",
                    "direction": "out",
                    "text": "note",
                    "time": 100.0
                }),
            )
            .unwrap();
        let self_only = store.recent_group_senders(self_grp, Some(&book), Some(&id_map), 3_usize);
        assert_eq!(self_only, vec!["Bạn".to_owned()]);
    }

    #[test]
    fn pc_thread_evidence_extracts_numeric_global_msg_ids_for_group_and_user() {
        let root = Fixture::new();
        let store = Store::open(&root.0, "100").unwrap();
        let pc_user = "7000000000000000111";
        let pc_grp = "8000000000000000222";

        // User thread: global_msg_id, raw.msgId, non-numeric, "0", and cliMsgId-only
        store
            .record(
                "user",
                pc_user,
                &json!({
                    "id": "8500000000001",
                    "global_msg_id": "8500000000001",
                    "sender_id": pc_user,
                    "text": "u1",
                    "time": 100.0,
                    "raw": {"msgId": "8500000000001", "cliMsgId": "1700000000001"}
                }),
            )
            .unwrap();
        store
            .record(
                "user",
                pc_user,
                &json!({
                    "id": "8500000000002",
                    "sender_id": "100",
                    "is_self": true,
                    "text": "u2",
                    "time": 200.0,
                    "raw": {"msgId": 8500000000002_u64, "cliMsgId": 1700000000002_u64}
                }),
            )
            .unwrap();
        // cliMsgId-only message: msg_id == client_id must be ignored
        store
            .record(
                "user",
                pc_user,
                &json!({
                    "id": "1700000000003",
                    "client_id": "1700000000003",
                    "sender_id": "100",
                    "is_self": true,
                    "text": "u-cli-only",
                    "time": 300.0,
                    "raw": {"cliMsgId": "1700000000003"}
                }),
            )
            .unwrap();
        // Non-numeric and "0" IDs must be ignored
        store
            .record(
                "user",
                pc_user,
                &json!({
                    "id": "not-numeric-id",
                    "global_msg_id": "0",
                    "sender_id": pc_user,
                    "text": "u-bad",
                    "time": 400.0,
                    "raw": {"msgId": "abc", "globalMsgId": "0"}
                }),
            )
            .unwrap();

        // Group thread: raw.globalMsgId + global_msg_id + cliMsgID-only ignored
        store
            .record(
                "group",
                pc_grp,
                &json!({
                    "id": "8600000000001",
                    "sender_id": pc_user,
                    "text": "g1",
                    "time": 150.0,
                    "raw": {"globalMsgId": "8600000000001", "msgId": "8600000000002", "cliMsgID": "1700000000004"}
                }),
            )
            .unwrap();
        store
            .record(
                "group",
                pc_grp,
                &json!({
                    "id": "1700000000005",
                    "sender_id": pc_user,
                    "text": "g-cli-only",
                    "time": 250.0,
                    "raw": {"msgID": "1700000000005", "cliMsgID": "1700000000005"}
                }),
            )
            .unwrap();

        let evs = store
            .pc_thread_evidence(|id| id.len() >= 18 && id.bytes().all(|b| b.is_ascii_digit()))
            .unwrap();
        let u_ev = evs.iter().find(|e| e.kind == "user" && e.thread_id == pc_user).unwrap();
        assert_eq!(
            u_ev.msg_ids,
            vec!["8500000000002".to_owned(), "8500000000001".to_owned()]
        );
        assert!(!u_ev.msg_ids.contains(&"1700000000003".to_owned()));
        assert!(!u_ev.msg_ids.contains(&"0".to_owned()));
        assert!(!u_ev.msg_ids.contains(&"not-numeric-id".to_owned()));

        let g_ev = evs.iter().find(|e| e.kind == "group" && e.thread_id == pc_grp).unwrap();
        assert_eq!(
            g_ev.msg_ids,
            vec!["8600000000001".to_owned(), "8600000000002".to_owned()]
        );
        assert!(!g_ev.msg_ids.contains(&"1700000000005".to_owned()));
    }

    #[test]
    fn mobile_thread_msg_ids_extracts_mobile_threads_and_skips_pc_and_left_groups() {
        let root = Fixture::new();
        let store = Store::open(&root.0, "100").unwrap();
        let is_mobile = |id: &str| id.len() < 18 && id.bytes().all(|b| b.is_ascii_digit());

        store
            .record(
                "user",
                "301",
                &json!({
                    "id": "9100000000001",
                    "global_msg_id": "9100000000001",
                    "sender_id": "301",
                    "text": "m1",
                    "time": 100.0
                }),
            )
            .unwrap();
        store
            .record(
                "user",
                "301",
                &json!({
                    "id": "9100000000002",
                    "sender_id": "301",
                    "text": "m2",
                    "time": 200.0,
                    "raw": {"msgId": "9100000000002", "cliMsgId": "1700000000010"}
                }),
            )
            .unwrap();
        store
            .record(
                "group",
                "901",
                &json!({
                    "id": "9200000000001",
                    "sender_id": "301",
                    "text": "g1",
                    "time": 300.0,
                    "raw": {"globalMsgId": "9200000000001"}
                }),
            )
            .unwrap();
        // Left group must be skipped
        store
            .record(
                "group",
                "902",
                &json!({
                    "id": "9200000000002",
                    "sender_id": "301",
                    "text": "g-left",
                    "time": 300.0
                }),
            )
            .unwrap();
        store.mark_group_left("902").unwrap();
        // PC thread ID must be skipped
        store
            .record(
                "group",
                "8000000000000000903",
                &json!({
                    "id": "9300000000001",
                    "sender_id": "7000000000000000301",
                    "text": "pc",
                    "time": 300.0
                }),
            )
            .unwrap();

        assert!(store.mobile_thread_msg_ids(is_mobile, 0).unwrap().is_empty());

        let map = store.mobile_thread_msg_ids(is_mobile, 10).unwrap();
        assert_eq!(map.len(), 2);
        assert_eq!(
            map.get(&("user".to_owned(), "301".to_owned())),
            Some(&vec!["9100000000002".to_owned(), "9100000000001".to_owned()])
        );
        assert_eq!(
            map.get(&("group".to_owned(), "901".to_owned())),
            Some(&vec!["9200000000001".to_owned()])
        );
        assert!(!map.contains_key(&("group".to_owned(), "902".to_owned())));
        assert!(!map.contains_key(&("group".to_owned(), "8000000000000000903".to_owned())));
    }

    #[test]
    fn recent_group_senders_resolves_names_when_contact_book_uses_canonical_pc_ids() {
        let root = Fixture::new();
        let store = Store::open(&root.0, "100").unwrap();
        let id_map = crate::mobile::id_map::IdMapStore::open(&root.0);
        let pc_sender = "7000000000000000401";
        let mobile_sender = "401";
        id_map
            .upsert_manual(
                crate::mobile::id_map::IdKind::User,
                pc_sender,
                mobile_sender,
                None,
                100.0,
            )
            .unwrap();

        let book = ContactBook::default();
        book.update_contacts(&json!({
            "friends": {
                "rows": [
                    { "id": pc_sender, "name": "Đặng Minh" }
                ]
            }
        }));

        let grp = "8000000000000000950";
        store
            .record(
                "group",
                grp,
                &json!({
                    "id": "m-canon-1",
                    "sender_id": mobile_sender,
                    "sender_name": mobile_sender,
                    "text": "hello",
                    "time": 100.0
                }),
            )
            .unwrap();

        let senders = store.recent_group_senders(grp, Some(&book), Some(&id_map), 5_usize);
        assert_eq!(senders, vec!["Đặng Minh".to_owned()]);
    }

    #[test]
    fn zalo_ttl_expiration_helper_handles_units_variants_and_exclusions() {
        let now = 1_700_000_100.0;
        assert!(!is_zalo_ttl_expired(&json!({"ttl": 1000, "time": 100.0}), 0.0));
        assert!(!is_zalo_ttl_expired(&json!({"ttl": 1000, "time": 100.0}), -5.0));
        assert!(!is_zalo_ttl_expired(&json!({"ttl": 1000, "time": 100.0}), f64::NAN));
        assert!(!is_zalo_ttl_expired(&json!({"ttl": 1000, "time": 100.0}), f64::INFINITY));

        // APK `pzk.java:168`, `ry3.java:8793-8795`, `be7.java:116-230`: SQL xoá hết hạn không loại trừ `MsgType`.
        assert!(is_zalo_ttl_expired(&json!({"kind": "system", "ttl": 1000, "time": 100.0}), now));
        // APK `g8n.java:158-179`, `ny3.java:32`: thông báo đặt/tắt tự xoá KHÔNG hết hạn dù `raw.ttl > 0`.
        assert!(!is_zalo_ttl_expired(&json!({
            "kind": "system",
            "auto_delete_notice": {"ttl_ms": 86_400_000},
            "raw": {"ttl": 1000},
            "time": 100.0
        }), now));
        assert!(!is_zalo_ttl_expired(&json!({
            "kind": "system",
            "system_event": {
                "ttl_ms": 0,
                "action": {"type": "open_ttl_settings"}
            },
            "raw": {"ttl": 1000},
            "time": 100.0
        }), now));
        assert!(!is_zalo_ttl_expired(&json!({"recalled": true, "ttl": 1000, "time": 100.0}), now));
        assert!(!is_zalo_ttl_expired(&json!({"ttl": 0, "time": 100.0}), now));
        assert!(!is_zalo_ttl_expired(&json!({"ttl": -10, "time": 100.0}), now));
        assert!(!is_zalo_ttl_expired(&json!({"time": 100.0}), now));

        assert!(is_zalo_ttl_expired(&json!({"ttl": 10_000, "time": now - 10.0}), now));
        assert!(!is_zalo_ttl_expired(&json!({"ttl": 10_001, "time": now - 10.0}), now));
        assert!(is_zalo_ttl_expired(&json!({"raw": {"ttl": "5000", "ts": ((now - 6.0) * 1000.0) as i64}}), now));
        assert!(is_zalo_ttl_expired(&json!({"raw": {"msgTtl": 5000, "createdAt": now - 6.0}}), now));
        assert!(!is_zalo_ttl_expired(&json!({"raw": {"msgTtl": 60_000, "sentAt": ((now - 5.0) * 1000.0) as i64}}), now));
    }

    #[test]
    fn zalo_ttl_expired_messages_are_hidden_by_default_and_preserved_in_db_across_all_store_reads() {
        let root = Fixture::new();
        let store = Store::open(&root.0, "fake-own").unwrap();
        let now = auth::now();

        store.record("user", "peer-mixed", &json!({
            "id": "m-keep-old",
            "sender_id": "fake-own",
            "sender_name": "Tôi",
            "text": "bình thường cũ",
            "time": now - 3600.0,
            "is_self": true,
            "raw": {"msgId": "m-keep-old"}
        })).unwrap();
        store.record("user", "peer-mixed", &json!({
            "id": "m-exp-ttl",
            "sender_id": "peer-mixed",
            "sender_name": "Bạn A",
            "text": "tự huỷ mật",
            "time": now - 120.0,
            "kind": "file",
            "is_self": false,
            "ttl": 30_000,
            "file_name": "secret.pdf",
            "file_url": "https://cdn.example/secret.pdf",
            "raw": {"msgId": "m-exp-ttl", "ttl": 30_000, "msgType": "share.file"}
        })).unwrap();
        store.record("user", "peer-mixed", &json!({
            "id": "m-active-ttl",
            "sender_id": "peer-mixed",
            "sender_name": "Bạn A",
            "text": "đang đếm ngược",
            "time": now - 10.0,
            "is_self": false,
            "ttl": 600_000,
            "raw": {"msgId": "m-active-ttl", "ttl": 600_000}
        })).unwrap();
        store.record("user", "peer-mixed", &json!({
            "id": "m-exp-latest",
            "sender_id": "peer-mixed",
            "sender_name": "Bạn A",
            "text": "tự huỷ mới nhất",
            "time": now - 5.0,
            "is_self": false,
            "raw": {"msgId": "m-exp-latest", "msgTtl": 1_000, "ts": ((now - 5.0) * 1000.0) as i64}
        })).unwrap();

        store.record("user", "peer-all-exp", &json!({
            "id": "m-only-exp",
            "sender_id": "peer-all-exp",
            "sender_name": "Bạn B",
            "text": "chỉ có tin tự huỷ",
            "time": now - 60.0,
            "is_self": false,
            "ttl": 10_000,
            "raw": {"msgId": "m-only-exp", "ttl": 10_000}
        })).unwrap();

        store.record("group", "grp-ttl", &json!({
            "id": "g-exp",
            "sender_id": "member-1",
            "sender_name": "Thành viên 1",
            "text": "nhóm tự huỷ",
            "time": now - 60.0,
            "is_self": false,
            "ttl": 15_000,
            "raw": {"msgId": "g-exp", "ttl": 15_000}
        })).unwrap();
        store.record("group", "grp-ttl", &json!({
            "id": "g-keep",
            "sender_id": "member-2",
            "sender_name": "Thành viên 2",
            "text": "nhóm bình thường",
            "time": now - 30.0,
            "is_self": false,
            "raw": {"msgId": "g-keep"}
        })).unwrap();

        let db_before = snapshot_messages(&store);

        let (hist, more) = store.history("user", "peer-mixed", 10, 0, None).unwrap();
        assert!(!more);
        let hist_ids: Vec<&str> = hist.iter().map(|m| m["id"].as_str().unwrap()).collect();
        assert_eq!(hist_ids, vec!["m-keep-old", "m-active-ttl"]);

        let (p1, p1_more) = store.history("user", "peer-mixed", 1, 0, None).unwrap();
        assert!(p1_more);
        assert_eq!(p1[0]["id"], "m-active-ttl");
        let (p2, p2_more) = store.history("user", "peer-mixed", 1, 1, None).unwrap();
        assert!(!p2_more);
        assert_eq!(p2[0]["id"], "m-keep-old");
        let (p0, p0_more) = store.history("user", "peer-mixed", 0, 0, None).unwrap();
        assert!(p0.is_empty());
        assert!(p0_more);

        let (hist_all, _) = store.history_with_options("user", "peer-mixed", 10, 0, None, true).unwrap();
        assert_eq!(hist_all.len(), 4);
        assert_eq!(hist_all[0].get("expired"), None);
        assert_eq!(hist_all[1]["expired"], true);
        assert_eq!(hist_all[2].get("expired"), None);
        assert_eq!(hist_all[3]["expired"], true);

        assert_eq!(store.history("user", "peer-all-exp", 10, 0, None).unwrap().0.len(), 0);
        let (all_exp_inc, _) = store.history_with_options("user", "peer-all-exp", 10, 0, None, true).unwrap();
        assert_eq!(all_exp_inc.len(), 1);
        assert_eq!(all_exp_inc[0]["expired"], true);

        let aliases = vec!["peer-mixed".to_owned(), "peer-all-exp".to_owned()];
        let (many_def, _) = store.history_many("user", &aliases, 10, 0, None).unwrap();
        assert_eq!(many_def.iter().map(|m| m["id"].as_str().unwrap()).collect::<Vec<_>>(), vec!["m-keep-old", "m-active-ttl"]);
        let (many_inc, _) = store.history_many_with_options("user", &aliases, 10, 0, None, true).unwrap();
        assert_eq!(many_inc.len(), 5);
        assert_eq!(many_inc.iter().filter(|m| m["expired"] == true).count(), 3);

        let threads_def = store.threads().unwrap();
        assert!(!threads_def.iter().any(|t| t["thread_id"] == "peer-all-exp"));
        let mixed_row = threads_def.iter().find(|t| t["thread_id"] == "peer-mixed").unwrap();
        assert_eq!(mixed_row["count"], 2);
        assert_eq!(mixed_row["incoming_count"], 1);
        assert_eq!(mixed_row["unread"], 1);
        assert_eq!(mixed_row["last_text"], "đang đếm ngược");
        assert!(mixed_row.get("last_expired").is_none());
        let grp_row = threads_def.iter().find(|t| t["thread_id"] == "grp-ttl").unwrap();
        assert_eq!(grp_row["count"], 1);
        assert_eq!(grp_row["unread"], 1);

        let threads_inc = store.threads_with_options(true).unwrap();
        let all_exp_row = threads_inc.iter().find(|t| t["thread_id"] == "peer-all-exp").unwrap();
        assert_eq!(all_exp_row["last_expired"], true);
        let mixed_inc_row = threads_inc.iter().find(|t| t["thread_id"] == "peer-mixed").unwrap();
        assert_eq!(mixed_inc_row["count"], 4);
        assert_eq!(mixed_inc_row["last_text"], "tự huỷ mới nhất");
        assert_eq!(mixed_inc_row["last_expired"], true);

        assert_eq!(store.unread_total().unwrap(), 2);
        let unread_threads = store.unread_threads().unwrap();
        assert!(!unread_threads.iter().any(|(_, tid)| tid == "peer-all-exp"));
        assert_eq!(unread_threads.len(), 2);

        let (s_def, total_def, _) = store.search_history("tự huỷ", None, None, 10, 0).unwrap();
        assert_eq!(total_def, 0);
        assert!(s_def.is_empty());
        let (s_inc, total_inc, _) = store.search_history_with_options("tự huỷ", None, None, 10, 0, true).unwrap();
        assert_eq!(total_inc, 4);
        assert_eq!(s_inc.len(), 4);
        assert!(s_inc.iter().all(|m| m["expired"] == true));

        let (exp_def, _) = store.export_messages("user", "peer-mixed", None, None, 100).unwrap();
        assert_eq!(exp_def.len(), 2);
        let (exp_inc, _) = store.export_messages_with_options("user", "peer-mixed", None, None, 100, true).unwrap();
        assert_eq!(exp_inc.len(), 4);
        assert_eq!(exp_inc.iter().filter(|m| m["expired"] == true).count(), 2);

        assert!(store.m7_attachments("user", "peer-mixed").unwrap().is_empty());
        let att_inc = store.m7_attachments_with_options("user", "peer-mixed", true).unwrap();
        assert_eq!(att_inc.len(), 1);
        assert_eq!(att_inc[0].1["expired"], true);
        assert!(store.m7_attachment("user", "peer-mixed", "m-exp-ttl").unwrap().is_some());

        let notif_cands = store.scan_recent_notification_candidates(50).unwrap();
        let notif_ids: Vec<&str> = notif_cands.iter().map(|(_, _, _, m)| m["id"].as_str().unwrap()).collect();
        assert!(notif_ids.contains(&"m-active-ttl"));
        assert!(notif_ids.contains(&"g-keep"));
        assert!(!notif_ids.contains(&"m-exp-ttl"));
        assert!(!notif_ids.contains(&"m-exp-latest"));
        assert!(!notif_ids.contains(&"m-only-exp"));
        assert!(!notif_ids.contains(&"g-exp"));

        assert!(!store.mark_read("user", "peer-all-exp").unwrap());
        assert!(store.mark_read("user", "peer-mixed").unwrap());
        assert!(!store.mark_read("user", "peer-mixed").unwrap());
        assert_eq!(store.unread_total().unwrap(), 1);

        assert_eq!(snapshot_messages(&store), db_before);
    }

    #[test]
    fn merge_duplicate_message_upgrades_unknown_to_link_list_and_thread_is_oa_detects_chat_list_action() {
        let mut old_unknown = json!({
            "id": "oa-dup-1",
            "kind": "unknown",
            "text": "",
            "raw": {
                "msgId": "oa-dup-1",
                "msgType": "chat.list.action",
                "content": {}
            }
        });
        let incoming_link_list = json!({
            "id": "oa-dup-1",
            "kind": "link_list",
            "text": "Tin nổi bật",
            "account_kind": "oa",
            "is_oa": true,
            "verified": true,
            "items": [
                {
                    "role": "header",
                    "title": "Tin nổi bật",
                    "description": "Tóm tắt",
                    "href": "https://zalo.me/v/video/1",
                    "thumb": "https://zchannel-photo-resize.zadn.vn/1.jpg"
                },
                {
                    "role": "child",
                    "title": "Tin phụ",
                    "description": "",
                    "href": "https://zalo.me/v/video/2",
                    "thumb": "https://zchannel-photo-resize.zadn.vn/2.jpg"
                }
            ],
            "raw": {
                "msgId": "oa-dup-1",
                "msgType": "chat.list.action",
                "content": []
            }
        });

        assert!(merge_duplicate_message(&mut old_unknown, &incoming_link_list));
        assert_eq!(old_unknown["kind"], "link_list");
        assert_eq!(old_unknown["text"], "Tin nổi bật");
        assert_eq!(old_unknown["items"].as_array().unwrap().len(), 2);
        assert_eq!(old_unknown["is_oa"], true);
        assert_eq!(old_unknown["account_kind"], "oa");
        assert_eq!(old_unknown["verified"], true);

        let root = Fixture::new();
        let store = Store::open(&root.0, "fake-own").unwrap();
        store
            .record(
                "user",
                "376669503",
                &json!({
                    "id": "oa-thread-1",
                    "sender_id": "376669503",
                    "kind": "unknown",
                    "text": "",
                    "time": 1_700_000_500_i64,
                    "raw": {
                        "msgId": "oa-thread-1",
                        "uidFrom": "376669503",
                        "idTo": "fake-own",
                        "msgType": "chat.list.action",
                        "content": {}
                    }
                }),
            )
            .unwrap();
        assert!(store.thread_is_oa_or_bot("user", "376669503").unwrap());
        assert!(!store.thread_is_oa_or_bot("group", "376669503").unwrap());

        store
            .record(
                "user",
                "376669503",
                &json!({
                    "id": "oa-self-reply-1",
                    "sender_id": "fake-own",
                    "is_self": true,
                    "kind": "text",
                    "text": "Cảm ơn shop",
                    "time": 1_700_000_600_i64,
                    "raw": {
                        "msgId": "oa-self-reply-1",
                        "uidFrom": "fake-own",
                        "idTo": "376669503",
                        "msgType": "webchat",
                        "content": "Cảm ơn shop"
                    }
                }),
            )
            .unwrap();
        let threads = store.threads().unwrap();
        let oa_thread = threads
            .iter()
            .find(|t| t["thread_type"] == "user" && t["thread_id"] == "376669503")
            .unwrap();
        assert_eq!(oa_thread["last_out"], true);
        assert_eq!(oa_thread["is_oa"], true);
    }

    #[test]
    fn merge_duplicate_message_replaces_json_array_text_on_link_list_upgrade() {
        let json_array_text = json!([{
            "type": "l.a.header.only",
            "title": "Tin nổi bật"
        }])
        .to_string();
        let incoming_link_list = json!({
            "id": "oa-dup-json-1",
            "sender_id": "376669503",
            "kind": "link_list",
            "text": "Tin nổi bật",
            "time": 1_700_000_500_i64,
            "account_kind": "oa",
            "is_oa": true,
            "verified": true,
            "items": [
                {
                    "role": "header",
                    "title": "Tin nổi bật",
                    "description": "Tóm tắt",
                    "href": "https://zalo.me/v/video/1",
                    "thumb": "https://zchannel-photo-resize.zadn.vn/1.jpg"
                },
                {
                    "role": "child",
                    "title": "Tin phụ",
                    "description": "",
                    "href": "https://zalo.me/v/video/2",
                    "thumb": "https://zchannel-photo-resize.zadn.vn/2.jpg"
                }
            ],
            "raw": {
                "msgId": "oa-dup-json-1",
                "uidFrom": "376669503",
                "idTo": "fake-own",
                "msgType": "chat.list.action",
                "content": []
            }
        });

        for old_kind in ["unknown", "text"] {
            let mut old_msg = json!({
                "id": "oa-dup-json-1",
                "sender_id": "376669503",
                "kind": old_kind,
                "text": json_array_text,
                "time": 1_700_000_500_i64,
                "raw": {
                    "msgId": "oa-dup-json-1",
                    "uidFrom": "376669503",
                    "idTo": "fake-own",
                    "msgType": "chat.list.action",
                    "content": json_array_text
                }
            });
            assert!(merge_duplicate_message(&mut old_msg, &incoming_link_list));
            assert_eq!(old_msg["kind"], "link_list");
            assert_eq!(old_msg["text"], "Tin nổi bật");
            assert_eq!(old_msg["items"].as_array().unwrap().len(), 2);
        }

        let root = Fixture::new();
        let store = Store::open(&root.0, "fake-own").unwrap();
        let old_stored = json!({
            "id": "oa-dup-json-1",
            "sender_id": "376669503",
            "kind": "unknown",
            "text": json_array_text,
            "time": 1_700_000_500_i64,
            "raw": {
                "msgId": "oa-dup-json-1",
                "uidFrom": "376669503",
                "idTo": "fake-own",
                "msgType": "chat.list.action",
                "content": json_array_text
            }
        });
        assert!(store.record("user", "376669503", &old_stored).unwrap());
        assert!(!store.record("user", "376669503", &incoming_link_list).unwrap());

        let (hist, _) = store.history("user", "376669503", 10_usize, 0_usize, None).unwrap();
        assert_eq!(hist.len(), 1);
        assert_eq!(hist[0]["kind"], "link_list");
        assert_eq!(hist[0]["text"], "Tin nổi bật");
        assert!(!hist[0]["text"].as_str().unwrap().starts_with('['));

        let threads = store.threads().unwrap();
        let oa_thread = threads
            .iter()
            .find(|t| t["thread_type"] == "user" && t["thread_id"] == "376669503")
            .unwrap();
        assert_eq!(oa_thread["last_text"], "Tin nổi bật");
        assert!(!oa_thread["last_text"].as_str().unwrap().starts_with('['));
    }

    #[test]
    fn record_merges_group_event_update_mems_into_existing_empty_content_row() {
        let root = Fixture::new();
        let store = Store::open(&root.0, "7000000000000000999").unwrap();

        let initial = json!({
            "id": "9001",
            "sender_id": "7000000000000000699",
            "sender_name": "",
            "kind": "system",
            "text": "Trần Minh đã bổ nhiệm phó nhóm",
            "time": 1_734_194_000.0,
            "is_self": false,
            "system_event": {
                "icon": "key",
                "actor_id": "7000000000000000699",
                "target_ids": [],
                "highlights": []
            },
            "raw": {
                "msgId": "9001",
                "uidFrom": "7000000000000000699",
                "idTo": "3133000000000001234",
                "ts": 1_734_194_000_000_i64,
                "msgType": "group.add.admin",
                "content": {},
                "dName": ""
            }
        });
        assert!(store.record("group", "3133000000000001234", &initial).unwrap());

        let duplicate = json!({
            "id": "9001",
            "sender_id": "7000000000000000699",
            "sender_name": "",
            "kind": "system",
            "text": "Trần Minh đã bổ nhiệm bạn làm phó nhóm",
            "time": 1_734_194_000.0,
            "is_self": false,
            "system_event": {
                "icon": "key",
                "actor_id": "7000000000000000699",
                "target_ids": ["7000000000000000999"],
                "highlights": []
            },
            "raw": {
                "msgId": "9001",
                "uidFrom": "7000000000000000699",
                "idTo": "3133000000000001234",
                "ts": 1_734_194_000_000_i64,
                "msgType": "group.add.admin",
                "content": {
                    "updateMems": [{"id": "7000000000000000999"}]
                },
                "dName": ""
            }
        });
        assert!(!store.record("group", "3133000000000001234", &duplicate).unwrap());

        let (hist, _) = store.history("group", "3133000000000001234", 10_usize, 0_usize, None).unwrap();
        assert_eq!(hist.len(), 1_usize);
        assert_eq!(
            hist[0]["raw"]["content"]["updateMems"],
            json!([{"id": "7000000000000000999"}])
        );
        assert_eq!(
            hist[0]["system_event"]["target_ids"],
            json!(["7000000000000000999"])
        );
        assert_eq!(hist[0]["text"], "Trần Minh đã bổ nhiệm bạn làm phó nhóm");

        // Also verify empty [] / {} replacement in raw.content and bidirectional actor_id / target_ids preservation.
        let mut old_empty_arr = json!({
            "id": "9002",
            "sender_id": "7000000000000000699",
            "sender_name": "",
            "kind": "system",
            "text": "Trần Minh đã bổ nhiệm phó nhóm",
            "time": 1_734_194_001.0,
            "system_event": {
                "icon": "key",
                "actor_id": "7000000000000000699",
                "target_ids": []
            },
            "raw": {
                "msgId": "9002",
                "msgType": "group.add.admin",
                "content": { "updateMems": [], "extraInfo": {} }
            }
        });
        let incoming_targets_missing_actor = json!({
            "id": "9002",
            "kind": "system",
            "text": "Bạn đã trở thành phó nhóm",
            "system_event": {
                "icon": "key",
                "actor_id": null,
                "target_ids": ["7000000000000000999"]
            },
            "raw": {
                "msgId": "9002",
                "msgType": "group.add.admin",
                "content": {
                    "updateMems": [{"id": "7000000000000000999"}],
                    "extraInfo": {"source": "sync"}
                }
            }
        });
        assert!(merge_duplicate_message(&mut old_empty_arr, &incoming_targets_missing_actor));
        assert_eq!(
            old_empty_arr["raw"]["content"]["updateMems"],
            json!([{"id": "7000000000000000999"}])
        );
        assert_eq!(
            old_empty_arr["raw"]["content"]["extraInfo"],
            json!({"source": "sync"})
        );
        assert_eq!(old_empty_arr["system_event"]["actor_id"], "7000000000000000699");
        assert_eq!(
            old_empty_arr["system_event"]["target_ids"],
            json!(["7000000000000000999"])
        );

        let mut old_targets_missing_actor = json!({
            "id": "9003",
            "kind": "system",
            "text": "Bạn đã trở thành phó nhóm",
            "system_event": {
                "icon": "key",
                "actor_id": null,
                "target_ids": ["7000000000000000999"]
            },
            "raw": { "msgId": "9003", "msgType": "group.add.admin", "content": {} }
        });
        let incoming_actor_empty_targets = json!({
            "id": "9003",
            "kind": "system",
            "text": "Trần Minh đã bổ nhiệm bạn làm phó nhóm",
            "system_event": {
                "icon": "key",
                "actor_id": "7000000000000000699",
                "target_ids": []
            },
            "raw": { "msgId": "9003", "msgType": "group.add.admin", "content": {} }
        });
        assert!(merge_duplicate_message(&mut old_targets_missing_actor, &incoming_actor_empty_targets));
        assert_eq!(
            old_targets_missing_actor["system_event"]["actor_id"],
            "7000000000000000699"
        );
        assert_eq!(
            old_targets_missing_actor["system_event"]["target_ids"],
            json!(["7000000000000000999"])
        );
    }

    #[test]
    fn record_with_outcome_preserves_incoming_full_system_event_text_and_highlights_without_contacts() {
        let root = Fixture::new();
        let store = Store::open(&root.0, "7000000000000000999").unwrap();

        let initial = json!({
            "id": "9015",
            "sender_id": "7000000000000000699",
            "sender_name": "",
            "kind": "system",
            "text": "Trần Minh đã bổ nhiệm phó nhóm",
            "time": 1_734_194_000.0,
            "is_self": false,
            "system_event": {
                "icon": "key",
                "actor_id": "7000000000000000699",
                "target_ids": [],
                "highlights": [
                    { "text": "Trần Minh", "uid": "7000000000000000699", "bold": true }
                ]
            },
            "raw": {
                "msgId": "9015",
                "uidFrom": "7000000000000000699",
                "idTo": "3133000000000001234",
                "ts": 1_734_194_000_000_i64,
                "msgType": "group.add.admin",
                "content": {},
                "dName": ""
            }
        });
        assert!(store.record("group", "3133000000000001234", &initial).unwrap());

        let expected_highlights = json!([
            { "text": "Trần Minh", "uid": "7000000000000000699", "bold": true },
            { "text": "bạn", "uid": "7000000000000000999", "bold": false }
        ]);
        let synced = json!({
            "id": "9015",
            "sender_id": "7000000000000000699",
            "sender_name": "",
            "kind": "system",
            "text": "Trần Minh đã bổ nhiệm bạn làm phó nhóm",
            "time": 1_734_194_000.0,
            "is_self": false,
            "system_event": {
                "icon": "key",
                "actor_id": "7000000000000000699",
                "target_ids": ["7000000000000000999"],
                "highlights": expected_highlights
            },
            "raw": {
                "msgId": "9015",
                "uidFrom": "7000000000000000699",
                "idTo": "3133000000000001234",
                "ts": 1_734_194_000_000_i64,
                "msgType": "group.add.admin",
                "content": {
                    "updateMems": [{ "id": "7000000000000000999" }]
                },
                "dName": ""
            }
        });
        let outcome = store
            .record_with_outcome("group", "3133000000000001234", &synced)
            .unwrap();
        let RecordOutcome::Enriched(ev) = outcome else {
            panic!("expected Enriched outcome, got {outcome:?}");
        };
        assert_eq!(ev["text"], "Trần Minh đã bổ nhiệm bạn làm phó nhóm");
        assert_eq!(ev["system_event"]["actor_id"], "7000000000000000699");
        assert_eq!(
            ev["system_event"]["target_ids"],
            json!(["7000000000000000999"])
        );
        assert_eq!(ev["system_event"]["highlights"], expected_highlights);

        let (hist, _) = store
            .history("group", "3133000000000001234", 10_usize, 0_usize, None)
            .unwrap();
        assert_eq!(hist.len(), 1_usize);
        assert_eq!(hist[0]["text"], "Trần Minh đã bổ nhiệm bạn làm phó nhóm");
        assert_eq!(hist[0]["system_event"]["actor_id"], "7000000000000000699");
        assert_eq!(
            hist[0]["system_event"]["target_ids"],
            json!(["7000000000000000999"])
        );
        assert_eq!(hist[0]["system_event"]["highlights"], expected_highlights);
    }

    #[test]
    fn merge_recursively_combines_nested_raw_text_data_and_survives_reopen() {
        let root = Fixture::new();
        let make_book = || {
            let id_map = Arc::new(crate::mobile::id_map::IdMapStore::open(&root.0));
            id_map
                .upsert_manual(
                    crate::mobile::id_map::IdKind::Group,
                    "3133000000000001234",
                    "900008001",
                    None,
                    1.0,
                )
                .unwrap();
            id_map
                .upsert_manual(
                    crate::mobile::id_map::IdKind::User,
                    "7000000000000000699",
                    "699000111",
                    None,
                    1.0,
                )
                .unwrap();
            let book = Arc::new(ContactBook::default());
            book.set_id_map(id_map);
            book.update_contacts(&json!({
                "friends": { "rows": [{ "id": "7000000000000000699", "name": "Trần Minh" }] },
                "groups": { "rows": [] }
            }));
            book
        };

        {
            let store = Store::open(&root.0, "7000000000000000999").unwrap();
            store.set_contacts(make_book());

            let initial = json!({
                "id": "9020",
                "sender_id": "900008001",
                "sender_name": "",
                "kind": "system",
                "text": "Đã bổ nhiệm phó nhóm",
                "time": 1_734_194_000.0,
                "is_self": false,
                "system_event": {
                    "icon": "key",
                    "actor_id": null,
                    "target_ids": [],
                    "highlights": []
                },
                "raw": {
                    "msgId": "9020",
                    "uidFrom": "900008001",
                    "idTo": "3133000000000001234",
                    "ts": 1_734_194_000_000_i64,
                    "msgType": "group.add.admin",
                    "content": {},
                    "text": {
                        "type": "group.add.admin",
                        "data": { "senderId": "699000111" }
                    },
                    "dName": ""
                }
            });
            assert!(store.record("group", "3133000000000001234", &initial).unwrap());

            let synced = json!({
                "id": "9020",
                "sender_id": "",
                "sender_name": "",
                "kind": "system",
                "text": "Bạn đã trở thành phó nhóm",
                "time": 1_734_194_000.0,
                "is_self": false,
                "system_event": {
                    "icon": "key",
                    "actor_id": null,
                    "target_ids": ["7000000000000000999"],
                    "highlights": []
                },
                "raw": {
                    "msgId": "9020",
                    "uidFrom": "",
                    "idTo": "3133000000000001234",
                    "ts": 1_734_194_000_000_i64,
                    "msgType": "group.add.admin",
                    "content": {},
                    "text": {
                        "type": "group.add.admin",
                        "data": { "updateMems": [{ "id": "699000999" }] }
                    },
                    "dName": ""
                }
            });
            let outcome = store
                .record_with_outcome("group", "3133000000000001234", &synced)
                .unwrap();
            let RecordOutcome::Enriched(merged) = outcome else {
                panic!("expected Enriched outcome, got {outcome:?}");
            };
            assert_eq!(merged["raw"]["text"]["data"]["senderId"], "699000111");
            assert_eq!(
                merged["raw"]["text"]["data"]["updateMems"],
                json!([{ "id": "699000999" }])
            );
        }

        let reopened = Store::open(&root.0, "7000000000000000999").unwrap();
        reopened.set_contacts(make_book());
        let (hist, _) = reopened
            .history("group", "3133000000000001234", 10_usize, 0_usize, None)
            .unwrap();
        assert_eq!(hist.len(), 1_usize);
        assert_eq!(hist[0]["raw"]["text"]["data"]["senderId"], "699000111");
        assert_eq!(
            hist[0]["raw"]["text"]["data"]["updateMems"],
            json!([{ "id": "699000999" }])
        );

        let mut old_str = json!({
            "id": "9021",
            "kind": "system",
            "text": "Đã bổ nhiệm phó nhóm",
            "system_event": { "icon": "key", "actor_id": null, "target_ids": [] },
            "raw": {
                "msgId": "9021",
                "msgType": "group.add.admin",
                "content": {},
                "text": "{\"type\":\"group.add.admin\",\"data\":{\"senderId\":\"699000111\"}}"
            }
        });
        let new_str = json!({
            "id": "9021",
            "kind": "system",
            "text": "Bạn đã trở thành phó nhóm",
            "system_event": { "icon": "key", "actor_id": null, "target_ids": ["7000000000000000999"] },
            "raw": {
                "msgId": "9021",
                "msgType": "group.add.admin",
                "content": {},
                "text": "{\"type\":\"group.add.admin\",\"data\":{\"updateMems\":[{\"id\":\"699000999\"}]}}"
            }
        });
        assert!(merge_duplicate_message(&mut old_str, &new_str));
        let parsed: Value = serde_json::from_str(old_str["raw"]["text"].as_str().unwrap()).unwrap();
        assert_eq!(parsed["data"]["senderId"], "699000111");
        assert_eq!(
            parsed["data"]["updateMems"],
            json!([{ "id": "699000999" }])
        );
    }

    #[test]
    fn threads_resolves_mobile_uid_actor_in_group_system_last_text_via_id_map() {
        let root = Fixture::new();
        let store = Store::open(&root.0, "7000000000000000999").unwrap();
        let id_map = Arc::new(crate::mobile::id_map::IdMapStore::open(&root.0));
        id_map
            .upsert_manual(
                crate::mobile::id_map::IdKind::User,
                "7000000000000000699",
                "699000111",
                None,
                1.0,
            )
            .unwrap();
        let book = Arc::new(ContactBook::default());
        book.set_id_map(id_map);
        book.update_contacts(&json!({
            "friends": { "rows": [{ "id": "7000000000000000699", "name": "Trần Minh" }] },
            "groups": { "rows": [] }
        }));
        store.set_contacts(book);

        assert!(
            store
                .record(
                    "group",
                    "3133000000000001234",
                    &json!({
                        "id": "9004",
                        "sender_id": "699000111",
                        "sender_name": "",
                        "kind": "system",
                        "text": "Đã bổ nhiệm phó nhóm",
                        "time": 1_734_194_000.0,
                        "is_self": false,
                        "system_event": {
                            "icon": "key",
                            "actor_id": "699000111",
                            "target_ids": [],
                            "highlights": []
                        },
                        "raw": {
                            "msgId": "9004",
                            "uidFrom": "699000111",
                            "idTo": "3133000000000001234",
                            "ts": 1_734_194_000_000_i64,
                            "msgType": "group.add.admin",
                            "content": {},
                            "dName": ""
                        }
                    }),
                )
                .unwrap()
        );

        let threads = store.threads().unwrap();
        let grp = threads
            .iter()
            .find(|t| t["thread_type"] == "group" && t["thread_id"] == "3133000000000001234")
            .unwrap();
        assert_eq!(grp["last_text"], "Trần Minh đã bổ nhiệm phó nhóm");
        assert_eq!(grp["last_sender_name"], "");
    }

    #[test]
    fn zalo_ttl_expired_policy_persists_per_account_and_purges_only_expired_zalo_ttl_in_batches() {
        let root1 = Fixture::new();
        let root2 = Fixture::new();
        let store1 = Store::open(&root1.0, "fake-own").unwrap();
        let store2 = Store::open(&root2.0, "other-own").unwrap();
        let now: f64 = 1_700_000_500.0;

        assert_eq!(store1.zalo_ttl_expired_policy(), ZaloTtlExpiredPolicy::Keep);
        assert_eq!(Store::zalo_ttl_expired_policy_in(&root1.0), ZaloTtlExpiredPolicy::Keep);
        assert_eq!(ZaloTtlExpiredPolicy::parse("keep"), Some(ZaloTtlExpiredPolicy::Keep));
        assert_eq!(ZaloTtlExpiredPolicy::parse("DELETE"), Some(ZaloTtlExpiredPolicy::Delete));
        assert_eq!(ZaloTtlExpiredPolicy::parse("other"), None);

        let inbox1 = crate::zalo::file_inbox::FileInbox::new(
            &root1.0,
            "fake-own",
            crate::zalo::http::ZaloEndpoints::loopback("127.0.0.1:9".parse().unwrap()),
            "zpw_sek=fake-cookie",
            "fake-agent",
            Arc::new(std::sync::atomic::AtomicBool::new(true)),
        );
        let dl_dir1 = root1.0.join(format!("m7-downloads-{}", auth::digest("fake-own")));
        let dl_dir2 = root2.0.join(format!("m7-downloads-{}", auth::digest("other-own")));
        fs::create_dir_all(&dl_dir1).unwrap();
        fs::create_dir_all(&dl_dir2).unwrap();

        // 1) 3 expired Zalo TTL messages (2 attachments + 1 text) => 2 batches when batch_size = 2.
        store1.record("user", "peer-1", &json!({
            "id": "exp-att-save",
            "sender_id": "peer-1",
            "text": "tệp hết hạn 1",
            "kind": "file",
            "file_name": "a.txt",
            "time": now - 120.0,
            "ttl": 30_000,
            "raw": {"msgId": "exp-att-save", "ttl": 30_000, "msgType": "share.file"}
        })).unwrap();
        let exp_save_payload = b"expired-saved-file";
        inbox1.save("user", "peer-1", "exp-att-save", "", exp_save_payload).unwrap();
        let exp_save_key = auth::digest(&json!(["user", "peer-1", "exp-att-save", ""]).to_string());

        store1.record("user", "peer-1", &json!({
            "id": "exp-att-url",
            "sender_id": "peer-1",
            "text": "tệp hết hạn 2",
            "kind": "photo",
            "file_url": "https://cdn.example/exp.jpg",
            "time": now - 90.0,
            "ttl": 30_000,
            "raw": {"msgId": "exp-att-url", "ttl": 30_000, "msgType": "chat.photo"}
        })).unwrap();
        let exp_url_payload = b"expired-url-photo-bytes";
        let exp_url_key = auth::digest(
            &json!(["user", "peer-1", "exp-att-url", "https://cdn.example/exp.jpg"]).to_string(),
        );
        fs::write(dl_dir1.join(&exp_url_key), exp_url_payload).unwrap();
        fs::write(dl_dir1.join(format!("{exp_url_key}.ready")), b"1").unwrap();

        store1.record("user", "peer-1", &json!({
            "id": "exp-text",
            "sender_id": "peer-1",
            "text": "tin hết hạn 3",
            "time": now - 60.0,
            "raw": {"msgId": "exp-text", "msgTtl": 5_000, "ts": ((now - 60.0) * 1000.0) as i64}
        })).unwrap();

        // 2) Preserved messages + cached files + pending Ralo auto-delete job.
        store1.record("user", "peer-1", &json!({
            "id": "unexpired-ttl",
            "sender_id": "peer-1",
            "text": "còn hạn",
            "kind": "file",
            "file_url": "https://cdn.example/active.pdf",
            "time": now - 10.0,
            "ttl": 600_000,
            "raw": {"msgId": "unexpired-ttl", "ttl": 600_000, "msgType": "share.file"}
        })).unwrap();
        let active_key = auth::digest(
            &json!(["user", "peer-1", "unexpired-ttl", "https://cdn.example/active.pdf"]).to_string(),
        );
        fs::write(dl_dir1.join(&active_key), b"active-file").unwrap();
        fs::write(dl_dir1.join(format!("{active_key}.ready")), b"1").unwrap();

        store1.record("user", "peer-1", &json!({
            "id": "normal-msg",
            "sender_id": "peer-1",
            "text": "tin thường",
            "kind": "file",
            "time": now - 500.0,
            "raw": {"msgId": "normal-msg", "msgType": "share.file"}
        })).unwrap();
        inbox1.save("user", "peer-1", "normal-msg", "", b"normal-file").unwrap();
        let normal_key = auth::digest(&json!(["user", "peer-1", "normal-msg", ""]).to_string());

        store1.record("user", "peer-1", &json!({
            "id": "recalled-ttl",
            "sender_id": "peer-1",
            "text": "",
            "recalled": true,
            "time": now - 200.0,
            "ttl": 1_000,
            "raw": {"msgId": "recalled-ttl", "ttl": 1_000}
        })).unwrap();

        store1.record("user", "peer-1", &json!({
            "id": "ttl-notice",
            "sender_id": "peer-1",
            "kind": "system",
            "text": "Đã bật tin nhắn tự xóa",
            "auto_delete_notice": {"ttl_ms": 86_400_000},
            "time": now - 200.0,
            "raw": {"msgId": "ttl-notice", "ttl": 1_000}
        })).unwrap();

        let pending_ralo = json!({
            "id": "pending-ralo",
            "sender_id": "fake-own",
            "text": "hẹn giờ xóa ralo",
            "time": now - 30.0,
            "is_self": true,
            "raw": {"msgId": "pending-ralo"}
        });
        store1.record("user", "peer-1", &pending_ralo).unwrap();
        let scheduler = crate::auto_delete::Scheduler::open_resilient(root1.0.join("auto_delete.json"));
        scheduler.add("user", "peer-1", pending_ralo, now + 3600.0, "auto").unwrap();

        // 3) Second account store + expired msg + cached file must stay isolated.
        store2.record("user", "peer-1", &json!({
            "id": "other-exp",
            "sender_id": "peer-1",
            "text": "tài khoản khác",
            "kind": "file",
            "time": now - 120.0,
            "ttl": 10_000,
            "raw": {"msgId": "other-exp", "ttl": 10_000, "msgType": "share.file"}
        })).unwrap();
        let other_key = auth::digest(&json!(["user", "peer-1", "other-exp", ""]).to_string());
        fs::write(dl_dir2.join(&other_key), b"other-account-file").unwrap();

        // Keep policy: if_enabled is a no-op; preview reports exact counts without deleting.
        assert_eq!(
            store1.purge_expired_zalo_ttl_if_enabled(now).unwrap(),
            ZaloTtlPurgeReport::default()
        );
        let expected_freed: u64 = (exp_save_payload.len() + exp_url_payload.len()) as u64;
        assert_eq!(
            store1.preview_expired_zalo_ttl(now).unwrap(),
            ZaloTtlPurgeReport {
                messages_deleted: 3,
                files_deleted: 2,
                freed_bytes: expected_freed,
                batches: 0,
            }
        );
        assert!(dl_dir1.join(&exp_save_key).exists());
        assert!(dl_dir1.join(&exp_url_key).exists());

        // Persist Delete policy across reopen; account 2 stays Keep.
        assert_eq!(
            store1.set_zalo_ttl_expired_policy(ZaloTtlExpiredPolicy::Delete).unwrap(),
            ZaloTtlExpiredPolicy::Delete
        );
        drop(store1);
        let reopened1 = Store::open(&root1.0, "fake-own").unwrap();
        assert_eq!(reopened1.zalo_ttl_expired_policy(), ZaloTtlExpiredPolicy::Delete);
        assert_eq!(store2.zalo_ttl_expired_policy(), ZaloTtlExpiredPolicy::Keep);

        let purged = reopened1.purge_expired_zalo_ttl_with_batch(now, 2).unwrap();
        assert_eq!(
            purged,
            ZaloTtlPurgeReport {
                messages_deleted: 3,
                files_deleted: 2,
                freed_bytes: expected_freed,
                batches: 2,
            }
        );

        let (remaining, _) = reopened1.history_with_options("user", "peer-1", 50, 0, None, true).unwrap();
        let remaining_ids: Vec<&str> = remaining.iter().map(|m| m["id"].as_str().unwrap()).collect();
        assert_eq!(
            remaining_ids,
            vec!["normal-msg", "recalled-ttl", "ttl-notice", "pending-ralo", "unexpired-ttl"]
        );

        assert!(!dl_dir1.join(&exp_save_key).exists());
        assert!(!dl_dir1.join(format!("{exp_save_key}.ready")).exists());
        assert!(!dl_dir1.join(&exp_url_key).exists());
        assert!(!dl_dir1.join(format!("{exp_url_key}.ready")).exists());

        assert!(dl_dir1.join(&active_key).exists());
        assert!(dl_dir1.join(format!("{active_key}.ready")).exists());
        assert!(dl_dir1.join(&normal_key).exists());

        let reloaded_scheduler =
            crate::auto_delete::Scheduler::open_resilient(root1.0.join("auto_delete.json"));
        let jobs = reloaded_scheduler.list()["jobs"].as_array().unwrap().clone();
        assert_eq!(jobs.len(), 1);
        assert_eq!(jobs[0]["status"], "pending");

        let (other_msgs, _) = store2.history_with_options("user", "peer-1", 10, 0, None, true).unwrap();
        assert_eq!(other_msgs.len(), 1);
        assert!(dl_dir2.join(&other_key).exists());
    }

    #[test]
    fn zalo_ttl_expired_thread_purge_only_touches_requested_thread() {
        let root = Fixture::new();
        let store = Store::open(&root.0, "fake-own").unwrap();
        let now: f64 = 1_700_000_500.0;

        let dl_dir = root.0.join(format!("m7-downloads-{}", auth::digest("fake-own")));
        fs::create_dir_all(&dl_dir).unwrap();

        for (kind, thread, id, payload) in [
            ("user", "peer-a", "exp-a", b"bytes-a".as_slice()),
            ("user", "peer-b", "exp-b", b"bytes-b".as_slice()),
            ("group", "peer-a", "exp-g", b"bytes-g".as_slice()),
        ] {
            store.record(kind, thread, &json!({
                "id": id,
                "sender_id": thread,
                "text": "hết hạn",
                "kind": "file",
                "time": now - 120.0,
                "ttl": 10_000,
                "raw": {"msgId": id, "ttl": 10_000, "msgType": "share.file"}
            })).unwrap();
            let key = auth::digest(&json!([kind, thread, id, ""]).to_string());
            fs::write(dl_dir.join(&key), payload).unwrap();
            fs::write(dl_dir.join(format!("{key}.ready")), b"1").unwrap();
        }

        assert_eq!(
            store.purge_expired_zalo_ttl_in_threads_if_enabled("user", &["peer-a".to_owned()], now).unwrap(),
            ZaloTtlPurgeReport::default()
        );

        store.set_zalo_ttl_expired_policy(ZaloTtlExpiredPolicy::Delete).unwrap();
        let report = store
            .purge_expired_zalo_ttl_in_threads_if_enabled(
                "user",
                &["peer-a".to_owned(), "peer-a".to_owned()],
                now,
            )
            .unwrap();
        assert_eq!(
            report,
            ZaloTtlPurgeReport {
                messages_deleted: 1,
                files_deleted: 1,
                freed_bytes: b"bytes-a".len() as u64,
                batches: 1,
            }
        );

        let key_a = auth::digest(&json!(["user", "peer-a", "exp-a", ""]).to_string());
        let key_b = auth::digest(&json!(["user", "peer-b", "exp-b", ""]).to_string());
        let key_g = auth::digest(&json!(["group", "peer-a", "exp-g", ""]).to_string());

        assert!(store.history_with_options("user", "peer-a", 10, 0, None, true).unwrap().0.is_empty());
        assert!(!dl_dir.join(&key_a).exists());
        assert!(!dl_dir.join(format!("{key_a}.ready")).exists());

        assert_eq!(store.history_with_options("user", "peer-b", 10, 0, None, true).unwrap().0.len(), 1);
        assert!(dl_dir.join(&key_b).exists());
        assert_eq!(store.history_with_options("group", "peer-a", 10, 0, None, true).unwrap().0.len(), 1);
        assert!(dl_dir.join(&key_g).exists());
    }

    #[test]
    fn record_with_outcome_rebuilds_text_and_highlights_when_sync_adds_targets_without_actor() {
        let root = Fixture::new();
        let store = Store::open(&root.0, "7000000000000000999").unwrap();
        let book = Arc::new(ContactBook::default());
        book.update_contacts(&json!({
            "friends": { "rows": [{ "id": "7000000000000000699", "name": "Trần Minh" }] },
            "groups": { "rows": [] }
        }));
        store.set_contacts(book);

        let initial = json!({
            "id": "9010",
            "sender_id": "7000000000000000699",
            "sender_name": "",
            "kind": "system",
            "text": "Trần Minh đã bổ nhiệm phó nhóm",
            "time": 1_734_194_000.0,
            "is_self": false,
            "system_event": {
                "icon": "key",
                "actor_id": "7000000000000000699",
                "target_ids": [],
                "highlights": [
                    { "text": "Trần Minh", "uid": "7000000000000000699", "bold": true }
                ]
            },
            "raw": {
                "msgId": "9010",
                "uidFrom": "7000000000000000699",
                "idTo": "3133000000000001234",
                "ts": 1_734_194_000_000_i64,
                "msgType": "group.add.admin",
                "content": {},
                "dName": ""
            }
        });
        assert!(store.record("group", "3133000000000001234", &initial).unwrap());

        let synced = json!({
            "id": "9010",
            "sender_id": "",
            "sender_name": "",
            "kind": "system",
            "text": "Bạn đã trở thành phó nhóm",
            "time": 1_734_194_000.0,
            "is_self": false,
            "system_event": {
                "icon": "key",
                "actor_id": null,
                "target_ids": ["7000000000000000999"],
                "highlights": []
            },
            "raw": {
                "msgId": "9010",
                "uidFrom": "",
                "idTo": "3133000000000001234",
                "ts": 1_734_194_000_000_i64,
                "msgType": "group.add.admin",
                "content": {
                    "updateMems": [{ "id": "7000000000000000999" }]
                },
                "dName": ""
            }
        });
        let outcome = store
            .record_with_outcome("group", "3133000000000001234", &synced)
            .unwrap();
        let RecordOutcome::Enriched(merged) = outcome else {
            panic!("expected Enriched outcome, got {outcome:?}");
        };
        assert_eq!(merged["text"], "Trần Minh đã bổ nhiệm bạn làm phó nhóm");
        assert_eq!(merged["system_event"]["actor_id"], "7000000000000000699");
        assert_eq!(
            merged["system_event"]["target_ids"],
            json!(["7000000000000000999"])
        );
        let highlights = merged["system_event"]["highlights"].as_array().unwrap();
        assert_eq!(highlights.len(), 2_usize);
        assert_eq!(highlights[0]["text"], "Trần Minh");
        assert_eq!(highlights[0]["bold"], true);
        assert_eq!(highlights[1]["text"], "bạn");
        assert_eq!(highlights[1]["bold"], false);

        let (hist, _) = store
            .history("group", "3133000000000001234", 10_usize, 0_usize, None)
            .unwrap();
        assert_eq!(hist.len(), 1_usize);
        assert_eq!(hist[0]["text"], "Trần Minh đã bổ nhiệm bạn làm phó nhóm");
        assert_eq!(hist[0]["system_event"]["actor_id"], "7000000000000000699");
        assert_eq!(
            hist[0]["system_event"]["target_ids"],
            json!(["7000000000000000999"])
        );
        let hist_hl = hist[0]["system_event"]["highlights"].as_array().unwrap();
        assert_eq!(hist_hl.len(), 2_usize);
        assert_eq!(hist_hl[0]["text"], "Trần Minh");
        assert_eq!(hist_hl[0]["bold"], true);
        assert_eq!(hist_hl[1]["text"], "bạn");
        assert_eq!(hist_hl[1]["bold"], false);
    }

    #[test]
    fn history_and_threads_heal_group_alias_actor_to_null() {
        let root = Fixture::new();
        let store = Store::open(&root.0, "7000000000000000999").unwrap();
        let id_map = Arc::new(crate::mobile::id_map::IdMapStore::open(&root.0));
        id_map
            .upsert_manual(
                crate::mobile::id_map::IdKind::Group,
                "3133000000000001234",
                "900008001",
                None,
                1.0,
            )
            .unwrap();
        let book = Arc::new(ContactBook::default());
        book.set_id_map(id_map);
        store.set_contacts(book);

        assert!(
            store
                .record(
                    "group",
                    "3133000000000001234",
                    &json!({
                        "id": "9011",
                        "sender_id": "900008001",
                        "sender_name": "",
                        "kind": "system",
                        "text": "900008001 đã bổ nhiệm phó nhóm",
                        "time": 1_734_194_000.0,
                        "is_self": false,
                        "system_event": {
                            "icon": "key",
                            "actor_id": "900008001",
                            "target_ids": [],
                            "highlights": [
                                { "text": "900008001", "uid": "900008001", "bold": true }
                            ]
                        },
                        "raw": {
                            "msgId": "9011",
                            "uidFrom": "900008001",
                            "idTo": "3133000000000001234",
                            "ts": 1_734_194_000_000_i64,
                            "msgType": "group.add.admin",
                            "content": {},
                            "dName": ""
                        }
                    }),
                )
                .unwrap()
        );

        let (hist, _) = store
            .history("group", "3133000000000001234", 10_usize, 0_usize, None)
            .unwrap();
        assert_eq!(hist.len(), 1_usize);
        assert_eq!(hist[0]["text"], "Đã bổ nhiệm phó nhóm");
        assert_eq!(hist[0]["system_event"]["actor_id"], Value::Null);
        assert_eq!(hist[0]["system_event"]["highlights"], json!([]));

        let threads = store.threads().unwrap();
        let grp = threads
            .iter()
            .find(|t| t["thread_type"] == "group" && t["thread_id"] == "3133000000000001234")
            .unwrap();
        assert_eq!(grp["last_text"], "Đã bổ nhiệm phó nhóm");
        assert_eq!(grp["last_sender_name"], "");
    }

    #[test]
    fn ralo_auto_delete_keep_setting_persists_and_resolves_aliases() {
        let root = Fixture::new();
        let store = Store::open(&root.0, "fake-own").unwrap();

        assert!(!store.ralo_auto_delete_keep("user", "peer-a").unwrap());
        assert!(!store
            .ralo_auto_delete_keep_many("user", "peer-a", &["alias-1".to_owned()])
            .unwrap());

        assert!(store.set_ralo_auto_delete_keep("user", "peer-a", true, 100.0_f64).unwrap());
        assert!(store.ralo_auto_delete_keep("user", "peer-a").unwrap());
        assert!(!store.ralo_auto_delete_keep("user", "peer-b").unwrap());
        assert!(!store.ralo_auto_delete_keep("group", "peer-a").unwrap());

        assert!(store.set_ralo_auto_delete_keep("user", "alias-1", false, 150.0_f64).unwrap());
        assert!(store.set_ralo_auto_delete_keep("user", "alias-2", true, 200.0_f64).unwrap());
        // Canonical row takes precedence over aliases.
        assert!(store
            .ralo_auto_delete_keep_many(
                "user",
                "peer-a",
                &["alias-1".to_owned(), "alias-2".to_owned()],
            )
            .unwrap());
        // When canonical has no row, newest alias by updated_at wins.
        assert!(store
            .ralo_auto_delete_keep_many(
                "user",
                "canon-missing",
                &["alias-1".to_owned(), "alias-2".to_owned()],
            )
            .unwrap());

        // set_ralo_auto_delete_keep_many removes stale alias rows and upserts canonical.
        assert!(store
            .set_ralo_auto_delete_keep_many(
                "user",
                "peer-a",
                &["alias-1".to_owned(), "alias-2".to_owned()],
                false,
                300.0_f64,
            )
            .unwrap());
        assert!(!store.ralo_auto_delete_keep("user", "peer-a").unwrap());
        assert!(!store.ralo_auto_delete_keep("user", "alias-1").unwrap());
        assert!(!store.ralo_auto_delete_keep("user", "alias-2").unwrap());

        assert!(store.set_ralo_auto_delete_keep("group", "grp-1", true, 400.0_f64).unwrap());
        drop(store);

        let reopened = Store::open(&root.0, "fake-own").unwrap();
        assert!(reopened.ralo_auto_delete_keep("group", "grp-1").unwrap());
        assert!(!reopened.ralo_auto_delete_keep("user", "peer-a").unwrap());
    }

    #[test]
    fn ralo_auto_deleted_visibility_unread_search_export_attachments_and_echo_guard() {
        let root = Fixture::new();
        let store = Store::open(&root.0, "fake-own").unwrap();
        let now = auth::now();

        assert!(!is_ralo_auto_deleted(&json!({})));
        assert!(!is_ralo_auto_deleted(&json!({"ralo_deleted": false, "ralo_deleted_at": 0})));
        assert!(is_ralo_auto_deleted(&json!({"ralo_deleted": true})));
        assert!(is_ralo_auto_deleted(&json!({"ralo_deleted_at": now})));

        store
            .record(
                "user",
                "peer-mix",
                &json!({
                    "id": "m-normal",
                    "client_id": "c-normal",
                    "sender_id": "peer-mix",
                    "sender_name": "Peer Mix",
                    "text": "tin thuong",
                    "time": now - 100.0_f64,
                    "is_self": false,
                    "raw": {"msgId": "m-normal", "cliMsgId": "c-normal"}
                }),
            )
            .unwrap();
        store
            .record(
                "user",
                "peer-mix",
                &json!({
                    "id": "m-srv-ttl",
                    "client_id": "c-srv-ttl",
                    "sender_id": "peer-mix",
                    "sender_name": "Peer Mix",
                    "text": "luu tru may chu het han",
                    "kind": "file",
                    "file_name": "server.pdf",
                    "file_url": "https://cdn.example.invalid/server.pdf",
                    "time": now - 80.0_f64,
                    "is_self": false,
                    "ttl": 10_000,
                    "raw": {"msgId": "m-srv-ttl", "cliMsgId": "c-srv-ttl", "ttl": 10_000, "msgType": "share.file"}
                }),
            )
            .unwrap();
        store
            .record(
                "user",
                "peer-mix",
                &json!({
                    "id": "m-ralo-file",
                    "client_id": "c-ralo-file",
                    "sender_id": "peer-mix",
                    "sender_name": "Peer Mix",
                    "text": "luu tru ban xoa tu dong",
                    "kind": "file",
                    "file_name": "archive.pdf",
                    "file_url": "https://cdn.example.invalid/archive.pdf",
                    "time": now - 60.0_f64,
                    "is_self": false,
                    "raw": {"msgId": "m-ralo-file", "cliMsgId": "c-ralo-file", "msgType": "share.file"}
                }),
            )
            .unwrap();
        store
            .record(
                "user",
                "peer-mix",
                &json!({
                    "id": "",
                    "client_id": "c-ralo-cid",
                    "sender_id": "fake-own",
                    "text": "luu tru chi co client id",
                    "time": now - 40.0_f64,
                    "is_self": true,
                    "raw": {"cliMsgId": "c-ralo-cid"}
                }),
            )
            .unwrap();
        store
            .record(
                "user",
                "peer-only-ralo",
                &json!({
                    "id": "m-only-ralo",
                    "client_id": "c-only-ralo",
                    "sender_id": "peer-only-ralo",
                    "sender_name": "Only Ralo",
                    "text": "tin duy nhat bi an",
                    "time": now - 20.0_f64,
                    "is_self": false,
                    "raw": {"msgId": "m-only-ralo", "cliMsgId": "c-only-ralo"}
                }),
            )
            .unwrap();
        // Poor message that will be marked ralo_deleted must be skipped by find_poor_messages.
        store
            .record(
                "user",
                "peer-mix",
                &json!({
                    "id": "m-poor-ralo",
                    "client_id": "c-poor-ralo",
                    "sender_id": "peer-mix",
                    "kind": "photo",
                    "text": "",
                    "time": now - 50.0_f64,
                    "is_self": false,
                    "raw": {"msgId": "m-poor-ralo", "cliMsgId": "c-poor-ralo", "msgType": "chat.photo"}
                }),
            )
            .unwrap();

        let marked = store
            .mark_ralo_deleted(
                "user",
                "peer-mix",
                &json!([
                    {"msgId": "m-ralo-file", "cliMsgId": "c-ralo-file"},
                    {"cliMsgId": "c-ralo-cid"},
                    {"msgId": "m-poor-ralo", "cliMsgId": "c-poor-ralo"}
                ]),
                now - 5.0_f64,
                "auto",
                "phia_toi",
            )
            .unwrap();
        assert_eq!(marked, vec!["m-ralo-file", "c-ralo-cid", "m-poor-ralo"]);
        // Idempotent re-mark returns empty.
        assert!(store
            .mark_ralo_deleted(
                "user",
                "peer-mix",
                &json!({"msgId": "m-ralo-file"}),
                now,
                "phia_toi",
                "phia_toi",
            )
            .unwrap()
            .is_empty());

        let marked_only = store
            .mark_ralo_deleted_many(
                "user",
                &["peer-only-ralo".to_owned(), "peer-only-ralo".to_owned()],
                &json!({"msgId": "m-only-ralo"}),
                now - 2.0_f64,
                "thu_hoi",
                "thu_hoi",
            )
            .unwrap();
        assert_eq!(marked_only, vec!["m-only-ralo"]);

        assert!(store
            .has_ralo_auto_deleted_match(
                "user",
                &["peer-mix".to_owned()],
                &json!({"globalDelMsgId": "m-ralo-file"}),
            )
            .unwrap());
        assert!(!store
            .has_ralo_auto_deleted_match(
                "user",
                &["peer-mix".to_owned()],
                &json!({"msgId": "m-normal"}),
            )
            .unwrap());

        // Echo guard: change_message (both delete=true and delete=false) must NOT alter or remove kept ralo_deleted rows.
        assert!(store
            .change_message(
                "user",
                "peer-mix",
                &json!({"globalDelMsgId": "m-ralo-file", "clientDelMsgId": "c-ralo-file"}),
                true,
            )
            .unwrap()
            .is_empty());
        assert!(store
            .change_message(
                "user",
                "peer-mix",
                &json!({"globalDelMsgId": "m-ralo-file", "clientDelMsgId": "c-ralo-file"}),
                false,
            )
            .unwrap()
            .is_empty());

        // Default visibility hides both server-TTL expired and ralo_deleted messages.
        let (h_none, _) = store
            .history_with_visibility(
                "user",
                "peer-mix",
                20,
                0,
                None,
                ExpiredVisibility {
                    include_server_ttl: false,
                    include_ralo_deleted: false,
                },
            )
            .unwrap();
        assert_eq!(
            h_none.iter().map(|m| m["id"].as_str().unwrap()).collect::<Vec<_>>(),
            vec!["m-normal"]
        );

        // include_ralo_deleted only shows normal + ralo_deleted, preserving original content/file metadata.
        let (h_ralo, _) = store
            .history_with_visibility(
                "user",
                "peer-mix",
                20,
                0,
                None,
                ExpiredVisibility {
                    include_server_ttl: false,
                    include_ralo_deleted: true,
                },
            )
            .unwrap();
        assert_eq!(h_ralo.len(), 4);
        let ralo_file = h_ralo.iter().find(|m| m["id"] == "m-ralo-file").unwrap();
        assert_eq!(ralo_file["ralo_deleted"], true);
        assert_eq!(ralo_file["ralo_deleted_mode"], "auto");
        assert_eq!(ralo_file["ralo_deleted_result"], "phia_toi");
        assert_eq!(ralo_file["text"], "luu tru ban xoa tu dong");
        assert_eq!(ralo_file["file_name"], "archive.pdf");
        assert_eq!(ralo_file["file_url"], "https://cdn.example.invalid/archive.pdf");

        // include_server_ttl only shows normal + server TTL expired.
        let (h_srv, _) = store
            .history_with_visibility(
                "user",
                "peer-mix",
                20,
                0,
                None,
                ExpiredVisibility {
                    include_server_ttl: true,
                    include_ralo_deleted: false,
                },
            )
            .unwrap();
        assert_eq!(
            h_srv.iter().map(|m| m["id"].as_str().unwrap()).collect::<Vec<_>>(),
            vec!["m-normal", "m-srv-ttl"]
        );
        assert_eq!(h_srv[1]["expired"], true);

        // includes_all fast branch shows all 5 and tags both flags appropriately.
        let (h_all, _) = store
            .history_with_visibility(
                "user",
                "peer-mix",
                20,
                0,
                None,
                ExpiredVisibility::from_bool(true),
            )
            .unwrap();
        assert_eq!(h_all.len(), 5);
        assert_eq!(h_all.iter().filter(|m| m["ralo_deleted"] == true).count(), 3);
        assert_eq!(h_all.iter().filter(|m| m["expired"] == true).count(), 1);

        // history_many_with_visibility respects split visibility.
        let aliases = vec!["peer-mix".to_owned(), "peer-only-ralo".to_owned()];
        let (hm_ralo, _) = store
            .history_many_with_visibility(
                "user",
                &aliases,
                20,
                0,
                None,
                ExpiredVisibility {
                    include_server_ttl: false,
                    include_ralo_deleted: true,
                },
            )
            .unwrap();
        assert_eq!(hm_ralo.len(), 5);
        assert!(hm_ralo.iter().any(|m| m["id"] == "m-only-ralo" && m["ralo_deleted"] == true));
        assert!(!hm_ralo.iter().any(|m| m["id"] == "m-srv-ttl"));

        // threads_with_visibility hides peer-only-ralo by default and exposes last_ralo_deleted when included.
        let threads_none = store.threads().unwrap();
        assert!(!threads_none.iter().any(|t| t["thread_id"] == "peer-only-ralo"));
        let mix_none = threads_none.iter().find(|t| t["thread_id"] == "peer-mix").unwrap();
        assert_eq!(mix_none["count"], 1);
        assert_eq!(mix_none["unread"], 1);
        assert_eq!(mix_none["last_text"], "tin thuong");
        assert!(mix_none.get("last_ralo_deleted").is_none());

        let threads_ralo = store
            .threads_with_visibility(ExpiredVisibility {
                include_server_ttl: false,
                include_ralo_deleted: true,
            })
            .unwrap();
        let only_ralo_row = threads_ralo
            .iter()
            .find(|t| t["thread_id"] == "peer-only-ralo")
            .unwrap();
        assert_eq!(only_ralo_row["last_ralo_deleted"], true);
        assert!(only_ralo_row.get("last_expired").is_none());
        let mix_ralo = threads_ralo.iter().find(|t| t["thread_id"] == "peer-mix").unwrap();
        assert_eq!(mix_ralo["count"], 4);
        assert_eq!(mix_ralo["last_ralo_deleted"], true);

        // Unread totals & threads exclude both server-TTL expired and ralo_deleted.
        assert_eq!(store.unread_total().unwrap(), 1);
        let unread_threads = store.unread_threads().unwrap();
        assert_eq!(unread_threads, vec![("user".to_owned(), "peer-mix".to_owned())]);

        // Search, export, attachments respect visibility.
        let (_, total_def, _) = store.search_history("luu tru", None, None, 10, 0).unwrap();
        assert_eq!(total_def, 0);
        let (s_ralo, total_ralo, _) = store
            .search_history_with_visibility(
                "luu tru",
                None,
                None,
                10,
                0,
                ExpiredVisibility {
                    include_server_ttl: false,
                    include_ralo_deleted: true,
                },
            )
            .unwrap();
        assert_eq!(total_ralo, 2);
        assert_eq!(s_ralo.len(), 2);
        assert!(s_ralo.iter().all(|m| m["ralo_deleted"] == true));

        let (exp_none, _) = store.export_messages("user", "peer-mix", None, None, 20).unwrap();
        assert_eq!(exp_none.len(), 1);
        let (exp_ralo, _) = store
            .export_messages_with_visibility(
                "user",
                "peer-mix",
                None,
                None,
                20,
                ExpiredVisibility {
                    include_server_ttl: false,
                    include_ralo_deleted: true,
                },
            )
            .unwrap();
        assert_eq!(exp_ralo.len(), 4);

        assert!(store.m7_attachments("user", "peer-mix").unwrap().is_empty());
        let att_ralo = store
            .m7_attachments_with_visibility(
                "user",
                "peer-mix",
                ExpiredVisibility {
                    include_server_ttl: false,
                    include_ralo_deleted: true,
                },
            )
            .unwrap();
        assert_eq!(att_ralo.len(), 2);
        assert!(att_ralo.iter().all(|(_, m)| m["ralo_deleted"] == true));

        let (st_ralo, st_total, _) = store
            .search_history_threads_with_visibility(
                "luu tru",
                Some("user"),
                Some(&aliases),
                10,
                0,
                ExpiredVisibility {
                    include_server_ttl: false,
                    include_ralo_deleted: true,
                },
            )
            .unwrap();
        assert_eq!(st_total, 2);
        assert_eq!(st_ralo.len(), 2);

        let (expm_ralo, _) = store
            .export_messages_many_with_visibility(
                "user",
                &aliases,
                None,
                None,
                20,
                ExpiredVisibility {
                    include_server_ttl: false,
                    include_ralo_deleted: true,
                },
            )
            .unwrap();
        assert_eq!(expm_ralo.len(), 5);

        let attm_ralo = store
            .m7_attachments_many_with_visibility(
                "user",
                &aliases,
                ExpiredVisibility {
                    include_server_ttl: false,
                    include_ralo_deleted: true,
                },
            )
            .unwrap();
        assert_eq!(attm_ralo.len(), 2);

        // Notification candidates, deletion candidates, and poor-message scan skip ralo_deleted rows.
        let notif = store.scan_recent_notification_candidates(50).unwrap();
        let notif_ids: Vec<&str> = notif.iter().map(|(_, _, _, m)| m["id"].as_str().unwrap()).collect();
        assert_eq!(notif_ids, vec!["m-normal"]);

        let del_cands = store.deletion_candidates("user", "peer-mix", now).unwrap();
        assert_eq!(del_cands.len(), 2);
        let del_after = store.deletion_candidates_after("user", "peer-mix", now, 0.0_f64, "").unwrap();
        assert_eq!(del_after.len(), 2);
        let del_counts = store
            .deletion_candidate_counts("user", "peer-mix", now, "fake-own", now - 86_400.0_f64)
            .unwrap();
        assert_eq!(del_counts.total, 2);

        let poor = store.find_poor_messages(20).unwrap();
        assert!(!poor.iter().any(|p| p.msg_id == "m-poor-ralo"));
    }

    #[test]
    fn backfill_global_msg_id_updates_client_only_row_and_skips_collisions() {
        let root = Fixture::new();
        let store = Store::open(&root.0, "fake-own").unwrap();
        store
            .record(
                "group",
                "9001",
                &json!({
                    "id": "",
                    "client_id": "1001",
                    "sender_id": "fake-own",
                    "text": "xin chao",
                    "time": 1_730_538_800.0,
                    "raw": {"cliMsgId": "1001", "msgId": ""}
                }),
            )
            .unwrap();
        assert!(!store.backfill_global_msg_id("group", "9001", "1001", "0").unwrap());
        assert!(!store.backfill_global_msg_id("group", "9001", "1001", "1001").unwrap());
        assert!(store.backfill_global_msg_id("group", "9001", "1001", "555555").unwrap());
        assert!(!store.backfill_global_msg_id("group", "9001", "1001", "555555").unwrap());
        assert!(!store.backfill_global_msg_id("group", "9001", "1001", "666666").unwrap());

        let (hist, _) = store.history("group", "9001", 10, 0, None).unwrap();
        assert_eq!(hist.len(), 1);
        assert_eq!(hist[0]["id"], "555555");
        assert_eq!(hist[0]["global_msg_id"], "555555");
        assert_eq!(hist[0]["raw"]["msgId"], "555555");
        assert_eq!(hist[0]["raw"]["globalMsgId"], "555555");

        store
            .record(
                "group",
                "9001",
                &json!({
                    "id": "",
                    "client_id": "1002",
                    "sender_id": "fake-own",
                    "text": "thu hai",
                    "time": 1_730_538_805.0,
                    "raw": {"cliMsgId": "1002", "msgId": ""}
                }),
            )
            .unwrap();
        assert!(!store.backfill_global_msg_id("group", "9001", "1002", "555555").unwrap());
        assert!(
            store
                .backfill_global_msg_id_many(
                    "group",
                    &["other-alias".to_owned(), "9001".to_owned()],
                    "1002",
                    "777777",
                )
                .unwrap()
        );
        assert!(store.has_message_id("group", "9001", "777777").unwrap());
    }

    #[test]
    fn sync_conversation_ttl_snapshot_reconciles_and_allows_older_server_ts_after_reset() {
        let root = Fixture::new();
        let store = Store::open(&root.0, "fake-own").unwrap();
        assert!(store.set_conversation_ttl("group", "g1", 86_400_000_i64, 100.0).unwrap());
        assert!(store.set_conversation_ttl("group", "g2", 604_800_000_i64, 1_900_000_000.0).unwrap());
        assert!(store.set_conversation_ttl("user", "u1", 86_400_000_i64, 200.0).unwrap());

        let active = vec![
            ("group", "g1".to_owned(), 86_400_000_i64, None),
            ("group", "g3".to_owned(), 2_592_000_000_i64, Some(1_730_538_800_000.0_f64)),
            ("user", "u1".to_owned(), 604_800_000_i64, Some(150.0_f64)),
        ];
        let changed = store.sync_conversation_ttl_snapshot(&active).unwrap();
        assert!(changed.contains(&("group".to_owned(), "g3".to_owned(), 2_592_000_000_i64)));
        assert!(changed.contains(&("group".to_owned(), "g2".to_owned(), 0_i64)));
        assert!(!changed.iter().any(|(_, t, _)| t == "g1" || t == "u1"));

        assert_eq!(store.get_conversation_ttl("group", "g1").unwrap(), Some(86_400_000_i64));
        assert_eq!(store.get_conversation_ttl("group", "g2").unwrap(), Some(0_i64));
        assert_eq!(store.get_conversation_ttl("group", "g3").unwrap(), Some(2_592_000_000_i64));
        assert_eq!(store.get_conversation_ttl("user", "u1").unwrap(), Some(86_400_000_i64));

        assert!(store.set_conversation_ttl("group", "g2", 86_400_000_i64, 1_730_538_900.0).unwrap());
        assert_eq!(store.get_conversation_ttl("group", "g2").unwrap(), Some(86_400_000_i64));
    }

    #[test]
    fn cloud_history_many_helpers_handle_aliases_cursors_and_offsets() {
        let root = Fixture::new();
        let store = Store::open(&root.0, "fake-own").unwrap();

        assert_eq!(store.thread_message_count_many("user", &[]).unwrap(), 0);
        assert_eq!(store.oldest_cloud_cursor_many("user", &[]).unwrap(), None);
        assert_eq!(store.client_msg_id_for_global_many("user", &[], "100").unwrap(), None);
        assert_eq!(store.history_offset_after_global_many("user", &[], "100", false).unwrap(), None);

        // Bản ghi cũ nhất không có mã số dương toàn cục -> bị bỏ qua khi tìm con trỏ.
        store.record("user", "t-pc", &json!({
            "id": "local-only", "sender_id": "t-pc", "text": "tam", "time": 5.0,
            "raw": {"msgId": "local-only"}
        })).unwrap();
        // Bản ghi cũ nhất có msgId dạng số dương, lấy cmi từ raw.cliMsgId.
        store.record("user", "t-mob", &json!({
            "id": "m100", "sender_id": "t-mob", "text": "mot", "time": 10.0,
            "raw": {"msgId": "100", "cliMsgId": "1001"}
        })).unwrap();
        // Tin hết hạn nằm giữa lịch sử.
        store.record("user", "t-pc", &json!({
            "id": "m150", "global_msg_id": "150", "sender_id": "t-pc", "text": "het han", "time": 15.0,
            "ttl": 1000,
            "raw": {"msgId": "150", "ttl": 1000}
        })).unwrap();
        // Tin trùng nhau trên hai bí danh cùng một global_msg_id.
        store.record("user", "t-pc", &json!({
            "id": "pc-200", "global_msg_id": "200", "client_id": "2002", "sender_id": "t-pc", "text": "hai", "time": 20.0,
            "raw": {"msgId": "pc-200", "globalMsgId": "200"}
        })).unwrap();
        store.record("user", "t-mob", &json!({
            "id": "200", "global_msg_id": "200", "client_id": "2002", "sender_id": "t-mob", "text": "hai", "time": 20.0,
            "raw": {"msgId": "200", "globalMsgId": "200"}
        })).unwrap();
        store.record("user", "t-mob", &json!({
            "id": "300", "global_msg_id": "300", "sender_id": "t-mob", "text": "ba", "time": 30.0,
            "raw": {"msgId": "300", "globalMsgId": "300"}
        })).unwrap();

        let aliases = vec!["t-pc".to_owned(), " ".to_owned(), "t-mob".to_owned(), "t-pc".to_owned()];
        assert_eq!(store.thread_message_count_many("user", &["t-pc".to_owned()]).unwrap(), 3);
        assert_eq!(store.thread_message_count_many("user", &aliases).unwrap(), 6);

        assert_eq!(store.oldest_cloud_cursor_many("user", &aliases).unwrap(), Some((1001, 100)));
        assert_eq!(store.client_msg_id_for_global_many("user", &aliases, "200").unwrap(), Some(2002));
        assert_eq!(store.client_msg_id_for_global_many("user", &aliases, "100").unwrap(), Some(1001));
        assert_eq!(store.client_msg_id_for_global_many("user", &aliases, "300").unwrap(), None);
        assert_eq!(store.client_msg_id_for_global_many("user", &aliases, " ").unwrap(), None);

        // Thứ tự mới -> cũ (không gồm tin hết hạn): 300 (1), 200 đã khử trùng (2), 100 (3), local-only (4).
        let off_200 = store.history_offset_after_global_many("user", &aliases, "200", false).unwrap();
        assert_eq!(off_200, Some(2));
        assert_eq!(store.history_offset_after_global_many("user", &aliases, "100", false).unwrap(), Some(3));
        let (older_page, more) = store.history_many_with_options("user", &aliases, 10, off_200.unwrap(), None, false).unwrap();
        assert!(!more);
        let older_ids: Vec<&str> = older_page.iter().map(|m| m["id"].as_str().unwrap()).collect();
        assert_eq!(older_ids, vec!["local-only", "m100"]);

        // Khi gồm cả tin hết hạn, mốc 150 xuất hiện ở vị trí thứ 3 (sau 300, 200).
        assert_eq!(store.history_offset_after_global_many("user", &aliases, "150", false).unwrap(), None);
        assert_eq!(store.history_offset_after_global_many("user", &aliases, "150", true).unwrap(), Some(3));
        assert_eq!(store.history_offset_after_global_many("user", &aliases, "999", true).unwrap(), None);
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
        self.m7_attachments_with_options(kind, thread, false)
    }

    pub(crate) fn m7_attachments_with_options(&self, kind: &str, thread: &str, include_expired: bool) -> Result<Vec<(String,Value)>, Error> {
        self.m7_attachments_with_visibility(kind, thread, ExpiredVisibility::from_bool(include_expired))
    }

    pub(crate) fn m7_attachments_with_visibility(&self, kind: &str, thread: &str, vis: ExpiredVisibility) -> Result<Vec<(String,Value)>, Error> {
        let now = auth::now();
        let conn = self.conn.lock().unwrap();
        let mut statement = conn.prepare("SELECT msg_id,raw_json FROM messages WHERE thread_type=? AND thread_id=? AND msg_type IN ('file','photo','video','voice') ORDER BY ts DESC,rowid DESC LIMIT 2000")?;
        let mut rows = statement.query(params![kind,thread])?;
        let mut out = Vec::new();
        let mut bytes = 0_usize;
        while let Some(row) = rows.next()? {
            let raw: String = row.get(1)?;
            let val: Value = serde_json::from_str(&raw).map_err(|_| Error::Database)?;
            let mut healed = crate::ingress::heal(&val, &self.uid);
            let ttl_expired = is_zalo_ttl_expired(&healed, now);
            let ralo_deleted = is_ralo_auto_deleted(&healed);
            if (ttl_expired && !vis.include_server_ttl) || (ralo_deleted && !vis.include_ralo_deleted) {
                continue;
            }
            if ttl_expired {
                healed["expired"] = json!(true);
            }
            if ralo_deleted {
                healed["ralo_deleted"] = json!(true);
            }
            bytes += raw.len();
            if bytes > 8 * 1024 * 1024 { break; }
            out.push((row.get(0)?, healed));
        }
        Ok(out)
    }

    pub(crate) fn m7_attachment_many(&self, kind: &str, threads: &[String], id: &str) -> Result<Option<(String, Value)>, Error> {
        if id.is_empty() {
            return Ok(None);
        }
        let uniq = dedup_threads(threads, Some(16));
        if uniq.is_empty() {
            return Ok(None);
        }
        let mut args: Vec<rusqlite::types::Value> = Vec::with_capacity(uniq.len() + 2);
        args.push(rusqlite::types::Value::Text(kind.to_owned()));
        let placeholders: Vec<String> = uniq
            .iter()
            .map(|t| {
                args.push(rusqlite::types::Value::Text(t.clone()));
                format!("?{}", args.len())
            })
            .collect();
        args.push(rusqlite::types::Value::Text(id.to_owned()));
        let id_idx = args.len();
        let threads_in = placeholders.join(",");
        // Tìm theo cột msg_id/global_msg_id trước, ÉP dùng index một phần idx_messages_thread_msgid/gmsgid
        // (không ép thì SQLite chọn idx_messages_thread_ts vì ORDER BY ⇒ vẫn quét cả hội thoại; đo 48 ảnh:
        // 1,2 s → 0,005 s). Chỉ khi không thấy mới dò
        // json_extract trên mọi tin của hội thoại: dò ngay từ đầu tốn ~120 ms mỗi ảnh ở nhóm
        // 20 nghìn tin, lại giữ khoá kho ⇒ lưới 48 ảnh phải xếp hàng nhiều giây.
        let by_column = format!(
            "SELECT thread_id, raw_json, ts, rowid FROM messages INDEXED BY idx_messages_thread_msgid WHERE thread_type=?1 AND thread_id IN ({threads_in}) AND msg_id<>'' AND msg_id=?{id_idx} \
             UNION ALL SELECT thread_id, raw_json, ts, rowid FROM messages INDEXED BY idx_messages_thread_gmsgid WHERE thread_type=?1 AND thread_id IN ({threads_in}) AND global_msg_id<>'' AND global_msg_id=?{id_idx} \
             ORDER BY 3 DESC, 4 DESC LIMIT 1"
        );
        let by_json = format!(
            "SELECT thread_id, raw_json FROM messages WHERE thread_type=?1 AND thread_id IN ({threads_in}) AND (msg_id=?{id_idx} OR global_msg_id=?{id_idx} OR CAST(json_extract(raw_json,'$.id') AS TEXT)=?{id_idx} OR CAST(json_extract(raw_json,'$.client_id') AS TEXT)=?{id_idx} OR CAST(json_extract(raw_json,'$.raw.msgId') AS TEXT)=?{id_idx} OR CAST(json_extract(raw_json,'$.raw.cliMsgId') AS TEXT)=?{id_idx}) ORDER BY ts DESC, rowid DESC LIMIT 1"
        );
        let conn = self.conn.lock().unwrap();
        let mut row: Option<(String, String)> = conn
            .query_row(&by_column, rusqlite::params_from_iter(args.iter()), |r| Ok((r.get(0)?, r.get(1)?)))
            .optional()?;
        if row.is_none() {
            row = conn
                .query_row(&by_json, rusqlite::params_from_iter(args.iter()), |r| Ok((r.get(0)?, r.get(1)?)))
                .optional()?;
        }
        row.map(|(tid, raw)| {
            serde_json::from_str::<Value>(&raw)
                .map(|val| (tid, val))
                .map_err(|_| Error::Database)
        })
        .transpose()
    }

    pub(crate) fn m7_attachments_many(&self, kind: &str, threads: &[String]) -> Result<Vec<(String, String, Value)>, Error> {
        self.m7_attachments_many_with_options(kind, threads, false)
    }

    pub(crate) fn m7_attachments_many_with_options(&self, kind: &str, threads: &[String], include_expired: bool) -> Result<Vec<(String, String, Value)>, Error> {
        self.m7_attachments_many_with_visibility(kind, threads, ExpiredVisibility::from_bool(include_expired))
    }

    pub(crate) fn m7_attachments_many_with_visibility(&self, kind: &str, threads: &[String], vis: ExpiredVisibility) -> Result<Vec<(String, String, Value)>, Error> {
        let uniq = dedup_threads(threads, Some(16));
        if uniq.is_empty() {
            return Ok(Vec::new());
        }
        let mut args: Vec<rusqlite::types::Value> = Vec::with_capacity(uniq.len() + 1);
        args.push(rusqlite::types::Value::Text(kind.to_owned()));
        let placeholders: Vec<String> = uniq
            .iter()
            .map(|t| {
                args.push(rusqlite::types::Value::Text(t.clone()));
                format!("?{}", args.len())
            })
            .collect();
        let sql = format!(
            "SELECT thread_id, msg_id, raw_json FROM messages WHERE thread_type=?1 AND thread_id IN ({}) AND msg_type IN ('file','photo','video','voice') ORDER BY ts DESC, rowid DESC LIMIT 2000",
            placeholders.join(",")
        );
        let now = auth::now();
        let conn = self.conn.lock().unwrap();
        let mut statement = conn.prepare(&sql)?;
        let mut rows = statement.query(rusqlite::params_from_iter(args))?;
        let mut out = Vec::new();
        let mut seen: HashSet<String> = HashSet::new();
        let mut bytes: usize = 0;
        while let Some(row) = rows.next()? {
            let tid: String = row.get(0)?;
            let msg_id: String = row.get(1)?;
            if !msg_id.is_empty() && seen.contains(&msg_id) {
                continue;
            }
            let raw: String = row.get(2)?;
            let val: Value = serde_json::from_str(&raw).map_err(|_| Error::Database)?;
            let mut healed = crate::ingress::heal(&val, &self.uid);
            let ttl_expired = is_zalo_ttl_expired(&healed, now);
            let ralo_deleted = is_ralo_auto_deleted(&healed);
            if (ttl_expired && !vis.include_server_ttl) || (ralo_deleted && !vis.include_ralo_deleted) {
                continue;
            }
            if ttl_expired {
                healed["expired"] = json!(true);
            }
            if ralo_deleted {
                healed["ralo_deleted"] = json!(true);
            }
            if !msg_id.is_empty() {
                seen.insert(msg_id.clone());
            }
            bytes += raw.len();
            if bytes > 8 * 1024 * 1024 {
                break;
            }
            out.push((tid, msg_id, healed));
        }
        Ok(out)
    }
}
