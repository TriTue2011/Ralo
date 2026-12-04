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
    cell::Cell,
    collections::{BTreeMap, HashMap, HashSet, VecDeque},
    fmt,
    fs::File,
    io::{self, BufReader, Read, Seek, SeekFrom},
    path::{Path, PathBuf},
    rc::Rc,
    sync::{Arc, Mutex},
};

use serde::{
    Deserialize, Serialize,
    de::{DeserializeSeed, Deserializer, Error as _, IgnoredAny, MapAccess, SeqAccess, Visitor},
};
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
const MAX_EVICTED_TRACKED: usize = MAX_SNAPSHOTS * 2;
const MAX_FILE_BYTES: u64 = 2 * 1024 * 1024;
/// Trần độ dài chuỗi giữ trong ảnh chụp (như avatar ở profiles).
const MAX_STRING_CHARS: usize = 4096;
/// Trần byte đọc tối đa cho từng phần tử khi di trú tệp cũ quá cỡ.
const MAX_LEGACY_VERSION_ENTRY_BYTES: usize = 4 * 1024;
const MAX_LEGACY_SNAPSHOT_ENTRY_BYTES: usize = 512 * 1024;
const MAX_LEGACY_CHANGE_ENTRY_BYTES: usize = 512 * 1024;
const MAX_LEGACY_FIELD_BYTES: usize = 64 * 1024;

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

fn prune_state_to_max_bytes(state: &mut State, max_bytes: usize) -> Result<Vec<u8>, serde_json::Error> {
    let mut bytes = serde_json::to_vec(state)?;
    if bytes.len() <= max_bytes {
        return Ok(bytes);
    }

    // Bước 1: cắt dòng thay đổi cũ nhất trước để giữ ảnh chụp nền và version.
    let mut est = bytes.len();
    while est > max_bytes {
        let Some(front) = state.changes.pop_front() else {
            break;
        };
        let row_bytes = serde_json::to_vec(&front).map(|v| v.len() + 1).unwrap_or(0);
        est = est.saturating_sub(row_bytes);
    }
    bytes = serde_json::to_vec(state)?;
    while bytes.len() > max_bytes && !state.changes.is_empty() {
        state.changes.pop_front();
        bytes = serde_json::to_vec(state)?;
    }

    // Bước 2: nếu vẫn vượt trần, tỉa ảnh chụp (+ version tương ứng) theo thứ tự tất định.
    if bytes.len() > max_bytes && !state.snapshots.is_empty() {
        let mut ranked: Vec<(usize, String)> = state
            .snapshots
            .iter()
            .map(|(uid, snap)| {
                let snap_bytes = serde_json::to_vec(snap).map(|v| v.len()).unwrap_or(0);
                let ver_bytes = state
                    .versions
                    .get(uid)
                    .map(|v| v.len() + uid.len() + 6)
                    .unwrap_or(0);
                (snap_bytes + uid.len() + ver_bytes + 8, uid.clone())
            })
            .collect();
        ranked.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| b.1.cmp(&a.1)));

        let mut est = bytes.len();
        let mut idx = 0;
        while est > max_bytes && idx < ranked.len() {
            let (entry_bytes, uid) = &ranked[idx];
            state.snapshots.remove(uid);
            state.versions.remove(uid);
            est = est.saturating_sub(*entry_bytes);
            idx += 1;
        }
        bytes = serde_json::to_vec(state)?;
        while bytes.len() > max_bytes && idx < ranked.len() {
            let (_, uid) = &ranked[idx];
            state.snapshots.remove(uid);
            state.versions.remove(uid);
            idx += 1;
            bytes = serde_json::to_vec(state)?;
        }
    }

    // Bước 3: nếu vẫn vượt trần do version mồ côi, tỉa nốt theo thứ tự tất định.
    if bytes.len() > max_bytes && !state.versions.is_empty() {
        let mut orphan_uids: Vec<String> = state.versions.keys().cloned().collect();
        orphan_uids.sort_by(|a, b| b.cmp(a));
        let mut est = bytes.len();
        let mut idx = 0;
        while est > max_bytes && idx < orphan_uids.len() {
            let uid = &orphan_uids[idx];
            let ver_bytes = state
                .versions
                .remove(uid)
                .map(|v| v.len() + uid.len() + 6)
                .unwrap_or(0);
            est = est.saturating_sub(ver_bytes);
            idx += 1;
        }
        bytes = serde_json::to_vec(state)?;
        while bytes.len() > max_bytes && idx < orphan_uids.len() {
            state.versions.remove(&orphan_uids[idx]);
            idx += 1;
            bytes = serde_json::to_vec(state)?;
        }
    }

    Ok(bytes)
}

fn sanitize_loaded_state(state: &mut State) {
    state.versions.retain(|uid, _| valid_id(uid));
    state.snapshots.retain(|uid, _| valid_id(uid));
    state.changes.retain(|row| valid_id(&row.uid));
    if state.snapshots.len() > MAX_SNAPSHOTS {
        let mut uids: Vec<String> = state.snapshots.keys().cloned().collect();
        uids.sort_by(|a, b| b.cmp(a));
        let excess = state.snapshots.len() - MAX_SNAPSHOTS;
        for uid in uids.into_iter().take(excess) {
            state.snapshots.remove(&uid);
            state.versions.remove(&uid);
        }
    }
    if state.versions.len() > MAX_SNAPSHOTS {
        let keep: std::collections::HashSet<String> = state.snapshots.keys().cloned().collect();
        state.versions.retain(|uid, _| keep.contains(uid));
    }
    while state.changes.len() > MAX_CHANGES {
        state.changes.pop_front();
    }
}

#[derive(Clone)]
struct ElementBudget {
    used: Rc<Cell<usize>>,
    limit: Rc<Cell<usize>>,
}

impl ElementBudget {
    fn new(limit: usize) -> Self {
        Self {
            used: Rc::new(Cell::new(0)),
            limit: Rc::new(Cell::new(limit)),
        }
    }

