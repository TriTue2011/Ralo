//! Call state and the M4b media boundary. No network transport lives here.
use std::sync::Mutex;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

pub mod media;
pub(crate) mod browser_cam;
pub(crate) mod account_media;
pub mod service;
pub mod answer_mode;
pub mod relay;
pub mod devices;
pub mod trace;
pub use media::{CallRole, MediaError, MediaEvent, MediaOptions, MediaTransport, RelayEndpoint, RelayInfo, VideoSourceInfo};


pub const MAX_RECORDS: usize = 50;
pub const RING_TIMEOUT_SECONDS: u64 = 30;
pub const MAX_CALL_ID: u32 = u32::MAX;

pub const LIVE_STATUSES: [&str; 3] = ["sent", "answered", "incoming"];

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
pub struct CallEntry {
    pub call_id: String,
    pub peer: String,
    pub thread_id: String,
    #[serde(rename = "type")]
    pub call_type: String,
    pub direction: String,
    pub status: String,
    pub started_at: f64,
    pub ended_at: Option<f64>,
    pub detail: String,
    pub request_sent: Option<bool>,
    pub request_detail: String,
    pub answered_at: Option<f64>,
    pub answer_source: String,
    pub diag: Value,
    #[serde(default,skip_serializing_if="String::is_empty")]
    pub error_kind: String,
}

impl CallEntry {
    fn new(call_id: u32, peer: &str, thread_id: &str, call_type: &str, direction: &str, status: &str, now: f64) -> Self {
        Self {
            call_id: call_id.to_string(), peer: peer.into(), thread_id: thread_id.into(),
            call_type: call_type.into(), direction: direction.into(), status: status.into(),
            started_at: now, ended_at: None, detail: String::new(), request_sent: None,
            request_detail: String::new(), answered_at: None, answer_source: String::new(), diag: json!({}), error_kind:String::new(),
        }
    }
    fn live(&self) -> bool { LIVE_STATUSES.contains(&self.status.as_str()) }
}

#[derive(Default)]
struct State { calls: Vec<CallEntry> }

/// Thread-safe in-memory call monitor, matching the Python `CallLog` snapshot.
#[derive(Default)]
pub struct CallStore { state: Mutex<State> }

impl CallStore {
    pub fn snapshot(&self) -> Value {
        let state = self.state.lock().unwrap();
        let calls: Vec<_> = state.calls.iter().rev().map(|entry| serde_json::to_value(entry).unwrap()).collect();
        let active = pick_active(&state.calls).map(|entry| serde_json::to_value(entry).unwrap());
        json!({"calls":calls,"active":active})
    }

    pub fn find(&self, call_id: u32) -> Option<CallEntry> {
        self.state.lock().unwrap().calls.iter().rev().find(|entry| entry.call_id == call_id.to_string()).cloned()
    }

    pub fn has_call(&self, call_id: u32) -> bool { self.find(call_id).is_some() }

    pub fn active(&self)->Option<CallEntry> {
        let state = self.state.lock().unwrap();
        pick_active(&state.calls).cloned()
    }

    pub fn busy(&self,call_id:u32,peer:&str,thread_id:&str,call_type:&str,now:f64)->Option<CallEntry> {
        let mut state=self.state.lock().unwrap();if state.calls.iter().any(|entry|entry.call_id==call_id.to_string()){return None;}
        let mut entry=CallEntry::new(call_id,peer,thread_id,call_type,"in","ended",now);
        entry.ended_at=Some(now);entry.detail="busy_rejected".into();push(&mut state.calls,entry.clone());Some(entry)
    }

    pub fn error_kind(&self,call_id:u32,kind:&str) {
        if let Some(entry)=self.state.lock().unwrap().calls.iter_mut().rev().find(|entry|entry.call_id==call_id.to_string()) {entry.error_kind=kind.into();}
    }

    pub fn incoming(&self, call_id: u32, peer: &str, thread_id: &str, call_type: &str, now: f64) -> Option<CallEntry> {
        let mut state = self.state.lock().unwrap();
        if state.calls.iter().any(|entry| entry.call_id == call_id.to_string()) { return None; }
        let _ = supersede(&mut state.calls, now);
        let entry = CallEntry::new(call_id, peer, thread_id, call_type, "in", "incoming", now);
        push(&mut state.calls, entry.clone()); Some(entry)
    }

    pub(crate) fn incoming_taking_superseded(&self, call_id: u32, peer: &str, thread_id: &str, call_type: &str, now: f64) -> (Option<CallEntry>, Vec<CallEntry>) {
        let mut state = self.state.lock().unwrap();
        if state.calls.iter().any(|entry| entry.call_id == call_id.to_string()) { return (None, Vec::new()); }
        let superseded = supersede(&mut state.calls, now);
        let entry = CallEntry::new(call_id, peer, thread_id, call_type, "in", "incoming", now);
        push(&mut state.calls, entry.clone()); (Some(entry), superseded)
    }

