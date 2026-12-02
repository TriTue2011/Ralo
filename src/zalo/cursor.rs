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

/// Con trỏ đơn điệu: giá trị mới chỉ thay giá trị cũ khi lớn hơn (so dạng số khi parse được).
/// Giá trị không parse được dạng số giữ hành vi cũ (ghi đè) để không đổi ngữ nghĩa các id lạ.
fn moi_hon(cu: &Value, moi: &Value) -> bool {
    match (text(cu).parse::<i64>(), text(moi).parse::<i64>()) {
        (Ok(cu), Ok(moi)) => moi > cu,
        _ => true,
    }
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
                    // 2-15: lastId của hàng đợi cũng đơn điệu — frame đến sau mang lastId cũ hơn
                    // không được lùi mục đã lưu.
                    if let Some(old) = self.0["queues"][name].get("lastId") {
                        if !moi_hon(old, &info["lastId"]) { continue; }
                    }
                    let mut entry = json!({"lastId":text(&info["lastId"])});
                    if let Some(ids) = info["ids"].as_array() { entry["ids"] = json!(ids.iter().take(10).map(text).collect::<Vec<_>>()); }
                    self.0["queues"][name] = entry;
                }
            }
        }
    }

    /// Gộp con trỏ mới vào con trỏ hiện tại theo nguyên tắc đơn điệu từng trường
    /// (chỉ lấy giá trị mới khi mới hơn, so dạng số khi parse được). Dùng ở
    /// `CursorStore::save` để hai writer (WS/poll) ghi cùng kênh không làm lùi nhau.
    pub fn merge_newer(&mut self, other: &Cursor) {
        for key in ["lastActionId", "lastActionIdOther"] {
            if moi_hon(&self.0[key], &other.0[key]) { self.0[key] = other.0[key].clone(); }
        }
        self.merge_queues(&other.0["queues"]);
    }

    pub fn update(&mut self, data: &Value) {
        let reset = text(&data["resetLastActionId"]);
        if !matches!(reset.as_str(), "" | "0" | "NaN") {
            *self = Self::default(); self.0["lastActionId"] = json!(reset); return;
        }
        for key in ["lastActionId", "lastActionIdOther"] {
            let val = text(&data[key]);
            // 2-15: chỉ tăng khi giá trị mới lớn hơn (so dạng số khi parse được);
            // frame đến sau mang id cũ hơn không được lùi con trỏ.
            if !val.is_empty() && moi_hon(&self.0[key], &json!(val)) { self.0[key] = json!(val); }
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
        // 2-15: lưu max(đã lưu, mới) từng trường, nguyên tử dưới mutex của store — writer
        // đến sau mang giá trị cũ hơn (WS/poll lệch nhau) không được lùi con trỏ đã lưu.
        let mut effective = Cursor::from_value(&next[channel.name()]);
        effective.merge_newer(cursor);
        next[channel.name()] = effective.0.clone();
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

    #[test]
    fn update_khong_lui_khi_frame_mang_last_action_id_cu_hon() {
        let mut cursor = Cursor::default();
        cursor.update(&json!({"lastActionId": 120, "lastActionIdOther": 50}));
        assert_eq!(cursor.0["lastActionId"], "120");
        // Frame WS đến sau mang lastActionId cũ hơn: con trỏ không được lùi.
        cursor.update(&json!({"lastActionId": 110}));
        assert_eq!(cursor.0["lastActionId"], "120");
        cursor.update(&json!({"lastActionIdOther": 40}));
        assert_eq!(cursor.0["lastActionIdOther"], "50");
        // Giá trị mới lớn hơn vẫn tăng bình thường.
        cursor.update(&json!({"lastActionId": 130, "lastActionIdOther": 60}));
        assert_eq!(cursor.0["lastActionId"], "130");
        assert_eq!(cursor.0["lastActionIdOther"], "60");
        // Giá trị không parse được dạng số giữ hành vi cũ (ghi đè).
        cursor.update(&json!({"lastActionId": "recovered"}));
        assert_eq!(cursor.0["lastActionId"], "recovered");
        // Server chủ động reset vẫn có hiệu lực.
        cursor.update(&json!({"resetLastActionId": 81}));
        assert_eq!(cursor.0["lastActionId"], "81");
        // Hàng đợi: lastId cũ hơn không lùi, lớn hơn thì tăng.
        cursor.update(&json!({"queueStatus": {"q": {"lastId": 7, "ids": [7]}}}));
        cursor.update(&json!({"queueStatus": {"q": {"lastId": 5, "ids": [5]}}}));
        assert_eq!(cursor.0["queues"]["q"]["lastId"], "7");
        cursor.update(&json!({"queueStatus": {"q": {"lastId": 9, "ids": [9]}}}));
        assert_eq!(cursor.0["queues"]["q"]["lastId"], "9");
    }

    #[test]
    fn hai_writer_lech_nhau_store_khong_lui() {
        let root = Fixture::new();
        let store = CursorStore::open(&root.0);
        // Poll lưu Msg = 120 trước.
        let mut poll_cursor = Cursor::default();
        poll_cursor.update(&json!({"lastActionId": 120}));
        store.save(Channel::Msg, "fake-own", &poll_cursor).unwrap();
        assert_eq!(store.load(Channel::Msg, "fake-own").0["lastActionId"], "120");
        // WS giữ bản sao cục bộ cũ (100), frame đến sau mang 110: lưu xong store vẫn 120.
        let mut ws_cursor = Cursor::default();
        ws_cursor.update(&json!({"lastActionId": 100}));
        ws_cursor.update(&json!({"lastActionId": 110}));
        store.save(Channel::Msg, "fake-own", &ws_cursor).unwrap();
        assert_eq!(store.load(Channel::Msg, "fake-own").0["lastActionId"], "120");
        // WS nhận frame mới hơn (130) thì store tăng lên 130.
        ws_cursor.update(&json!({"lastActionId": 130}));
        store.save(Channel::Msg, "fake-own", &ws_cursor).unwrap();
        assert_eq!(store.load(Channel::Msg, "fake-own").0["lastActionId"], "130");
        // Hai writer ghi đồng thời, lệch nhau: giá trị cuối vẫn là max.
        let shared = std::sync::Arc::new(CursorStore::open(&root.0));
        std::thread::scope(|s| {
            for i in 0..8 {
                let st = shared.clone();
                s.spawn(move || {
                    let mut c = Cursor::default();
                    c.update(&json!({"lastActionId": 110 + i}));
                    st.save(Channel::Msg, "fake-own", &c).unwrap();
                    let mut d = Cursor::default();
                    d.update(&json!({"lastActionId": 130}));
                    st.save(Channel::Msg, "fake-own", &d).unwrap();
                });
            }
        });
        assert_eq!(shared.load(Channel::Msg, "fake-own").0["lastActionId"], "130");
    }
}