    fn reset(&self, limit: usize) {
        self.used.set(0);
        self.limit.set(limit);
    }

    fn remaining(&self) -> usize {
        self.limit.get().saturating_sub(self.used.get())
    }

    fn charge(&self, n: usize) -> io::Result<()> {
        let next = self.used.get().saturating_add(n);
        self.used.set(next);
        if next > self.limit.get() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "vuot_ngan_sach_phan_tu_profile_sync",
            ));
        }
        Ok(())
    }
}

struct BudgetReader<R> {
    inner: R,
    budget: ElementBudget,
}

impl<R> BudgetReader<R> {
    fn new(inner: R, budget: ElementBudget) -> Self {
        Self { inner, budget }
    }
}

impl<R: Read> Read for BudgetReader<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        let remaining = self.budget.remaining();
        if remaining == 0 {
            let mut probe = [0u8; 1];
            let n = self.inner.read(&mut probe)?;
            if n == 0 {
                return Ok(0);
            }
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "vuot_ngan_sach_phan_tu_profile_sync",
            ));
        }
        let cap = buf.len().min(remaining);
        let n = self.inner.read(&mut buf[..cap])?;
        self.budget.charge(n)?;
        Ok(n)
    }
}

fn record_evicted(
    evicted_uids: &mut HashSet<String>,
    evicted_overflow: &mut bool,
    uid: String,
) {
    if evicted_uids.contains(&uid) {
        return;
    }
    if evicted_uids.len() < MAX_EVICTED_TRACKED {
        evicted_uids.insert(uid);
    } else {
        *evicted_overflow = true;
    }
}

#[derive(Default)]
struct BoundedVersions(HashMap<String, String>);

struct BoundedVersionsSeed {
    budget: ElementBudget,
}

impl<'de> DeserializeSeed<'de> for BoundedVersionsSeed {
    type Value = BoundedVersions;

    fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<Self::Value, D::Error> {
        deserializer.deserialize_map(self)
    }
}

impl<'de> Visitor<'de> for BoundedVersionsSeed {
    type Value = BoundedVersions;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("map versions")
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
        let mut kept: BTreeMap<String, String> = BTreeMap::new();
        loop {
            self.budget.reset(MAX_LEGACY_VERSION_ENTRY_BYTES);
            let Some((uid, ver)) = map.next_entry::<String, String>()? else {
                break;
            };
            if !valid_id(&uid) || ver.len() > 1024 {
                continue;
            }
            kept.insert(uid, ver);
            if kept.len() > MAX_SNAPSHOTS {
                kept.pop_last();
            }
        }
        self.budget.reset(MAX_LEGACY_FIELD_BYTES);
        Ok(BoundedVersions(kept.into_iter().collect()))
    }
}

#[derive(Default)]
struct BoundedSnapshots {
    map: HashMap<String, Map<String, Value>>,
    evicted_uids: HashSet<String>,
    evicted_overflow: bool,
}

struct BoundedSnapshotsSeed {
    budget: ElementBudget,
}

impl<'de> DeserializeSeed<'de> for BoundedSnapshotsSeed {
    type Value = BoundedSnapshots;

    fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<Self::Value, D::Error> {
        deserializer.deserialize_map(self)
    }
}

impl<'de> Visitor<'de> for BoundedSnapshotsSeed {
    type Value = BoundedSnapshots;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("map snapshots")
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
        const BUDGET: usize = MAX_FILE_BYTES as usize;
        let mut snaps: BTreeMap<(usize, String), Map<String, Value>> = BTreeMap::new();
        let mut uid_sizes: HashMap<String, usize> = HashMap::new();
        let mut total_bytes: usize = 0;
        let mut evicted_uids: HashSet<String> = HashSet::new();
        let mut evicted_overflow = false;

        loop {
            self.budget.reset(MAX_LEGACY_SNAPSHOT_ENTRY_BYTES);
            let Some((uid, snap)) = map.next_entry::<String, Map<String, Value>>()? else {
                break;
            };
            if !valid_id(&uid) {
                continue;
            }
            let est_bytes = serde_json::to_vec(&snap)
                .map(|v| v.len())
                .unwrap_or(0)
                .saturating_add(uid.len())
                .saturating_add(8);
            if let Some(prev_sz) = uid_sizes.remove(&uid) {
                snaps.remove(&(prev_sz, uid.clone()));
                total_bytes = total_bytes.saturating_sub(prev_sz);
            }
            if est_bytes > BUDGET {
                record_evicted(&mut evicted_uids, &mut evicted_overflow, uid);
                continue;
            }
            total_bytes = total_bytes.saturating_add(est_bytes);
            uid_sizes.insert(uid.clone(), est_bytes);
            snaps.insert((est_bytes, uid.clone()), snap);
            evicted_uids.remove(&uid);
            while total_bytes > BUDGET || snaps.len() > MAX_SNAPSHOTS {
                let Some(((sz, old_uid), _)) = snaps.pop_last() else {
                    break;
                };
                uid_sizes.remove(&old_uid);
                total_bytes = total_bytes.saturating_sub(sz);
                record_evicted(&mut evicted_uids, &mut evicted_overflow, old_uid);
            }
        }
        self.budget.reset(MAX_LEGACY_FIELD_BYTES);

        let map = snaps
            .into_iter()
            .map(|((_, uid), snap)| (uid, snap))
            .collect();
        Ok(BoundedSnapshots {
            map,
            evicted_uids,
            evicted_overflow,
        })
    }
}

#[derive(Default)]
struct BoundedChanges(VecDeque<ChangeRow>);

struct BoundedChangesSeed {
    budget: ElementBudget,
}

impl<'de> DeserializeSeed<'de> for BoundedChangesSeed {
    type Value = BoundedChanges;

    fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<Self::Value, D::Error> {
        deserializer.deserialize_seq(self)
    }
}

