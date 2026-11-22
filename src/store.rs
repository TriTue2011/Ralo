//! Schema và khóa chống trùng tương thích message_store.py (Python).
use std::{fs::{self, OpenOptions}, path::{Path, PathBuf}, sync::Mutex, time::Duration};
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Value, json};
use crate::{auth, zalo::cursor::text};

const SCHEMA: &str = "CREATE TABLE IF NOT EXISTS meta (key TEXT PRIMARY KEY, value TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS messages (
 thread_type TEXT NOT NULL, thread_id TEXT NOT NULL, dedup_key TEXT NOT NULL,
 sender_id TEXT NOT NULL DEFAULT '', msg_id TEXT NOT NULL DEFAULT '', global_msg_id TEXT NOT NULL DEFAULT '',
 msg_type TEXT NOT NULL DEFAULT '', content TEXT NOT NULL DEFAULT '', ts REAL NOT NULL DEFAULT 0,
 raw_json TEXT NOT NULL DEFAULT '{}', PRIMARY KEY (thread_type, thread_id, dedup_key));
CREATE INDEX IF NOT EXISTS idx_messages_thread_ts ON messages (thread_type, thread_id, ts DESC);
CREATE TABLE IF NOT EXISTS reads (thread_type TEXT NOT NULL, thread_id TEXT NOT NULL, ts REAL NOT NULL DEFAULT 0,
 PRIMARY KEY (thread_type, thread_id));";
const MAX_MESSAGE: usize = 256 * 1024;

pub fn first(value: &Value, keys: &[&str]) -> String {
    keys.iter().map(|key| text(&value[key])).find(|v| !v.is_empty() && v != "0").unwrap_or_default()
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

#[derive(Debug, PartialEq, Eq)]
pub enum Error { Io, Database, Account, TooLarge }
impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self { Self::Io => "khong_mo_duoc_kho_tin", Self::Database => "loi_kho_tin", Self::Account => "kho_tin_khac_tai_khoan", Self::TooLarge => "tin_nhan_qua_lon" })
    }
}
impl From<rusqlite::Error> for Error { fn from(_: rusqlite::Error) -> Self { Self::Database } }

pub struct Store { conn: Mutex<Connection>, path: PathBuf, uid: String, dir: PathBuf }

impl Store {
    pub fn open(dir: &Path, uid: &str) -> Result<Self, Error> {
        let path = dir.join("messages.db");
        match Self::at(dir, path, uid) {
            // Bảo toàn DB tài khoản cũ thay vì DELETE như Python. Không để lẫn lịch sử.
            Err(Error::Account) => Self::at(dir, dir.join(format!("messages-{}.db",auth::digest(uid))), uid),
            other => other,
        }
    }

    fn at(dir: &Path, path: PathBuf, uid: &str) -> Result<Self, Error> {
        let mut options = OpenOptions::new(); options.read(true).write(true).create(true).truncate(false);
        #[cfg(unix)] { use std::os::unix::fs::OpenOptionsExt; options.mode(0o600); }
        let file = options.open(&path).map_err(|_| Error::Io)?;
        #[cfg(unix)] { use std::os::unix::fs::PermissionsExt; file.set_permissions(fs::Permissions::from_mode(0o600)).map_err(|_| Error::Io)?; }
        let conn = Connection::open(&path)?;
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
        Ok(Self { conn: Mutex::new(conn), path, uid: uid.into(), dir: dir.into() })
    }

