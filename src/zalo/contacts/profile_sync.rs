//! Đồng bộ hồ sơ bạn bè qua `/api/social/friend/getprofiles/v2` (phiếu RALO-TRIEN-KHAI-1-11, P1-12).
//!
//! Bám đúng thiết kế ở `bao-cao/RALO-TRIEN-KHAI-1-8.md` §1.3:
//! - Gửi `friend_pversion_map` với version đã lưu: server chỉ trả `changed_profiles`
//!   (hồ sơ đầy đủ mới) và `unchanged_profiles` (phần đổi nhỏ, gộp vào ảnh chụp như PC).
//! - Theo dõi đúng 27 trường PC liệt kê (báo cáo 1-8 ghi "26" nhưng liệt kê 27 tên) (`TRACKED_FIELDS`); chỉ ghi dòng thay đổi khi
//!   đã có ảnh chụp trước đó và có trường lên dòng thời gian đổi (bỏ 3 trường ồn
//!   theo online/offline `isActive`/`isActivePC`/`isActiveWeb`).
//! - Tối đa một lần đồng bộ thường mỗi 5 phút (như PC); `force` (tương đương
//!   `FORCE_GET` của PC) bỏ qua giới hạn.
//! - Lưu bền `profile_sync.json` (0600, cùng cơ chế `storage::write_private_atomic`
//!   và trần dung lượng như `profile_names.json`): version từng uid, ảnh chụp 27
//!   trường, lịch sử thay đổi (tối đa 1000 dòng), thời điểm đồng bộ gần nhất.
//!
//! KHÔNG làm Nhật ký thật (feed thật đã bỏ theo quyết định của ba 08:09): màn hình
//! chỉ liệt kê thay đổi hồ sơ, không có bài viết, bình luận hay like.

use std::{
    collections::{HashMap, VecDeque},
    fs::File,
    io::Read,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use super::profiles::valid_id;
use crate::storage;

pub const FILENAME: &str = "profile_sync.json";
/// Khoảng cách tối thiểu giữa hai lần đồng bộ thường (PC: 5 phút, `_isNeedRequestServer`).
pub const SYNC_MIN_INTERVAL_SECS: f64 = 300.0;
/// Số uid tối đa trong một lần gọi `getprofiles/v2`.
pub const SYNC_BATCH: usize = 100;
/// Số giây webui/handler hẹn thử lại khi Zalo trả 429 (như `RateLimited(60)` ở contacts).
pub const RATE_LIMIT_RETRY_SECONDS: u64 = 60;
/// Trần số dòng thay đổi giữ lại (dòng cũ nhất bị bỏ khi vượt trần).
const MAX_CHANGES: usize = 1000;
/// Trần số ảnh chụp hồ sơ giữ lại (như `MAX_ENTRIES` ở profile_names).
const MAX_SNAPSHOTS: usize = 10_000;
const MAX_FILE_BYTES: u64 = 2 * 1024 * 1024;
/// Trần độ dài chuỗi giữ trong ảnh chụp (như avatar ở profiles).
const MAX_STRING_CHARS: usize = 4096;

/// 27 trường PC theo dõi thay đổi (báo cáo 1-8 §1.2 liệt kê 27 tên dù ghi "26") (`checkPropertyChange`, bao-cao/RALO-TRIEN-KHAI-1-8.md §1.2).
pub const TRACKED_FIELDS: &[&str] = &[
    "userId", "avatar", "bgavatar", "cover", "displayName", "dob", "gender", "isActive",
    "isActivePC", "isActiveWeb", "isFr", "isBlocked", "isValid", "phoneNumber", "sdob",
    "zaloName", "type", "user_mode", "username", "userKey", "status", "accountStatus",
    "oaInfo", "key", "bizInfo", "createdTs", "globalId",
];

/// Trường đổi liên tục theo online/offline: vẫn theo dõi trong ảnh chụp nhưng KHÔNG
/// ghi lên dòng thời gian (bao-cao/RALO-TRIEN-KHAI-1-8.md §1.3 mục 2).
pub const NOISY_FIELDS: &[&str] = &["isActive", "isActivePC", "isActiveWeb"];

/// Một dòng thay đổi hồ sơ lên «Tường nhà» rút gọn: chỉ các trường lên dòng thời gian.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct ChangeRow {
    pub uid: String,
    pub at: f64,
    #[serde(default)]
    pub changed_fields: Vec<String>,
    #[serde(default)]
    pub before: Map<String, Value>,
    #[serde(default)]
    pub after: Map<String, Value>,
}

