//! Tên hiển thị của NGƯỜI LẠ (không có trong danh bạ), khớp `profile_names.py`.
//! Tra hồ sơ nền qua `/api/social/friend/getprofiles/v2`, lưu bền `profile_names.json` (0600),
//! nhớ cả lần miss trong `RETRY_SECONDS` để tránh gọi Zalo lặp lại, không ghi tên vào log.
use std::{
    collections::{HashMap, HashSet},
    fs::File,
    future::Future,
    io::{self, Read},
    path::{Path, PathBuf},
    pin::Pin,
    sync::{
        Arc, Mutex, Weak,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use super::{ContactBook, is_valid_display_name, profiles::valid_id};
use crate::{auth, events::EventHub, storage, zalo::cursor::text};

pub const FILENAME: &str = "profile_names.json";
pub const RETRY_SECONDS: f64 = 6.0 * 3600.0;
pub const BATCH: usize = 10;
const MAX_ENTRIES: usize = 10_000;
/// Trần số uid đang chờ tra cứu (= số tra cứu nền chạy cùng lúc × BATCH). Vượt trần thì bỏ qua
/// lần này; uid sẽ được hỏi lại ở lần `ensure` sau (mỗi lần hiển thị tên thiếu).
const MAX_PENDING: usize = 100;
const MAX_FILE_BYTES: u64 = 2 * 1024 * 1024;
const MAX_LEGACY_MIGRATION_BYTES: u64 = 16 * 1024 * 1024;

pub type LookupFn =
    Arc<dyn Fn(String) -> Pin<Box<dyn Future<Output = Result<String, String>> + Send>> + Send + Sync>;

#[derive(Clone, Debug, Serialize, Deserialize)]
struct StoredName {
    #[serde(default)]
    name: String,
    #[serde(default)]
    at: f64,
}

#[derive(Default)]
struct State {
    entries: HashMap<String, StoredName>,
    pending: HashSet<String>,
}

/// Tìm tên hiển thị trong phản hồi `getprofiles/v2` (`changed_profiles` / `unchanged_profiles` / ...).
/// Quét đệ quy mọi object có `displayName`/`zaloName`/`dName`; ưu tiên hồ sơ khớp `uid`,
/// nếu không khớp chỉ nhận khi phản hồi có đúng một hồ sơ.
pub fn find_name(data: &Value, uid: &str) -> String {
    fn walk<'a>(val: &'a Value, key: &str, found: &mut Vec<(String, &'a Map<String, Value>)>) {
        match val {
            Value::Object(map) => {
                if map.contains_key("displayName")
                    || map.contains_key("zaloName")
                    || map.contains_key("dName")
                    || map.contains_key("dpn")
                {
                    found.push((key.to_owned(), map));
                    return;
                }
                for (k, v) in map {
                    walk(v, k, found);
                }
            }
            Value::Array(items) => {
                for v in items {
                    walk(v, key, found);
                }
            }
            _ => {}
        }
    }

    fn extract(map: &Map<String, Value>, uid: &str) -> String {
        for key in ["displayName", "zaloName", "dName", "dpn"] {
            if let Some(val) = map.get(key) {
                let cleaned: String = text(val)
                    .chars()
                    .filter(|c| !c.is_control())
                    .take(256)
                    .collect();
                let trimmed = cleaned.trim();
                if is_valid_display_name(trimmed, uid) {
                    return trimmed.to_owned();
                }
            }
        }
        String::new()
    }

    let uid = uid.trim();
    if uid.is_empty() {
        return String::new();
    }
    let mut found = Vec::new();
    walk(data, "", &mut found);

    for (k, map) in &found {
        let base_key = k.split('_').next().unwrap_or("");
        let uid_field = map.get("userId").map(text).unwrap_or_default();
        let u_field = map.get("uid").map(text).unwrap_or_default();
        let id_field = map.get("id").map(text).unwrap_or_default();
        if k == uid || base_key == uid || uid_field == uid || u_field == uid || id_field == uid {
            let name = extract(map, uid);
            if !name.is_empty() {
                return name;
            }
        }
    }
    if found.len() == 1 {
        return extract(found[0].1, uid);
    }
    String::new()
}

struct ByteCounter(usize);

impl io::Write for ByteCounter {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.0 = self.0.saturating_add(buf.len());
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// Độ dài byte chính xác của một mục `"uid":entry,` trong JSON nén.
fn serialized_entry_bytes(uid: &str, entry: &StoredName) -> usize {
    let mut counter = ByteCounter(2); // ':' và ','
    if serde_json::to_writer(&mut counter, uid).is_err()
        || serde_json::to_writer(&mut counter, entry).is_err()
    {
        return 0;
    }
    counter.0
}

fn prune_entries_to_max_bytes(
    entries: &mut HashMap<String, StoredName>,
    max_bytes: usize,
) -> Result<Vec<u8>, serde_json::Error> {
    let mut bytes = serde_json::to_vec(entries)?;
    if bytes.len() <= max_bytes {
        return Ok(bytes);
    }
    let mut ranked: Vec<(f64, String)> = entries
        .iter()
        .map(|(uid, entry)| (entry.at, uid.clone()))
        .collect();
    ranked.sort_by(|a, b| a.0.total_cmp(&b.0).then_with(|| a.1.cmp(&b.1)));

    let mut est = bytes.len();
    let mut idx: usize = 0;
    while est > max_bytes && idx < ranked.len() {
        let (_, uid) = &ranked[idx];
        if let Some(removed) = entries.remove(uid) {
            est = est.saturating_sub(serialized_entry_bytes(uid, &removed));
        }
        idx += 1;
    }
    bytes = serde_json::to_vec(entries)?;
    while bytes.len() > max_bytes && idx < ranked.len() {
        let (_, uid) = &ranked[idx];
        entries.remove(uid);
        idx += 1;
        bytes = serde_json::to_vec(entries)?;
    }
    Ok(bytes)
}

pub struct ProfileNames {
    path: PathBuf,
    state: Mutex<State>,
    save_lock: tokio::sync::Mutex<()>,
    book: Arc<ContactBook>,
    events: Arc<EventHub>,
    own: String,
    valid: Arc<AtomicBool>,
    lookup: LookupFn,
    pause: Duration,
    retry_seconds: f64,
}

impl ProfileNames {
    pub fn open(
        dir: &Path,
        own: String,
        book: Arc<ContactBook>,
        events: Arc<EventHub>,
        valid: Arc<AtomicBool>,
        lookup: LookupFn,
        pause: Duration,
    ) -> Arc<Self> {
        let path = dir.join(FILENAME);
        let mut entries = HashMap::new();
        if let Ok(mut file) = File::open(&path) {
            let mut raw = Vec::new();
            if file
                .by_ref()
                .take(MAX_FILE_BYTES + 1)
                .read_to_end(&mut raw)
                .is_ok()
            {
                let oversized = raw.len() as u64 > MAX_FILE_BYTES;
                let within_limit = if oversized {
                    file.by_ref()
                        .take(MAX_LEGACY_MIGRATION_BYTES - MAX_FILE_BYTES)
                        .read_to_end(&mut raw)
                        .is_ok()
                        && raw.len() as u64 <= MAX_LEGACY_MIGRATION_BYTES
                } else {
                    true
                };
                if within_limit
                    && let Ok(Value::Object(map)) = serde_json::from_slice::<Value>(&raw)
                {
                    for (uid, val) in map {
                        if entries.len() >= MAX_ENTRIES {
                            break;
                        }
                        if !valid_id(&uid) || !val.is_object() {
                            continue;
                        }
                        let raw_name: String = val
                            .get("name")
                            .and_then(Value::as_str)
                            .unwrap_or("")
                            .chars()
                            .filter(|c| !c.is_control())
                            .take(256)
                            .collect();
                        let trimmed = raw_name.trim();
                        let name = if is_valid_display_name(trimmed, &uid) {
                            trimmed.to_owned()
                        } else {
                            String::new()
                        };
                        let at = val
                            .get("at")
                            .and_then(Value::as_f64)
                            .filter(|n| n.is_finite())
                            .unwrap_or(0.0);
                        entries.insert(uid, StoredName { name, at });
                    }
                    if oversized {
                        match prune_entries_to_max_bytes(&mut entries, MAX_FILE_BYTES as usize) {
                            Ok(bytes) if bytes.len() <= MAX_FILE_BYTES as usize => {
                                if let Err(err) = storage::write_private_atomic(&path, &bytes) {
                                    eprintln!(
                                        "[profile_names] khong luu duoc tep {} sau khi cat tia di tru: {err}",
                                        path.display()
                                    );
                                }
                            }
                            _ => {
                                entries.clear();
                            }
                        }
                    }
                    for (uid, entry) in &entries {
                        if !entry.name.is_empty() {
                            book.remember_profile(uid, &entry.name);
                        }
                    }
                }
            }
        }
        Arc::new(Self {
            path,
            state: Mutex::new(State {
                entries,
                pending: HashSet::new(),
            }),
            save_lock: tokio::sync::Mutex::new(()),
            book,
            events,
            own,
            valid,
            lookup,
            pause,
            retry_seconds: RETRY_SECONDS,
        })
    }

    pub fn name(&self, uid: &str) -> String {
        self.state
            .lock()
            .unwrap()
            .entries
            .get(uid)
            .map(|e| e.name.clone())
            .filter(|n| is_valid_display_name(n, uid))
            .unwrap_or_default()
    }

    pub fn all_names(&self) -> HashMap<String, String> {
        self.state
            .lock()
            .unwrap()
            .entries
            .iter()
            .filter(|(k, v)| is_valid_display_name(&v.name, k))
            .map(|(k, v)| (k.clone(), v.name.clone()))
            .collect()
    }

    pub fn ensurer(self: &Arc<Self>) -> Arc<dyn Fn(&[String]) + Send + Sync> {
        let weak: Weak<Self> = Arc::downgrade(self);
        Arc::new(move |ids: &[String]| {
            if let Some(this) = weak.upgrade() {
                this.ensure(ids);
            }
        })
    }

    pub fn ensure(self: &Arc<Self>, uids: &[String]) {
        if !self.valid.load(Ordering::Acquire) || uids.is_empty() {
            return;
        }
        let Ok(handle) = tokio::runtime::Handle::try_current() else {
            return;
        };
        let now = auth::now();
        let todo: Vec<String> = {
            let mut st = self.state.lock().unwrap();
            let mut seen = HashSet::new();
            let mut batch = Vec::new();
            for raw in uids {
                let u = raw.trim();
                if u.is_empty()
                    || u == "0"
                    || u == self.own
                    || !valid_id(u)
                    || !seen.insert(u.to_owned())
                {
                    continue;
                }
                if self.book.has_known_name("user", u) || st.pending.contains(u) {
                    continue;
                }
                let needs = match st.entries.get(u) {
                    None => true,
                    Some(entry) if !entry.name.is_empty() => false,
                    Some(entry) => now - entry.at >= self.retry_seconds,
                };
                if needs {
                    if st.pending.len() + batch.len() >= MAX_PENDING {
                        break;
                    }
                    batch.push(u.to_owned());
                    if batch.len() >= BATCH {
                        break;
                    }
                }
            }
            for u in &batch {
                st.pending.insert(u.clone());
            }
            batch
        };
        if !todo.is_empty() {
            handle.spawn(self.clone().work(todo));
        }
    }

    async fn work(self: Arc<Self>, todo: Vec<String>) {
        let mut changed = false;
        let mut dirty = false;
        let len = todo.len();
        for (idx, uid) in todo.iter().enumerate() {
            if !self.valid.load(Ordering::Acquire) {
                let mut st = self.state.lock().unwrap();
                for rem in &todo[idx..] {
                    st.pending.remove(rem);
                }
                break;
            }
            let res = (self.lookup)(uid.clone()).await;
            if !self.valid.load(Ordering::Acquire) {
                let mut st = self.state.lock().unwrap();
                for rem in &todo[idx..] {
                    st.pending.remove(rem);
                }
                break;
            }
            let raw_name = match res {
                Ok(raw_name) => raw_name,
                Err(_) => {
                    self.state.lock().unwrap().pending.remove(uid);
                    if !self.pause.is_zero() && idx + 1 < len {
                        tokio::time::sleep(self.pause).await;
                    }
                    continue;
                }
            };
            let cleaned: String = raw_name
                .chars()
                .filter(|c| !c.is_control())
                .take(256)
                .collect();
            let trimmed = cleaned.trim();
            let name = if is_valid_display_name(trimmed, uid) {
                trimmed.to_owned()
            } else {
                String::new()
            };
            {
                let mut st = self.state.lock().unwrap();
                if st.entries.len() >= MAX_ENTRIES && !st.entries.contains_key(uid) {
                    if let Some(oldest) = st
                        .entries
                        .iter()
                        .min_by(|a, b| a.1.at.total_cmp(&b.1.at))
                        .map(|(k, _)| k.clone())
                    {
                        st.entries.remove(&oldest);
                    }
                }
                st.entries.insert(
                    uid.clone(),
                    StoredName {
                        name: name.clone(),
                        at: auth::now(),
                    },
                );
                st.pending.remove(uid);
                dirty = true;
            }
            if !name.is_empty() {
                self.book.remember_profile(uid, &name);
                changed = true;
            }
            if !self.pause.is_zero() && idx + 1 < len {
                tokio::time::sleep(self.pause).await;
            }
        }
        if dirty && self.valid.load(Ordering::Acquire) {
            let _ = self.save().await;
        }
        if changed && self.valid.load(Ordering::Acquire) {
            self.events
                .publish_for(&self.own, json!({"type": "names", "at": auth::now()}));
        }
    }

    async fn save(&self) -> io::Result<()> {
        let _save_guard = self.save_lock.lock().await;
        let blob = {
            let mut st = self.state.lock().unwrap();
            prune_entries_to_max_bytes(&mut st.entries, MAX_FILE_BYTES as usize)
        };
        let bytes = match blob {
            Ok(bytes) => bytes,
            Err(err) => {
                eprintln!(
                    "[profile_names] khong tuan tu hoa duoc tep {}: {err}",
                    self.path.display()
                );
                return Err(io::Error::other(err));
            }
        };
        if bytes.len() > MAX_FILE_BYTES as usize {
            eprintln!(
                "[profile_names] tep {} van vuot qua gioi han {} bytes sau khi cat tia ({} bytes)",
                self.path.display(),
                MAX_FILE_BYTES,
                bytes.len()
            );
            return Err(io::Error::other("vuot_tran_dung_luong_profile_names"));
        }
        let path = self.path.clone();
        match tokio::task::spawn_blocking(move || storage::write_private_atomic(&path, &bytes)).await
        {
            Ok(Ok(())) => Ok(()),
            Ok(Err(err)) => {
                eprintln!("[profile_names] khong luu duoc tep {}: {err}", self.path.display());
                Err(err)
            }
            Err(join_err) => {
                let err = io::Error::other(join_err);
                eprintln!(
                    "[profile_names] loi tac vu luu tep {}: {err}",
                    self.path.display()
                );
                Err(err)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;
    use crate::test_support::Fixture;

    #[test]
    fn find_name_handles_all_getprofiles_v2_shapes_and_rejects_id_or_self() {
        assert_eq!(
            find_name(
                &json!({"changed_profiles": {"12345_0": {"displayName": "Khach A", "userId": "12345"}}}),
                "12345"
            ),
            "Khach A"
        );
        assert_eq!(
            find_name(
                &json!({"unchanged_profiles": {"12345": {"zaloName": "Khach B"}}}),
                "12345"
            ),
            "Khach B"
        );
        assert_eq!(
            find_name(
                &json!({"changed_profiles": {"other": {"displayName": "Ten Duy Nhat"}}}),
                "99999"
            ),
            "Ten Duy Nhat"
        );
        assert_eq!(
            find_name(
                &json!({"changed_profiles": {"a": {"displayName": "A"}, "b": {"displayName": "B"}}}),
                "99999"
            ),
            ""
        );
        assert_eq!(
            find_name(
                &json!({"changed_profiles": {"12345": {"displayName": "12345"}}}),
                "12345"
            ),
            ""
        );
        assert_eq!(
            find_name(
                &json!({"changed_profiles": {"12345": {"displayName": "Tôi"}}}),
                "12345"
            ),
            ""
        );
    }

    #[tokio::test]
    async fn pending_lookups_are_capped_when_lookups_hang() {
        let root = Fixture::new();
        let book = Arc::new(ContactBook::default());
        let events = Arc::new(EventHub::default());
        let valid = Arc::new(AtomicBool::new(true));
        let lookup: LookupFn = Arc::new(|_uid: String| {
            Box::pin(async move { std::future::pending::<Result<String, String>>().await })
        });
        let pn = ProfileNames::open(&root.0, "fake-own".into(), book, events, valid, lookup, Duration::ZERO);
        for round in 0_usize..40_usize {
            let ids: Vec<String> = (0_usize..BATCH).map(|n| format!("stranger-{round}-{n}")).collect();
            pn.ensure(&ids);
        }
        let pending = pn.state.lock().unwrap().pending.len();
        assert_eq!(pending, MAX_PENDING, "pending phải dừng ở trần, không tăng theo số uid lạ");
    }

    #[tokio::test]
    async fn profile_names_persists_0600_updates_book_emits_sse_and_caches_misses() {
        let root = Fixture::new();
        let book = Arc::new(ContactBook::default());
        let events = Arc::new(EventHub::default());
        let sub = events.subscribe(Some("fake-own".into())).unwrap();
        let valid = Arc::new(AtomicBool::new(true));
        let calls = Arc::new(AtomicUsize::new(0));
        let c = calls.clone();
        let lookup: LookupFn = Arc::new(move |uid: String| {
            let c = c.clone();
            Box::pin(async move {
                c.fetch_add(1, Ordering::Relaxed);
                if uid == "stranger-1" {
                    Ok("Khach La 1".into())
                } else {
                    Ok(String::new())
                }
            })
        });

        let pn = ProfileNames::open(
            &root.0,
            "fake-own".into(),
            book.clone(),
            events.clone(),
            valid.clone(),
            lookup.clone(),
            Duration::ZERO,
        );
        book.set_ensurer(pn.ensurer());

        pn.ensure(&["stranger-1".into(), "stranger-miss".into(), "fake-own".into(), "0".into()]);
        let ev = tokio::time::timeout(Duration::from_secs(2), sub.next())
            .await
            .unwrap();
        assert_eq!(ev["type"], "names");
        assert_eq!(pn.name("stranger-1"), "Khach La 1");
        assert_eq!(book.name("user", "stranger-1").as_deref(), Some("Khach La 1"));
        assert_eq!(calls.load(Ordering::Relaxed), 2);

        let file_path = root.0.join(FILENAME);
        tokio::time::timeout(Duration::from_secs(2), async {
            while !file_path.exists() {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(&file_path).unwrap().permissions().mode() & 0o777, 0o600);
        }

        // Miss không gọi lại trong RETRY_SECONDS và cũng không tự phát thêm SSE
        pn.ensure(&["stranger-miss".into(), "stranger-1".into()]);
        tokio::time::sleep(Duration::from_millis(20)).await;
        assert_eq!(calls.load(Ordering::Relaxed), 2);
        assert!(tokio::time::timeout(Duration::from_millis(30), sub.next()).await.is_err());

        // Reload từ đĩa vẫn nạp sẵn vào ContactBook mới
        let book2 = Arc::new(ContactBook::default());
        let pn2 = ProfileNames::open(
            &root.0,
            "fake-own".into(),
            book2.clone(),
            events,
            valid,
            lookup,
            Duration::ZERO,
        );
        assert_eq!(pn2.name("stranger-1"), "Khach La 1");
        assert_eq!(book2.name("user", "stranger-1").as_deref(), Some("Khach La 1"));
    }

    #[tokio::test]
    async fn profile_names_does_not_cache_lookup_errors_and_retries_on_next_ensure() {
        let root = Fixture::new();
        let book = Arc::new(ContactBook::default());
        let events = Arc::new(EventHub::default());
        let sub = events.subscribe(Some("fake-own".into())).unwrap();
        let valid = Arc::new(AtomicBool::new(true));
        let calls = Arc::new(AtomicUsize::new(0));
        let c = calls.clone();
        let lookup: LookupFn = Arc::new(move |_uid: String| {
            let c = c.clone();
            Box::pin(async move {
                let n = c.fetch_add(1, Ordering::Relaxed);
                if n == 0 {
                    Err("timeout".into())
                } else {
                    Ok("Khach Sau Loi".into())
                }
            })
        });

        let pn = ProfileNames::open(
            &root.0,
            "fake-own".into(),
            book.clone(),
            events,
            valid,
            lookup,
            Duration::ZERO,
        );
        pn.ensure(&["stranger-err".into()]);
        tokio::time::timeout(Duration::from_secs(2), async {
            while calls.load(Ordering::Relaxed) == 0
                || pn.state.lock().unwrap().pending.contains("stranger-err")
            {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .unwrap();
        assert_eq!(pn.name("stranger-err"), "");
        assert!(!root.0.join(FILENAME).exists());

        pn.ensure(&["stranger-err".into()]);
        let ev = tokio::time::timeout(Duration::from_secs(2), sub.next())
            .await
            .unwrap();
        assert_eq!(ev["type"], "names");
        assert_eq!(calls.load(Ordering::Relaxed), 2);
        assert_eq!(pn.name("stranger-err"), "Khach Sau Loi");
        assert_eq!(book.name("user", "stranger-err").as_deref(), Some("Khach Sau Loi"));
    }

    #[tokio::test]
    async fn profile_names_writer_caps_file_size_at_2mib_and_reopens_consistently() {
        let root = Fixture::new();
        let book = Arc::new(ContactBook::default());
        let events = Arc::new(EventHub::default());
        let sub = events.subscribe(Some("fake-own".into())).unwrap();
        let valid = Arc::new(AtomicBool::new(true));
        let lookup: LookupFn = Arc::new(|_uid: String| {
            Box::pin(async move { Ok("Khach Moi".into()) })
        });

        let pn = ProfileNames::open(
            &root.0,
            "fake-own".into(),
            book.clone(),
            events.clone(),
            valid.clone(),
            lookup.clone(),
            Duration::ZERO,
        );
        {
            let mut st = pn.state.lock().unwrap();
            let long_name = "A".repeat(256);
            for i in 0..8_000 {
                st.entries.insert(
                    format!("{}", 100_000 + i),
                    StoredName {
                        name: long_name.clone(),
                        at: 1000.0 + i as f64,
                    },
                );
            }
        }

        pn.ensure(&["stranger-new".into()]);
        let ev = tokio::time::timeout(Duration::from_secs(10), sub.next())
            .await
            .unwrap();
        assert_eq!(ev["type"], "names");

        let file_path = root.0.join(FILENAME);
        tokio::time::timeout(Duration::from_secs(10), async {
            while !file_path.exists() {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .unwrap();
        assert!(std::fs::metadata(&file_path).unwrap().len() <= MAX_FILE_BYTES);

        let book2 = Arc::new(ContactBook::default());
        let pn2 = ProfileNames::open(
            &root.0,
            "fake-own".into(),
            book2,
            events,
            valid,
            lookup,
            Duration::ZERO,
        );
        assert_eq!(pn2.name("stranger-new"), "Khach Moi");
        assert!(!pn2.all_names().is_empty());
        assert_eq!(pn2.all_names().len(), pn.all_names().len());
    }

    #[tokio::test]
    async fn profile_names_migrates_legacy_oversized_file_on_open() {
        let root = Fixture::new();
        let file_path = root.0.join(FILENAME);
        let mut legacy = HashMap::new();
        let long_name = "B".repeat(256);
        for i in 0..8_000 {
            legacy.insert(
                format!("{}", 100_000 + i),
                StoredName {
                    name: long_name.clone(),
                    at: 1000.0 + i as f64,
                },
            );
        }
        let raw = serde_json::to_vec(&legacy).unwrap();
        assert!(raw.len() as u64 > MAX_FILE_BYTES);
        std::fs::write(&file_path, &raw).unwrap();

        let book = Arc::new(ContactBook::default());
        let events = Arc::new(EventHub::default());
        let valid = Arc::new(AtomicBool::new(true));
        let lookup: LookupFn = Arc::new(|_uid: String| Box::pin(async move { Ok(String::new()) }));

        let pn = ProfileNames::open(
            &root.0,
            "fake-own".into(),
            book.clone(),
            events.clone(),
            valid.clone(),
            lookup.clone(),
            Duration::ZERO,
        );
        assert!(!pn.all_names().is_empty());
        assert!(std::fs::metadata(&file_path).unwrap().len() <= MAX_FILE_BYTES);
        assert_eq!(book.name("user", "107999").as_deref(), Some(long_name.as_str()));
        assert!(book.name("user", "100000").is_none());

        let book2 = Arc::new(ContactBook::default());
        let pn2 = ProfileNames::open(
            &root.0,
            "fake-own".into(),
            book2.clone(),
            events,
            valid,
            lookup,
            Duration::ZERO,
        );
        assert_eq!(pn2.all_names().len(), pn.all_names().len());
        assert_eq!(book2.name("user", "107999").as_deref(), Some(long_name.as_str()));
        assert!(book2.name("user", "100000").is_none());
    }
}
