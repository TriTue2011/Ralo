use std::{fs, io, net::IpAddr, path::{Path,PathBuf}, sync::{Arc,Mutex,atomic::{AtomicU64,Ordering}}, time::Duration};
use reqwest::{Client,Url,dns::{Name,Resolve,Resolving}};
use serde_json::{Value,json};
use tokio::sync::mpsc;
use crate::storage::write_private_atomic;

pub const KINDS: [&str;4] = ["message","group_event","reaction","call"];

fn allowed_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => !ip.is_link_local() && !ip.is_unspecified() && !ip.is_multicast()
            && ip.octets()[0] != 0 && ip.octets()[0] < 224 && ip.octets() != [100,100,100,200],
        IpAddr::V6(ip) => {
            if let Some(mapped) = ip.to_ipv4_mapped() { return allowed_ip(mapped.into()); }
            !ip.is_unspecified() && !ip.is_multicast() && ip.segments()[0] & 0xffc0 != 0xfe80
                && ip != "fd00:ec2::254".parse::<std::net::Ipv6Addr>().unwrap()
        }
    }
}

pub fn validate_url(raw: &str) -> Result<Url,&'static str> {
    if raw.len() > 2048 { return Err("webhook_url_qua_dai"); }
    let url = Url::parse(raw).map_err(|_|"webhook_url_khong_hop_le")?;
    if !matches!(url.scheme(),"http"|"https") || !url.username().is_empty() || url.password().is_some() || url.host_str().is_none() { return Err("webhook_url_khong_hop_le"); }
    let host = url.host_str().unwrap().trim_matches(['[',']']);
    if matches!(host.trim_end_matches('.'), "metadata.google.internal" | "metadata" | "instance-data") { return Err("webhook_dich_bi_chan"); }
    if let Ok(ip) = host.parse::<IpAddr>() { if !allowed_ip(ip) { return Err("webhook_dich_bi_chan"); } }
    Ok(url)
}

struct WebhookDns;
impl Resolve for WebhookDns {
    fn resolve(&self,name: Name) -> Resolving {
        Box::pin(async move {
            let addresses: Vec<_> = tokio::net::lookup_host((name.as_str(),0)).await?.filter(|a|allowed_ip(a.ip())).collect();
            if addresses.is_empty() { return Err(io::Error::other("webhook_dich_bi_chan").into()); }
            Ok(Box::new(addresses.into_iter()) as reqwest::dns::Addrs)
        })
    }
}

pub fn normalize(raw: &Value) -> Result<Value,&'static str> {
    if !raw.is_object() { return Err("cau_hinh_webhook_phai_la_object"); }
    let mut out = json!({});
    for kind in KINDS {
        let url_key = format!("{kind}_webhook_url"); let enabled_key = format!("{kind}_enabled");
        let url = match raw.get(&url_key) { None|Some(Value::Null) => "", Some(Value::String(s)) => s.trim(), _ => return Err("webhook_url_phai_la_chuoi") };
        if !url.is_empty() { validate_url(url)?; }
        out[&url_key] = json!(url); out[&enabled_key] = json!(raw.get(&enabled_key).and_then(Value::as_bool).unwrap_or(true));
    }
    Ok(out)
}

pub struct Webhooks {
    path: PathBuf, config: Mutex<Value>, client: Client, sender: mpsc::Sender<(String,Value)>,
    pub dropped: AtomicU64, pub delivered: AtomicU64, pub failed: AtomicU64,
}

impl Webhooks {
    pub fn open(dir: &Path, seed: &Value) -> Arc<Self> {
        let path = dir.join("webhooks.json");
        let config = fs::read(&path).ok().and_then(|raw|serde_json::from_slice(&raw).ok()).and_then(|v|normalize(&v).ok())
            .unwrap_or_else(||normalize(seed).unwrap_or_else(|_|normalize(&json!({})).unwrap()));
        // Seed chỉ khi chưa có tệp; không ghi đè cấu hình hỏng hoặc cấu hình admin.
        if !path.exists() && config.as_object().unwrap().values().any(|v|v.as_str().is_some_and(|s|!s.is_empty())) {
            let _ = write_private_atomic(&path,&serde_json::to_vec_pretty(&config).unwrap());
        }
        let client = Client::builder().no_proxy().redirect(reqwest::redirect::Policy::none()).retry(reqwest::retry::never())
            .dns_resolver(Arc::new(WebhookDns)).timeout(Duration::from_secs(5)).build().expect("HTTP webhook client");
        let (sender, mut receiver) = mpsc::channel::<(String,Value)>(200);
        let hooks = Arc::new(Self { path,config: Mutex::new(config),client,sender,dropped:AtomicU64::new(0),delivered:AtomicU64::new(0),failed:AtomicU64::new(0) });
        let weak = Arc::downgrade(&hooks);
        tokio::spawn(async move {
            while let Some((kind,payload)) = receiver.recv().await {
                let Some(hooks) = weak.upgrade() else { return; };
                // Worker tách khỏi ingress; hàng đợi có trần và retry tối đa 3 lần.
                if hooks.send(&kind,&payload,3).await["ok"] == true { hooks.delivered.fetch_add(1,Ordering::Relaxed); }
                else { hooks.failed.fetch_add(1,Ordering::Relaxed); }
            }
        });
        hooks
    }

