use std::{collections::{BTreeMap, VecDeque}, fs::File, io::Read, path::{Path, PathBuf}, sync::Mutex};

use serde_json::{Map, Value};

const MAX_ROWS: usize = 2048;
const MAX_ROW_BYTES: usize = 768;
const MAX_BYTES: u64 = (MAX_ROWS * (MAX_ROW_BYTES + 1) + 2) as u64;
const MAX_LAST_SEEN_ENTRIES: usize = 4096;
const MAX_LAST_SEEN_BYTES: u64 = 512 * 1024;
const MAX_LAST_SEEN_KEY_LEN: usize = 128;

// The tuple keeps literal IDs separate even if they contain delimiters.
pub(crate) type Row = [String; 5]; // type, thread, message, sender, icon

#[derive(Default, serde::Serialize, serde::Deserialize)]
struct LastSeenMap {
    #[serde(default)]
    user: BTreeMap<String, String>,
    #[serde(default)]
    group: BTreeMap<String, String>,
}

#[derive(Default)]
pub(crate) struct Reactions {
    path: Option<PathBuf>,
    rows: Mutex<VecDeque<Row>>,
    last_seen_path: Option<PathBuf>,
    last_seen: Mutex<LastSeenMap>,
}

fn parse_positive_last_seen_msg_id(raw: &str) -> Option<u64> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.len() > MAX_LAST_SEEN_KEY_LEN
        || !trimmed.bytes().all(|b| b.is_ascii_digit())
    {
        return None;
    }
    trimmed.parse::<u64>().ok().filter(|&n| n > 0)
}

fn sanitize_last_seen_map(map: &mut BTreeMap<String, String>) {
    map.retain(|k, v| {
        let kt = k.trim();
        !kt.is_empty()
            && k.len() <= MAX_LAST_SEEN_KEY_LEN
            && parse_positive_last_seen_msg_id(v).is_some()
    });
    while map.len() > MAX_LAST_SEEN_ENTRIES {
        map.pop_first();
    }
}

fn bounded(row: &Row) -> bool {
    matches!(row[0].as_str(), "user" | "group") && row[1..4].iter().all(|id| !id.is_empty())
        && serde_json::to_vec(row).is_ok_and(|raw| raw.len() <= MAX_ROW_BYTES)
}

impl Reactions {
    pub(crate) fn open(dir: &Path, uid: &str) -> Self {
        let digest = crate::auth::digest(uid);
        let path = dir.join(format!("reactions-{digest}.json"));
        let rows = (|| {
            let mut raw = Vec::new();
            File::open(&path).ok()?.take(MAX_BYTES + 1).read_to_end(&mut raw).ok()?;
            if raw.len() as u64 > MAX_BYTES { return None; }
            let mut rows: VecDeque<Row> = serde_json::from_slice(&raw).ok()?;
            rows.retain(|row| bounded(row) && !row[4].is_empty());
            rows.drain(..rows.len().saturating_sub(MAX_ROWS));
            Some(rows)
        })().unwrap_or_default();
        let last_seen_path = dir.join(format!("last-seen-reactions-{digest}.json"));
        let last_seen = (|| {
            let mut raw = Vec::new();
            File::open(&last_seen_path)
                .ok()?
                .take(MAX_LAST_SEEN_BYTES + 1)
                .read_to_end(&mut raw)
                .ok()?;
            if raw.len() as u64 > MAX_LAST_SEEN_BYTES {
                return None;
            }
            let mut parsed: LastSeenMap = serde_json::from_slice(&raw).ok()?;
            sanitize_last_seen_map(&mut parsed.user);
            sanitize_last_seen_map(&mut parsed.group);
            Some(parsed)
        })()
        .unwrap_or_default();
        Self {
            path: Some(path),
            rows: Mutex::new(rows),
            last_seen_path: Some(last_seen_path),
            last_seen: Mutex::new(last_seen),
        }
    }