impl<'de> Visitor<'de> for BoundedChangesSeed {
    type Value = BoundedChanges;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("seq changes")
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
        const BUDGET: usize = MAX_FILE_BYTES as usize;
        let mut rows: VecDeque<ChangeRow> = VecDeque::new();
        let mut sizes: VecDeque<usize> = VecDeque::new();
        let mut total_bytes: usize = 0;

        loop {
            self.budget.reset(MAX_LEGACY_CHANGE_ENTRY_BYTES);
            let Some(row) = seq.next_element::<ChangeRow>()? else {
                break;
            };
            if !valid_id(&row.uid) {
                continue;
            }
            let row_bytes = serde_json::to_vec(&row)
                .map(|v| v.len().saturating_add(1))
                .unwrap_or(0);
            if row_bytes > BUDGET {
                continue;
            }
            rows.push_back(row);
            sizes.push_back(row_bytes);
            total_bytes = total_bytes.saturating_add(row_bytes);
            while rows.len() > MAX_CHANGES || total_bytes > BUDGET {
                rows.pop_front();
                if let Some(front_sz) = sizes.pop_front() {
                    total_bytes = total_bytes.saturating_sub(front_sz);
                }
            }
        }
        self.budget.reset(MAX_LEGACY_FIELD_BYTES);
        Ok(BoundedChanges(rows))
    }
}

struct StreamingLegacyState {
    phonebook_version: u64,
    last_sync_at: f64,
    versions: BoundedVersions,
    snapshots: BoundedSnapshots,
    changes: BoundedChanges,
    last_changed: usize,
    last_unchanged: usize,
}

struct StreamingLegacyStateSeed {
    budget: ElementBudget,
}

impl<'de> DeserializeSeed<'de> for StreamingLegacyStateSeed {
    type Value = StreamingLegacyState;

    fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<Self::Value, D::Error> {
        deserializer.deserialize_map(self)
    }
}

impl<'de> Visitor<'de> for StreamingLegacyStateSeed {
    type Value = StreamingLegacyState;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("struct StreamingLegacyState")
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
        let mut phonebook_version: Option<u64> = None;
        let mut last_sync_at: Option<f64> = None;
        let mut versions: Option<BoundedVersions> = None;
        let mut snapshots: Option<BoundedSnapshots> = None;
        let mut changes: Option<BoundedChanges> = None;
        let mut last_changed: Option<usize> = None;
        let mut last_unchanged: Option<usize> = None;

        loop {
            self.budget.reset(MAX_LEGACY_FIELD_BYTES);
            let Some(key) = map.next_key::<String>()? else {
                break;
            };
            self.budget.reset(MAX_LEGACY_FIELD_BYTES);
            match key.as_str() {
                "phonebook_version" => {
                    if phonebook_version.is_some() {
                        return Err(A::Error::duplicate_field("phonebook_version"));
                    }
                    phonebook_version = Some(map.next_value()?);
                }
                "last_sync_at" => {
                    if last_sync_at.is_some() {
                        return Err(A::Error::duplicate_field("last_sync_at"));
                    }
                    last_sync_at = Some(map.next_value()?);
                }
                "versions" => {
                    if versions.is_some() {
                        return Err(A::Error::duplicate_field("versions"));
                    }
                    versions = Some(map.next_value_seed(BoundedVersionsSeed {
                        budget: self.budget.clone(),
                    })?);
                }
                "snapshots" => {
                    if snapshots.is_some() {
                        return Err(A::Error::duplicate_field("snapshots"));
                    }
                    snapshots = Some(map.next_value_seed(BoundedSnapshotsSeed {
                        budget: self.budget.clone(),
                    })?);
                }
                "changes" => {
                    if changes.is_some() {
                        return Err(A::Error::duplicate_field("changes"));
                    }
                    changes = Some(map.next_value_seed(BoundedChangesSeed {
                        budget: self.budget.clone(),
                    })?);
                }
                "last_changed" => {
                    if last_changed.is_some() {
                        return Err(A::Error::duplicate_field("last_changed"));
                    }
                    last_changed = Some(map.next_value()?);
                }
                "last_unchanged" => {
                    if last_unchanged.is_some() {
                        return Err(A::Error::duplicate_field("last_unchanged"));
                    }
                    last_unchanged = Some(map.next_value()?);
                }
                _ => {
                    map.next_value::<IgnoredAny>()?;
                }
            }
        }
        self.budget.reset(MAX_LEGACY_FIELD_BYTES);

        Ok(StreamingLegacyState {
            phonebook_version: phonebook_version.unwrap_or_default(),
            last_sync_at: last_sync_at.unwrap_or_default(),
            versions: versions.unwrap_or_default(),
            snapshots: snapshots.unwrap_or_default(),
            changes: changes.unwrap_or_default(),
            last_changed: last_changed.unwrap_or_default(),
            last_unchanged: last_unchanged.unwrap_or_default(),
        })
    }
}

fn parse_oversized_legacy_reader<R: Read>(reader: R) -> io::Result<State> {
    let budget = ElementBudget::new(MAX_LEGACY_FIELD_BYTES);
    let mut de =
        serde_json::Deserializer::from_reader(BudgetReader::new(reader, budget.clone()));
    let parsed = StreamingLegacyStateSeed { budget }
        .deserialize(&mut de)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
    de.end()
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;

    let mut versions = parsed.versions.0;
    let snapshots = parsed.snapshots.map;
    if parsed.snapshots.evicted_overflow {
        versions.retain(|uid, _| snapshots.contains_key(uid));
    } else {
        for uid in &parsed.snapshots.evicted_uids {
            if !snapshots.contains_key(uid) {
                versions.remove(uid);
            }
        }
    }
    let mut state = State {
        phonebook_version: parsed.phonebook_version,
        last_sync_at: parsed.last_sync_at,
        versions,
        snapshots,
        changes: parsed.changes.0,
        last_changed: parsed.last_changed,
        last_unchanged: parsed.last_unchanged,
    };
    sanitize_loaded_state(&mut state);
    Ok(state)
}