/// Kết quả gộp một phản hồi `getprofiles/v2` vào trạng thái bền.
pub struct ApplyOutcome {
    pub changed: usize,
    pub unchanged: usize,
    pub changes: Vec<ChangeRow>,
    pub changed_profiles: Map<String, Value>,
    pub unchanged_profiles: Map<String, Value>,
}

#[derive(Default, Serialize, Deserialize)]
struct State {
    #[serde(default)]
    phonebook_version: u64,
    #[serde(default)]
    last_sync_at: f64,
    #[serde(default)]
    versions: HashMap<String, String>,
    #[serde(default)]
    snapshots: HashMap<String, Map<String, Value>>,
    #[serde(default)]
    changes: VecDeque<ChangeRow>,
    #[serde(default)]
    last_changed: usize,
    #[serde(default)]
    last_unchanged: usize,
}

/// Chuẩn hoá một giá trị hồ sơ trước khi so sánh/lưu: chuỗi bỏ ký tự điều khiển và
/// cắt ở 4096 ký tự; object/array làm sạch đệ quy tới sâu 4 (dữ liệu server nông).
fn clean_value(value: &Value, depth: usize) -> Value {
    match value {
        Value::String(s) => Value::String(
            s.chars()
                .filter(|c| !c.is_control())
                .take(MAX_STRING_CHARS)
                .collect(),
        ),
        Value::Array(items) if depth < 4 => {
            Value::Array(items.iter().map(|v| clean_value(v, depth + 1)).collect())
        }
        Value::Object(map) if depth < 4 => {
            let mut out = Map::new();
            for (k, v) in map {
                out.insert(k.clone(), clean_value(v, depth + 1));
            }
            Value::Object(out)
        }
        _ => value.clone(),
    }
}

/// Chỉ giữ 27 trường PC theo dõi trong một hồ sơ (bỏ mọi trường khác).
pub fn tracked_snapshot(profile: &Value) -> Map<String, Value> {
    let mut out = Map::new();
    let Some(obj) = profile.as_object() else {
        return out;
    };
    for field in TRACKED_FIELDS {
        if let Some(value) = obj.get(*field) {
            out.insert(field.to_string(), clean_value(value, 0));
        }
    }
    out
}

/// Các trường theo dõi đổi giữa hai ảnh chụp (đúng thứ tự `TRACKED_FIELDS`).
/// Trường vắng mặt coi như `null` nên thêm/bớt trường cũng tính là đổi.
pub fn diff_profile(before: &Map<String, Value>, after: &Map<String, Value>) -> Vec<String> {
    TRACKED_FIELDS
        .iter()
        .filter(|field| {
            before.get(**field).unwrap_or(&Value::Null) != after.get(**field).unwrap_or(&Value::Null)
        })
        .map(|field| field.to_string())
        .collect()
}

/// Các trường trong diff được ghi lên dòng thời gian (bỏ trường ồn online/offline).
pub fn timeline_fields(changed: &[String]) -> Vec<String> {
    changed
        .iter()
        .filter(|field| !NOISY_FIELDS.contains(&field.as_str()))
        .cloned()
        .collect()
}

