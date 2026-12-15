//! Nhật ký sức khỏe tài khoản (<data>/account_health.jsonl, quyền 0600): ghi start/login/channel_open/session_end.
use std::{
    collections::BTreeMap,
    fs::{self, OpenOptions},
    io::Write,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::storage::write_private_atomic;

pub const FILENAME: &str = "account_health.jsonl";
const LEGACY_FILENAME: &str = "health.jsonl";
pub const MAX_EVENTS: usize = 200;
pub const MAX_FILE_BYTES: u64 = 256 * 1024;

pub const REASON_LOCAL_LOGOUT: &str = "local_logout";
pub const REASON_REMOTE_REVOKED: &str = "remote_revoked";
pub const REASON_SESSION_REJECTED: &str = "session_rejected";

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Event {
    pub t: f64,
    pub kind: String,
    pub detail: String,
}

pub struct AccountHealth {
    path: PathBuf,
    started_at: f64,
    max_bytes: u64,
    events: Mutex<Vec<Event>>,
}

fn round_ms(ts: f64) -> f64 {
    (ts * 1000.0).round() / 1000.0
}

fn clean_detail(raw: &str) -> String {
    raw.chars()
        .map(|ch| match ch {
            '\r' | '\n' | '\t' => ' ',
            ch if ch.is_control() => ' ',
            ch => ch,
        })
        .take(200)
        .collect::<String>()
        .trim()
        .to_owned()
}

fn load_events(path: &Path) -> Vec<Event> {
    let Ok(raw) = fs::read_to_string(path) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let Ok(ev) = serde_json::from_str::<Event>(trimmed) else {
            continue;
        };
        if ev.t.is_finite() && !ev.kind.is_empty() {
            out.push(ev);
        }
    }
    if out.len() > MAX_EVENTS {
        out.drain(..out.len() - MAX_EVENTS);
    }
    out
}

impl AccountHealth {
    pub fn open(dir: &Path) -> Arc<Self> {
        Self::open_with_limit(dir, MAX_FILE_BYTES)
    }

    pub(crate) fn open_with_limit(dir: &Path, max_bytes: u64) -> Arc<Self> {
        let path = dir.join(FILENAME);
        let events = if path.exists() {
            load_events(&path)
        } else {
            let legacy = dir.join(LEGACY_FILENAME);
            if legacy.exists() {
                load_events(&legacy)
            } else {
                Vec::new()
            }
        };
        Arc::new(Self {
            path,
            started_at: round_ms(crate::auth::now()),
            max_bytes,
            events: Mutex::new(events),
        })
    }

    pub fn record(&self, kind: &str, detail: &str) -> Value {
        let ev = Event {
            t: round_ms(crate::auth::now()),
            kind: clean_detail(kind),
            detail: clean_detail(detail),
        };
        let mut events = self.events.lock().unwrap();
        events.push(ev.clone());
        if events.len() > MAX_EVENTS {
            let drop_count = events.len() - MAX_EVENTS;
            events.drain(..drop_count);
        }
        self.persist(&events, &ev);
        serde_json::to_value(ev).unwrap_or(Value::Null)
    }

