//! Hàng đợi bền hẹn giờ thu hồi tin nhắn sau N giây (recall_queue.json).
use std::{
    fs,
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::sync::Mutex as AsyncMutex;

pub const MAX_AFTER_SECONDS: u64 = 24 * 3600;
pub const MAX_ATTEMPTS: u32 = 3;
pub const RETRY_GAP: f64 = 5.0;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UndoError {
    NotReady,
    Failed(String),
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RecallItem {
    pub thread_type: String,
    pub thread_id: String,
    pub msg_id: String,
    #[serde(default)]
    pub cli_msg_id: String,
    pub at: f64,
    #[serde(default)]
    pub attempts: u32,
    #[serde(skip)]
    seq: u64,
}

type ClockFn = Arc<dyn Fn() -> f64 + Send + Sync>;

pub fn parse_after(value: Option<&Value>) -> Result<u64, &'static str> {
    let Some(val) = value else {
        return Ok(0);
    };
    match val {
        Value::Null | Value::Bool(false) => return Ok(0),
        Value::String(s) if s.trim().is_empty() => return Ok(0),
        _ => {}
    }
    let seconds = match val {
        Value::Number(n) => n.as_f64(),
        Value::String(s) => s.trim().parse::<f64>().ok(),
        _ => None,
    }
    .filter(|v| v.is_finite())
    .ok_or("recall_after phai la so giay (0 = khong hen)")?;
    if !(0.0..=MAX_AFTER_SECONDS as f64).contains(&seconds) {
        return Err("recall_after phai trong 0..86400 giay");
    }
    Ok(seconds.trunc() as u64)
}

pub struct RecallQueue {
    path: PathBuf,
    clock: ClockFn,
    items: Mutex<Vec<RecallItem>>,
    next_seq: AtomicU64,
    run_lock: AsyncMutex<()>,
}

impl RecallQueue {
    pub fn open(path: PathBuf) -> Self {
        Self::open_with_clock(path, Arc::new(crate::auth::now))
    }

    pub fn open_with_clock(path: PathBuf, clock: ClockFn) -> Self {
        let next_seq = AtomicU64::new(1);
        let items = load_items(&path, &next_seq);
        Self {
            path,
            clock,
            items: Mutex::new(items),
            next_seq,
            run_lock: AsyncMutex::new(()),
        }
    }

    pub fn add(
        &self,
        thread_type: &str,
        thread_id: &str,
        msg_id: &str,
        cli_msg_id: &str,
        after_seconds: u64,
    ) -> Option<f64> {
        let tid = thread_id.trim();
        let mid = msg_id.trim();
        if after_seconds == 0 || tid.is_empty() || mid.is_empty() {
            return None;
        }
        let at = (self.clock)() + after_seconds as f64;
        let seq = self.next_seq.fetch_add(1, Ordering::Relaxed);
        let item = RecallItem {
            thread_type: if thread_type == "group" {
                "group".into()
            } else {
                "user".into()
            },
            thread_id: tid.to_owned(),
            msg_id: mid.to_owned(),
            cli_msg_id: cli_msg_id.trim().to_owned(),
            at,
            attempts: 0,
            seq,
        };
        let mut items = self.items.lock().unwrap();
        items.push(item);
        let _ = save_items(&self.path, &items);
        Some(at)
    }

    pub fn pending(&self) -> Vec<RecallItem> {
        self.items.lock().unwrap().clone()
    }

    pub async fn run_due<F, Fut>(&self, mut undo: F) -> usize
    where
        F: FnMut(RecallItem) -> Fut,
        Fut: std::future::Future<Output = Result<(), UndoError>>,
    {
        let _guard = self.run_lock.lock().await;
        let now = (self.clock)();
        let due: Vec<RecallItem> = {
            self.items
                .lock()
                .unwrap()
                .iter()
                .filter(|item| item.at <= now)
                .cloned()
                .collect()
        };
        let mut done = 0usize;
        for it in due {
            match undo(it.clone()).await {
                Ok(()) => {
                    let mut items = self.items.lock().unwrap();
                    items.retain(|entry| entry.seq != it.seq);
                    let _ = save_items(&self.path, &items);
                    done += 1;
                }
                Err(UndoError::NotReady) => continue,
                Err(UndoError::Failed(_)) => {
                    let mut items = self.items.lock().unwrap();
                    let mut removed = false;
                    if let Some(pos) = items.iter().position(|entry| entry.seq == it.seq) {
                        items[pos].attempts += 1;
                        if items[pos].attempts < MAX_ATTEMPTS {
                            items[pos].at = (self.clock)() + RETRY_GAP;
                        } else {
                            items.remove(pos);
                            removed = true;
                        }
                        let _ = save_items(&self.path, &items);
                    }
                    if removed {
                        done += 1;
                    }
                }
            }
        }
        done
    }
}

fn load_items(path: &PathBuf, next_seq: &AtomicU64) -> Vec<RecallItem> {
    let Ok(bytes) = fs::read(path) else {
        return Vec::new();
    };
    let Ok(Value::Array(raw_items)) = serde_json::from_slice::<Value>(&bytes) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for entry in raw_items {
        if !entry.is_object() {
            continue;
        }
        let msg_id = crate::zalo::cursor::text(&entry["msg_id"]).trim().to_owned();
        let thread_id = crate::zalo::cursor::text(&entry["thread_id"]).trim().to_owned();
        if msg_id.is_empty() || thread_id.is_empty() {
            continue;
        }
        let thread_type = match entry["thread_type"].as_str().unwrap_or("user") {
            "group" => "group".to_owned(),
            _ => "user".to_owned(),
        };
        let cli_msg_id = crate::zalo::cursor::text(&entry["cli_msg_id"]).trim().to_owned();
        let at = entry["at"].as_f64().filter(|v| v.is_finite()).unwrap_or(0.0);
        let attempts = entry["attempts"].as_u64().unwrap_or(0).min(u32::MAX as u64) as u32;
        out.push(RecallItem {
            thread_type,
            thread_id,
            msg_id,
            cli_msg_id,
            at,
            attempts,
            seq: next_seq.fetch_add(1, Ordering::Relaxed),
        });
    }
    out
}

fn save_items(path: &PathBuf, items: &[RecallItem]) -> std::io::Result<()> {
    let bytes = serde_json::to_vec(&json!(items)).map_err(std::io::Error::other)?;
    crate::storage::write_private_atomic(path, &bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::Fixture;
    use std::sync::atomic::AtomicUsize;

    #[test]
    fn parse_after_validates_bounds_and_false_empty() {
        assert_eq!(parse_after(None), Ok(0));
        assert_eq!(parse_after(Some(&Value::Null)), Ok(0));
        assert_eq!(parse_after(Some(&json!(false))), Ok(0));
        assert_eq!(parse_after(Some(&json!(""))), Ok(0));
        assert_eq!(parse_after(Some(&json!("0"))), Ok(0));
        assert_eq!(parse_after(Some(&json!(" 15.9 "))), Ok(15));
        assert_eq!(parse_after(Some(&json!(86400))), Ok(86400));
        for bad in [json!(-1), json!(86401), json!("abc"), json!(true), json!({})] {
            assert!(parse_after(Some(&bad)).is_err(), "{bad}");
        }
    }

    #[tokio::test]
    async fn fake_clock_not_ready_retries_and_restart_persistence() {
        let root = Fixture::new();
        let qpath = root.0.join("recall_queue.json");
        let now = Arc::new(Mutex::new(1000.0f64));
        let clock: ClockFn = {
            let now = now.clone();
            Arc::new(move || *now.lock().unwrap())
        };

        let queue = RecallQueue::open_with_clock(qpath.clone(), clock.clone());
        assert!(queue.add("user", "fake-peer", "msg-1", "101", 0).is_none());
        let at = queue.add("user", "fake-peer", "msg-1", "101", 10).unwrap();
        assert_eq!(at, 1010.0);

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(fs::metadata(&qpath).unwrap().permissions().mode() & 0o777, 0o600);
        }

        // Before due
        *now.lock().unwrap() = 1009.9;
        let seen = Arc::new(AtomicUsize::new(0));
        assert_eq!(
            queue
                .run_due(|_| {
                    seen.fetch_add(1, Ordering::Relaxed);
                    async { Ok(()) }
                })
                .await,
            0
        );
        assert_eq!(seen.load(Ordering::Relaxed), 0);

        // NotReady does not burn attempts
        *now.lock().unwrap() = 1010.0;
        assert_eq!(
            queue
                .run_due(|_| async { Err(UndoError::NotReady) })
                .await,
            0
        );
        assert_eq!(queue.pending()[0].attempts, 0);

        // First real failure schedules +5s retry
        assert_eq!(
            queue
                .run_due(|_| async { Err(UndoError::Failed("upstream_502".into())) })
                .await,
            0
        );
        assert_eq!(queue.pending()[0].attempts, 1);
        assert_eq!(queue.pending()[0].at, 1015.0);

        // Restart preserves queue & attempts
        drop(queue);
        let restarted = RecallQueue::open_with_clock(qpath.clone(), clock.clone());
        assert_eq!(restarted.pending().len(), 1);
        assert_eq!(restarted.pending()[0].attempts, 1);
        *now.lock().unwrap() = 1014.9;
        assert_eq!(restarted.run_due(|_| async { Ok(()) }).await, 0);

        *now.lock().unwrap() = 1015.0;
        assert_eq!(restarted.run_due(|_| async { Ok(()) }).await, 1);
        assert!(restarted.pending().is_empty());

        // 3 failures drop the entry
        restarted.add("group", "fake-grp", "msg-2", "102", 5).unwrap();
        for ts in [1020.0, 1025.0] {
            *now.lock().unwrap() = ts;
            assert_eq!(
                restarted
                    .run_due(|_| async { Err(UndoError::Failed("err".into())) })
                    .await,
                0
            );
        }
        *now.lock().unwrap() = 1030.0;
        assert_eq!(
            restarted
                .run_due(|_| async { Err(UndoError::Failed("err".into())) })
                .await,
            1
        );
        assert!(restarted.pending().is_empty());
    }

    #[tokio::test]
    async fn failure_schedules_retry_relative_to_clock_after_undo_finishes() {
        let root = Fixture::new();
        let qpath = root.0.join("recall_queue.json");
        let now = Arc::new(Mutex::new(990.0f64));
        let clock: ClockFn = {
            let now = now.clone();
            Arc::new(move || *now.lock().unwrap())
        };
        let queue = RecallQueue::open_with_clock(qpath, clock);
        queue.add("user", "fake-peer", "msg-1", "101", 10).unwrap();
        *now.lock().unwrap() = 1000.0;
        let done = queue
            .run_due(|_| {
                let now = now.clone();
                async move {
                    *now.lock().unwrap() += 20.0;
                    Err(UndoError::Failed("slow".into()))
                }
            })
            .await;
        assert_eq!(done, 0);
        assert_eq!(queue.pending()[0].at, 1020.0 + RETRY_GAP);
    }
}
