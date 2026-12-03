use std::{
    collections::VecDeque,
    fs::{self, OpenOptions},
    io::{self, Write},
    net::IpAddr,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, atomic::{AtomicU64, Ordering}},
    time::Duration,
};
use reqwest::{Client, Url, dns::{Name, Resolve, Resolving}};
use serde_json::{Value, json};
use tokio::sync::mpsc;
use crate::storage::write_private_atomic;

pub const KINDS: [&str; 4] = ["message", "group_event", "reaction", "call"];
const MAX_LAST_DELIVERIES: usize = 20;
const QUEUE_CAPACITY: usize = 200;
const ERROR_LOG_FILENAME: &str = "webhook_errors.jsonl";
const MAX_ERROR_LOG_LINES: usize = 200;
const MAX_ERROR_LOG_BYTES: u64 = 256 * 1024;

fn allowed_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => !ip.is_link_local() && !ip.is_unspecified() && !ip.is_multicast()
            && ip.octets()[0] != 0 && ip.octets()[0] < 224 && ip.octets() != [100, 100, 100, 200],
        IpAddr::V6(ip) => {
            if let Some(mapped) = ip.to_ipv4_mapped() { return allowed_ip(mapped.into()); }
            !ip.is_unspecified() && !ip.is_multicast() && ip.segments()[0] & 0xffc0 != 0xfe80
                && ip != "fd00:ec2::254".parse::<std::net::Ipv6Addr>().unwrap()
        }
    }
}

pub fn validate_url(raw: &str) -> Result<Url, &'static str> {
    if raw.len() > 2048 { return Err("webhook_url_qua_dai"); }
    let url = Url::parse(raw).map_err(|_| "webhook_url_khong_hop_le")?;
    if !matches!(url.scheme(), "http" | "https") || !url.username().is_empty() || url.password().is_some() || url.host_str().is_none() {
        return Err("webhook_url_khong_hop_le");
    }
    let host = url.host_str().unwrap().trim_matches(['[', ']']);
    if matches!(host.trim_end_matches('.'), "metadata.google.internal" | "metadata" | "instance-data") {
        return Err("webhook_dich_bi_chan");
    }
    if let Ok(ip) = host.parse::<IpAddr>() {
        if !allowed_ip(ip) { return Err("webhook_dich_bi_chan"); }
    }
    Ok(url)
}

/// Chỉ giữ scheme://host[:port]/path với query/fragment/userinfo bị lược bỏ và
/// phân đoạn token/webhook ID được che thành `…abcd` để không bao giờ lộ bí mật vào log.
pub fn redact_url(raw: &str) -> String {
    let Ok(url) = Url::parse(raw) else {
        return "<url_khong_hop_le>".into();
    };
    let Some(host) = url.host_str() else {
        return "<url_khong_hop_le>".into();
    };
    let mut out = format!("{}://{}", url.scheme(), host);
    if let Some(port) = url.port() {
        out.push(':');
        out.push_str(&port.to_string());
    }
    let segments: Vec<&str> = url.path().split('/').filter(|s| !s.is_empty()).collect();
    if segments.is_empty() {
        out.push('/');
        return out;
    }
    let mut prev_is_hook = false;
    for seg in segments {
        out.push('/');
        let char_count = seg.chars().count();
        if prev_is_hook || char_count >= 16 {
            if char_count > 4 {
                let tail: String = seg.chars().skip(char_count - 4).collect();
                out.push('…');
                out.push_str(&tail);
            } else {
                out.push('…');
            }
        } else {
            out.push_str(seg);
        }
        prev_is_hook = matches!(seg.to_ascii_lowercase().as_str(), "webhook" | "webhooks" | "hooks");
    }
    out
}

struct WebhookDns;
impl Resolve for WebhookDns {
    fn resolve(&self, name: Name) -> Resolving {
        Box::pin(async move {
            let addresses: Vec<_> = tokio::net::lookup_host((name.as_str(), 0)).await?.filter(|a| allowed_ip(a.ip())).collect();
            if addresses.is_empty() { return Err(io::Error::other("webhook_dich_bi_chan").into()); }
            Ok(Box::new(addresses.into_iter()) as reqwest::dns::Addrs)
        })
    }
}