    fn persist(&self, events: &[Event], ev: &Event) {
        if let Some(parent) = self.path.parent().filter(|p| !p.as_os_str().is_empty())
            && !parent.exists()
            && crate::storage::private_dir(parent).is_err()
        {
            return;
        }
        let too_big = fs::metadata(&self.path).is_ok_and(|m| m.len() > self.max_bytes);
        if too_big || (!self.path.exists() && events.len() > 1) {
            let mut buf = Vec::new();
            for item in events {
                if let Ok(line) = serde_json::to_vec(item) {
                    buf.extend_from_slice(&line);
                    buf.push(b'\n');
                }
            }
            let _ = write_private_atomic(&self.path, &buf);
            return;
        }
        let Ok(line) = serde_json::to_string(ev) else {
            return;
        };
        let mut opts = OpenOptions::new();
        opts.create(true).append(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        if let Ok(mut file) = opts.open(&self.path) {
            let _ = writeln!(file, "{line}");
        }
    }

    pub fn last(&self, kind: &str) -> Option<Event> {
        let events = self.events.lock().unwrap();
        events.iter().rev().find(|ev| ev.kind == kind).cloned()
    }

    pub fn summary(&self, n: usize) -> Value {
        let events = self.events.lock().unwrap();
        let keep = n.min(events.len());
        let tail = &events[events.len() - keep..];
        let mut counts: BTreeMap<String, usize> = BTreeMap::new();
        let mut last_session_end: Option<&Event> = None;
        let mut last_login: Option<&Event> = None;
        for ev in events.iter() {
            *counts.entry(ev.kind.clone()).or_insert(0) += 1;
            if ev.kind == "session_end" {
                last_session_end = Some(ev);
            } else if ev.kind == "login" {
                last_login = Some(ev);
            }
        }
        json!({
            "started_at": self.started_at,
            "events": tail,
            "counts": counts,
            "last_session_end": last_session_end,
            "session_type": "pc_web",
            "last_transport_end": events.iter().rev().find(|e|e.kind=="session_transport"),
            "last_login": last_login,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::Fixture;

    #[test]
    fn persists_private_jsonl_survives_corrupt_lines_and_compacts() {
        let root = Fixture::new();
        let log = AccountHealth::open(&root.0);
        log.record("start", "restored");
        log.record("login", "pc");
        log.record("channel_open", "sync");
        log.record("session_end", REASON_REMOTE_REVOKED);

        let file = root.0.join(FILENAME);
        assert!(file.is_file());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(fs::metadata(&file).unwrap().permissions().mode() & 0o777, 0o600);
        }

        let summary = log.summary(8);
        assert_eq!(summary["counts"]["start"], 1);
        assert_eq!(summary["counts"]["login"], 1);
        assert_eq!(summary["counts"]["channel_open"], 1);
        assert_eq!(summary["counts"]["session_end"], 1);
        assert_eq!(summary["last_session_end"]["detail"], REASON_REMOTE_REVOKED);
        assert_eq!(summary["last_login"]["detail"], "pc");

        // Nạp lại từ đĩa có dòng hỏng ở giữa.
        let mut opts = OpenOptions::new();
        opts.append(true);
        writeln!(opts.open(&file).unwrap(), "{{not-json").unwrap();
        let reopened = AccountHealth::open(&root.0);
        assert_eq!(reopened.last("session_end").unwrap().detail, REASON_REMOTE_REVOKED);
        assert_eq!(reopened.summary(8)["events"].as_array().unwrap().len(), 4);

        // Nén tệp khi vượt ngưỡng max_bytes.
        let small = AccountHealth::open_with_limit(&root.0, 200);
        for i in 0..10 {
            small.record("note", &format!("su-kien-{i}"));
        }
        assert!(fs::metadata(&file).unwrap().len() <= 1024);
        assert_eq!(small.last("note").unwrap().detail, "su-kien-9");
    }

    #[test]
    fn migrates_legacy_health_jsonl_and_flushes_all_events_on_first_record() {
        let root = Fixture::new();
        let legacy = root.0.join(LEGACY_FILENAME);
        write_private_atomic(
            &legacy,
            b"{\"t\":1.0,\"kind\":\"start\",\"detail\":\"legacy-1\"}\n{\"t\":2.0,\"kind\":\"login\",\"detail\":\"legacy-2\"}\n",
        )
        .unwrap();

        let log = AccountHealth::open(&root.0);
        log.record("channel_open", "new-3");

        let reopened = AccountHealth::open(&root.0);
        let summary = reopened.summary(10);
        assert_eq!(summary["events"].as_array().unwrap().len(), 3);
        assert_eq!(summary["counts"]["start"], 1);
        assert_eq!(summary["counts"]["login"], 1);
        assert_eq!(summary["counts"]["channel_open"], 1);
    }
}