/// Tách khoá `<uid>_<pversion>` của `getprofiles/v2` thành (uid, pversion).
/// Khoá không có hậu tố số thì version là `"0"` (như `fetch_profile_v2`).
pub fn split_version_key(key: &str) -> (String, String) {
    match key.rsplit_once('_') {
        Some((uid, ver))
            if !uid.is_empty()
                && !ver.is_empty()
                && ver.bytes().all(|b| b.is_ascii_digit()) =>
        {
            (uid.to_owned(), ver.to_owned())
        }
        _ => (key.to_owned(), "0".to_owned()),
    }
}

fn ingest(
    state: &mut State,
    map: &Map<String, Value>,
    now: f64,
    merge: bool,
    rows: &mut Vec<ChangeRow>,
) -> usize {
    let mut count = 0;
    for (key, profile) in map {
        let (uid, ver) = split_version_key(key);
        if !valid_id(&uid) {
            continue;
        }
        count += 1;
        state.versions.insert(uid.clone(), format!("{uid}_{ver}"));
        // Hồ sơ không phải object (server trả rác): vẫn nhận version mới nhưng không
        // suy ra thay đổi nào — không được bịa dòng thay đổi từ ảnh chụp cũ.
        if !profile.is_object() {
            continue;
        }
        let partial = tracked_snapshot(profile);
        // `changed_profiles` là hồ sơ đầy đủ mới: thay ảnh chụp. `unchanged_profiles`
        // chỉ là phần đổi nhỏ: gộp vào ảnh chụp như PC (`Object.assign({}, cache, delta)`),
        // và chỉ gộp khi đã có ảnh chụp (phần đổi nhỏ không đủ thành hồ sơ đầy đủ).
        let after = if merge {
            match state.snapshots.get(&uid) {
                Some(prev) => {
                    let mut merged = prev.clone();
                    for (k, v) in partial {
                        merged.insert(k, v);
                    }
                    merged
                }
                None => continue,
            }
        } else {
            partial
        };
        if let Some(before) = state.snapshots.get(&uid) {
            let diff = diff_profile(before, &after);
            let timeline = timeline_fields(&diff);
            if !timeline.is_empty() {
                let mut before_fields = Map::new();
                let mut after_fields = Map::new();
                for field in &timeline {
                    before_fields.insert(
                        field.clone(),
                        before.get(field).cloned().unwrap_or(Value::Null),
                    );
                    after_fields
                        .insert(field.clone(), after.get(field).cloned().unwrap_or(Value::Null));
                }
                rows.push(ChangeRow {
                    uid: uid.clone(),
                    at: now,
                    changed_fields: timeline,
                    before: before_fields,
                    after: after_fields,
                });
            }
        }
        // Lần đầu thấy uid: chỉ lưu ảnh chụp, không ghi dòng thay đổi (tránh lần đồng
        // bộ đầu tiên tràn dòng thời gian bằng toàn bộ danh bạ).
        state.snapshots.insert(uid, after);
    }
    count
}

pub struct ProfileSync {
    path: PathBuf,
    state: Mutex<State>,
}

impl ProfileSync {
    pub fn open(dir: &Path) -> Arc<Self> {
        let path = dir.join(FILENAME);
        let mut state = State::default();
        if let Ok(file) = File::open(&path) {
            let mut raw = Vec::new();
            if file.take(MAX_FILE_BYTES + 1).read_to_end(&mut raw).is_ok()
                && raw.len() as u64 <= MAX_FILE_BYTES
                && let Ok(loaded) = serde_json::from_slice::<State>(&raw)
            {
                state = loaded;
                state.versions.retain(|uid, _| valid_id(uid));
                state.snapshots.retain(|uid, _| valid_id(uid));
                state.changes.retain(|row| valid_id(&row.uid));
                while state.snapshots.len() > MAX_SNAPSHOTS {
                    match state.snapshots.keys().next().cloned() {
                        Some(k) => {
                            state.snapshots.remove(&k);
                        }
                        None => break,
                    }
                }
                if state.versions.len() > MAX_SNAPSHOTS {
                    state.versions.retain(|uid, _| state.snapshots.contains_key(uid));
                }
                while state.changes.len() > MAX_CHANGES {
                    state.changes.pop_front();
                }
            }
        }
        Arc::new(Self {
            path,
            state: Mutex::new(state),
        })
    }