pub fn normalize(raw: &Value) -> Result<Value, &'static str> {
    if !raw.is_object() { return Err("cau_hinh_webhook_phai_la_object"); }
    let mut out = json!({});
    for kind in KINDS {
        let url_key = format!("{kind}_webhook_url");
        let enabled_key = format!("{kind}_enabled");
        let url = match raw.get(&url_key) {
            None | Some(Value::Null) => "",
            Some(Value::String(s)) => s.trim(),
            _ => return Err("webhook_url_phai_la_chuoi"),
        };
        if !url.is_empty() { validate_url(url)?; }
        out[&url_key] = json!(url);
        out[&enabled_key] = json!(raw.get(&enabled_key).and_then(Value::as_bool).unwrap_or(true));
    }
    Ok(out)
}

pub struct Webhooks {
    path: PathBuf,
    error_log_path: PathBuf,
    config: Mutex<Value>,
    client: Client,
    /// Mỗi loại sự kiện (thứ tự như `KINDS`) một hàng đợi + một worker riêng: một đích treo chỉ làm chậm đúng loại của nó.
    senders: Vec<mpsc::Sender<Value>>,
    /// Số sự kiện bị bỏ vì đầy hàng đợi, theo từng loại (`dropped` là tổng, health đọc ở receive.rs/zalo_login.rs).
    dropped_by_kind: [AtomicU64; KINDS.len()],
    last: Mutex<VecDeque<Value>>,
    error_log_lock: Mutex<()>,
    pub dropped: AtomicU64,
    pub delivered: AtomicU64,
    pub failed: AtomicU64,
}

impl Webhooks {
    pub fn open(dir: &Path, seed: &Value) -> Arc<Self> {
        let path = dir.join("webhooks.json");
        let error_log_path = dir.join(ERROR_LOG_FILENAME);
        let config = fs::read(&path).ok().and_then(|raw| serde_json::from_slice(&raw).ok()).and_then(|v| normalize(&v).ok())
            .unwrap_or_else(|| normalize(seed).unwrap_or_else(|_| normalize(&json!({})).unwrap()));
        // Seed chỉ khi chưa có tệp; không ghi đè cấu hình hỏng hoặc cấu hình admin.
        if !path.exists() && config.as_object().unwrap().values().any(|v| v.as_str().is_some_and(|s| !s.is_empty())) {
            let _ = write_private_atomic(&path, &serde_json::to_vec_pretty(&config).unwrap());
        }
        let client = Client::builder().no_proxy().redirect(reqwest::redirect::Policy::none()).retry(reqwest::retry::never())
            .dns_resolver(Arc::new(WebhookDns)).timeout(Duration::from_secs(5)).build().expect("HTTP webhook client");
        let (senders, receivers): (Vec<_>, Vec<_>) = KINDS.iter().map(|_| mpsc::channel::<Value>(QUEUE_CAPACITY)).unzip();
        let hooks = Arc::new(Self {
            path,
            error_log_path,
            config: Mutex::new(config),
            client,
            senders,
            dropped_by_kind: std::array::from_fn(|_| AtomicU64::new(0)),
            last: Mutex::new(VecDeque::with_capacity(MAX_LAST_DELIVERIES)),
            error_log_lock: Mutex::new(()),
            dropped: AtomicU64::new(0),
            delivered: AtomicU64::new(0),
            failed: AtomicU64::new(0),
        });
        for (kind, mut receiver) in KINDS.iter().copied().zip(receivers) {
            let weak = Arc::downgrade(&hooks);
            tokio::spawn(async move {
                while let Some(payload) = receiver.recv().await {
                    let Some(hooks) = weak.upgrade() else { return; };
                    // Worker tách khỏi ingress; hàng đợi có trần và retry tối đa 3 lần.
                    let res = hooks.send(kind, &payload, 3).await;
                    if res["ok"] == true {
                        hooks.delivered.fetch_add(1, Ordering::Relaxed);
                    } else if !matches!(res["reason"].as_str(), Some("disabled" | "no_url")) {
                        hooks.failed.fetch_add(1, Ordering::Relaxed);
                    }
                }
            });
        }
        hooks
    }