fn parse_oversized_legacy_file(file: &mut File) -> io::Result<State> {
    file.seek(SeekFrom::Start(0))?;
    parse_oversized_legacy_reader(BufReader::new(file))
}

pub struct ProfileSync {
    path: PathBuf,
    state: Mutex<State>,
    save_lock: Arc<tokio::sync::Mutex<()>>,
    corrupt: bool,
    last_save_error: Arc<Mutex<Option<String>>>,
    #[cfg(test)]
    write_hook: Mutex<Option<Arc<dyn Fn(&Path, &[u8]) -> io::Result<()> + Send + Sync>>>,
}

impl ProfileSync {
    pub fn open(dir: &Path) -> Arc<Self> {
        let path = dir.join(FILENAME);
        let mut state = State::default();
        let mut corrupt = false;
        let mut load_error: Option<String> = None;
        match File::open(&path) {
            Err(err) if err.kind() == io::ErrorKind::NotFound => {}
            Err(err) => {
                corrupt = true;
                load_error = Some(err.to_string());
                eprintln!("[profile_sync] khong mo duoc tep {}: {err}", path.display());
            }
            Ok(mut file) => {
                let mut raw = Vec::new();
                if let Err(err) = file.by_ref().take(MAX_FILE_BYTES + 1).read_to_end(&mut raw) {
                    corrupt = true;
                    load_error = Some(err.to_string());
                    eprintln!("[profile_sync] khong doc duoc tep {}: {err}", path.display());
                } else if raw.len() as u64 <= MAX_FILE_BYTES {
                    match serde_json::from_slice::<State>(&raw) {
                        Ok(mut loaded) => {
                            sanitize_loaded_state(&mut loaded);
                            state = loaded;
                        }
                        Err(err) => {
                            corrupt = true;
                            load_error = Some("tep_profile_sync_hong".to_owned());
                            eprintln!("[profile_sync] tep {} bi hong: {err}", path.display());
                        }
                    }
                } else {
                    drop(raw);
                    match parse_oversized_legacy_file(&mut file) {
                        Err(err) => {
                            corrupt = true;
                            load_error = Some(if err.kind() == io::ErrorKind::InvalidData {
                                "tep_profile_sync_hong".to_owned()
                            } else {
                                err.to_string()
                            });
                            eprintln!("[profile_sync] tep {} bi hong: {err}", path.display());
                        }
                        Ok(mut loaded) => {
                            match prune_state_to_max_bytes(&mut loaded, MAX_FILE_BYTES as usize) {
                                Ok(bytes) if bytes.len() <= MAX_FILE_BYTES as usize => {
                                    match storage::write_private_atomic(&path, &bytes) {
                                        Ok(()) => {
                                            state = loaded;
                                            corrupt = false;
                                            load_error = None;
                                        }
                                        Err(err) => {
                                            state = loaded;
                                            corrupt = false;
                                            load_error = Some(err.to_string());
                                            eprintln!(
                                                "[profile_sync] khong luu duoc tep {} sau khi cat tia di tru: {err}",
                                                path.display()
                                            );
                                        }
                                    }
                                }
                                Ok(_) => {
                                    corrupt = true;
                                    load_error =
                                        Some("vuot_tran_dung_luong_profile_sync".to_owned());
                                    eprintln!(
                                        "[profile_sync] tep {} van vuot qua gioi han {} bytes sau khi cat tia",
                                        path.display(),
                                        MAX_FILE_BYTES
                                    );
                                }
                                Err(err) => {
                                    corrupt = true;
                                    load_error = Some(err.to_string());
                                    eprintln!(
                                        "[profile_sync] khong tuan tu hoa duoc tep {}: {err}",
                                        path.display()
                                    );
                                }
                            }
                        }
                    }
                }
            }
        }
        Arc::new(Self {
            path,
            state: Mutex::new(state),
            save_lock: Arc::new(tokio::sync::Mutex::new(())),
            corrupt,
            last_save_error: Arc::new(Mutex::new(load_error)),
            #[cfg(test)]
            write_hook: Mutex::new(None),
        })
    }