    pub fn group_incoming(&self,call_id:u32,peer:&str,thread_id:&str,now:f64)->Option<CallEntry> {
        let mut state=self.state.lock().unwrap();if state.calls.iter().any(|entry|entry.call_id==call_id.to_string()){return None;}
        let entry=CallEntry::new(call_id,peer,thread_id,"group","in","incoming",now);push(&mut state.calls,entry.clone());Some(entry)
    }

    pub fn web_incoming(&self, call_id: u32, peer: &str, thread_id: &str, call_type: &str, detail: &str, now: f64) -> Option<CallEntry> {
        let mut state = self.state.lock().unwrap();
        if state.calls.iter().any(|entry| entry.call_id == call_id.to_string()) { return None; }
        let mut entry = CallEntry::new(call_id, peer, thread_id, call_type, "in", "ended", now);
        entry.ended_at = Some(now);
        entry.detail = detail.into();
        entry.diag = json!({"web_only": true});
        push(&mut state.calls, entry.clone());
        Some(entry)
    }

    pub fn outgoing(&self, call_id: u32, peer: &str, thread_id: &str, call_type: &str, now: f64) -> CallEntry {
        let mut state = self.state.lock().unwrap();
        let _ = supersede(&mut state.calls, now);
        let entry = CallEntry::new(call_id, peer, thread_id, call_type, "out", "sent", now);
        push(&mut state.calls, entry.clone()); entry
    }

    pub(crate) fn outgoing_taking_superseded(&self, call_id: u32, peer: &str, thread_id: &str, call_type: &str, now: f64) -> (CallEntry, Vec<CallEntry>) {
        let mut state = self.state.lock().unwrap();
        let superseded = supersede(&mut state.calls, now);
        let entry = CallEntry::new(call_id, peer, thread_id, call_type, "out", "sent", now);
        push(&mut state.calls, entry.clone()); (entry, superseded)
    }

    pub fn error(&self, call_id: u32, peer: &str, thread_id: &str, call_type: &str, detail: &str, now: f64) -> CallEntry {
        let mut entry = CallEntry::new(call_id, peer, thread_id, call_type, "out", "error", now);
        entry.ended_at = Some(now); entry.detail = detail.into();
        let mut state = self.state.lock().unwrap(); push(&mut state.calls, entry.clone()); entry
    }

    pub fn answered(&self, call_id: u32, source: &str, now: f64) -> Option<CallEntry> {
        self.transition_answered(call_id,source,now).map(|(entry,_)|entry)
    }

    pub fn transition_answered(&self,call_id:u32,source:&str,now:f64)->Option<(CallEntry,bool)> {
        let mut state = self.state.lock().unwrap();
        let entry = state.calls.iter_mut().rev().find(|entry| entry.call_id == call_id.to_string())?;
        if entry.status == "answered" { return Some((entry.clone(),false)); }
        if !matches!(entry.status.as_str(), "sent" | "incoming") { return None; }
        entry.status = "answered".into(); entry.answered_at = Some(now); entry.answer_source = source.into();
        Some((entry.clone(),true))
    }

    pub fn request_result(&self, call_id: u32, sent: bool, detail: &str) -> Option<CallEntry> {
        let mut state = self.state.lock().unwrap();
        let entry = state.calls.iter_mut().rev().find(|entry| entry.call_id == call_id.to_string() && entry.status == "sent")?;
        entry.request_sent = Some(sent); entry.request_detail = detail.into(); Some(entry.clone())
    }

    pub fn diagnostic(&self, call_id: u32, diagnostic: Value) -> Option<CallEntry> {
        let mut state = self.state.lock().unwrap();
        let entry = state.calls.iter_mut().rev().find(|entry| entry.call_id == call_id.to_string() && entry.live())?;
        if let (Some(current), Some(incoming)) = (entry.diag.as_object_mut(), diagnostic.as_object()) {
            current.extend(incoming.clone());
        }
        Some(entry.clone())
    }

    pub fn set_call_type(&self, call_id: u32, call_type: &str) -> Option<CallEntry> {
        let mut state = self.state.lock().unwrap();
        let entry = state.calls.iter_mut().rev().find(|entry| entry.call_id == call_id.to_string() && entry.live())?;
        entry.call_type = call_type.into();
        Some(entry.clone())
    }

    pub fn end(&self, call_id: u32, reason: &str, now: f64) -> Option<CallEntry> {
        let mut state = self.state.lock().unwrap();
        let entry = state.calls.iter_mut().rev().find(|entry| entry.call_id == call_id.to_string() && entry.live())?;
        entry.status = "ended".into(); entry.ended_at = Some(now); entry.detail = reason.into(); Some(entry.clone())
    }

    pub fn end_active(&self, reason: &str, now: f64) -> Option<CallEntry> {
        let mut state = self.state.lock().unwrap();
        let entry = state.calls.iter_mut().rev().find(|entry| entry.live())?;
        entry.status = "ended".into(); entry.ended_at = Some(now); entry.detail = reason.into(); Some(entry.clone())
    }
}