    pub fn has_any_url(config: &Value) -> bool {
        KINDS.iter().any(|kind| config[format!("{kind}_webhook_url")].as_str().is_some_and(|s| !s.trim().is_empty()))
    }

    pub fn test_payload(kind: &str, uid: &str) -> Value {
        let now = crate::auth::now();
        let mut payload = json!({
            "event": kind,
            "type": format!("{kind}.test"),
            "account_id": uid,
            "account": uid,
            "sent_at": now as u64,
            "test": true,
            "message": "Gui thu webhook tu Zalo PC"
        });
        if kind == "call" {
            payload["status"] = json!("sent");
            payload["call_id"] = json!("0");
            payload["thread_id"] = json!("0");
            payload["peer"] = json!("Kiểm tra kết nối");
            payload["call_type"] = json!("user");
            payload["started_at"] = json!(now);
            payload["ended_at"] = Value::Null;
            payload["contact_status"] = json!("friend");
        } else if kind == "message" {
            payload["thread_id"] = json!("0");
            payload["thread_type"] = json!(0);
            payload["sender_id"] = json!("0");
            payload["message_id"] = json!("");
            payload["sender_name"] = json!("Kiểm tra kết nối");
            payload["content"] = json!("Gui thu webhook tu Zalo PC");
            payload["is_self"] = json!(false);
            payload["is_stranger"] = json!(false);
            payload["contact_status"] = json!("friend");
            payload["kind"] = json!("text");
        } else if kind == "group_event" {
            payload["thread_id"] = json!("");
            payload["group_event"] = json!({});
        } else if kind == "reaction" {
            payload["thread_id"] = json!("");
            payload["thread_type"] = json!(0);
            payload["message_id"] = json!("");
            payload["sender_id"] = json!("");
            payload["icon"] = json!("like");
        }
        payload
    }

    pub fn config(&self) -> Value { self.config.lock().unwrap().clone() }