    pub fn last_save_error(&self) -> Option<String> {
        self.last_save_error
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    fn set_save_error(&self, err: Option<String>) {
        *self
            .last_save_error
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = err;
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
        let mut out = {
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
        };
        if let Some(err) = self
            .last_save_error
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
        {
            out["save_error"] = json!(err);
        }
        out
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
        let _ = self.save().await;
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
        let _ = self.save().await;
    }

    #[cfg(test)]
    fn set_write_hook(
        &self,
        hook: Option<Arc<dyn Fn(&Path, &[u8]) -> io::Result<()> + Send + Sync>>,
    ) {
        *self.write_hook.lock().unwrap() = hook;
    }

    pub async fn save(&self) -> io::Result<()> {
        let save_guard = self.save_lock.clone().lock_owned().await;
        if self.corrupt {
            self.set_save_error(Some("tep_profile_sync_hong".to_owned()));
            eprintln!(
                "[profile_sync] bo qua luu de giu nguyen tep loi {}",
                self.path.display()
            );
            return Err(io::Error::other("tep_profile_sync_hong"));
        }
        let blob = {
            let mut state = self.state.lock().unwrap();
            prune_state_to_max_bytes(&mut state, MAX_FILE_BYTES as usize)
        };
        let bytes = match blob {
            Ok(bytes) => bytes,
            Err(err) => {
                self.set_save_error(Some(err.to_string()));
                eprintln!(
                    "[profile_sync] khong tuan tu hoa duoc tep {}: {err}",
                    self.path.display()
                );
                return Err(io::Error::other(err));
            }
        };
        if bytes.len() > MAX_FILE_BYTES as usize {
            self.set_save_error(Some("vuot_tran_dung_luong_profile_sync".to_owned()));
            eprintln!(
                "[profile_sync] tep {} van vuot qua gioi han {} bytes sau khi cat tia ({} bytes)",
                self.path.display(),
                MAX_FILE_BYTES,
                bytes.len()
            );
            return Err(io::Error::other("vuot_tran_dung_luong_profile_sync"));
        }
        #[cfg(test)]
        let hook = self.write_hook.lock().unwrap().clone();
        let path = self.path.clone();
        let last_save_error = self.last_save_error.clone();
        match tokio::task::spawn_blocking(move || {
            let _save_guard = save_guard;
            #[cfg(test)]
            let result = match hook {
                Some(f) => f(&path, &bytes),
                None => storage::write_private_atomic(&path, &bytes),
            };
            #[cfg(not(test))]
            let result = storage::write_private_atomic(&path, &bytes);
            match &result {
                Ok(()) => {
                    *last_save_error.lock().unwrap_or_else(|e| e.into_inner()) = None;
                }
                Err(err) => {
                    *last_save_error.lock().unwrap_or_else(|e| e.into_inner()) =
                        Some(err.to_string());
                    eprintln!("[profile_sync] khong luu duoc tep {}: {err}", path.display());
                }
            }
            result
        })
        .await
        {
            Ok(res) => res,
            Err(join_err) => {
                let err = io::Error::other(join_err);
                self.set_save_error(Some(err.to_string()));
                eprintln!("[profile_sync] loi tac vu luu tep {}: {err}", self.path.display());
                Err(err)
            }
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

    #[tokio::test]
    async fn near_and_over_2mib_prunes_consistently_and_reopens_without_losing_state() {
        let root = Fixture::new();
        let ps = ProfileSync::open(&root.0);
        let now = auth::now();

        let mut near_profiles = Map::new();
        let near_status = "a".repeat(MAX_STRING_CHARS);
        for i in 0..400 {
            let key = format!("{}_0", 100_000 + i);
            near_profiles.insert(key, json!({"status": near_status}));
        }
        ps.apply(
            &json!({"phonebook_version": 7, "changed_profiles": near_profiles}),
            now,
        )
        .await;
        assert!(ps.state_json().get("save_error").is_none());
        let file_path = root.0.join(FILENAME);
        assert!(std::fs::metadata(&file_path).unwrap().len() <= MAX_FILE_BYTES);
        assert_eq!(ps.state_json()["stored_profiles"], 400);

        let reopened_near = ProfileSync::open(&root.0);
        assert!(reopened_near.state_json().get("save_error").is_none());
        assert_eq!(reopened_near.state_json()["stored_profiles"], 400);
        assert_eq!(reopened_near.phonebook_version(), 7);

        let root2 = Fixture::new();
        let ps2 = ProfileSync::open(&root2.0);
        ps2.apply(
            &json!({"changed_profiles": {"200000_0": {"status": "old"}}}),
            now,
        )
        .await;
        ps2.apply(
            &json!({"changed_profiles": {"200000_1": {"status": "new"}}}),
            now + 1.0,
        )
        .await;
        assert_eq!(ps2.state_json()["stored_changes"], 1);

        let mut over_profiles = Map::new();
        let over_status = "b".repeat(MAX_STRING_CHARS);
        for i in 0..600 {
            let key = format!("{}_2", 200_000 + i);
            over_profiles.insert(key, json!({"status": over_status}));
        }
        ps2.apply(
            &json!({"phonebook_version": 99, "changed_profiles": over_profiles}),
            now + 2.0,
        )
        .await;
        assert!(ps2.state_json().get("save_error").is_none());
        let file_path2 = root2.0.join(FILENAME);
        assert!(std::fs::metadata(&file_path2).unwrap().len() <= MAX_FILE_BYTES);
        let ram_count = ps2.state_json()["stored_profiles"].as_u64().unwrap();
        assert!(ram_count > 0 && ram_count < 600);

        let reopened = ProfileSync::open(&root2.0);
        assert!(reopened.state_json().get("save_error").is_none());
        assert_eq!(reopened.state_json()["stored_profiles"], ram_count);
        assert_eq!(reopened.phonebook_version(), 99);
    }

    #[tokio::test]
    async fn legacy_oversized_valid_json_migrates_prunes_and_preserves_version_and_baseline() {
        let root = Fixture::new();
        let file_path = root.0.join(FILENAME);
        let status = "s".repeat(MAX_STRING_CHARS);
        let mut snapshots = Map::new();
        let mut versions = Map::new();
        for i in 0..600 {
            let uid = format!("{}", 300_000 + i);
            snapshots.insert(uid.clone(), json!({"status": status}));
            versions.insert(uid.clone(), json!(format!("{uid}_3")));
        }
        let legacy = json!({
            "phonebook_version": 42,
            "last_sync_at": 1234.5,
            "versions": versions,
            "snapshots": snapshots,
            "changes": [],
            "last_changed": 0,
            "last_unchanged": 0
        });
        let raw = serde_json::to_vec(&legacy).unwrap();
        assert!(raw.len() as u64 > MAX_FILE_BYTES);
        std::fs::write(&file_path, &raw).unwrap();

        let ps = ProfileSync::open(&root.0);
        assert!(ps.state_json().get("save_error").is_none());
        assert_eq!(ps.phonebook_version(), 42);
        let ram_count = ps.state_json()["stored_profiles"].as_u64().unwrap();
        assert!(ram_count > 0 && ram_count < 600);
        assert!(std::fs::metadata(&file_path).unwrap().len() <= MAX_FILE_BYTES);
        assert_eq!(
            ps.versions_for(&["300000".to_owned()]),
            vec!["300000_3".to_owned()]
        );

        ps.apply(
            &json!({"changed_profiles": {"999999_1": profile("Moi", "m.png", 1)}}),
            auth::now(),
        )
        .await;
        assert!(ps.state_json().get("save_error").is_none());

        let reopened = ProfileSync::open(&root.0);
        assert!(reopened.state_json().get("save_error").is_none());
        assert_eq!(reopened.phonebook_version(), 42);
        assert_eq!(
            reopened.versions_for(&["300000".to_owned(), "999999".to_owned()]),
            vec!["300000_3".to_owned(), "999999_1".to_owned()]
        );
        assert_eq!(
            reopened.state_json()["stored_profiles"],
            ps.state_json()["stored_profiles"]
        );
    }

    #[tokio::test]
    async fn legacy_over_16mib_valid_json_migrates_open_apply_reopen() {
        let root = Fixture::new();
        let file_path = root.0.join(FILENAME);
        let status = "s".repeat(MAX_STRING_CHARS);
        let mut snapshots = Map::new();
        let mut versions = Map::new();
        for i in 0..4200 {
            let uid = format!("{}", 400_000 + i);
            snapshots.insert(uid.clone(), json!({"status": status}));
            versions.insert(uid.clone(), json!(format!("{uid}_3")));
        }
        let legacy = json!({
            "phonebook_version": 42,
            "last_sync_at": 1234.5,
            "versions": versions,
            "snapshots": snapshots,
            "changes": [],
            "last_changed": 0,
            "last_unchanged": 0
        });
        let raw = serde_json::to_vec(&legacy).unwrap();
        assert!(raw.len() as u64 > 16_u64 * 1024 * 1024);
        std::fs::write(&file_path, &raw).unwrap();

        let ps = ProfileSync::open(&root.0);
        assert!(ps.state_json().get("save_error").is_none());
        assert_eq!(ps.phonebook_version(), 42);
        let ram_count = ps.state_json()["stored_profiles"].as_u64().unwrap();
        assert!(ram_count > 0 && ram_count < 4200);
        assert!(std::fs::metadata(&file_path).unwrap().len() <= MAX_FILE_BYTES);
        assert_eq!(
            ps.versions_for(&["400000".to_owned()]),
            vec!["400000_3".to_owned()]
        );

        ps.apply(
            &json!({"changed_profiles": {"999999_1": profile("Moi", "m.png", 1)}}),
            auth::now(),
        )
        .await;
        assert!(ps.state_json().get("save_error").is_none());

        let reopened = ProfileSync::open(&root.0);
        assert!(reopened.state_json().get("save_error").is_none());
        assert_eq!(reopened.phonebook_version(), 42);
        assert_eq!(
            reopened.versions_for(&["400000".to_owned(), "999999".to_owned()]),
            vec!["400000_3".to_owned(), "999999_1".to_owned()]
        );
        assert_eq!(
            reopened.state_json()["stored_profiles"],
            ps.state_json()["stored_profiles"]
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn aborted_save_caller_still_holds_lock_until_after_rename() {
        use std::{
            sync::atomic::{AtomicBool, AtomicUsize, Ordering},
            time::{Duration, Instant},
        };

        let root = Fixture::new();
        let ps = ProfileSync::open(&root.0);
        let write_calls = Arc::new(AtomicUsize::new(0));
        let entered = Arc::new(AtomicBool::new(false));
        let release = Arc::new(AtomicBool::new(false));

        let hook_calls = write_calls.clone();
        let hook_entered = entered.clone();
        let hook_release = release.clone();
        ps.set_write_hook(Some(Arc::new(move |path: &Path, bytes: &[u8]| {
            let n = hook_calls.fetch_add(1, Ordering::AcqRel);
            if n == 0 {
                hook_entered.store(true, Ordering::Release);
                let deadline = Instant::now() + Duration::from_secs(3);
                while !hook_release.load(Ordering::Acquire) && Instant::now() < deadline {
                    std::thread::sleep(Duration::from_millis(5));
                }
            }
            storage::write_private_atomic(path, bytes)
        })));

        let ps_a = ps.clone();
        let task_a = tokio::spawn(async move {
            ps_a.mark_synced(100.0, 1, 0).await;
        });
        tokio::time::timeout(Duration::from_secs(2), async {
            while !entered.load(Ordering::Acquire) {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .unwrap();

        task_a.abort();
        let _ = task_a.await;

        let ps_b = ps.clone();
        let task_b = tokio::spawn(async move {
            let _ = ps_b
                .apply(
                    &json!({"phonebook_version": 20, "changed_profiles": {"222_1": profile("Binh", "b.png", 1)}}),
                    200.0,
                )
                .await;
        });
        tokio::time::timeout(Duration::from_secs(2), async {
            while ps.phonebook_version() != 20 {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .unwrap();

        tokio::time::sleep(Duration::from_millis(30)).await;
        assert_eq!(write_calls.load(Ordering::Acquire), 1);

        release.store(true, Ordering::Release);
        task_b.await.unwrap();

        let reopened = ProfileSync::open(&root.0);
        assert_eq!(reopened.phonebook_version(), 20);
        assert_eq!(reopened.state_json()["stored_profiles"], 1);
        assert!((reopened.last_sync_at() - 100.0).abs() < 0.001);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn concurrent_saves_serialize_snapshot_to_rename_order() {
        use std::{
            sync::atomic::{AtomicBool, AtomicUsize, Ordering},
            time::{Duration, Instant},
        };

        let root = Fixture::new();
        let ps = ProfileSync::open(&root.0);
        let write_calls = Arc::new(AtomicUsize::new(0));
        let entered = Arc::new(AtomicBool::new(false));
        let release = Arc::new(AtomicBool::new(false));

        let hook_calls = write_calls.clone();
        let hook_entered = entered.clone();
        let hook_release = release.clone();
        ps.set_write_hook(Some(Arc::new(move |path: &Path, bytes: &[u8]| {
            let n = hook_calls.fetch_add(1, Ordering::AcqRel);
            if n == 0 {
                hook_entered.store(true, Ordering::Release);
                let deadline = Instant::now() + Duration::from_secs(3);
                while !hook_release.load(Ordering::Acquire) && Instant::now() < deadline {
                    std::thread::sleep(Duration::from_millis(5));
                }
            }
            storage::write_private_atomic(path, bytes)
        })));

        let ps_a = ps.clone();
        let task_a = tokio::spawn(async move {
            ps_a.mark_synced(100.0, 1, 0).await;
        });
        tokio::time::timeout(Duration::from_secs(2), async {
            while !entered.load(Ordering::Acquire) {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .unwrap();

        let ps_b = ps.clone();
        let task_b = tokio::spawn(async move {
            let _ = ps_b
                .apply(
                    &json!({"phonebook_version": 20, "changed_profiles": {"222_1": profile("Binh", "b.png", 1)}}),
                    200.0,
                )
                .await;
        });
        tokio::time::timeout(Duration::from_secs(2), async {
            while ps.phonebook_version() != 20 {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .unwrap();

        tokio::time::sleep(Duration::from_millis(30)).await;
        assert_eq!(write_calls.load(Ordering::Acquire), 1);

        release.store(true, Ordering::Release);
        task_a.await.unwrap();
        task_b.await.unwrap();

        let reopened = ProfileSync::open(&root.0);
        assert_eq!(reopened.phonebook_version(), 20);
        assert_eq!(reopened.state_json()["stored_profiles"], 1);
        assert!((reopened.last_sync_at() - 100.0).abs() < 0.001);
    }

    #[tokio::test]
    async fn save_records_error_and_preserves_existing_oversized_or_corrupt_file() {
        let root = Fixture::new();
        let file_path = root.0.join(FILENAME);
        let oversized_len = MAX_FILE_BYTES as usize + 128;
        std::fs::write(&file_path, vec![b'x'; oversized_len]).unwrap();

        let ps = ProfileSync::open(&root.0);
        assert!(ps.last_save_error().is_some());
        assert!(ps.state_json()["save_error"].is_string());

        let _ = ps
            .apply(
                &json!({"phonebook_version": 12, "changed_profiles": {"111_0": profile("An", "a.png", 1)}}),
                auth::now(),
            )
            .await;
        assert!(ps.save().await.is_err());
        assert!(ps.last_save_error().is_some());
        assert_eq!(
            std::fs::metadata(&file_path).unwrap().len(),
            oversized_len as u64
        );

        let root2 = Fixture::new();
        let ps2 = ProfileSync::open(&root2.0);
        assert!(ps2.last_save_error().is_none());
        std::fs::create_dir(root2.0.join(FILENAME)).unwrap();
        assert!(ps2.save().await.is_err());
        assert!(ps2.last_save_error().is_some());
        assert!(ps2.state_json()["save_error"].is_string());
    }

    #[tokio::test]
    async fn legacy_oversized_migration_preserves_standalone_version_without_snapshot() {
        let root = Fixture::new();
        let file_path = root.0.join(FILENAME);
        let status = "s".repeat(MAX_STRING_CHARS);
        let mut snapshots = Map::new();
        let mut versions = Map::new();
        versions.insert("222".to_owned(), json!("222_4"));
        for i in 0..600 {
            let uid = format!("{}", 300_000 + i);
            snapshots.insert(uid.clone(), json!({"status": status}));
            versions.insert(uid.clone(), json!(format!("{uid}_3")));
        }
        let legacy = json!({
            "phonebook_version": 42,
            "last_sync_at": 1234.5,
            "versions": versions,
            "snapshots": snapshots,
            "changes": [],
            "last_changed": 0,
            "last_unchanged": 0
        });
        let raw = serde_json::to_vec(&legacy).unwrap();
        assert!(raw.len() as u64 > MAX_FILE_BYTES);
        std::fs::write(&file_path, &raw).unwrap();

        let ps = ProfileSync::open(&root.0);
        assert!(ps.state_json().get("save_error").is_none());
        assert!(std::fs::metadata(&file_path).unwrap().len() <= MAX_FILE_BYTES);
        assert_eq!(
            ps.versions_for(&["222".to_owned(), "300599".to_owned()]),
            vec!["222_4".to_owned(), "300599_0".to_owned()]
        );

        let reopened = ProfileSync::open(&root.0);
        assert!(reopened.state_json().get("save_error").is_none());
        assert_eq!(
            reopened.versions_for(&["222".to_owned(), "300599".to_owned()]),
            vec!["222_4".to_owned(), "300599_0".to_owned()]
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn aborted_caller_and_overlapping_callers_preserve_save_error_inside_worker() {
        use std::{
            future::Future,
            sync::atomic::{AtomicBool, AtomicUsize, Ordering},
            task::{Context, Wake, Waker},
            time::{Duration, Instant},
        };

        struct NoopWake;
        impl Wake for NoopWake {
            fn wake(self: Arc<Self>) {}
        }

        // Phần 1: caller bị abort giữa chừng vẫn ghi nhận lỗi từ worker vào last_save_error.
        let root = Fixture::new();
        let ps = ProfileSync::open(&root.0);
        let entered = Arc::new(AtomicBool::new(false));
        let release = Arc::new(AtomicBool::new(false));
        let hook_finished = Arc::new(AtomicBool::new(false));

        let hook_entered = entered.clone();
        let hook_release = release.clone();
        let hook_done = hook_finished.clone();
        ps.set_write_hook(Some(Arc::new(move |_path: &Path, _bytes: &[u8]| {
            hook_entered.store(true, Ordering::Release);
            let deadline = Instant::now() + Duration::from_secs(3);
            while !hook_release.load(Ordering::Acquire) && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(5));
            }
            hook_done.store(true, Ordering::Release);
            Err(io::Error::other("loi_ghi_sau_huy"))
        })));

        let ps_a = ps.clone();
        let task_a = tokio::spawn(async move {
            let _ = ps_a.save().await;
        });
        tokio::time::timeout(Duration::from_secs(2), async {
            while !entered.load(Ordering::Acquire) {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .unwrap();

        task_a.abort();
        let _ = task_a.await;

        release.store(true, Ordering::Release);
        tokio::time::timeout(Duration::from_secs(2), async {
            while !hook_finished.load(Ordering::Acquire) {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
            let _ = ps.save_lock.clone().lock_owned().await;
        })
        .await
        .unwrap();
        assert_eq!(ps.last_save_error().as_deref(), Some("loi_ghi_sau_huy"));
        assert_eq!(ps.state_json()["save_error"], "loi_ghi_sau_huy");

        // Phần 2: caller A thành công, caller B (chờ save_lock) thất bại sau đó;
        // kết thúc .await của caller A sau khi B đã lỗi không được xoá lỗi của B.
        let root2 = Fixture::new();
        let ps2 = ProfileSync::open(&root2.0);
        let calls = Arc::new(AtomicUsize::new(0));
        let a_entered = Arc::new(AtomicBool::new(false));
        let a_release = Arc::new(AtomicBool::new(false));

        let hook_calls = calls.clone();
        let hook_a_entered = a_entered.clone();
        let hook_a_release = a_release.clone();
        ps2.set_write_hook(Some(Arc::new(move |path: &Path, bytes: &[u8]| {
            let n = hook_calls.fetch_add(1, Ordering::AcqRel);
            if n == 0 {
                hook_a_entered.store(true, Ordering::Release);
                let deadline = Instant::now() + Duration::from_secs(3);
                while !hook_a_release.load(Ordering::Acquire) && Instant::now() < deadline {
                    std::thread::sleep(Duration::from_millis(5));
                }
                storage::write_private_atomic(path, bytes)
            } else {
                Err(io::Error::other("loi_ghi_moi_hon"))
            }
        })));

        let mut fut_a = Box::pin(ps2.save());
        {
            let waker = Waker::from(Arc::new(NoopWake));
            let mut cx = Context::from_waker(&waker);
            assert!(fut_a.as_mut().poll(&mut cx).is_pending());
        }

        tokio::time::timeout(Duration::from_secs(2), async {
            while !a_entered.load(Ordering::Acquire) {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .unwrap();

        let ps_b = ps2.clone();
        let task_b = tokio::spawn(async move { ps_b.save().await });
        tokio::time::sleep(Duration::from_millis(30)).await;

        a_release.store(true, Ordering::Release);
        let res_b = task_b.await.unwrap();
        assert!(res_b.is_err());

        let res_a = fut_a.await;
        assert!(res_a.is_ok());
        assert_eq!(ps2.last_save_error().as_deref(), Some("loi_ghi_moi_hon"));
        assert_eq!(ps2.state_json()["save_error"], "loi_ghi_moi_hon");
    }

    #[tokio::test]
    async fn legacy_migration_aborts_during_oversized_element_decode_and_preserves_file() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        struct CountingReader<R> {
            inner: R,
            bytes_read: Arc<AtomicUsize>,
        }

        impl<R: Read> Read for CountingReader<R> {
            fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
                let n = self.inner.read(buf)?;
                self.bytes_read.fetch_add(n, Ordering::Relaxed);
                Ok(n)
            }
        }

        // (a) 1 chuỗi version ~3 MiB bị ngắt sớm trong lúc giải mã phần tử.
        let big_ver = "v".repeat(3 * 1024 * 1024);
        let payload_a = serde_json::to_vec(&json!({"versions": {"111": big_ver}})).unwrap();
        let count_a = Arc::new(AtomicUsize::new(0));
        let err_a = parse_oversized_legacy_reader(CountingReader {
            inner: io::Cursor::new(&payload_a),
            bytes_read: count_a.clone(),
        })
        .err().expect("phải trả lỗi");   // State không có Debug nên không dùng unwrap_err
        assert_eq!(err_a.kind(), io::ErrorKind::InvalidData);
        assert!(count_a.load(Ordering::Relaxed) < 1024 * 1024);

        // (b) 1 đối tượng snapshot ~3 MiB bị ngắt sớm trong lúc giải mã phần tử.
        let big_snap = "s".repeat(3 * 1024 * 1024);
        let raw_snap = serde_json::to_vec(&json!({
            "snapshots": {"111": {"status": big_snap}}
        }))
        .unwrap();
        assert!(raw_snap.len() as u64 > MAX_FILE_BYTES);
        let count_b = Arc::new(AtomicUsize::new(0));
        let err_b = parse_oversized_legacy_reader(CountingReader {
            inner: io::Cursor::new(&raw_snap),
            bytes_read: count_b.clone(),
        })
        .err().expect("phải trả lỗi");   // State không có Debug nên không dùng unwrap_err
        assert_eq!(err_b.kind(), io::ErrorKind::InvalidData);
        assert!(count_b.load(Ordering::Relaxed) < 1024 * 1024);

        // (c) 1 dòng thay đổi ~3 MiB bị ngắt sớm trong lúc giải mã phần tử.
        let big_change = "c".repeat(3 * 1024 * 1024);
        let payload_c = serde_json::to_vec(&json!({
            "changes": [{
                "uid": "111",
                "at": 1.0,
                "changed_fields": ["status"],
                "before": {},
                "after": {"status": big_change}
            }]
        }))
        .unwrap();
        let count_c = Arc::new(AtomicUsize::new(0));
        let err_c = parse_oversized_legacy_reader(CountingReader {
            inner: io::Cursor::new(&payload_c),
            bytes_read: count_c.clone(),
        })
        .err().expect("phải trả lỗi");   // State không có Debug nên không dùng unwrap_err
        assert_eq!(err_c.kind(), io::ErrorKind::InvalidData);
        assert!(count_c.load(Ordering::Relaxed) < 1024 * 1024);

        // Ghi tệp > 2 MiB chứa snapshot 3 MiB xuống đĩa: open đánh dấu lỗi và giữ nguyên tệp.
        let root = Fixture::new();
        let file_path = root.0.join(FILENAME);
        std::fs::write(&file_path, &raw_snap).unwrap();

        let ps = ProfileSync::open(&root.0);
        assert!(ps.last_save_error().is_some());
        assert!(ps.save().await.is_err());
        assert_eq!(std::fs::read(&file_path).unwrap(), raw_snap);
    }
}