    pub(crate) fn update(&self, entries: Vec<Row>) {
        let mut rows = self.rows.lock().unwrap();
        let mut changed = false;
        for entry in entries.into_iter().filter(bounded) {
            if let Some(index) = rows.iter().position(|row| row[..4] == entry[..4]) {
                if rows[index][4] == entry[4] { continue; }
                rows.remove(index);
                changed = true;
            }
            if !entry[4].is_empty() {
                if rows.len() == MAX_ROWS { rows.pop_front(); }
                rows.push_back(entry);
                changed = true;
            }
        }
        if changed && let Some(path) = &self.path && let Ok(raw) = serde_json::to_vec(&*rows) {
            let _ = crate::storage::write_private_atomic(path, &raw);
        }
    }

    pub(crate) fn for_thread(&self, kind: &str, thread: &str) -> Value {
        self.collect_for_threads(kind, |row_thread| row_thread == thread)
    }

    pub(crate) fn for_threads(&self, kind: &str, threads: &[String]) -> Value {
        if threads.is_empty() {
            return Value::Object(Map::new());
        }
        self.collect_for_threads(kind, |row_thread| {
            threads.iter().any(|t| {
                let trimmed = t.trim();
                !trimmed.is_empty() && trimmed == row_thread
            })
        })
    }

    fn collect_for_threads(&self, kind: &str, mut match_thread: impl FnMut(&str) -> bool) -> Value {
        let mut out = Map::new();
        for [row_kind, row_thread, message, sender, icon] in self.rows.lock().unwrap().iter() {
            if row_kind == kind && match_thread(row_thread) {
                out.entry(message.clone())
                    .or_insert_with(|| Value::Object(Map::new()))[sender] =
                    Value::String(icon.clone());
            }
        }
        Value::Object(out)
    }

    pub(crate) fn update_last_seen(&self, kind: &str, thread_id: &str, msg_id: &str) -> bool {
        if !matches!(kind, "user" | "group") {
            return false;
        }
        let tid = thread_id.trim();
        if tid.is_empty() || tid.len() > MAX_LAST_SEEN_KEY_LEN {
            return false;
        }
        let Some(new_num) = parse_positive_last_seen_msg_id(msg_id) else {
            return false;
        };
        let canonical_mid = new_num.to_string();
        let mut guard = self.last_seen.lock().unwrap();
        let target = if kind == "group" {
            &mut guard.group
        } else {
            &mut guard.user
        };
        if let Some(existing) = target.get(tid) {
            if let Some(old_num) = parse_positive_last_seen_msg_id(existing)
                && new_num <= old_num
            {
                return false;
            }
        } else if target.len() >= MAX_LAST_SEEN_ENTRIES {
            target.pop_first();
        }
        target.insert(tid.to_owned(), canonical_mid);
        if let Some(path) = &self.last_seen_path
            && let Ok(raw) = serde_json::to_vec(&*guard)
        {
            let _ = crate::storage::write_private_atomic(path, &raw);
        }
        true
    }

    pub(crate) fn last_seen_snapshot(&self, kind: &str) -> BTreeMap<String, String> {
        let guard = self.last_seen.lock().unwrap();
        match kind {
            "user" => guard.user.clone(),
            "group" => guard.group.clone(),
            _ => BTreeMap::new(),
        }
    }

