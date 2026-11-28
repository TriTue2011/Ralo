//! Schema và khóa chống trùng tương thích message_store.py (Python).
use std::{fs::{self, OpenOptions}, path::{Path, PathBuf}, sync::{Arc, Mutex}, time::Duration};
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Value, json};
use crate::{auth, zalo::{contacts::{ContactBook, PLACEHOLDER_GROUP_MEMBER, is_placeholder_name, is_valid_display_name, placeholder_for}, cursor::text}};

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
CREATE TABLE IF NOT EXISTS left_groups (thread_id TEXT PRIMARY KEY, left_at REAL NOT NULL DEFAULT 0);";
const MAX_MESSAGE: usize = 256 * 1024;

pub fn first(value: &Value, keys: &[&str]) -> String {
    keys.iter().map(|key| text(&value[key])).find(|v| !v.is_empty() && v != "0").unwrap_or_default()
}

fn first_text(value: &Value, keys: &[&str]) -> String {
    keys.iter().map(|key| text(&value[key])).find(|v| !v.is_empty()).unwrap_or_default()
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

#[derive(Debug, PartialEq, Eq)]
pub enum Error { Io, Database, Account, TooLarge }
impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self { Self::Io => "khong_mo_duoc_kho_tin", Self::Database => "loi_kho_tin", Self::Account => "kho_tin_khac_tai_khoan", Self::TooLarge => "tin_nhan_qua_lon" })
    }
}
impl From<rusqlite::Error> for Error { fn from(_: rusqlite::Error) -> Self { Self::Database } }

pub struct Store { conn: Mutex<Connection>, path: PathBuf, uid: String, dir: PathBuf, contacts: Mutex<Option<Arc<ContactBook>>> }

const RETENTION_NUMBERS: [(&str,u64);8] = [("messages_days",3650),("max_per_thread",500000),("files_days",3650),("sync_days",365),("stream_ttl_s",86400),("max_cache_mb",1_048_576),("keep_user_days",3650),("keep_group_days",3650)];

