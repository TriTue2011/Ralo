use std::{
    collections::HashMap,
    fs, io,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, OnceLock, Weak,
        atomic::{AtomicU64, Ordering},
    },
};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde_json::{Value, json};
use crate::storage::write_private_atomic;

static PATH_STATES: OnceLock<Mutex<HashMap<PathBuf, Weak<Mutex<Value>>>>> = OnceLock::new();

fn next_reset_token() -> u64 {
    static SALT: OnceLock<u64> = OnceLock::new();
    static SEQ: AtomicU64 = AtomicU64::new(1);
    let salt = *SALT.get_or_init(|| {
        let mut bytes = [0u8; 8];
        if getrandom::fill(&mut bytes).is_ok() {
            u64::from_le_bytes(bytes)
        } else {
            0x9e37_79b9_7f4a_7c15
        }
    });
    loop {
        let seq = SEQ.fetch_add(1, Ordering::Relaxed);
        let token = salt ^ seq;
        if token != 0 {
            return token;
        }
    }
}

fn path_lock_key(path: &Path) -> PathBuf {
    if let (Some(parent), Some(name)) = (path.parent(), path.file_name()) {
        let dir = if parent.as_os_str().is_empty() { Path::new(".") } else { parent };
        if let Ok(canon_dir) = fs::canonicalize(dir) {
            return canon_dir.join(name);
        }
    }
    path.to_path_buf()
}

fn path_state(path: &Path) -> Arc<Mutex<Value>> {
    let key = path_lock_key(path);
    let table = PATH_STATES.get_or_init(|| Mutex::new(HashMap::new()));
    let mut map = table.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(existing) = map.get(&key).and_then(Weak::upgrade) {
        return existing;
    }
    map.retain(|_, w| w.strong_count() > 0);
    let state = Arc::new(Mutex::new(json!({})));
    map.insert(key, Arc::downgrade(&state));
    state
}

#[derive(Clone, Copy)]
pub enum Channel { Msg, Ctrl }
impl Channel { pub fn name(self) -> &'static str { match self { Self::Msg => "msg", Self::Ctrl => "ctrl" } } }

pub fn text(value: &Value) -> String {
    match value { Value::String(v) => v.clone(), Value::Number(v) => v.to_string(), _ => String::new() }
}

#[derive(Clone, Debug, Default)]
struct ResetMeta {
    base_epoch: Option<u64>,
    token: Option<u64>,
    ancestor_tokens: Vec<u64>,
}

#[derive(Clone, Debug)]
pub struct Cursor(Value, u64, ResetMeta);

impl PartialEq for Cursor {
    fn eq(&self, other: &Self) -> bool {
        self.0 == other.0 && self.1 == other.1
    }
}

impl Default for Cursor {
    fn default() -> Self {
        Self(
            json!({"lastActionId":"1","lastActionIdOther":"1","queues":{}}),
            0,
            ResetMeta::default(),
        )
    }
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
    pub fn epoch(&self) -> u64 { self.1 }

    pub fn base_epoch(&self) -> u64 { self.2.base_epoch.unwrap_or(self.1) }

    fn to_stored_value(&self) -> Value {
        let mut val = self.0.clone();
        if self.1 > 0 { val["resetEpoch"] = json!(self.1); }
        if let Some(tok) = self.2.token { val["resetToken"] = json!(tok); }
        val
    }

    pub fn sync_from(&mut self, other: &Cursor) {
        if other.1 > self.1 {
            *self = Self(
                other.0.clone(),
                other.1,
                ResetMeta {
                    base_epoch: None,
                    token: other.2.token,
                    ancestor_tokens: Vec::new(),
                },
            );
        } else if other.1 == self.1 {
            self.merge_newer(other);
            if self.2.token.is_none() {
                self.2.token = other.2.token;
            }
        }
    }

