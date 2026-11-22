use std::{collections::VecDeque, sync::Mutex, time::Duration};

use serde_json::{Value, json};
use tokio::sync::watch;

const MAX_RESULTS: usize = 200;
const MAX_RESULT_BYTES: usize = 64 * 1024;

#[derive(Default)]
pub(crate) struct Results {
    items: Mutex<VecDeque<(String, Value)>>,
    changed: watch::Sender<()>,
}

pub(crate) fn id(value: &Value) -> String {
    let value = super::cursor::text(value);
    if value.len() > 256 || value == "0" { String::new() } else { value }
}

pub(crate) fn request_id(data: &Value, depth: u8) -> Option<String> {
    let obj = data.as_object()?;
    let direct = id(&data["req_id"]);
    if !direct.is_empty() { return Some(direct); }
    if depth == 4 { return None; }
    obj.values().find_map(|value| request_id(value, depth + 1))
}

impl Results {
    pub(crate) fn record(&self, data: &Value) -> Option<Value> {
        let req_id = id(&data["req_id"]);
        if req_id.is_empty() { return None; }
        let text = data["text"].as_str().or_else(|| data["content"].as_str()).unwrap_or("");
        let error = match &data["err"] {
            val if *val == 0 || *val == "0" || *val == false => &Value::Null,
            val => val,
        };
        let event = json!({"req_id":req_id,"text":text,"error":error});
        if serde_json::to_vec(&event).ok()?.len() > MAX_RESULT_BYTES { return None; }
        let result = json!({"text":text,"error":error,"at":crate::auth::now() as u64});
        let mut items = self.items.lock().unwrap();
        if let Some((_, old)) = items.iter_mut().find(|(key, _)| *key == req_id) {
            if old["text"] == text && old["error"] == *error { return None; }
            *old = result;
        } else {
            if items.len() == MAX_RESULTS { items.pop_front(); }
            items.push_back((req_id, result));
        }
        self.changed.send_replace(());
        Some(event)
    }

    pub(crate) fn get(&self, id: &str) -> Option<Value> {
        self.items.lock().unwrap().iter().find(|(key, _)| key == id).map(|(_, value)| value.clone())
    }

    pub(crate) async fn wait(&self, id: &str, wait: Duration) -> Option<Value> {
        let mut changed = self.changed.subscribe();
        tokio::time::timeout(wait, async {
            loop {
                if let Some(value) = self.get(id) { return Some(value); }
                changed.changed().await.ok()?;
            }
        }).await.unwrap_or(None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn bounded_results_and_waiter_receive_the_correct_request() {
        let results = std::sync::Arc::new(Results::default());
        for n in 0..MAX_RESULTS+1 { results.record(&json!({"req_id":format!("req-{n}"),"text":"fake"})); }
        assert!(results.get("req-0").is_none());
        assert!(results.record(&json!({"req_id":"large","text":"x".repeat(MAX_RESULT_BYTES)})).is_none());
        let late = results.clone();
        let sender = tokio::spawn(async move {
            tokio::task::yield_now().await;
            late.record(&json!({"req_id":"other","text":"other"}));
            late.record(&json!({"req_id":"wanted","content":"wanted","err":3}));
        });
        let result = results.wait("wanted",Duration::from_secs(1)).await.unwrap();
        assert_eq!(result["text"],"wanted");
        assert_eq!(result["error"],3);
        sender.await.unwrap();
        assert!(results.wait("missing",Duration::from_millis(1)).await.is_none());
    }
}