impl Store {
    pub fn set_contacts(&self, book: Arc<ContactBook>) { *self.contacts.lock().unwrap() = Some(book); }
    pub fn dir(&self) -> &Path { &self.dir }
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
        conn.execute_batch("PRAGMA journal_mode=WAL; PRAGMA synchronous=NORMAL; PRAGMA journal_size_limit=16777216;")?;
        let page_size: u64 = conn.query_row("PRAGMA page_size",[],|r|r.get(0))?;
        conn.pragma_update(None,"max_page_count",(1024 * 1024 * 1024u64) / page_size)?;
        conn.execute_batch(SCHEMA)?;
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
            fs::copy(path, &backup_path).map_err(|_| Error::Io)?;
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
        let raw = serde_json::to_string(message).map_err(|_| Error::Database)?;
        if raw.len() > MAX_MESSAGE { return Err(Error::TooLarge); }
        let settings = self.retention();
        let max = settings["max_per_thread"].as_u64().unwrap_or(20000);
        let exempt = settings["exceptions"].as_array().into_iter().flatten().any(|e| {
            e["thread_type"].as_str() == Some(kind) && e["thread_id"].as_str() == Some(thread)
        });
        let key = dedup_key(message);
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
        let mut conn = self.conn.lock().unwrap();
        let tx = conn.transaction()?;
        let mut existing_key: Option<String> = None;
        for cid in &candidate_ids {
            existing_key = tx.query_row(
                "SELECT dedup_key FROM messages WHERE thread_type=? AND thread_id=? AND (msg_id=? OR global_msg_id=?) LIMIT 1",
                params![kind, thread, cid, cid],
                |r| r.get(0),
            ).optional()?;
            if existing_key.is_some() {
                break;
            }
        }
        let (inserted, target_key): (usize, String) = if let Some(found_key) = existing_key {
            (0usize, found_key)
        } else {
            let n = tx.execute(
                "INSERT OR IGNORE INTO messages(thread_type,thread_id,dedup_key,sender_id,msg_id,global_msg_id,msg_type,content,ts,raw_json) VALUES(?,?,?,?,?,?,?,?,?,?)",
                params![kind, thread, &key, text(&message["sender_id"]), &msg_id_col, &global_id_col, first(message, &["msg_type", "kind"]), first_text(message, &["text", "file_name"]), message["time"].as_f64().unwrap_or(0.0), raw],
            )?;
            (n, key)
        };
        if inserted == 0 {
            let has_file_url = message.get("file_url").and_then(Value::as_str).is_some_and(|s| !s.is_empty());
            let has_thumb_url = message.get("thumb_url").and_then(Value::as_str).is_some_and(|s| !s.is_empty());
            let has_sticker = message.get("sticker").is_some_and(Value::is_object);
            let new_content = message.get("raw").and_then(|r| r.get("content")).filter(|v| !v.is_null());
            let new_extra = message.get("raw").and_then(|r| r.get("extraData")).filter(|v| !v.is_null());
            if has_file_url || has_thumb_url || has_sticker || new_content.is_some() || new_extra.is_some() {
                let old_raw: Option<String> = tx.query_row(
                    "SELECT raw_json FROM messages WHERE thread_type=? AND thread_id=? AND dedup_key=?",
                    params![kind, thread, &target_key], |r| r.get(0)).optional()?;
                if let Some(old_s) = old_raw && let Ok(mut old_json) = serde_json::from_str::<Value>(&old_s)
                    && old_json["recalled"] != true {
                    let mut changed = false;
                    if has_file_url && old_json.get("file_url").and_then(Value::as_str).unwrap_or("").is_empty() {
                        old_json["file_url"] = message["file_url"].clone();
                        changed = true;
                    }
                    if has_thumb_url && old_json.get("thumb_url").and_then(Value::as_str).unwrap_or("").is_empty() {
                        old_json["thumb_url"] = message["thumb_url"].clone();
                        changed = true;
                    }
                    if let Some(raw_obj) = old_json.get_mut("raw").and_then(Value::as_object_mut) {
                        if let Some(content) = new_content {
                            let old_content = raw_obj.get("content");
                            let incoming_has_href = content.get("href").and_then(Value::as_str).is_some_and(|s| !s.is_empty());
                            let incoming_is_sticker = first(&message["raw"], &["msgType", "type"]) == "chat.sticker"
                                || message["kind"].as_str() == Some("sticker");
                            let incoming_has_sticker = incoming_is_sticker
                                && crate::ingress::sticker_info("chat.sticker", content).is_some();
                            let old_missing_or_incomplete = match old_content {
                                None => true,
                                Some(v) if v.is_null() => true,
                                Some(Value::String(s)) => incoming_has_sticker && (s.is_empty() || s == "[Sticker]" || s == "{}"),
                                Some(v) if v.is_object() => {
                                    (incoming_has_href && v.get("href").and_then(Value::as_str).unwrap_or("").is_empty())
                                        || (incoming_has_sticker && first(v, &["id", "stickerId", "sticker_id"]).is_empty())
                                }
                                _ => false,
                            };
                            if old_missing_or_incomplete {
                                raw_obj.insert("content".to_string(), content.clone());
                                changed = true;
                            }
                        }
                        if let Some(extra) = new_extra && raw_obj.get("extraData").is_none_or(Value::is_null) {
                            raw_obj.insert("extraData".to_string(), extra.clone());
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
                    if changed && let Ok(updated_raw) = serde_json::to_string(&old_json) && updated_raw.len() <= MAX_MESSAGE {
                        let _ = tx.execute(
                            "UPDATE messages SET raw_json=? WHERE thread_type=? AND thread_id=? AND dedup_key=?",
                            params![updated_raw, kind, thread, &target_key]);
                    }
                }
            }
        }
        if inserted > 0 && max > 0 && !exempt {
            tx.execute("DELETE FROM messages WHERE rowid IN (SELECT rowid FROM messages WHERE thread_type=? AND thread_id=? ORDER BY ts DESC,rowid DESC LIMIT -1 OFFSET ?)", params![kind,thread,max])?;
        }
        tx.commit()?;
        Ok(inserted > 0)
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

    pub fn threads(&self) -> Result<Vec<Value>, Error> {
        let book = self.contacts.lock().unwrap().clone();
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare("SELECT thread_type,thread_id,COUNT(*),MIN(ts),MAX(ts) FROM messages WHERE thread_id NOT IN ('','0') AND NOT (thread_type='group' AND thread_id IN (SELECT thread_id FROM left_groups)) GROUP BY thread_type,thread_id ORDER BY MAX(ts) DESC LIMIT 300")?;
        let mut rows = stmt.query([])?;
        let mut out = Vec::new();
        while let Some(row) = rows.next()? {
            let kind: String = row.get(0)?; let thread: String = row.get(1)?;
            let (incoming,unread): (u64,u64) = conn.query_row("SELECT COUNT(*),COALESCE(SUM(ts>COALESCE((SELECT ts FROM reads WHERE thread_type=? AND thread_id=?),0)),0) FROM messages WHERE thread_type=? AND thread_id=? AND ((?='group' AND sender_id NOT IN (?,'me','')) OR (?='user' AND sender_id=?))",params![kind,thread,kind,thread,kind,self.uid,kind,thread],|r|Ok((r.get(0)?,r.get(1)?)))?;
            let latest: String = conn.query_row("SELECT raw_json FROM messages WHERE thread_type=? AND thread_id=? ORDER BY ts DESC,rowid DESC LIMIT 1",params![kind,thread],|r|r.get(0))?;
            let last: Value = crate::ingress::heal(&serde_json::from_str(&latest).unwrap_or(json!({})), &self.uid);
            let contact_name = book.as_ref().and_then(|b| b.name(&kind, &thread));
            let incoming_name = if contact_name.is_none() && kind == "user" {
                conn.query_row(
                    "SELECT raw_json FROM messages WHERE thread_type=? AND thread_id=? AND sender_id=? ORDER BY ts DESC,rowid DESC LIMIT 1",
                    params![kind, thread, thread], |r| r.get::<_, String>(0),
                ).optional()?.and_then(|s| serde_json::from_str::<Value>(&s).ok()).and_then(|v| {
                    let name = first(&v, &["sender_name"]);
                    let name = if name.is_empty() { first(&v["raw"], &["dName", "displayName", "zaloName"]) } else { name };
                    is_valid_display_name(&name, &thread).then_some(name)
                })
            } else {
                None
            };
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
            out.push(json!({"thread_type":kind,"thread_id":thread,"count":row.get::<_,u64>(2)?,"incoming_count":incoming,"unread":unread,
                "first_ts":row.get::<_,f64>(3)?,"last_ts":row.get::<_,f64>(4)?,"last_text":first_text(&last,&["text","file_name"]),
                "last_out":last_out,"last_sender_name":resolved_sender,"name":display_name}));
        }
        Ok(out)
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

    /// Giao diện theo tài khoản (đồng bộ giữa các trình duyệt, như Tele). Mọi trường đều tùy chọn; giá trị lạ bị từ chối.
    pub fn appearance(&self) -> Value {
        fs::read(self.dir.join("appearance.json")).ok().and_then(|raw| serde_json::from_slice::<Value>(&raw).ok())
            .and_then(|v| Self::appearance_checked(&v).ok()).unwrap_or_else(|| json!({}))
    }

    pub fn update_appearance(&self, value: &Value) -> Result<Value, &'static str> {
        let settings = Self::appearance_checked(value)?;
        crate::storage::write_private_atomic(&self.dir.join("appearance.json"), &serde_json::to_vec(&settings).unwrap()).map_err(|_| "khong_luu_duoc_giao_dien")?;
        Ok(settings)
    }

    fn appearance_checked(value: &Value) -> Result<Value, &'static str> {
        const CHOICES: [(&str, &[&str]); 8] = [
            ("theme", &["auto","light","dark","midnight","contrast","sepia","forest","amoled","rose","ocean"]), ("font", &["zalo","system","sans","serif","mono","arial","times","georgia","verdana","tahoma","trebuchet","segoe","roboto","calibri","cambria","palatino","garamond","couriernew","consolas","comic","dejavu","noto","liberation"]), ("fscope", &["chat","all"]), ("fsize", &["auto","sm","md","lg","xl"]),
            ("accent", &["ralo","blue","green","purple","orange","pink","teal"]), ("bubble", &["classic","rounded","compact"]),
            ("lh", &["compact","normal","relaxed"]), ("bg", &["plain","pattern","gradient"]),
        ];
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
    fn appearance_is_validated_persisted_per_account_and_rejects_unknown_values() {
        let root = Fixture::new();
        let store = Store::open(&root.0, "fake-own").unwrap();
        assert_eq!(store.appearance(), json!({}), "chưa lưu ⇒ rỗng (trình duyệt dùng bản cục bộ)");
        let saved = store.update_appearance(&json!({"theme":"midnight","font":"times","fscope":"all","size":17,"accent":"teal","bubble":"rounded","lh":"relaxed","bg":"gradient"})).unwrap();
        assert_eq!((saved["theme"].as_str(), saved["font"].as_str(), saved["fscope"].as_str()), (Some("midnight"), Some("times"), Some("all")));
        assert_eq!(Store::open(&root.0, "fake-own").unwrap().appearance()["size"], 17, "lưu bền qua khởi động lại");
        for theme in ["sepia","forest","amoled","rose","ocean"] { assert_eq!(store.update_appearance(&json!({"theme":theme})).unwrap()["theme"], theme, "chủ đề mới phải lưu được"); }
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
    fn storage_mode_settings_validate_persist_and_default_to_local() {
        let root = Fixture::new();
        let store = Store::open(&root.0, "fake-own").unwrap();
        let d = store.retention();
        assert_eq!((d["mode"].as_str(), d["stream_ttl_s"].as_u64(), d["max_cache_mb"].as_u64()), (Some("local"), Some(600), Some(0)));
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