    pub fn phonebook_version(&self) -> u64 {
        self.state.lock().unwrap().phonebook_version
    }

    pub fn last_sync_at(&self) -> f64 {
        self.state.lock().unwrap().last_sync_at
    }

    /// Số giây còn phải chờ trước lần đồng bộ thường tiếp theo (0 = được đồng bộ;
    /// `force` bỏ qua giới hạn, như `FORCE_GET` của PC).
    pub fn retry_after(&self, force: bool, now: f64) -> f64 {
        if force {
            return 0.0;
        }
        let last = self.state.lock().unwrap().last_sync_at;
        if last <= 0.0 {
            return 0.0;
        }
        (SYNC_MIN_INTERVAL_SECS - (now - last)).max(0.0)
    }

    /// Bản `friend_pversion_map` cho một loạt uid (dùng version đã lưu, chưa có thì `<uid>_0`).
    pub fn versions_for(&self, uids: &[String]) -> Vec<String> {
        let state = self.state.lock().unwrap();
        uids.iter()
            .map(|uid| {
                state
                    .versions
                    .get(uid)
                    .cloned()
                    .unwrap_or_else(|| format!("{uid}_0"))
            })
            .collect()
    }

    /// Trạng thái đồng bộ bền hiện tại (dùng cho phản hồi bị giới hạn/không có bạn bè).
    pub fn state_json(&self) -> Value {
        let state = self.state.lock().unwrap();
        json!({
            "last_sync_at": state.last_sync_at,
            "phonebook_version": state.phonebook_version,
            "last_changed": state.last_changed,
            "last_unchanged": state.last_unchanged,
            "stored_profiles": state.snapshots.len(),
            "stored_changes": state.changes.len(),
            "recent_changes": state.changes.iter().rev().take(20).cloned().collect::<Vec<_>>(),
        })
    }

    /// Gộp một phản hồi `getprofiles/v2` vào trạng thái bền và lưu tệp ngay.
    /// KHÔNG cập nhật `last_sync_at` (người gọi cập nhật qua `mark_synced` sau khi
    /// mọi chunk xong, để đồng bộ dở vì 429/upstream không chặn lần thử lại).
    pub async fn apply(&self, raw: &Value, now: f64) -> ApplyOutcome {
        let changed_map = raw
            .get("changed_profiles")
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default();
        let unchanged_map = raw
            .get("unchanged_profiles")
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default();
        let mut rows = Vec::new();
        let (changed, unchanged) = {
            let mut state = self.state.lock().unwrap();
            if let Some(v) = raw.get("phonebook_version").and_then(Value::as_u64) {
                state.phonebook_version = v;
            }
            let changed = ingest(&mut state, &changed_map, now, false, &mut rows);
            let unchanged = ingest(&mut state, &unchanged_map, now, true, &mut rows);
            while state.snapshots.len() > MAX_SNAPSHOTS {
                match state.snapshots.keys().next().cloned() {
                    Some(k) => {
                        state.snapshots.remove(&k);
                    }
                    None => break,
                }
            }
            if state.versions.len() > MAX_SNAPSHOTS {
                // Qua MutexGuard không mượn rời hai trường được: chụp tập khoá (sở hữu) trước.
                let keep: std::collections::HashSet<String> =
                    state.snapshots.keys().cloned().collect();
                state.versions.retain(|uid, _| keep.contains(uid));
            }
            for row in &rows {
                state.changes.push_back(row.clone());
            }
            while state.changes.len() > MAX_CHANGES {
                state.changes.pop_front();
            }
            (changed, unchanged)
        };
        self.save().await;
        ApplyOutcome {
            changed,
            unchanged,
            changes: rows,
            changed_profiles: changed_map,
            unchanged_profiles: unchanged_map,
        }
    }