    fn apply_from_base(&mut self, base_epoch: u64, incoming: &Cursor) -> bool {
        if incoming.2.base_epoch.is_some()
            && incoming.2.token.is_some()
            && incoming.2.token == self.2.token
            && incoming.1 == self.1
        {
            let before = self.0.clone();
            self.merge_newer(incoming);
            return self.0 != before;
        }
        if incoming.2.base_epoch.is_some()
            && self.2.token.is_some_and(|tok| incoming.2.ancestor_tokens.contains(&tok))
            && incoming.1 > self.1
        {
            let next_epoch = self.1.saturating_add(1).max(incoming.1);
            *self = Self(
                incoming.0.clone(),
                next_epoch,
                ResetMeta {
                    base_epoch: None,
                    token: incoming.2.token,
                    ancestor_tokens: Vec::new(),
                },
            );
            return true;
        }
        let effective_base = match incoming.2.base_epoch {
            Some(rb) => base_epoch.min(rb),
            None => base_epoch,
        };
        let is_reset = incoming.2.base_epoch.is_some() || incoming.1 > effective_base;
        if effective_base < self.1 {
            return false;
        }
        if effective_base == self.1 {
            if is_reset {
                let next_epoch = self.1.saturating_add(1).max(incoming.1);
                *self = Self(
                    incoming.0.clone(),
                    next_epoch,
                    ResetMeta {
                        base_epoch: None,
                        token: incoming.2.token,
                        ancestor_tokens: Vec::new(),
                    },
                );
                return true;
            }
            let before = self.0.clone();
            self.merge_newer(incoming);
            return self.0 != before;
        }
        let next_epoch = if is_reset {
            effective_base.saturating_add(1).max(incoming.1)
        } else {
            incoming.1.max(effective_base)
        };
        *self = Self(
            incoming.0.clone(),
            next_epoch,
            ResetMeta {
                base_epoch: None,
                token: incoming.2.token,
                ancestor_tokens: Vec::new(),
            },
        );
        true
    }

    fn epoch_from_value(value: &Value) -> u64 {
        value
            .get("resetEpoch")
            .and_then(|v| v.as_u64().or_else(|| v.as_str().and_then(|s| s.parse::<u64>().ok())))
            .unwrap_or(0)
    }

    fn token_from_value(value: &Value) -> Option<u64> {
        value
            .get("resetToken")
            .and_then(|v| v.as_u64().or_else(|| v.as_str().and_then(|s| s.parse::<u64>().ok())))
            .filter(|t| *t > 0)
    }

