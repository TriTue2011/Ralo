use std::{collections::VecDeque, sync::{Arc, Mutex, Weak}};
use serde_json::{Value, json};
use tokio::sync::Notify;

#[derive(Default)]
pub struct EventHub { subscribers: Mutex<Vec<Weak<Queue>>> }
struct Queue {
    account: Option<String>,
    items: Mutex<VecDeque<Value>>,
    ready: Notify,
}
pub struct Subscription(Arc<Queue>);

impl EventHub {
    pub fn subscribe(&self, account: Option<String>) -> Option<Subscription> {
        let mut subs = self.subscribers.lock().unwrap(); subs.retain(|sub| sub.strong_count() > 0);
        if subs.len() >= 50 { return None; }
        let queue = Arc::new(Queue { account, items: Mutex::new(VecDeque::new()), ready: Notify::new() });
        subs.push(Arc::downgrade(&queue)); Some(Subscription(queue))
    }
    pub fn publish_for(&self, account: &str, mut event: Value) {
        event["account"] = json!(account);
        let mut subs = self.subscribers.lock().unwrap();
        subs.retain(|sub| {
            let Some(sub) = sub.upgrade() else { return false; };
            if sub.account.as_deref().is_some_and(|uid| uid != account) { return true; }
            let mut items = sub.items.lock().unwrap(); if items.len() >= 200 { items.pop_front(); }
            items.push_back(event.clone()); sub.ready.notify_one(); true
        });
    }
}

impl Subscription {
    pub async fn next(&self) -> Value {
        loop {
            let notified = self.0.ready.notified();
            if let Some(event) = self.0.items.lock().unwrap().pop_front() { return event; }
            notified.await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn bounded_subscribers_drop_oldest_without_blocking_publisher() {
        let hub = EventHub::default(); let mut subs = Vec::new();
        subs.push(hub.subscribe(Some("one".into())).unwrap());
        for _ in 1..50 { subs.push(hub.subscribe(None).unwrap()); }
        assert!(hub.subscribe(None).is_none());
        hub.publish_for("one", json!({"n":0}));
        for n in 1..=201 { hub.publish_for("two", json!({"n":n})); }
        assert_eq!(subs[0].next().await, json!({"n":0,"account":"one"}));
        assert_eq!(subs[1].next().await, json!({"n":2,"account":"two"}));
        subs.pop();
        assert!(hub.subscribe(None).is_some());
    }
}