    /// Ghi nhận một lần đồng bộ trọn vẹn: thời điểm + số hồ sơ đổi/không đổi, rồi lưu tệp.
    pub async fn mark_synced(&self, now: f64, changed: usize, unchanged: usize) {
        {
            let mut state = self.state.lock().unwrap();
            state.last_sync_at = now;
            state.last_changed = changed;
            state.last_unchanged = unchanged;
        }
        self.save().await;
    }

    async fn save(&self) {
        let blob = {
            let state = self.state.lock().unwrap();
            serde_json::to_vec(&*state)
        };
        if let Ok(bytes) = blob {
            let path = self.path.clone();
            let _ = tokio::task::spawn_blocking(move || {
                storage::write_private_atomic(&path, &bytes)
            })
            .await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{auth, test_support::Fixture};

    fn profile(name: &str, avatar: &str, active: u64) -> Value {
        json!({"userId": "111", "displayName": name, "avatar": avatar, "isActive": active})
    }

    #[test]
    fn split_version_key_handles_versioned_and_bare_keys() {
        assert_eq!(split_version_key("12345_7"), ("12345".to_owned(), "7".to_owned()));
        assert_eq!(split_version_key("12345"), ("12345".to_owned(), "0".to_owned()));
        assert_eq!(split_version_key("oa-123"), ("oa-123".to_owned(), "0".to_owned()));
        assert_eq!(split_version_key(""), ("".to_owned(), "0".to_owned()));
    }

    #[test]
    fn diff_covers_27_tracked_fields_and_timeline_drops_noisy_online_fields() {
        assert_eq!(TRACKED_FIELDS.len(), 27);
        let before = tracked_snapshot(&json!({"displayName": "A", "isActive": 1, "extra": 9}));
        let after = tracked_snapshot(
            &json!({"displayName": "B", "isActive": 0, "isActivePC": 1, "extra": 9}),
        );
        assert!(!before.contains_key("extra"), "chỉ giữ 27 trường PC theo dõi");
        let diff = diff_profile(&before, &after);
        assert_eq!(diff, vec!["displayName", "isActive", "isActivePC"]);
        assert_eq!(timeline_fields(&diff), vec!["displayName"]);
        assert!(timeline_fields(&["isActive".to_owned(), "isActivePC".to_owned()]).is_empty());
    }

    #[tokio::test]
    async fn first_sync_stores_snapshot_without_rows_then_real_changes_are_recorded() {
        let root = Fixture::new();
        let ps = ProfileSync::open(&root.0);
        let now = auth::now();

        // Lần đầu: chỉ lưu ảnh chụp, không ghi dòng thay đổi.
        let out = ps
            .apply(
                &json!({"phonebook_version": 5, "changed_profiles": {"111_0": profile("An", "a.png", 1)}}),
                now,
            )
            .await;
        assert_eq!(out.changed, 1);
        assert!(out.changes.is_empty());
        assert_eq!(ps.phonebook_version(), 5);
        assert_eq!(ps.versions_for(&["111".to_owned()]), vec!["111_0".to_owned()]);

        // Chỉ đổi isActive: ảnh chụp cập nhật nhưng không ghi dòng.
        let out = ps
            .apply(
                &json!({"unchanged_profiles": {"111_1": {"isActive": 0}}}),
                now + 1.0,
            )
            .await;
        assert_eq!(out.unchanged, 1);
        assert!(out.changes.is_empty());

        // Đổi tên + ảnh bìa: một dòng, đúng trường trước/sau.
        let out = ps
            .apply(
                &json!({"changed_profiles": {"111_2": {"userId": "111", "displayName": "An Moi", "avatar": "a.png", "cover": "c.png", "isActive": 0}}}),
                now + 2.0,
            )
            .await;
        assert_eq!(out.changed, 1);
        assert_eq!(out.changes.len(), 1);
        assert_eq!(out.changes[0].changed_fields, vec!["cover", "displayName"]);
        assert_eq!(out.changes[0].before["displayName"], "An");
        assert_eq!(out.changes[0].after["displayName"], "An Moi");
        assert_eq!(out.changes[0].before["cover"], Value::Null);
        assert_eq!(out.changes[0].after["cover"], "c.png");
        assert_eq!(ps.versions_for(&["111".to_owned()]), vec!["111_2".to_owned()]);

        // Giới hạn 5 phút: vừa mark_synced thì chặn, force bỏ qua, quá 5 phút thì được.
        ps.mark_synced(now + 2.0, 1, 0).await;
        assert!(ps.retry_after(false, now + 3.0) > 0.0);
        assert_eq!(ps.retry_after(true, now + 3.0), 0.0);
        assert_eq!(ps.retry_after(false, now + 303.0), 0.0);

        // Tệp bền 0600, nạp lại vẫn đủ version + dòng thay đổi.
        let file_path = root.0.join(FILENAME);
        assert!(file_path.exists());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                std::fs::metadata(&file_path).unwrap().permissions().mode() & 0o777,
                0o600
            );
        }
        let ps2 = ProfileSync::open(&root.0);
        assert_eq!(ps2.versions_for(&["111".to_owned()]), vec!["111_2".to_owned()]);
        // So sánh với sai số 1 ms: f64 thời gian qua JSON có thể lệch 1 ULP.
        assert!((ps2.last_sync_at() - (now + 2.0)).abs() < 0.001);
        let state = ps2.state_json();
        assert_eq!(state["stored_changes"], 1);
        assert_eq!(state["recent_changes"][0]["changed_fields"], json!(["cover", "displayName"]));
    }