    pub(crate) fn last_seen_for_aliases(&self, kind: &str, aliases: &[String]) -> Option<String> {
        let guard = self.last_seen.lock().unwrap();
        let target = match kind {
            "user" => &guard.user,
            "group" => &guard.group,
            _ => return None,
        };
        let mut best: Option<(u64, String)> = None;
        for alias in aliases {
            let trimmed = alias.trim();
            if trimmed.is_empty() {
                continue;
            }
            let Some(val) = target.get(trimmed) else {
                continue;
            };
            let Some(new_num) = parse_positive_last_seen_msg_id(val) else {
                continue;
            };
            let replace = match &best {
                None => true,
                Some((cur_num, _)) => new_num > *cur_num,
            };
            if replace {
                best = Some((new_num, new_num.to_string()));
            }
        }
        best.map(|(_, s)| s)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn storage_bounds_entries_and_literal_keys() {
        let store = Reactions::default();
        for n in 0..MAX_ROWS+1 {
            store.update(vec![["user".into(),"peer".into(),n.to_string(),"sender".into(),"heart".into()]]);
        }
        let items = store.for_thread("user","peer");
        assert_eq!(items.as_object().unwrap().len(), MAX_ROWS);
        assert!(items.get("0").is_none());
        store.update(vec![["user".into(),"peer".into(),"huge".into(),"sender".into(),"x".repeat(MAX_ROW_BYTES)]]);
        assert!(store.for_thread("user","peer").get("huge").is_none());
        store.update(vec![["user".into(),"peer|other".into(),"mid".into(),"sender".into(),"heart".into()]]);
        assert_eq!(store.for_thread("user","peer|other")["mid"]["sender"],"heart");
        assert!(store.for_thread("user","peer").get("mid").is_none());
    }

    #[test]
    fn update_processes_duplicate_or_toggled_entries_in_batch_order() {
        let store = Reactions::default();
        store.update(vec![
            ["user".into(), "p".into(), "m1".into(), "s1".into(), "heart".into()],
            ["user".into(), "p".into(), "m1".into(), "s1".into(), "".into()],
            ["user".into(), "p".into(), "m1".into(), "s1".into(), "heart".into()],
        ]);
        assert_eq!(store.for_thread("user", "p")["m1"]["s1"], "heart");
    }

    #[test]
    fn last_seen_reaction_tracks_user_and_group_monotonically_and_persists() {
        let root = crate::test_support::Fixture::new();
        let store = Reactions::open(&root.0, "100");

        assert!(store.update_last_seen("user", "201", "5001"));
        assert!(store.update_last_seen("group", "201", "6001"));
        assert!(!store.update_last_seen("user", "201", "5001"));
        assert!(!store.update_last_seen("user", "201", "4999"));
        assert!(store.update_last_seen("user", "201", "5009"));
        assert!(!store.update_last_seen("user", "202", "0"));
        assert!(!store.update_last_seen("unknown", "202", "5001"));

        let user_snap = store.last_seen_snapshot("user");
        let group_snap = store.last_seen_snapshot("group");
        assert_eq!(user_snap.get("201").map(String::as_str), Some("5009"));
        assert_eq!(group_snap.get("201").map(String::as_str), Some("6001"));
        assert!(store.last_seen_snapshot("other").is_empty());

        assert!(store.update_last_seen("user", "pc_201", "5012"));
        let aliases = vec!["201".to_owned(), "pc_201".to_owned()];
        assert_eq!(
            store.last_seen_for_aliases("user", &aliases).as_deref(),
            Some("5012")
        );
        assert_eq!(
            store.last_seen_for_aliases("group", &aliases).as_deref(),
            Some("6001")
        );
        assert!(store.last_seen_for_aliases("user", &["missing".to_owned()]).is_none());

        drop(store);
        let reopened = Reactions::open(&root.0, "100");
        assert_eq!(
            reopened.last_seen_snapshot("user").get("201").map(String::as_str),
            Some("5009")
        );
        assert_eq!(
            reopened.last_seen_snapshot("user").get("pc_201").map(String::as_str),
            Some("5012")
        );
        assert_eq!(
            reopened.last_seen_snapshot("group").get("201").map(String::as_str),
            Some("6001")
        );
    }

    #[test]
    fn last_seen_reaction_rejects_non_numeric_and_prevents_regression() {
        let root = crate::test_support::Fixture::new();
        let store = Reactions::open(&root.0, "100");

        assert!(store.update_last_seen("user", "201", "5009"));
        assert!(!store.update_last_seen("user", "201", "abc"));
        assert!(!store.update_last_seen("user", "201", "5002"));
        assert!(!store.update_last_seen("user", "201", "+5020"));
        assert!(!store.update_last_seen("user", "201", "-1"));
        assert!(!store.update_last_seen("user", "201", "0"));
        assert_eq!(
            store.last_seen_snapshot("user").get("201").map(String::as_str),
            Some("5009")
        );
        assert!(store.update_last_seen("user", "201", "5010"));
        assert_eq!(
            store.last_seen_snapshot("user").get("201").map(String::as_str),
            Some("5010")
        );
        assert_eq!(
            store
                .last_seen_for_aliases("user", &["201".to_owned()])
                .as_deref(),
            Some("5010")
        );
    }
}
