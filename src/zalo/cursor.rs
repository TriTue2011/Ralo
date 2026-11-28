use std::{fs, io, path::{Path, PathBuf}, sync::Mutex};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde_json::{Value, json};
use crate::storage::write_private_atomic;

#[derive(Clone, Copy)]
pub enum Channel { Msg, Ctrl }
impl Channel { pub fn name(self) -> &'static str { match self { Self::Msg => "msg", Self::Ctrl => "ctrl" } } }

pub fn text(value: &Value) -> String {
    match value { Value::String(v) => v.clone(), Value::Number(v) => v.to_string(), _ => String::new() }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Cursor(Value);

impl Default for Cursor {
    fn default() -> Self { Self(json!({"lastActionId":"1","lastActionIdOther":"1","queues":{}})) }
}

impl Cursor {
    pub fn from_value(value: &Value) -> Self {
        let mut out = Self::default();
        for key in ["lastActionId", "lastActionIdOther"] {
            let val = text(&value[key]); if !val.is_empty() { out.0[key] = json!(val); }
        }
        out.merge_queues(&value["queues"]); out
    }

    fn merge_queues(&mut self, queues: &Value) {
        if let Some(queues) = queues.as_object() {
            for (name, info) in queues {
                if info.is_object() && info.get("lastId").is_some() {
                    let mut entry = json!({"lastId":text(&info["lastId"])});
                    if let Some(ids) = info["ids"].as_array() { entry["ids"] = json!(ids.iter().take(10).map(text).collect::<Vec<_>>()); }
                    self.0["queues"][name] = entry;
                }
            }
        }
    }

    pub fn update(&mut self, data: &Value) {
        let reset = text(&data["resetLastActionId"]);
        if !matches!(reset.as_str(), "" | "0" | "NaN") {
            *self = Self::default(); self.0["lastActionId"] = json!(reset); return;
        }
        for key in ["lastActionId", "lastActionIdOther"] {
            let val = text(&data[key]);
            if !val.is_empty() { self.0[key] = json!(val); }
        }
        self.merge_queues(&data["queueStatus"]);
    }

    pub fn param(&self) -> String {
        let tail = format!("{},1", STANDARD.encode(serde_json::to_vec(&self.0["queues"]).unwrap()));
        format!("{},{},{}", self.0["lastActionId"].as_str().unwrap(), self.0["lastActionIdOther"].as_str().unwrap(),
            percent_encoding::utf8_percent_encode(&tail, percent_encoding::NON_ALPHANUMERIC))
    }
}

pub struct CursorStore { path: PathBuf, data: Mutex<Value>, corrupt: bool }
impl CursorStore {
    pub fn open(dir: &Path) -> Self {
        let path = dir.join("sync_cursor.json");
        let (data, corrupt) = match fs::read(&path) {
            Ok(bytes) => match serde_json::from_slice::<Value>(&bytes) { Ok(v) if v.is_object() => (v, false), _ => (json!({}), true) },
            Err(error) => (json!({}), error.kind() != io::ErrorKind::NotFound),
        };
        Self { path, data: Mutex::new(data), corrupt }
    }

    pub fn load(&self, channel: Channel, uid: &str) -> Cursor {
        let data = self.data.lock().unwrap(); let saved = text(&data["uid"]);
        if !saved.is_empty() && saved != uid { return Cursor::default(); }
        Cursor::from_value(&data[channel.name()])
    }

    pub fn save(&self, channel: Channel, uid: &str, cursor: &Cursor) -> io::Result<()> {
        // Không ghi đè tệp hỏng: cần chủ kho giữ nguyên bytes để phục hồi.
        if self.corrupt { return Err(io::Error::other("tep_cursor_hong")); }
        let mut data = self.data.lock().unwrap();
        let saved = text(&data["uid"]);
        let mut next = if !saved.is_empty() && saved != uid { json!({}) } else { data.clone() };
        next["uid"] = json!(uid);
        for name in ["msg", "ctrl"] { if !next[name].is_object() { next[name] = Cursor::default().0; } }
        next[channel.name()] = cursor.0.clone();
        write_private_atomic(&self.path, &serde_json::to_vec_pretty(&next)?)?;
        *data = next;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::Fixture;
    #[test]
    fn python_wire_two_channels_restart_reset_account_and_corruption() {
        let root = Fixture::new(); let store = CursorStore::open(&root.0);
        let mut msg = Cursor::default(); assert_eq!(msg.param(), "1,1,e30%3D%2C1");
        msg.update(&json!({"lastActionId":42,"lastActionIdOther":"43","queueStatus":{"fake":{"lastId":4,"ids":[1,2]}}}));
        let mut ctrl = Cursor::default(); ctrl.update(&json!({"lastActionId":"99"}));
        std::thread::scope(|s| {
            s.spawn(|| store.save(Channel::Msg,"fake-own",&msg).unwrap());
            s.spawn(|| store.save(Channel::Ctrl,"fake-own",&ctrl).unwrap());
        });
        let restarted = CursorStore::open(&root.0);
        assert_eq!(restarted.load(Channel::Msg,"fake-own"),msg); assert_eq!(restarted.load(Channel::Ctrl,"fake-own"),ctrl);
        assert_eq!(restarted.load(Channel::Msg,"fake-other"),Cursor::default());
        restarted.save(Channel::Msg,"fake-other",&msg).unwrap(); assert_eq!(restarted.load(Channel::Ctrl,"fake-other"),Cursor::default());
        msg.update(&json!({"resetLastActionId":81})); assert_eq!(msg.0,json!({"lastActionId":"81","lastActionIdOther":"1","queues":{}}));
        #[cfg(unix)] { use std::os::unix::fs::PermissionsExt; assert_eq!(fs::metadata(&store.path).unwrap().permissions().mode() & 0o777,0o600); }
        fs::write(&store.path,b"fake-broken-json").unwrap(); let broken = CursorStore::open(&root.0);
        assert_eq!(broken.load(Channel::Msg,"fake-own"),Cursor::default()); assert!(broken.save(Channel::Msg,"fake-own",&msg).is_err());
        assert_eq!(fs::read(&store.path).unwrap(),b"fake-broken-json");
    }

    #[test]
    fn numeric_uid_resets_other_channel_on_account_switch_and_empty_update_preserves_cursor() {
        let root = Fixture::new();
        fs::write(
            root.0.join("sync_cursor.json"),
            br#"{"uid":111,"msg":{"lastActionId":"900","lastActionIdOther":"1","queues":{}},"ctrl":{"lastActionId":"800","lastActionIdOther":"1","queues":{}}}"#,
        ).unwrap();
        let store = CursorStore::open(&root.0);
        let mut cursor = store.load(Channel::Msg, "111");
        assert_eq!(cursor.0["lastActionId"], "900");
        cursor.update(&json!({"lastActionId": ""}));
        assert_eq!(cursor.0["lastActionId"], "900");
        store.save(Channel::Msg, "222", &cursor).unwrap();
        assert_eq!(store.load(Channel::Ctrl, "222"), Cursor::default());
    }
}