    #[tokio::test]
    async fn non_object_profile_updates_version_without_fabricating_rows() {
        let root = Fixture::new();
        let ps = ProfileSync::open(&root.0);
        let now = auth::now();
        let out = ps
            .apply(
                &json!({"changed_profiles": {"111_0": profile("An", "a.png", 1)}}),
                now,
            )
            .await;
        assert_eq!(out.changed, 1);
        // Server trả rác thay vì object: đếm vào changed, cập nhật version, nhưng
        // không bịa dòng «mọi trường bị xoá» từ ảnh chụp cũ.
        let out = ps
            .apply(&json!({"changed_profiles": {"111_1": "rac"}}), now + 1.0)
            .await;
        assert_eq!(out.changed, 1);
        assert!(out.changes.is_empty());
        assert_eq!(ps.versions_for(&["111".to_owned()]), vec!["111_1".to_owned()]);
        assert_eq!(ps.state_json()["stored_changes"], 0);
    }

    #[tokio::test]
    async fn unchanged_partial_without_snapshot_does_not_seed_a_wrong_snapshot() {
        let root = Fixture::new();
        let ps = ProfileSync::open(&root.0);
        let now = auth::now();
        // Phần đổi nhỏ của uid chưa từng thấy: chỉ cập nhật version, không tạo ảnh chụp dở.
        let out = ps
            .apply(
                &json!({"unchanged_profiles": {"222_4": {"avatar": "x.png"}}}),
                now,
            )
            .await;
        assert_eq!(out.unchanged, 1);
        assert!(out.changes.is_empty());
        assert_eq!(ps.versions_for(&["222".to_owned()]), vec!["222_4".to_owned()]);
        assert_eq!(ps.state_json()["stored_profiles"], 0);
        // Hồ sơ đầy đủ tới sau: vẫn tính là lần đầu, không ghi dòng đổi giả.
        let out = ps
            .apply(
                &json!({"changed_profiles": {"222_5": profile("Binh", "x.png", 1)}}),
                now + 1.0,
            )
            .await;
        assert_eq!(out.changed, 1);
        assert!(out.changes.is_empty());
        assert_eq!(ps.state_json()["stored_profiles"], 1);
    }
}