    pub fn from_value(value: &Value) -> Self {
        let mut out = Self::default();
        for key in ["lastActionId", "lastActionIdOther"] {
            let val = text(&value[key]); if !val.is_empty() { out.0[key] = json!(val); }
        }
        out.merge_queues(&value["queues"]);
        out.1 = Self::epoch_from_value(value);
        out.2 = ResetMeta {
            base_epoch: None,
            token: Self::token_from_value(value),
            ancestor_tokens: Vec::new(),
        };
        out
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
            let base = self.2.base_epoch.unwrap_or(self.1);
            let mut ancestors = std::mem::take(&mut self.2.ancestor_tokens);
            if let Some(prev) = self.2.token
                && !ancestors.contains(&prev)
            {
                if ancestors.len() >= 64 {
                    ancestors.remove(1);
                }
                ancestors.push(prev);
            }
            let next_epoch = self.1.saturating_add(1);
            *self = Self::default();
            self.0["lastActionId"] = json!(reset);
            self.1 = next_epoch;
            self.2 = ResetMeta {
                base_epoch: Some(base),
                token: Some(next_reset_token()),
                ancestor_tokens: ancestors,
            };
            return;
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

pub struct CursorStore {
    path: PathBuf,
    data: Arc<Mutex<Value>>,
    corrupt: bool,
}
impl CursorStore {
    pub fn open(dir: &Path) -> Self {
        let path = dir.join("sync_cursor.json");
        let data = path_state(&path);
        let corrupt = {
            let mut guard = data.lock().unwrap_or_else(|e| e.into_inner());
            match fs::read(&path) {
                Ok(bytes) => match serde_json::from_slice::<Value>(&bytes) {
                    Ok(v) if v.is_object() => {
                        *guard = v;
                        false
                    }
                    _ => true,
                },
                Err(error) if error.kind() == io::ErrorKind::NotFound => {
                    *guard = json!({});
                    false
                }
                Err(_) => true,
            }
        };
        Self { path, data, corrupt }
    }

    pub fn load(&self, channel: Channel, uid: &str) -> Cursor {
        if self.corrupt {
            return Cursor::default();
        }
        let data = self.data.lock().unwrap_or_else(|e| e.into_inner());
        let saved = text(&data["uid"]);
        if !saved.is_empty() && saved != uid { return Cursor::default(); }
        Cursor::from_value(&data[channel.name()])
    }

    pub fn epoch(&self, channel: Channel, uid: &str) -> u64 {
        if self.corrupt {
            return 0;
        }
        let data = self.data.lock().unwrap_or_else(|e| e.into_inner());
        let saved = text(&data["uid"]);
        if !saved.is_empty() && saved != uid {
            return 0;
        }
        Cursor::epoch_from_value(&data[channel.name()])
    }

    pub fn save(&self, channel: Channel, uid: &str, cursor: &Cursor) -> io::Result<()> {
        self.save_with_base_checked(channel, uid, cursor.base_epoch(), cursor).map(|_| ())
    }

    pub fn save_with_base(&self, channel: Channel, uid: &str, base_epoch: u64, cursor: &Cursor) -> io::Result<()> {
        self.save_with_base_checked(channel, uid, base_epoch, cursor).map(|_| ())
    }

    pub fn save_with_base_checked(&self, channel: Channel, uid: &str, base_epoch: u64, cursor: &Cursor) -> io::Result<(Cursor, bool)> {
        // Không ghi đè tệp hỏng: cần chủ kho giữ nguyên bytes để phục hồi.
        if self.corrupt { return Err(io::Error::other("tep_cursor_hong")); }
        let mut data = self.data.lock().unwrap_or_else(|e| e.into_inner());
        let disk_data = match fs::read(&self.path) {
            Ok(bytes) => match serde_json::from_slice::<Value>(&bytes) {
                Ok(v) if v.is_object() => Some(v),
                _ => return Err(io::Error::other("tep_cursor_hong")),
            },
            Err(error) if error.kind() == io::ErrorKind::NotFound => None,
            Err(error) => return Err(error),
        };
        let mut next = {
            let current = disk_data.as_ref().unwrap_or(&*data);
            let saved = text(&current["uid"]);
            let mut next = if !saved.is_empty() && saved != uid { json!({}) } else { current.clone() };
            next["uid"] = json!(uid);
            for name in ["msg", "ctrl"] {
                if !next[name].is_object() {
                    next[name] = Cursor::default().0;
                }
            }
            next
        };
        // H2: đồng bộ theo (resetEpoch, monotonic) dưới khoá state dùng chung theo đường dẫn — reset có epoch mới
        // thắng bản sao cũ và xóa sạch lastActionIdOther/queues; cùng epoch vẫn giữ đơn điệu.
        let mut effective = Cursor::from_value(&next[channel.name()]);
        let applied = effective.apply_from_base(base_epoch, cursor);
        if applied {
            next[channel.name()] = effective.to_stored_value();
        }
        if disk_data.as_ref() == Some(&next) {
            *data = next;
            return Ok((effective, applied));
        }
        write_private_atomic(&self.path, &serde_json::to_vec_pretty(&next)?)?;
        *data = next;
        Ok((effective, applied))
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

    #[test]
    fn reset_cursor_duoc_luu_va_nap_lai_cho_ca_msg_ctrl_va_xoa_queue() {
        let root = Fixture::new();
        let store = CursorStore::open(&root.0);
        let mut msg = Cursor::default();
        msg.update(&json!({"lastActionId": 200, "lastActionIdOther": 40, "queueStatus": {"q": {"lastId": 7, "ids": [7]}}}));
        store.save(Channel::Msg, "fake-own", &msg).unwrap();
        let mut ctrl = Cursor::default();
        ctrl.update(&json!({"lastActionId": 300, "lastActionIdOther": 60, "queueStatus": {"cq": {"lastId": 9, "ids": [9]}}}));
        store.save(Channel::Ctrl, "fake-own", &ctrl).unwrap();

        msg.update(&json!({"resetLastActionId": "81"}));
        store.save(Channel::Msg, "fake-own", &msg).unwrap();
        let loaded_msg = store.load(Channel::Msg, "fake-own");
        assert_eq!(loaded_msg.param(), "81,1,e30%3D%2C1");
        assert_eq!(loaded_msg.epoch(), 1);

        let reopened = CursorStore::open(&root.0);
        let reopened_msg = reopened.load(Channel::Msg, "fake-own");
        assert_eq!(reopened_msg.param(), "81,1,e30%3D%2C1");
        assert_eq!(reopened_msg.epoch(), 1);
        assert_eq!(reopened_msg.0["queues"], json!({}));
        let reopened_ctrl = reopened.load(Channel::Ctrl, "fake-own");
        assert_eq!(reopened_ctrl.0["lastActionId"], "300");
        assert_eq!(reopened_ctrl.0["lastActionIdOther"], "60");
        assert_eq!(reopened_ctrl.0["queues"]["cq"]["lastId"], "9");
        assert_eq!(reopened_ctrl.epoch(), 0);

        ctrl.update(&json!({"resetLastActionId": 55}));
        reopened.save(Channel::Ctrl, "fake-own", &ctrl).unwrap();
        let reopened2 = CursorStore::open(&root.0);
        let reopened_ctrl2 = reopened2.load(Channel::Ctrl, "fake-own");
        assert_eq!(reopened_ctrl2.param(), "55,1,e30%3D%2C1");
        assert_eq!(reopened_ctrl2.epoch(), 1);
        assert_eq!(reopened_ctrl2.0["queues"], json!({}));

        let mut msg = reopened2.load(Channel::Msg, "fake-own");
        msg.update(&json!({"lastActionId": 95, "queueStatus": {"q2": {"lastId": 2, "ids": [2]}}}));
        reopened2.save(Channel::Msg, "fake-own", &msg).unwrap();
        let reopened3 = CursorStore::open(&root.0);
        let mut msg2 = reopened3.load(Channel::Msg, "fake-own");
        assert_eq!(msg2.0["lastActionId"], "95");
        assert_eq!(msg2.0["queues"]["q2"]["lastId"], "2");
        assert_eq!(msg2.epoch(), 1);

        msg2.update(&json!({"resetLastActionId": "40"}));
        reopened3.save(Channel::Msg, "fake-own", &msg2).unwrap();
        let reopened4 = CursorStore::open(&root.0);
        let msg3 = reopened4.load(Channel::Msg, "fake-own");
        assert_eq!(msg3.param(), "40,1,e30%3D%2C1");
        assert_eq!(msg3.epoch(), 2);
        assert_eq!(msg3.0["queues"], json!({}));
    }

    #[test]
    fn hai_writer_ws_va_poll_khong_hoi_sinh_cursor_cu_sau_reset_nhung_van_chong_lui_cung_epoch() {
        let root = Fixture::new();
        let store = CursorStore::open(&root.0);
        let mut init = Cursor::default();
        init.update(&json!({"lastActionId": 200, "lastActionIdOther": 40, "queueStatus": {"q": {"lastId": 7, "ids": [7]}}}));
        store.save(Channel::Msg, "fake-own", &init).unwrap();

        let mut poll_cursor = store.load(Channel::Msg, "fake-own");
        let mut ws_cursor = store.load(Channel::Msg, "fake-own");

        poll_cursor.update(&json!({"resetLastActionId": "81"}));
        store.save(Channel::Msg, "fake-own", &poll_cursor).unwrap();
        poll_cursor = store.load(Channel::Msg, "fake-own");
        assert_eq!(poll_cursor.param(), "81,1,e30%3D%2C1");
        assert_eq!(poll_cursor.epoch(), 1);

        ws_cursor.update(&json!({"lastActionId": 250, "lastActionIdOther": 50, "queueStatus": {"q": {"lastId": 8, "ids": [8]}}}));
        assert_eq!(ws_cursor.epoch(), 0);
        store.save(Channel::Msg, "fake-own", &ws_cursor).unwrap();
        let after_stale = store.load(Channel::Msg, "fake-own");
        assert_eq!(after_stale.param(), "81,1,e30%3D%2C1");
        assert_eq!(after_stale.epoch(), 1);

        ws_cursor = store.load(Channel::Msg, "fake-own");
        assert_eq!(ws_cursor.param(), "81,1,e30%3D%2C1");
        assert_eq!(ws_cursor.epoch(), 1);

        poll_cursor.update(&json!({"lastActionId": 120}));
        store.save(Channel::Msg, "fake-own", &poll_cursor).unwrap();
        ws_cursor.update(&json!({"lastActionId": 110}));
        store.save(Channel::Msg, "fake-own", &ws_cursor).unwrap();
        let mid = store.load(Channel::Msg, "fake-own");
        assert_eq!(mid.0["lastActionId"], "120");
        assert_eq!(mid.epoch(), 1);

        ws_cursor.update(&json!({"lastActionId": 130}));
        store.save(Channel::Msg, "fake-own", &ws_cursor).unwrap();
        let reopened = CursorStore::open(&root.0).load(Channel::Msg, "fake-own");
        assert_eq!(reopened.param(), "130,1,e30%3D%2C1");
        assert_eq!(reopened.epoch(), 1);

        let mut stale = init.clone();
        assert_eq!(stale.epoch(), 0);
        stale.sync_from(&store.load(Channel::Msg, "fake-own"));
        assert_eq!(stale.param(), "130,1,e30%3D%2C1");
        assert_eq!(stale.epoch(), 1);
    }

    #[test]
    fn h2_base_api_reset_save_reopen_conflicting_resets_and_two_stores() {
        let root = Fixture::new();
        let store = CursorStore::open(&root.0);
        let mut msg = Cursor::default();
        msg.update(&json!({"lastActionId": 200, "lastActionIdOther": 40, "queueStatus": {"q": {"lastId": 7, "ids": [7]}}}));
        store.save(Channel::Msg, "fake-own", &msg).unwrap();
        let mut ctrl = Cursor::default();
        ctrl.update(&json!({"lastActionId": 300, "lastActionIdOther": 60, "queueStatus": {"cq": {"lastId": 9, "ids": [9]}}}));
        store.save(Channel::Ctrl, "fake-own", &ctrl).unwrap();

        let mut ws_msg = store.load(Channel::Msg, "fake-own");
        let mut poll_msg = store.load(Channel::Msg, "fake-own");
        ws_msg.update(&json!({"resetLastActionId": "81"}));
        store.save(Channel::Msg, "fake-own", &ws_msg).unwrap();
        let reopened = CursorStore::open(&root.0);
        let reopened_msg = reopened.load(Channel::Msg, "fake-own");
        assert_eq!(reopened_msg.param(), "81,1,e30%3D%2C1");
        assert_eq!(reopened_msg.0["queues"], json!({}));

        let mut ctrl_reset = reopened.load(Channel::Ctrl, "fake-own");
        ctrl_reset.update(&json!({"resetLastActionId": 55}));
        reopened.save(Channel::Ctrl, "fake-own", &ctrl_reset).unwrap();
        let reopened_ctrl = CursorStore::open(&root.0).load(Channel::Ctrl, "fake-own");
        assert_eq!(reopened_ctrl.param(), "55,1,e30%3D%2C1");
        assert_eq!(reopened_ctrl.0["queues"], json!({}));

        // Finding 1: hai writer cùng xuất phát từ 200 cùng nhận reset; WS lưu "81" trước,
        // poll đến muộn mang reset "180" từ bản sao trước reset không được ghi đè "81".
        poll_msg.update(&json!({"resetLastActionId": "180"}));
        store.save(Channel::Msg, "fake-own", &poll_msg).unwrap();
        assert_eq!(CursorStore::open(&root.0).load(Channel::Msg, "fake-own").param(), "81,1,e30%3D%2C1");

        // Finding 3: hai CursorStore mở riêng trên cùng tệp ở 200; store_a lưu reset "81",
        // store_b lưu "201" sau đó vẫn phải đối chiếu đĩa và giữ "81".
        let root2 = Fixture::new();
        let init_store = CursorStore::open(&root2.0);
        let mut init = Cursor::default();
        init.update(&json!({"lastActionId": 200, "lastActionIdOther": 40, "queueStatus": {"q": {"lastId": 7, "ids": [7]}}}));
        init_store.save(Channel::Msg, "fake-own", &init).unwrap();

        let store_a = CursorStore::open(&root2.0);
        let store_b = CursorStore::open(&root2.0);
        let mut cursor_a = store_a.load(Channel::Msg, "fake-own");
        let mut cursor_b = store_b.load(Channel::Msg, "fake-own");
        cursor_a.update(&json!({"resetLastActionId": "81"}));
        store_a.save(Channel::Msg, "fake-own", &cursor_a).unwrap();
        cursor_b.update(&json!({"lastActionId": 201}));
        store_b.save(Channel::Msg, "fake-own", &cursor_b).unwrap();
        assert_eq!(CursorStore::open(&root2.0).load(Channel::Msg, "fake-own").param(), "81,1,e30%3D%2C1");
        assert_eq!(store_b.load(Channel::Msg, "fake-own").param(), "81,1,e30%3D%2C1");

        // Writer cũ mang 250 không reset cũng không hồi sinh cursor cũ.
        let mut stale_non_reset = init.clone();
        stale_non_reset.update(&json!({"lastActionId": 250}));
        store_a.save(Channel::Msg, "fake-own", &stale_non_reset).unwrap();
        assert_eq!(CursorStore::open(&root2.0).load(Channel::Msg, "fake-own").param(), "81,1,e30%3D%2C1");

        // Sau khi nạp lại sau reset, đơn điệu trong cùng epoch vẫn giữ nguyên.
        let mut reloaded = store_a.load(Channel::Msg, "fake-own");
        reloaded.update(&json!({"lastActionId": 120}));
        store_a.save(Channel::Msg, "fake-own", &reloaded).unwrap();
        let mut older = store_b.load(Channel::Msg, "fake-own");
        older.update(&json!({"lastActionId": 110}));
        store_b.save(Channel::Msg, "fake-own", &older).unwrap();
        assert_eq!(CursorStore::open(&root2.0).load(Channel::Msg, "fake-own").0["lastActionId"], "120");
        older.update(&json!({"lastActionId": 130}));
        store_b.save(Channel::Msg, "fake-own", &older).unwrap();
        assert_eq!(CursorStore::open(&root2.0).load(Channel::Msg, "fake-own").0["lastActionId"], "130");
    }

    #[test]
    fn save_with_base_rejects_out_of_order_reset_and_stale_epoch_writes() {
        let root = Fixture::new();
        let store = CursorStore::open(&root.0);
        let mut init = Cursor::default();
        init.update(&json!({"lastActionId": 200, "lastActionIdOther": 40}));
        store.save_with_base(Channel::Msg, "fake-own", 0, &init).unwrap();
        assert_eq!(store.epoch(Channel::Msg, "fake-own"), 0);

        let mut reset1 = store.load(Channel::Msg, "fake-own");
        reset1.update(&json!({"resetLastActionId": "81"}));
        store.save_with_base(Channel::Msg, "fake-own", 0, &reset1).unwrap();
        assert_eq!(store.epoch(Channel::Msg, "fake-own"), 1);
        assert_eq!(store.load(Channel::Msg, "fake-own").param(), "81,1,e30%3D%2C1");

        let mut delayed_reset = init.clone();
        delayed_reset.update(&json!({"resetLastActionId": "180"}));
        store.save_with_base(Channel::Msg, "fake-own", 0, &delayed_reset).unwrap();
        assert_eq!(store.epoch(Channel::Msg, "fake-own"), 1);
        assert_eq!(store.load(Channel::Msg, "fake-own").param(), "81,1,e30%3D%2C1");

        let mut stale_advance = init.clone();
        stale_advance.update(&json!({"lastActionId": 250}));
        store.save_with_base(Channel::Msg, "fake-own", 0, &stale_advance).unwrap();
        assert_eq!(store.epoch(Channel::Msg, "fake-own"), 1);
        assert_eq!(store.load(Channel::Msg, "fake-own").param(), "81,1,e30%3D%2C1");

        let mut cur120 = store.load(Channel::Msg, "fake-own");
        cur120.update(&json!({"lastActionId": 120}));
        store.save_with_base(Channel::Msg, "fake-own", 1, &cur120).unwrap();
        assert_eq!(store.load(Channel::Msg, "fake-own").0["lastActionId"], "120");

        let mut cur110 = store.load(Channel::Msg, "fake-own");
        cur110.0["lastActionId"] = json!("110");
        store.save_with_base(Channel::Msg, "fake-own", 1, &cur110).unwrap();
        assert_eq!(store.load(Channel::Msg, "fake-own").0["lastActionId"], "120");
        assert_eq!(store.epoch(Channel::Msg, "fake-own"), 1);

        let mut reset2 = store.load(Channel::Msg, "fake-own");
        reset2.update(&json!({"resetLastActionId": "40"}));
        store.save_with_base(Channel::Msg, "fake-own", 1, &reset2).unwrap();
        assert_eq!(store.epoch(Channel::Msg, "fake-own"), 2);
        assert_eq!(store.load(Channel::Msg, "fake-own").param(), "40,1,e30%3D%2C1");
    }

    #[test]
    fn consecutive_saves_on_same_reset_cursor_variable_advance_and_still_reject_stale_writer() {
        let root = Fixture::new();
        let store = CursorStore::open(&root.0);
        let mut init = Cursor::default();
        init.update(&json!({"lastActionId": 200, "lastActionIdOther": 40, "queueStatus": {"q": {"lastId": 7, "ids": [7]}}}));
        store.save(Channel::Msg, "fake-own", &init).unwrap();

        let mut c = store.load(Channel::Msg, "fake-own");
        c.update(&json!({"resetLastActionId": "81"}));
        store.save(Channel::Msg, "fake-own", &c).unwrap();

        c.update(&json!({"lastActionId": 95}));
        store.save(Channel::Msg, "fake-own", &c).unwrap();
        let reopened1 = CursorStore::open(&root.0).load(Channel::Msg, "fake-own");
        assert_eq!(reopened1.param(), "95,1,e30%3D%2C1");
        assert_eq!(reopened1.epoch(), 1);

        c.update(&json!({"lastActionId": 90}));
        store.save(Channel::Msg, "fake-own", &c).unwrap();
        assert_eq!(CursorStore::open(&root.0).load(Channel::Msg, "fake-own").param(), "95,1,e30%3D%2C1");

        c.update(&json!({"resetLastActionId": "40"}));
        store.save(Channel::Msg, "fake-own", &c).unwrap();
        let reopened2 = CursorStore::open(&root.0);
        let loaded2 = reopened2.load(Channel::Msg, "fake-own");
        assert_eq!(loaded2.param(), "40,1,e30%3D%2C1");
        assert_eq!(loaded2.epoch(), 2);

        let mut other = reopened2.load(Channel::Msg, "fake-own");
        other.update(&json!({"resetLastActionId": "77"}));
        reopened2.save(Channel::Msg, "fake-own", &other).unwrap();
        assert_eq!(CursorStore::open(&root.0).epoch(Channel::Msg, "fake-own"), 3);

        c.update(&json!({"lastActionId": 50}));
        store.save(Channel::Msg, "fake-own", &c).unwrap();
        let final_loaded = CursorStore::open(&root.0).load(Channel::Msg, "fake-own");
        assert_eq!(final_loaded.param(), "77,1,e30%3D%2C1");
        assert_eq!(final_loaded.epoch(), 3);
    }

    #[test]
    fn second_store_reads_reset_from_first_store_without_saving() {
        let root = Fixture::new();
        let store_a = CursorStore::open(&root.0);
        let mut init = Cursor::default();
        init.update(&json!({"lastActionId": 200, "lastActionIdOther": 40, "queueStatus": {"q": {"lastId": 7, "ids": [7]}}}));
        store_a.save(Channel::Msg, "fake-own", &init).unwrap();

        let store_b = CursorStore::open(&root.0);
        assert_eq!(store_b.epoch(Channel::Msg, "fake-own"), 0);
        assert!(store_b.load(Channel::Msg, "fake-own").param().starts_with("200,40,"));

        let mut reset = store_a.load(Channel::Msg, "fake-own");
        reset.update(&json!({"resetLastActionId": "81"}));
        store_a.save(Channel::Msg, "fake-own", &reset).unwrap();

        assert_eq!(store_b.epoch(Channel::Msg, "fake-own"), 1);
        let seen_by_b = store_b.load(Channel::Msg, "fake-own");
        assert_eq!(seen_by_b.param(), "81,1,e30%3D%2C1");
        assert_eq!(seen_by_b.epoch(), 1);
    }

    #[test]
    fn two_resets_before_save_then_advance_persists_via_save_api() {
        let root = Fixture::new();
        let store = CursorStore::open(&root.0);
        let mut init = Cursor::default();
        init.update(&json!({"lastActionId": 200, "lastActionIdOther": 40, "queueStatus": {"q": {"lastId": 7, "ids": [7]}}}));
        store.save(Channel::Msg, "fake-own", &init).unwrap();
        assert_eq!(store.epoch(Channel::Msg, "fake-own"), 0);

        let mut c = store.load(Channel::Msg, "fake-own");
        c.update(&json!({"resetLastActionId": "81"}));
        c.update(&json!({"resetLastActionId": "40"}));
        store.save(Channel::Msg, "fake-own", &c).unwrap();

        let reopened1 = CursorStore::open(&root.0).load(Channel::Msg, "fake-own");
        assert_eq!(reopened1.param(), "40,1,e30%3D%2C1");
        assert_eq!(reopened1.epoch(), 2);

        c.update(&json!({"lastActionId": 95}));
        store.save(Channel::Msg, "fake-own", &c).unwrap();

        let reopened2 = CursorStore::open(&root.0).load(Channel::Msg, "fake-own");
        assert_eq!(reopened2.param(), "95,1,e30%3D%2C1");
        assert_eq!(reopened2.epoch(), 2);

        let mut stale_reset = init.clone();
        stale_reset.update(&json!({"resetLastActionId": "180"}));
        store.save(Channel::Msg, "fake-own", &stale_reset).unwrap();
        assert_eq!(CursorStore::open(&root.0).load(Channel::Msg, "fake-own").param(), "95,1,e30%3D%2C1");

        let mut stale_250 = init.clone();
        stale_250.update(&json!({"lastActionId": 250}));
        store.save(Channel::Msg, "fake-own", &stale_250).unwrap();
        assert_eq!(CursorStore::open(&root.0).load(Channel::Msg, "fake-own").param(), "95,1,e30%3D%2C1");

        c.update(&json!({"resetLastActionId": "30"}));
        c.update(&json!({"resetLastActionId": "20"}));
        store.save(Channel::Msg, "fake-own", &c).unwrap();
        c.update(&json!({"lastActionId": 25}));
        store.save(Channel::Msg, "fake-own", &c).unwrap();

        let reopened3 = CursorStore::open(&root.0);
        let loaded3 = reopened3.load(Channel::Msg, "fake-own");
        assert_eq!(loaded3.param(), "25,1,e30%3D%2C1");
        assert_eq!(loaded3.epoch(), 4);

        let mut other = reopened3.load(Channel::Msg, "fake-own");
        other.update(&json!({"resetLastActionId": "77"}));
        reopened3.save(Channel::Msg, "fake-own", &other).unwrap();
        assert_eq!(CursorStore::open(&root.0).epoch(Channel::Msg, "fake-own"), 5);

        c.update(&json!({"lastActionId": 35}));
        store.save(Channel::Msg, "fake-own", &c).unwrap();
        let final_loaded = CursorStore::open(&root.0).load(Channel::Msg, "fake-own");
        assert_eq!(final_loaded.param(), "77,1,e30%3D%2C1");
        assert_eq!(final_loaded.epoch(), 5);
    }
}