    pub fn record(&self, kind: &str, thread: &str, message: &Value) -> Result<bool, Error> {
        let raw = serde_json::to_string(message).map_err(|_| Error::Database)?;
        if raw.len() > MAX_MESSAGE { return Err(Error::TooLarge); }
        let max = self.retention()["max_per_thread"].as_u64().unwrap_or(20000);
        let mut conn = self.conn.lock().unwrap();
        let tx = conn.transaction()?;
        let inserted = tx.execute("INSERT OR IGNORE INTO messages(thread_type,thread_id,dedup_key,sender_id,msg_id,global_msg_id,msg_type,content,ts,raw_json) VALUES(?,?,?,?,?,?,?,?,?,?)",
            params![kind,thread,dedup_key(message),text(&message["sender_id"]),first(message,&["id","client_id"]),text(&message["global_msg_id"]),first(message,&["msg_type","kind"]),first(message,&["text","file_name"]),message["time"].as_f64().unwrap_or(0.0),raw])?;
        if inserted > 0 && max > 0 {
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
        let mut out: Vec<Value> = raw.into_iter().take(count).filter_map(|s| serde_json::from_str(&s).ok()).filter(Value::is_object).collect();
        out.reverse();
        Ok((out,more))
    }

    pub fn mark_read(&self, kind: &str, thread: &str) -> Result<(), Error> {
        self.conn.lock().unwrap().execute("INSERT OR REPLACE INTO reads(thread_type,thread_id,ts) VALUES(?,?,MAX(?,COALESCE((SELECT MAX(ts) FROM messages WHERE thread_type=? AND thread_id=?),0)))",params![kind,thread,auth::now(),kind,thread])?;
        Ok(())
    }

    pub fn change_message(&self, kind: &str, thread: &str, content: &Value, delete: bool) -> Result<Vec<String>, Error> {
        let items = content.as_array().cloned().unwrap_or_else(||vec![content.clone()]);
        let mut conn=self.conn.lock().unwrap();let tx=conn.transaction()?;let mut changed=Vec::new();
        for item in items {
            let gid=first(&item,&["globalDelMsgId","globalMsgId","msgId"]); let cid=first(&item,&["clientDelMsgId","cliMsgId"]);
            if gid.is_empty() && cid.is_empty(){continue;}
            let mut stmt=tx.prepare("SELECT dedup_key,raw_json FROM messages WHERE thread_type=? AND thread_id=? AND ((?<>'' AND (msg_id=? OR global_msg_id=? OR json_extract(raw_json,'$.raw.msgId')=?)) OR (?<>'' AND json_extract(raw_json,'$.raw.cliMsgId')=?))")?;
            let rows=stmt.query_map(params![kind,thread,gid,gid,gid,gid,cid,cid],|r|Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?)))?.collect::<Result<Vec<_>,_>>()?;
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

    pub fn threads(&self) -> Result<Vec<Value>, Error> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare("SELECT thread_type,thread_id,COUNT(*),MIN(ts),MAX(ts) FROM messages WHERE thread_id NOT IN ('','0') GROUP BY thread_type,thread_id ORDER BY MAX(ts) DESC LIMIT 300")?;
        let mut rows = stmt.query([])?;
        let mut out = Vec::new();
        while let Some(row) = rows.next()? {
            let kind: String = row.get(0)?; let thread: String = row.get(1)?;
            let (incoming,unread): (u64,u64) = conn.query_row("SELECT COUNT(*),COALESCE(SUM(ts>COALESCE((SELECT ts FROM reads WHERE thread_type=? AND thread_id=?),0)),0) FROM messages WHERE thread_type=? AND thread_id=? AND ((?='group' AND sender_id NOT IN (?,'me','')) OR (?='user' AND sender_id=?))",params![kind,thread,kind,thread,kind,self.uid,kind,thread],|r|Ok((r.get(0)?,r.get(1)?)))?;
            let latest: String = conn.query_row("SELECT raw_json FROM messages WHERE thread_type=? AND thread_id=? ORDER BY ts DESC,rowid DESC LIMIT 1",params![kind,thread],|r|r.get(0))?;
            let last: Value = serde_json::from_str(&latest).unwrap_or(json!({}));
            out.push(json!({"thread_type":kind,"thread_id":thread,"count":row.get::<_,u64>(2)?,"incoming_count":incoming,"unread":unread,
                "first_ts":row.get::<_,f64>(3)?,"last_ts":row.get::<_,f64>(4)?,"last_text":first(&last,&["text","file_name"]),
                "last_out":last["is_self"].as_bool().unwrap_or(false),"last_sender_name":text(&last["sender_name"]),"name":text(&last["sender_name"])}));
        }
        Ok(out)
    }

    pub fn retention(&self) -> Value {
        let mut settings = json!({"messages_days":365,"max_per_thread":20000,"files_days":30,"sync_days":7});
        if let Ok(raw) = fs::read(self.dir.join("retention.json")) {
            if let Ok(value) = serde_json::from_slice::<Value>(&raw) {
                for (key,max) in [("messages_days",3650),("max_per_thread",500000),("files_days",3650),("sync_days",365)] {
                    if let Some(n) = value[key].as_u64() { settings[key] = json!(n.min(max)); }
                }
            }
        }
        settings
    }

    pub fn update_retention(&self, value: &Value) -> Result<Value, &'static str> {
        if !value.is_object() { return Err("cai_dat_phai_la_object"); }
        let mut settings = self.retention();
        for (key,max) in [("messages_days",3650),("max_per_thread",500000),("files_days",3650),("sync_days",365)] {
            if let Some(v) = value.get(key) { settings[key] = json!(v.as_u64().filter(|n| *n <= max).ok_or("cai_dat_retention_khong_hop_le")?); }
        }
        crate::storage::write_private_atomic(&self.dir.join("retention.json"),&serde_json::to_vec(&settings).unwrap()).map_err(|_|"khong_luu_duoc_retention")?;
        Ok(settings)
    }

    pub fn prune(&self, now: f64) -> Result<usize, Error> {
        let settings = self.retention(); let days = settings["messages_days"].as_u64().unwrap(); let max = settings["max_per_thread"].as_u64().unwrap();
        let mut conn = self.conn.lock().unwrap(); let tx = conn.transaction()?; let mut deleted = 0;
        if days > 0 { deleted += tx.execute("DELETE FROM messages WHERE ts>0 AND ts<?",[now - days as f64 * 86400.0])?; }
        if max > 0 {
            deleted += tx.execute("DELETE FROM messages WHERE rowid IN (SELECT rowid FROM (SELECT rowid, ROW_NUMBER() OVER (PARTITION BY thread_type,thread_id ORDER BY ts DESC,rowid DESC) AS n FROM messages) WHERE n>?)",[max])?;
        }
        tx.commit()?; Ok(deleted)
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
}

// M7: exact attachment lookup on the already account-bound database.
impl Store {
    pub(crate) fn m7_attachment(&self, kind: &str, thread: &str, id: &str) -> Result<Option<Value>, Error> {
        let raw: Option<String> = self.conn.lock().unwrap().query_row(
            "SELECT raw_json FROM messages WHERE thread_type=? AND thread_id=? AND (msg_id=? OR global_msg_id=?) ORDER BY ts DESC,rowid DESC LIMIT 1",
            params![kind,thread,id,id], |row| row.get(0)).optional()?;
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