    pub fn config(&self) -> Value { self.config.lock().unwrap().clone() }
    pub fn save(&self,value: &Value) -> Result<Value,&'static str> {
        let value = normalize(value)?; let mut config = self.config.lock().unwrap();
        write_private_atomic(&self.path,&serde_json::to_vec_pretty(&value).unwrap()).map_err(|_|"khong_luu_duoc_webhook")?;
        *config = value.clone(); Ok(value)
    }
    pub fn enqueue(&self,kind: &str,payload: Value) {
        if self.sender.try_send((kind.into(),payload)).is_err() { self.dropped.fetch_add(1,Ordering::Relaxed); }
    }
    pub async fn send(&self,kind: &str,payload: &Value,attempts: usize) -> Value {
        let config = self.config();
        let url = config[format!("{kind}_webhook_url")].as_str().unwrap_or("");
        if config[format!("{kind}_enabled")] == false || url.is_empty() { return json!({"ok":false,"error":"webhook_chua_bat_hoac_chua_cau_hinh"}); }
        let Ok(url) = validate_url(url) else { return json!({"ok":false,"error":"webhook_dich_bi_chan"}); };
        let raw = serde_json::to_vec(payload).unwrap();
        if raw.len() > 2*1024*1024 { return json!({"ok":false,"error":"webhook_payload_qua_lon"}); }
        let mut status = None;
        for attempt in 0..attempts.min(3) {
            let result = self.client.post(url.clone()).header("Content-Type","application/json").body(raw.clone()).send().await;
            if let Ok(reply) = result {
                status = Some(reply.status().as_u16());
                if reply.status().is_success() { return json!({"ok":true,"status":status}); }
                if reply.status().is_client_error() || reply.status().is_redirection() { break; }
            }
            if attempt+1 < attempts.min(3) { tokio::time::sleep(Duration::from_millis(100 << attempt)).await; }
        }
        json!({"ok":false,"status":status,"error":"loi_gui_webhook"})
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{Fixture,FakeZalo};
    use axum::{Router,routing::post,http::StatusCode,response::Redirect};
    #[tokio::test]
    async fn lan_loopback_allowed_metadata_linklocal_file_and_redirects_blocked() {
        for raw in ["file:///fake", "http://169.254.169.254/latest/", "http://169.254.1.1/", "http://[fe80::1]/", "http://[::ffff:169.254.1.1]/", "http://100.100.100.200/", "http://metadata.google.internal/"] { assert!(validate_url(raw).is_err()); }
        for raw in ["http://127.0.0.1:1234/", "http://192.168.1.5:8123/", "http://[::1]/", "https://ha.example.invalid/"] { assert!(validate_url(raw).is_ok()); }
        let hits = Arc::new(AtomicU64::new(0));
        let h = hits.clone(); let fake = FakeZalo::spawn(Router::new().route("/hook",post(move || { let h=h.clone(); async move { let n=h.fetch_add(1,Ordering::Relaxed); if n<2 { StatusCode::SERVICE_UNAVAILABLE } else { StatusCode::OK } } }))
            .route("/redirect",post(||async { Redirect::temporary("http://169.254.169.254/") }))).await;
        let root = Fixture::new(); let hooks=Webhooks::open(&root.0,&json!({}));
        hooks.save(&json!({"message_webhook_url":format!("http://{}/hook",fake.addr)})).unwrap();
        assert_eq!(hooks.send("message",&json!({"fake":true}),3).await["ok"],true); assert_eq!(hits.load(Ordering::Relaxed),3);
        hooks.save(&json!({"message_webhook_url":format!("http://{}/redirect",fake.addr)})).unwrap();
        assert_eq!(hooks.send("message",&json!({}),3).await["status"],307);
        let before=hooks.config(); assert!(hooks.save(&json!({"message_webhook_url":"file:///fake"})).is_err()); assert_eq!(hooks.config(),before);
    }
}
