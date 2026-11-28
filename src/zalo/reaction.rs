use std::{collections::VecDeque, fs::File, io::Read, path::{Path, PathBuf}, sync::Mutex};

use serde_json::{Map, Value};

const MAX_ROWS: usize = 2048;
const MAX_ROW_BYTES: usize = 768;
const MAX_BYTES: u64 = (MAX_ROWS * (MAX_ROW_BYTES + 1) + 2) as u64;

// The tuple keeps literal IDs separate even if they contain delimiters.
pub(crate) type Row = [String; 5]; // type, thread, message, sender, icon

#[derive(Default)]
pub(crate) struct Reactions {
    path: Option<PathBuf>,
    rows: Mutex<VecDeque<Row>>,
}

fn bounded(row: &Row) -> bool {
    matches!(row[0].as_str(), "user" | "group") && row[1..4].iter().all(|id| !id.is_empty())
        && serde_json::to_vec(row).is_ok_and(|raw| raw.len() <= MAX_ROW_BYTES)
}

impl Reactions {
    pub(crate) fn open(dir: &Path, uid: &str) -> Self {
        let path = dir.join(format!("reactions-{}.json", crate::auth::digest(uid)));
        let rows = (|| {
            let mut raw = Vec::new();
            File::open(&path).ok()?.take(MAX_BYTES + 1).read_to_end(&mut raw).ok()?;
            if raw.len() as u64 > MAX_BYTES { return None; }
            let mut rows: VecDeque<Row> = serde_json::from_slice(&raw).ok()?;
            rows.retain(|row| bounded(row) && !row[4].is_empty());
            rows.drain(..rows.len().saturating_sub(MAX_ROWS));
            Some(rows)
        })().unwrap_or_default();
        Self { path: Some(path), rows: Mutex::new(rows) }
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
        let mut out = Map::new();
        for [row_kind, row_thread, message, sender, icon] in self.rows.lock().unwrap().iter() {
            if row_kind == kind && row_thread == thread {
                out.entry(message.clone()).or_insert_with(|| Value::Object(Map::new()))[sender] = Value::String(icon.clone());
            }
        }
        Value::Object(out)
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
}