fn pick_active(calls: &[CallEntry]) -> Option<&CallEntry> {
    calls.iter().rev().find(|entry| entry.live() && entry.call_type != "group")
        .or_else(|| calls.iter().rev().find(|entry| entry.live()))
}

fn supersede(calls: &mut [CallEntry], now: f64) -> Vec<CallEntry> {
    let mut superseded = Vec::new();
    for call in calls.iter_mut().filter(|call| call.live()) {
        call.status = "ended".into();
        call.ended_at = Some(now);
        call.detail = "superseded_by_new_call".into();
        superseded.push(call.clone());
    }
    superseded
}

fn push(calls: &mut Vec<CallEntry>, entry: CallEntry) {
    calls.push(entry);
    if calls.len() > MAX_RECORDS { calls.drain(..calls.len() - MAX_RECORDS); }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn snapshots_are_newest_first_and_only_one_call_is_live() {
        let calls = CallStore::default();
        calls.incoming(11, "peer-a", "thread-a", "user", 1.0).unwrap();
        let outgoing = calls.outgoing(12, "peer-b", "thread-b", "user", 2.0);
        assert_eq!(calls.find(11).unwrap().detail, "superseded_by_new_call");
        assert_eq!(outgoing.status, "sent");
        assert_eq!(calls.snapshot()["calls"][0]["call_id"], "12");
        assert_eq!(calls.snapshot()["active"]["call_id"], "12");
        assert_eq!(calls.answered(12, "sync", 3.0).unwrap().status, "answered");
        assert_eq!(calls.answered(12, "again", 4.0).unwrap().answer_source, "sync");
        assert_eq!(calls.end(12, "peer_ended", 5.0).unwrap().detail, "peer_ended");
        assert!(calls.end(12, "twice", 6.0).is_none());
        assert!(calls.snapshot()["active"].is_null());
    }

    #[test]
    fn incoming_duplicates_are_ignored_and_history_is_bounded() {
        let calls = CallStore::default();
        assert!(calls.incoming(7, "peer", "thread", "user", 1.0).is_some());
        assert!(calls.incoming(7, "peer", "thread", "user", 2.0).is_none());
        for id in 8..=MAX_RECORDS as u32 + 8 { calls.outgoing(id, "peer", "thread", "user", id as f64); }
        assert_eq!(calls.snapshot()["calls"].as_array().unwrap().len(), MAX_RECORDS);
        assert!(calls.find(7).is_none());
    }

    #[test]
    fn group_incoming_does_not_hijack_active_one_to_one_call_and_supersede_returns_ended_entries() {
        let calls = CallStore::default();
        calls.incoming(100, "peer-1", "thread-1", "user", 1.0).unwrap();
        calls.group_incoming(101, "group-peer", "group-1", 2.0).unwrap();
        assert_eq!(calls.active().unwrap().call_id, "100");
        assert_eq!(calls.snapshot()["active"]["call_id"], "100");

        let (inc, sup_inc) = calls.incoming_taking_superseded(102, "peer-2", "thread-2", "user", 3.0);
        assert_eq!(inc.unwrap().call_id, "102");
        let sup_inc_ids: Vec<&str> = sup_inc.iter().map(|e| e.call_id.as_str()).collect();
        assert_eq!(sup_inc_ids, vec!["100", "101"]);
        for entry in &sup_inc {
            assert_eq!(entry.status, "ended");
            assert_eq!(entry.ended_at, Some(3.0));
            assert_eq!(entry.detail, "superseded_by_new_call");
        }

        calls.group_incoming(103, "group-peer-2", "group-2", 4.0).unwrap();
        assert_eq!(calls.active().unwrap().call_id, "102");
        assert_eq!(calls.snapshot()["active"]["call_id"], "102");

        let (out, sup_out) = calls.outgoing_taking_superseded(104, "peer-3", "thread-3", "user", 5.0);
        assert_eq!(out.call_id, "104");
        assert_eq!(out.status, "sent");
        let sup_out_ids: Vec<&str> = sup_out.iter().map(|e| e.call_id.as_str()).collect();
        assert_eq!(sup_out_ids, vec!["102", "103"]);
        for entry in &sup_out {
            assert_eq!(entry.status, "ended");
            assert_eq!(entry.ended_at, Some(5.0));
            assert_eq!(entry.detail, "superseded_by_new_call");
        }

        assert_eq!(calls.end(104, "user_end", 6.0).unwrap().status, "ended");
        calls.group_incoming(105, "group-peer-3", "group-3", 7.0).unwrap();
        assert_eq!(calls.active().unwrap().call_id, "105");
        assert_eq!(calls.snapshot()["active"]["call_id"], "105");
    }

}
mod wire;
mod srtp;
pub mod udp;
pub(crate) mod source;
mod echo;
mod p2p;
mod twcc;
pub mod audio;
mod h264;
pub mod video;
