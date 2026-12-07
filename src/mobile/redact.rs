//! Redaction utilities and bounded diagnostic ring buffer for native mobile operations.

use std::{collections::VecDeque, sync::Mutex};
use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};

pub const MAX_TRACE_ENTRIES: usize = 256;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct TraceEntry {
    pub at_ms: u64,
    pub cmd: i16,
    pub sub_cmd: i8,
    pub req_bytes: usize,
    pub resp_bytes: usize,
    pub error_code: i32,
    pub elapsed_ms: u64,
    pub ok: bool,
    pub note: String,
}

/// Bounded in-memory diagnostic ring buffer capped at 256 entries.
pub struct MobileTrace {
    entries: Mutex<VecDeque<TraceEntry>>,
}

impl Default for MobileTrace {
    fn default() -> Self {
        Self::new()
    }
}

impl MobileTrace {
    pub fn new() -> Self {
        Self {
            entries: Mutex::new(VecDeque::with_capacity(MAX_TRACE_ENTRIES)),
        }
    }

    pub fn record(&self, mut entry: TraceEntry) {
        if entry.note.chars().count() > 240 {
            entry.note = entry.note.chars().take(240).collect();
        }
        let mut guard = self.entries.lock().unwrap();
        if guard.len() >= MAX_TRACE_ENTRIES {
            guard.pop_front();
        }
        guard.push_back(entry);
    }

    pub fn snapshot(&self) -> Vec<TraceEntry> {
        self.entries.lock().unwrap().iter().cloned().collect()
    }

    pub fn len(&self) -> usize {
        self.entries.lock().unwrap().len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.lock().unwrap().is_empty()
    }
}

/// Deterministically hashes an identifier (`uid`, `fid`, etc.) to `id#<8hex>` via SHA-256.
pub fn mask_id(id: i64) -> String {
    let digest = Sha256::digest(id.to_string().as_bytes());
    format!(
        "id#{:02x}{:02x}{:02x}{:02x}",
        digest[0], digest[1], digest[2], digest[3]
    )
}

/// Masks a phone number while keeping at most the last 2 digits.
pub fn mask_phone(phone: &str) -> String {
    let trimmed = phone.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let digits: String = trimmed.chars().filter(|c| c.is_ascii_digit()).collect();
    if digits.len() >= 4 {
        format!("***{}", &digits[digits.len() - 2..])
    } else {
        "***".to_owned()
    }
}

/// Masks a secret (`session_key`, `password`, `token`, `keySetValue`) using an 8-hex SHA-256 fingerprint.
pub fn mask_secret(secret: &str) -> String {
    let trimmed = secret.trim();
    if trimmed.is_empty() {
        return "none".to_owned();
    }
    let digest = Sha256::digest(trimmed.as_bytes());
    format!(
        "sha256:{:02x}{:02x}{:02x}{:02x}",
        digest[0], digest[1], digest[2], digest[3]
    )
}

/// Scrubs any secret substrings from diagnostic notes before storing or logging.
pub fn sanitize_log_note(raw: &str, secrets: &[&str]) -> String {
    let mut cleaned = raw.to_owned();
    let mut candidates: Vec<&str> = secrets
        .iter()
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .collect();
    candidates.sort_by(|a, b| b.len().cmp(&a.len()).then_with(|| a.cmp(b)));
    candidates.dedup();
    for secret in candidates {
        cleaned = cleaned.replace(secret, "[REDACTED]");
    }
    if cleaned.chars().count() > 240 {
        cleaned.chars().take(240).collect()
    } else {
        cleaned
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn masks_ids_phones_and_secrets_without_leaking() {
        let uid: i64 = 100_000_101;
        let fid: i64 = 987_654_321;
        let phone = "+84912345678";
        let token = "p-5E.100000101.a1.SUPER_SECRET_TOKEN";
        let password = "MyVerySecretPassword!";

        let m_uid = mask_id(uid);
        let m_fid = mask_id(fid);
        let m_phone = mask_phone(phone);
        let m_tok = mask_secret(token);
        let m_pwd = mask_secret(password);

        assert!(m_uid.starts_with("id#") && m_uid.len() == 11);
        assert!(!m_uid.contains("100000101"));
        assert!(!m_fid.contains("987654321"));
        assert!(!m_phone.contains("9123456"));
        assert_eq!(m_phone, "***78");
        assert!(m_tok.starts_with("sha256:") && !m_tok.contains("SUPER_SECRET"));
        assert!(m_pwd.starts_with("sha256:") && !m_pwd.contains("MyVerySecret"));

        let raw_note = format!(
            "auth failed uid=100000101 fid=987654321 phone=+84912345678 sk={token} pw={password}"
        );
        let sanitized = sanitize_log_note(
            &raw_note,
            &["100000101", "987654321", phone, token, password],
        );
        assert!(!sanitized.contains("100000101"));
        assert!(!sanitized.contains("987654321"));
        assert!(!sanitized.contains(phone));
        assert!(!sanitized.contains(token));
        assert!(!sanitized.contains("SUPER_SECRET_TOKEN"));
        assert!(!sanitized.contains(password));

        let trace = MobileTrace::new();
        for i in 0..300_usize {
            trace.record(TraceEntry {
                at_ms: i as u64,
                cmd: 1,
                sub_cmd: 5,
                req_bytes: 10,
                resp_bytes: 20,
                error_code: 0,
                elapsed_ms: 5,
                ok: true,
                note: sanitize_log_note(&format!("iter {i} {token}"), &[token]),
            });
        }
        assert_eq!(trace.len(), MAX_TRACE_ENTRIES);
        for entry in trace.snapshot() {
            assert!(!entry.note.contains(token));
        }
    }
}