    pub fn save(&self, value: &Value) -> Result<Value, &'static str> {
        let value = normalize(value)?;
        let mut config = self.config.lock().unwrap();
        write_private_atomic(&self.path, &serde_json::to_vec_pretty(&value).unwrap()).map_err(|_| "khong_luu_duoc_webhook")?;
        *config = value.clone();
        Ok(value)
    }

    pub fn inherit_if_empty(&self, source: &Value) -> bool {
        let Ok(value) = normalize(source) else { return false; };
        if !Self::has_any_url(&value) { return false; }
        let mut config = self.config.lock().unwrap();
        if Self::has_any_url(&config) { return false; }
        if write_private_atomic(&self.path, &serde_json::to_vec_pretty(&value).unwrap()).is_err() {
            return false;
        }
        *config = value;
        true
    }

    pub fn last_deliveries(&self) -> Vec<Value> {
        self.last.lock().unwrap().iter().rev().cloned().collect()
    }

    pub fn enqueue(&self, kind: &str, payload: Value) {
        if !KINDS.contains(&kind) {
            return;
        }
        let enabled_and_configured = {
            let config = self.config.lock().unwrap();
            config[format!("{kind}_enabled")] != false
                && config[format!("{kind}_webhook_url")].as_str().is_some_and(|s| !s.is_empty())
        };
        if !enabled_and_configured {
            return;
        }
        let Some(index) = KINDS.iter().position(|k| *k == kind) else { return; };
        let type_name = payload["type"].as_str().unwrap_or(kind).to_owned();
        if self.senders[index].try_send(payload).is_err() {
            self.dropped.fetch_add(1, Ordering::Relaxed);
            let dropped = self.dropped_by_kind[index].fetch_add(1, Ordering::Relaxed) + 1;
            // Không bỏ im lặng: ghi dấu lần đầu rồi cứ mỗi 50 lần (tránh ngập nhật ký khi đích chết lâu).
            if dropped == 1 || dropped % 50 == 0 {
                let note = format!("hang_doi_day_da_bo_{dropped}_su_kien");
                self.record_delivery(kind, &type_name, "", None, &note, "queue_full", 0, false);
            }
        }
    }

    /// Số sự kiện đã bị bỏ vì đầy hàng đợi của một loại (0 nếu loại không hợp lệ).
    pub fn dropped_of(&self, kind: &str) -> u64 {
        KINDS.iter().position(|k| *k == kind).map_or(0, |i| self.dropped_by_kind[i].load(Ordering::Relaxed))
    }

    fn record_delivery(
        &self,
        kind: &str,
        type_name: &str,
        dest_redacted: &str,
        status: Option<u16>,
        error: &str,
        reason: &str,
        attempts: usize,
        ok: bool,
    ) {
        let entry = json!({
            "kind": kind,
            "type": type_name,
            "dest": dest_redacted,
            "status": status,
            "error": error,
            "reason": reason,
            "attempts": attempts,
            "ok": ok,
            "at": crate::auth::now() as u64,
        });
        {
            let mut last = self.last.lock().unwrap();
            if last.len() >= MAX_LAST_DELIVERIES {
                last.pop_front();
            }
            last.push_back(entry.clone());
        }
        if !ok && !matches!(reason, "disabled" | "no_url") {
            eprintln!(
                "[webhook] kind={kind} type={type_name} dest={dest_redacted} status={} reason={reason} attempts={attempts}",
                status.map_or_else(|| "none".into(), |c| c.to_string())
            );
            self.append_error_log(&entry);
        }
    }

    fn append_error_log(&self, entry: &Value) {
        let _guard = self.error_log_lock.lock().unwrap();
        if let Some(parent) = self.error_log_path.parent().filter(|p| !p.as_os_str().is_empty())
            && !parent.exists()
            && crate::storage::private_dir(parent).is_err()
        {
            return;
        }
        let Ok(line) = serde_json::to_string(entry) else {
            return;
        };
        let too_big = fs::metadata(&self.error_log_path).is_ok_and(|m| m.len() > MAX_ERROR_LOG_BYTES);
        if too_big {
            let mut lines: Vec<String> = fs::read_to_string(&self.error_log_path)
                .map(|raw| raw.lines().filter(|l| !l.trim().is_empty()).map(str::to_owned).collect())
                .unwrap_or_default();
            lines.push(line);
            if lines.len() > MAX_ERROR_LOG_LINES {
                let drop_count = lines.len() - MAX_ERROR_LOG_LINES;
                lines.drain(..drop_count);
            }
            let body = format!("{}\n", lines.join("\n"));
            let _ = write_private_atomic(&self.error_log_path, body.as_bytes());
            return;
        }
        let mut opts = OpenOptions::new();
        opts.create(true).append(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        if let Ok(mut file) = opts.open(&self.error_log_path) {
            let _ = writeln!(file, "{line}");
        }
    }

    pub async fn send(&self, kind: &str, payload: &Value, attempts: usize) -> Value {
        let type_name = payload["type"].as_str().unwrap_or(kind);
        if !KINDS.contains(&kind) {
            return json!({"ok":false,"dispatched":false,"status":null,"error":"kind_khong_hop_le","reason":"bad_kind"});
        }
        let config = self.config();
        if config[format!("{kind}_enabled")] == false {
            return json!({"ok":false,"dispatched":false,"status":null,"error":"","reason":"disabled"});
        }
        let url = config[format!("{kind}_webhook_url")].as_str().unwrap_or("");
        if url.is_empty() {
            return json!({"ok":false,"dispatched":false,"status":null,"error":"","reason":"no_url"});
        }
        let dest = redact_url(url);
        let Ok(url) = validate_url(url) else {
            self.record_delivery(kind, type_name, &dest, None, "webhook_dich_bi_chan", "blocked_url", 0, false);
            return json!({"ok":false,"dispatched":false,"status":null,"error":"webhook_dich_bi_chan","reason":"blocked_url"});
        };
        let raw = serde_json::to_vec(payload).unwrap();
        if raw.len() > 2 * 1024 * 1024 {
            self.record_delivery(kind, type_name, &dest, None, "webhook_payload_qua_lon", "payload_too_large", 0, false);
            return json!({"ok":false,"dispatched":false,"status":null,"error":"webhook_payload_qua_lon","reason":"payload_too_large"});
        }
        let max_attempts = attempts.clamp(1, 5);
        let mut status = None;
        let mut tried = 0;
        for attempt in 0..max_attempts {
            tried = attempt + 1;
            let result = self.client.post(url.clone())
                .header("Content-Type", "application/json")
                .header("User-Agent", "zalo-pc-qr-webhook/1.0")
                .body(raw.clone())
                .send()
                .await;
            if let Ok(reply) = result {
                let code = reply.status().as_u16();
                status = Some(code);
                if reply.status().is_success() {
                    self.record_delivery(kind, type_name, &dest, Some(code), "", "sent", tried, true);
                    return json!({"ok":true,"dispatched":true,"status":code,"error":"","reason":"sent"});
                }
                let retryable = reply.status().is_server_error() || code == 429 || code == 408;
                if !retryable {
                    break;
                }
            }
            if attempt + 1 < max_attempts {
                tokio::time::sleep(Duration::from_millis(100u64 << attempt.min(4))).await;
            }
        }
        if let Some(code) = status {
            let err = format!("HTTP {code}");
            self.record_delivery(kind, type_name, &dest, Some(code), &err, "http_error", tried, false);
            json!({"ok":false,"dispatched":false,"status":code,"error":err,"reason":"http_error"})
        } else {
            self.record_delivery(kind, type_name, &dest, None, "loi_ket_noi_webhook", "error", tried, false);
            json!({"ok":false,"dispatched":false,"status":null,"error":"loi_ket_noi_webhook","reason":"error"})
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{Fixture, FakeZalo};
    use axum::{Router, routing::post, http::StatusCode, response::Redirect};

    #[tokio::test]
    async fn lan_loopback_allowed_metadata_linklocal_file_and_redirects_blocked() {
        for raw in ["file:///fake", "http://169.254.169.254/latest/", "http://169.254.1.1/", "http://[fe80::1]/", "http://[::ffff:169.254.1.1]/", "http://100.100.100.200/", "http://metadata.google.internal/"] { assert!(validate_url(raw).is_err()); }
        for raw in ["http://127.0.0.1:1234/", "http://192.168.1.5:8123/", "http://[::1]/", "https://ha.example.invalid/"] { assert!(validate_url(raw).is_ok()); }
        let hits = Arc::new(AtomicU64::new(0));
        let h = hits.clone();
        let fake = FakeZalo::spawn(Router::new()
            .route("/hook", post(move || { let h = h.clone(); async move { let n = h.fetch_add(1, Ordering::Relaxed); if n < 2 { StatusCode::SERVICE_UNAVAILABLE } else { StatusCode::OK } } }))
            .route("/redirect", post(|| async { Redirect::temporary("http://169.254.169.254/") }))).await;
        let root = Fixture::new();
        let hooks = Webhooks::open(&root.0, &json!({}));
        hooks.save(&json!({"message_webhook_url": format!("http://{}/hook", fake.addr)})).unwrap();
        assert_eq!(hooks.send("message", &json!({"fake": true}), 3).await["ok"], true);
        assert_eq!(hits.load(Ordering::Relaxed), 3);
        hooks.save(&json!({"message_webhook_url": format!("http://{}/redirect", fake.addr)})).unwrap();
        assert_eq!(hooks.send("message", &json!({}), 3).await["status"], 307);
        let before = hooks.config();
        assert!(hooks.save(&json!({"message_webhook_url": "file:///fake"})).is_err());
        assert_eq!(hooks.config(), before);
    }

    #[tokio::test]
    async fn webhook_queue_retries_500_then_200_and_redacts_error_log_and_test_payloads() {
        assert_eq!(
            redact_url("http://127.0.0.1:8123/api/webhook/fake-secret-hook-9876?token=fake-query-token#frag"),
            "http://127.0.0.1:8123/api/webhook/…9876"
        );
        assert_eq!(
            redact_url("https://user:pass@ha.example.invalid/hooks/secretidabcdefgh"),
            "https://ha.example.invalid/hooks/…efgh"
        );

        let hits = Arc::new(AtomicU64::new(0));
        let h = hits.clone();
        let fake = FakeZalo::spawn(Router::new()
            .route("/api/webhook/fake-ok-1234", post(move || {
                let h = h.clone();
                async move {
                    let n = h.fetch_add(1, Ordering::Relaxed);
                    if n < 2 { StatusCode::INTERNAL_SERVER_ERROR } else { StatusCode::OK }
                }
            }))
            .route("/api/webhook/fake-secret-hook-9876", post(|| async { StatusCode::INTERNAL_SERVER_ERROR }))
        ).await;

        let root = Fixture::new();
        let hooks = Webhooks::open(&root.0, &json!({}));

        assert_eq!(hooks.send("message", &json!({}), 1).await["reason"], "no_url");
        hooks.save(&json!({
            "message_webhook_url": format!("http://{}/api/webhook/fake-ok-1234?token=fake-q", fake.addr),
            "message_enabled": false
        })).unwrap();
        assert_eq!(hooks.send("message", &json!({}), 1).await["reason"], "disabled");

        hooks.save(&json!({
            "message_webhook_url": format!("http://{}/api/webhook/fake-ok-1234?token=fake-q", fake.addr),
            "message_enabled": true,
            "call_webhook_url": format!("http://{}/api/webhook/fake-secret-hook-9876?token=fake-query-token", fake.addr),
            "call_enabled": true
        })).unwrap();

        hooks.enqueue("message", json!({"event": "message", "type": "message.received"}));
        tokio::time::timeout(Duration::from_secs(3), async {
            while hooks.delivered.load(Ordering::Relaxed) < 1 {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        }).await.unwrap();
        assert_eq!(hits.load(Ordering::Relaxed), 3);
        assert_eq!(hooks.failed.load(Ordering::Relaxed), 0);

        hooks.enqueue("call", json!({"event": "call", "type": "call.incoming", "content": "NOI-DUNG-BI-MAT-KHONG-VAO-LOG"}));
        tokio::time::timeout(Duration::from_secs(3), async {
            while hooks.failed.load(Ordering::Relaxed) < 1 {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        }).await.unwrap();

        let err_path = root.0.join(ERROR_LOG_FILENAME);
        assert!(err_path.is_file());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(fs::metadata(&err_path).unwrap().permissions().mode() & 0o777, 0o600);
        }
        let log_raw = fs::read_to_string(&err_path).unwrap();
        assert!(log_raw.contains("…9876"));
        assert!(!log_raw.contains("fake-secret-hook"));
        assert!(!log_raw.contains("fake-query-token"));
        assert!(!log_raw.contains("NOI-DUNG-BI-MAT"));

        let last = hooks.last_deliveries();
        assert!(last.len() >= 2);
        assert_eq!(last[0]["ok"], false);
        assert_eq!(last[0]["status"], 500);
        assert_eq!(last[0]["reason"], "http_error");
        assert!(last[0]["dest"].as_str().unwrap().ends_with("…9876"));

        let ge = Webhooks::test_payload("group_event", "u1");
        assert_eq!(ge["event"], "group_event");
        assert!(ge["group_event"].is_object());
        let rx = Webhooks::test_payload("reaction", "u1");
        assert_eq!(rx["event"], "reaction");
        assert_eq!(rx["icon"], "like");
    }

    #[tokio::test]
    async fn unconfigured_and_disabled_kinds_do_not_increment_failed_or_starve_queue() {
        let hits = Arc::new(AtomicU64::new(0));
        let h = hits.clone();
        let fake = FakeZalo::spawn(Router::new().route("/hook", post(move || {
            let h = h.clone();
            async move {
                h.fetch_add(1, Ordering::Relaxed);
                StatusCode::OK
            }
        }))).await;

        let root = Fixture::new();
        let hooks = Webhooks::open(&root.0, &json!({}));
        let url = format!("http://{}/hook", fake.addr);
        hooks.save(&json!({
            "message_webhook_url": url,
            "message_enabled": true,
            "call_webhook_url": url,
            "call_enabled": false,
            "reaction_webhook_url": ""
        })).unwrap();

        for i in 0..250 {
            hooks.enqueue("reaction", json!({"event": "reaction", "type": "reaction.received", "i": i}));
            hooks.enqueue("call", json!({"event": "call", "type": "call.incoming", "i": i}));
        }
        hooks.enqueue("message", json!({"event": "message", "type": "message.received"}));

        tokio::time::timeout(Duration::from_secs(3), async {
            while hooks.delivered.load(Ordering::Relaxed) < 1 {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        }).await.unwrap();

        assert_eq!(hooks.delivered.load(Ordering::Relaxed), 1);
        assert_eq!(hooks.failed.load(Ordering::Relaxed), 0);
        assert_eq!(hooks.dropped.load(Ordering::Relaxed), 0);
        assert_eq!(hits.load(Ordering::Relaxed), 1);
    }

    /// Một webhook hỏng (treo, mỗi lần gửi tốn tới 3 x 5 giây) không được làm chậm loại khác — nhất là `call`.
    #[tokio::test]
    async fn a_hanging_message_hook_does_not_delay_the_call_hook() {
        let fake = FakeZalo::spawn(Router::new()
            .route("/slow", post(|| async { tokio::time::sleep(Duration::from_secs(60)).await; StatusCode::OK }))
            .route("/fast", post(|| async { StatusCode::OK }))).await;
        let root = Fixture::new();
        let hooks = Webhooks::open(&root.0, &json!({}));
        hooks.save(&json!({
            "message_webhook_url": format!("http://{}/slow", fake.addr),
            "call_webhook_url": format!("http://{}/fast", fake.addr),
        })).unwrap();
        hooks.enqueue("message", json!({"event": "message", "type": "message.received"}));
        tokio::time::sleep(Duration::from_millis(200)).await; // để worker nhận sự kiện message và kẹt ở /slow
        hooks.enqueue("call", json!({"event": "call", "type": "call.incoming"}));
        let delivered = tokio::time::timeout(Duration::from_secs(3), async {
            while hooks.delivered.load(Ordering::Relaxed) < 1 { tokio::time::sleep(Duration::from_millis(10)).await; }
        }).await;
        assert!(delivered.is_ok(), "webhook call phải tới đích trong 3 giây dù webhook message đang treo");
        assert_eq!(hooks.last_deliveries()[0]["kind"], "call");
    }

    /// Hàng đợi đầy thì sự kiện bị bỏ nhưng KHÔNG im lặng: có bộ đếm và dòng nhật ký `queue_full`.
    #[tokio::test]
    async fn a_full_queue_counts_and_logs_every_kind_of_drop() {
        let fake = FakeZalo::spawn(Router::new()
            .route("/slow", post(|| async { tokio::time::sleep(Duration::from_secs(60)).await; StatusCode::OK }))).await;
        let root = Fixture::new();
        let hooks = Webhooks::open(&root.0, &json!({}));
        hooks.save(&json!({"message_webhook_url": format!("http://{}/slow", fake.addr)})).unwrap();
        for i in 0..400 {
            hooks.enqueue("message", json!({"event": "message", "type": "message.received", "i": i}));
        }
        assert!(hooks.dropped.load(Ordering::Relaxed) >= 100, "400 sự kiện vào hàng đợi 200 chỗ phải có ít nhất 100 sự kiện bị bỏ");
        let log = fs::read_to_string(root.0.join(ERROR_LOG_FILENAME)).unwrap_or_default();
        assert!(log.contains("queue_full"), "sự kiện bị bỏ phải để lại dấu trong nhật ký lỗi webhook, thấy: {log:?}");
        assert!(hooks.last_deliveries().iter().any(|d| d["reason"] == "queue_full"));
    }
}
