//! Native mobile `service_map_all.bin` fetcher/decoder, `uploadConfig`/`domain_config` extractors,
//! upload-config candidate resolution, and DNS sinkhole guard (`0.0.0.0` / `::`).

use std::{
    collections::BTreeMap,
    io::{self, Read as _},
    net::{IpAddr, SocketAddr},
    time::Duration,
};

use aes::{
    Aes128,
    cipher::{BlockDecrypt as _, KeyInit as _, generic_array::GenericArray},
};
use flate2::read::GzDecoder;
use md5::{Digest as _, Md5};
use reqwest::dns::{Addrs, Name, Resolve, Resolving};
use serde_json::Value;

use crate::mobile::{
    constants::*,
    crypto::{DEFAULT_MAX_DECOMPRESS_BYTES, unhex},
    login::MobileError,
    session::{MobileSession, sanitize_service_host_lists},
};

const MAX_UPLOAD_CONFIG_DEPTH: usize = 6;
const SERVICE_MAP_FETCH_TIMEOUT: Duration = Duration::from_secs(8);

/// Returns `true` if `ip` is a DNS sinkhole unspecified address (`0.0.0.0`, `::`, or `::ffff:0.0.0.0`).
pub fn is_sinkhole_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => v4.is_unspecified(),
        IpAddr::V6(v6) => {
            v6.is_unspecified()
                || v6
                    .to_ipv4_mapped()
                    .is_some_and(|mapped| mapped.is_unspecified())
        }
    }
}

/// Returns `true` when DNS returned at least one address and every address is a sinkhole IP.
pub fn is_addrs_sinkholed(addrs: &[IpAddr]) -> bool {
    !addrs.is_empty() && addrs.iter().all(|ip| is_sinkhole_ip(*ip))
}

/// Drops DNS sinkhole addresses (`0.0.0.0`, `::`, `::ffff:0.0.0.0`); errors if none remain.
pub fn filter_non_sinkhole_addrs<I: IntoIterator<Item = SocketAddr>>(
    host: &str,
    addrs: I,
) -> Result<Vec<SocketAddr>, io::Error> {
    let valid: Vec<SocketAddr> = addrs
        .into_iter()
        .filter(|addr| !is_sinkhole_ip(addr.ip()))
        .collect();
    if valid.is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::AddrNotAvailable,
            format!("dns_sinkhole: {host}"),
        ));
    }
    Ok(valid)
}

/// Reqwest DNS resolver that rejects sinkholed (`0.0.0.0` / `::`) resolutions so host failover advances.
pub struct SinkholeGuardDns;

impl Resolve for SinkholeGuardDns {
    fn resolve(&self, name: Name) -> Resolving {
        Box::pin(async move {
            let host = name.as_str().to_owned();
            let resolved = tokio::net::lookup_host((host.as_str(), 0)).await?;
            let valid = filter_non_sinkhole_addrs(&host, resolved)?;
            Ok(Box::new(valid.into_iter()) as Addrs)
        })
    }
}

/// Returns `true` for network/transport/timeout errors where trying the next host candidate is safe.
pub fn is_retryable_host_error(err: &MobileError) -> bool {
    matches!(err, MobileError::Transport(_) | MobileError::Timeout(_))
}

/// Returns `true` for HTTP statuses that indicate a transient server/gateway issue worth retrying on another host.
pub fn is_retryable_http_status(status: reqwest::StatusCode) -> bool {
    let code = status.as_u16();
    code == 408 || (500..=599).contains(&code)
}

/// Returns `true` if `raw` is a loopback URL (used in `#[cfg(test)]` to keep tests offline).
pub fn is_loopback_http_url(raw: &str) -> bool {
    reqwest::Url::parse(raw.trim())
        .ok()
        .and_then(|u| u.host_str().map(str::to_owned))
        .is_some_and(|h| {
            let bare = h.trim_matches(['[', ']']).to_ascii_lowercase();
            bare == "localhost"
                || bare.ends_with(".localhost")
                || bare
                    .parse::<IpAddr>()
                    .is_ok_and(|ip| ip.is_loopback())
        })
}

/// Enforces HTTPS + non-LAN/loopback SSRF rules for `service_map_all.bin` mirrors outside `cfg!(test)`.
pub fn is_allowed_service_map_mirror_url(raw: &str, allow_local_http: bool) -> bool {
    let trimmed = raw.trim();
    if trimmed.is_empty() || is_forbidden_web_host(trimmed) {
        return false;
    }
    let Ok(url) = reqwest::Url::parse(trimmed) else {
        return false;
    };
    if allow_local_http {
        return matches!(url.scheme(), "http" | "https");
    }
    if url.scheme() != "https" {
        return false;
    }
    let Ok(valid) = crate::net_guard::validate_url_with(
        trimmed,
        "service_map_url_qua_dai",
        "service_map_url_khong_hop_le",
        "service_map_url_bi_chan",
    ) else {
        return false;
    };
    valid
        .host_str()
        .is_some_and(|h| !crate::net_guard::is_lan_or_loopback_host(h))
}

fn normalize_http_url(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let candidate = if trimmed.starts_with("//") {
        format!("https:{trimmed}")
    } else {
        trimmed.to_owned()
    };
    if is_forbidden_web_host(&candidate) {
        return None;
    }
    let parsed = reqwest::Url::parse(&candidate).ok()?;
    if !matches!(parsed.scheme(), "http" | "https") || parsed.host_str().is_none() {
        return None;
    }
    Some(candidate.trim_end_matches('/').to_owned())
}

fn push_unique_url(out: &mut Vec<String>, candidate: String) {
    let norm = candidate.trim().trim_end_matches('/').to_owned();
    if norm.is_empty() || is_forbidden_web_host(&norm) {
        return;
    }
    if !out
        .iter()
        .any(|existing| existing.trim().trim_end_matches('/').eq_ignore_ascii_case(&norm))
    {
        out.push(norm);
    }
}

fn read_bounded_gzip(compressed: &[u8], max_bytes: usize) -> Result<Vec<u8>, MobileError> {
    let mut decoder = GzDecoder::new(compressed);
    let mut out = Vec::new();
    let mut buf = [0_u8; 8192];
    loop {
        let n = decoder
            .read(&mut buf)
            .map_err(|e| MobileError::Crypto(format!("service_map gzip decode failed: {e}")))?;
        if n == 0 {
            return Ok(out);
        }
        if out.len().saturating_add(n) > max_bytes {
            return Err(MobileError::Crypto(
                "service_map gzip payload exceeds limit".into(),
            ));
        }
        out.extend_from_slice(&buf[..n]);
    }
}

/// Decrypts Android/iOS `service_map_all.bin` (ASCII hex -> AES-128-ECB `MD5("zalo@123ZALO")` -> GZIP -> JSON).
///
/// Citations:
/// - `tham-khao/apk-26-11-02/java-dex/sources/defpackage/z0h.java:245-275`
/// - `tham-khao/apk-26-11-02/java-dex/sources/defpackage/ken.java:40-157`
pub fn decrypt_service_map_bin(raw_hex: &[u8]) -> Result<BTreeMap<String, Vec<String>>, MobileError> {
    let hex_str = std::str::from_utf8(raw_hex)
        .map_err(|_| MobileError::Crypto("service_map_all.bin is not valid UTF-8 hex".into()))?
        .trim();
    let mut ct = unhex(hex_str)?;
    if ct.is_empty() || ct.len() % 16 != 0 {
        return Err(MobileError::Crypto(format!(
            "service_map ciphertext length invalid ({})",
            ct.len()
        )));
    }
    let key: [u8; 16] = Md5::digest(SERVICE_MAP_AES_PASSPHRASE.as_bytes()).into();
    let cipher = Aes128::new_from_slice(&key)
        .map_err(|_| MobileError::Crypto("invalid AES-128 key for service_map".into()))?;
    for chunk in ct.chunks_exact_mut(16) {
        let mut block = GenericArray::clone_from_slice(chunk);
        cipher.decrypt_block(&mut block);
        chunk.copy_from_slice(&block);
    }

    let plain = read_bounded_gzip(&ct, DEFAULT_MAX_DECOMPRESS_BYTES)?;
    let nul_pos = plain.iter().position(|&b| b == 0).unwrap_or(plain.len());
    let json_text = std::str::from_utf8(&plain[..nul_pos])
        .map_err(|_| MobileError::Crypto("service_map JSON is not valid UTF-8".into()))?;
    let val: Value = serde_json::from_str(json_text)
        .map_err(|e| MobileError::Crypto(format!("service_map JSON parse failed: {e}")))?;
    let obj = val
        .as_object()
        .ok_or_else(|| MobileError::Crypto("service_map root must be JSON object".into()))?;

    let mut map: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for (k, v) in obj {
        let mut list = Vec::new();
        match v {
            Value::Array(arr) => {
                for item in arr {
                    if let Some(s) = item.as_str().and_then(normalize_http_url) {
                        push_unique_url(&mut list, s);
                    }
                }
            }
            Value::String(s) => {
                if let Some(u) = normalize_http_url(s) {
                    push_unique_url(&mut list, u);
                }
            }
            _ => {}
        }
        if !list.is_empty() {
            map.insert(k.clone(), list);
        }
    }
    Ok(sanitize_service_host_lists(map))
}

#[cfg(test)]
pub fn encrypt_service_map_bin(json_val: &Value) -> String {
    use aes::cipher::BlockEncrypt as _;
    use flate2::{Compression, write::GzEncoder};
    use std::io::Write as _;

    let json_bytes = serde_json::to_vec(json_val).expect("serialize service_map json");
    let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
    encoder.write_all(&json_bytes).expect("gzip write");
    let mut gz = encoder.finish().expect("gzip finish");
    let rem = gz.len() % 16;
    if rem != 0 {
        gz.resize(gz.len() + (16 - rem), 0);
    }
    let key: [u8; 16] = Md5::digest(SERVICE_MAP_AES_PASSPHRASE.as_bytes()).into();
    let cipher = Aes128::new_from_slice(&key).expect("aes-128 key");
    for chunk in gz.chunks_exact_mut(16) {
        let mut block = GenericArray::clone_from_slice(chunk);
        cipher.encrypt_block(&mut block);
        chunk.copy_from_slice(&block);
    }
    crate::mobile::crypto::hex_lower(&gz)
}

fn is_zing_vn_url(raw: &str) -> bool {
    reqwest::Url::parse(raw)
        .ok()
        .and_then(|u| u.host_str().map(str::to_ascii_lowercase))
        .is_some_and(|h| h == "zing.vn" || h.ends_with(".zing.vn"))
}

fn ensure_service_map_bin_url(raw: &str) -> Option<String> {
    let norm = normalize_http_url(raw)?;
    let mut parsed = reqwest::Url::parse(&norm).ok()?;
    let path = parsed.path().to_owned();
    if !path.ends_with(".bin") {
        let trimmed_path = path.trim_end_matches('/');
        let new_path = if trimmed_path.is_empty() {
            "/service_map_all.bin".to_owned()
        } else {
            format!("{trimmed_path}/service_map_all.bin")
        };
        parsed.set_path(&new_path);
    }
    Some(parsed.to_string())
}

/// Builds ordered `service_map_all.bin` mirror URLs (`SERVICE_LINK` + `SERVICE_MAP_BIN_MIRRORS`),
/// prioritizing non-`zing.vn` mirrors ahead of `*.zing.vn` mirrors (`len.java:19-24`, `nen.java:5`).
pub fn service_map_mirror_urls(session: &MobileSession) -> Vec<String> {
    let mut raw_candidates = Vec::new();
    if let Some(list) = session.service_host_lists.get("SERVICE_LINK") {
        for item in list {
            if let Some(u) = ensure_service_map_bin_url(item) {
                push_unique_url(&mut raw_candidates, u);
            }
        }
    }
    if let Some(single) = session.service_hosts.get("SERVICE_LINK") {
        if let Some(u) = ensure_service_map_bin_url(single) {
            push_unique_url(&mut raw_candidates, u);
        }
    }
    for &mirror in SERVICE_MAP_BIN_MIRRORS {
        if let Some(u) = ensure_service_map_bin_url(mirror) {
            push_unique_url(&mut raw_candidates, u);
        }
    }

    let mut non_zing = Vec::new();
    let mut zing = Vec::new();
    for url in raw_candidates {
        if is_zing_vn_url(&url) {
            zing.push(url);
        } else {
            non_zing.push(url);
        }
    }
    non_zing.extend(zing);
    non_zing
}

/// Plain unauthenticated GET across `mirror_urls` (`nen.java:5`, `h9b.java:172-184`), failing over on error/sinkhole.
pub async fn fetch_service_map_bin(
    client: &reqwest::Client,
    mirror_urls: &[String],
) -> Result<BTreeMap<String, Vec<String>>, MobileError> {
    let allow_local_http = cfg!(test);
    let mut last_err: Option<MobileError> = None;
    for raw in mirror_urls {
        let trimmed = raw.trim();
        if !is_allowed_service_map_mirror_url(trimmed, allow_local_http) {
            continue;
        }
        let resp = match client
            .get(trimmed)
            .header("Accept", "*/*")
            .header("User-Agent", UA_UX_HTTP)
            .timeout(SERVICE_MAP_FETCH_TIMEOUT)
            .send()
            .await
        {
            Ok(r) => r,
            Err(e) => {
                let is_timeout = e.is_timeout();
                let clean = e.without_url();
                last_err = Some(if is_timeout {
                    MobileError::Timeout(format!("service_map timeout: {clean}"))
                } else {
                    MobileError::Transport(format!("service_map request failed: {clean}"))
                });
                continue;
            }
        };
        let status = resp.status();
        if !status.is_success() {
            last_err = Some(MobileError::Transport(format!(
                "service_map HTTP {status}"
            )));
            continue;
        }
        let bytes = match crate::net_guard::read_response_capped(
            resp,
            DEFAULT_MAX_DECOMPRESS_BYTES * 2,
        )
        .await
        {
            Ok(b) => b,
            Err(reason) => {
                last_err = Some(MobileError::Transport(format!(
                    "service_map read failed: {reason}"
                )));
                continue;
            }
        };
        match decrypt_service_map_bin(&bytes) {
            Ok(map) if !map.is_empty() => return Ok(map),
            Ok(_) => {
                last_err = Some(MobileError::Transport("service_map rỗng".into()));
            }
            Err(e) => {
                last_err = Some(e);
            }
        }
    }
    Err(last_err.unwrap_or_else(|| {
        MobileError::Transport("Không tải được service_map_all.bin từ mirror nào".into())
    }))
}

fn collect_upload_config_urls_from_value(val: &Value, depth: usize, out: &mut Vec<String>) {
    if depth > MAX_UPLOAD_CONFIG_DEPTH {
        return;
    }
    match val {
        Value::String(s) => {
            let trimmed = s.trim();
            if trimmed.starts_with('{') || trimmed.starts_with('[') {
                if let Ok(parsed) = serde_json::from_str::<Value>(trimmed) {
                    collect_upload_config_urls_from_value(&parsed, depth + 1, out);
                }
            } else if let Some(u) = normalize_http_url(trimmed) {
                push_unique_url(out, u);
            }
        }
        Value::Array(arr) => {
            for item in arr {
                collect_upload_config_urls_from_value(item, depth + 1, out);
            }
        }
        Value::Object(map) => {
            const URL_KEYS: &[&str] = &[
                "api_url",
                "apiUrl",
                "upload_config_url",
                "uploadConfigUrl",
                "api_urls",
                "apiUrls",
                "list_api_url",
                "listApiUrl",
                "urls",
                "listUrls",
                "upload_url",
                "uploadUrl",
            ];
            for &key in URL_KEYS {
                if let Some(v) = map.get(key) {
                    collect_upload_config_urls_from_value(v, depth + 1, out);
                }
            }
            for (k, v) in map {
                if URL_KEYS.contains(&k.as_str()) {
                    continue;
                }
                let lower = k.to_ascii_lowercase();
                if lower.ends_with("@api_url")
                    || lower.ends_with("@apiurl")
                    || lower.ends_with("@upload_config_url")
                    || lower.ends_with("@api_urls")
                    || lower.ends_with("@urls")
                    || matches!(v, Value::Object(_) | Value::Array(_))
                    || (v.as_str().is_some_and(|s| s.trim_start().starts_with('{')))
                {
                    collect_upload_config_urls_from_value(v, depth + 1, out);
                }
            }
        }
        _ => {}
    }
}

fn collect_prefixed_keys(val: &Value, prefix: &str, out: &mut Vec<(String, Value)>) {
    let Some(obj) = val.as_object() else {
        return;
    };
    for (k, v) in obj {
        if let Some(rest) = k.strip_prefix(prefix) {
            out.push((rest.to_owned(), v.clone()));
        }
    }
}

/// Extracts `uploadConfig.api_url` / `upload_config` URLs from `doLogin` or `getListZaloSettings` payloads
/// (`wcz.java:1447`, `ucd.java:5`, `ZolaZCA.swift:1110`).
pub fn extract_upload_config_urls(raw: &Value) -> Vec<String> {
    let mut out = Vec::new();
    const POINTERS: &[&str] = &[
        "/data/settings/uploadConfig",
        "/settings/uploadConfig",
        "/data/uploadConfig",
        "/uploadConfig",
    ];
    for ptr in POINTERS {
        if let Some(node) = raw.pointer(ptr) {
            collect_upload_config_urls_from_value(node, 0, &mut out);
        }
    }

    let containers = [
        raw.pointer("/data/settings"),
        raw.pointer("/settings"),
        raw.pointer("/data"),
        Some(raw),
    ];
    for container in containers.into_iter().flatten() {
        let mut prefixed = Vec::new();
        collect_prefixed_keys(container, "uploadConfig@", &mut prefixed);
        for (sub_key, sub_val) in prefixed {
            if sub_key.eq_ignore_ascii_case("api_url")
                || sub_key.eq_ignore_ascii_case("apiUrl")
                || sub_key.eq_ignore_ascii_case("upload_config_url")
                || sub_key.eq_ignore_ascii_case("api_urls")
                || sub_key.eq_ignore_ascii_case("urls")
                || sub_key.to_ascii_lowercase().ends_with("@api_url")
            {
                collect_upload_config_urls_from_value(&sub_val, 0, &mut out);
            } else if matches!(sub_val, Value::Object(_) | Value::Array(_))
                || sub_val.as_str().is_some_and(|s| s.trim_start().starts_with('{'))
            {
                collect_upload_config_urls_from_value(&sub_val, 0, &mut out);
            }
        }
    }

    if out.is_empty() {
        if let Some(obj) = raw.as_object() {
            if obj.contains_key("api_url")
                || obj.contains_key("apiUrl")
                || obj.contains_key("upload_config_url")
            {
                collect_upload_config_urls_from_value(raw, 0, &mut out);
            }
        }
    }
    out
}

fn collect_domain_config_from_obj(
    val: &Value,
    out: &mut BTreeMap<String, Vec<String>>,
) {
    let parsed_owned;
    let obj_val = if let Some(s) = val.as_str() {
        let trimmed = s.trim();
        if trimmed.starts_with('{') {
            if let Ok(v) = serde_json::from_str::<Value>(trimmed) {
                parsed_owned = v;
                &parsed_owned
            } else {
                return;
            }
        } else {
            return;
        }
    } else {
        val
    };
    let Some(map) = obj_val.as_object() else {
        return;
    };
    for (k, v) in map {
        let mut urls = Vec::new();
        match v {
            Value::String(s) => {
                if let Some(u) = normalize_http_url(s) {
                    push_unique_url(&mut urls, u);
                }
            }
            Value::Array(arr) => {
                for item in arr {
                    if let Some(s) = item.as_str().and_then(normalize_http_url) {
                        push_unique_url(&mut urls, s);
                    }
                }
            }
            _ => {}
        }
        if !urls.is_empty() {
            out.entry(k.clone()).or_default().extend(urls);
        }
    }
}

/// Extracts `domain_config` URLs from `doLogin` / `getListZaloSettings` (`ucd.java:5`).
pub fn extract_domain_config_hosts(raw: &Value) -> BTreeMap<String, Vec<String>> {
    let mut out = BTreeMap::new();
    const POINTERS: &[&str] = &[
        "/data/settings/domain_config",
        "/settings/domain_config",
        "/data/domain_config",
        "/domain_config",
    ];
    for ptr in POINTERS {
        if let Some(node) = raw.pointer(ptr) {
            collect_domain_config_from_obj(node, &mut out);
        }
    }
    let containers = [
        raw.pointer("/data/settings"),
        raw.pointer("/settings"),
        raw.pointer("/data"),
        Some(raw),
    ];
    for container in containers.into_iter().flatten() {
        let mut prefixed = Vec::new();
        collect_prefixed_keys(container, "domain_config@", &mut prefixed);
        for (sub_key, sub_val) in prefixed {
            if sub_key.is_empty() {
                continue;
            }
            let mut urls = Vec::new();
            match sub_val {
                Value::String(s) => {
                    if let Some(u) = normalize_http_url(&s) {
                        push_unique_url(&mut urls, u);
                    }
                }
                Value::Array(arr) => {
                    for item in arr {
                        if let Some(s) = item.as_str().and_then(normalize_http_url) {
                            push_unique_url(&mut urls, s);
                        }
                    }
                }
                _ => {}
            }
            if !urls.is_empty() {
                out.entry(sub_key).or_default().extend(urls);
            }
        }
    }
    sanitize_service_host_lists(out)
}

/// Normalizes a `upload_config` or `photo_talk` base/endpoint URL into a full `upload-config` URL.
pub fn normalize_upload_config_endpoint(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let normalized = if trimmed.starts_with("//") {
        format!("https:{trimmed}")
    } else if !trimmed.contains("://") {
        format!("https://{trimmed}")
    } else {
        trimmed.to_owned()
    };
    if is_forbidden_web_host(&normalized) {
        return None;
    }
    let mut parsed = reqwest::Url::parse(&normalized).ok()?;
    if !matches!(parsed.scheme(), "http" | "https") || parsed.host_str().is_none() {
        return None;
    }
    if parsed.path().is_empty() || parsed.path() == "/" {
        parsed.set_path(UPLOAD_CONFIG_PATH);
    }
    Some(parsed.to_string())
}

/// Resolves ordered `upload-config` endpoint candidates:
/// 1) `session.service_hosts` / `service_host_lists` `"upload_config"`,
/// 2) `session.service_hosts` / `service_host_lists` `"photo_talk"` (+ `/api/v1/video/upload-config`),
/// 3) `defaults`.
pub fn resolve_upload_config_candidates_with_defaults(
    session: &MobileSession,
    defaults: &[&str],
) -> Vec<String> {
    let mut out = Vec::new();
    let mut push_norm = |raw: &str| {
        if let Some(ep) = normalize_upload_config_endpoint(raw) {
            if !out.iter().any(|existing: &String| existing.eq_ignore_ascii_case(&ep)) {
                out.push(ep);
            }
        }
    };

    if let Some(v) = session.service_hosts.get("upload_config") {
        push_norm(v);
    }
    if let Some(list) = session.service_host_lists.get("upload_config") {
        for v in list {
            push_norm(v);
        }
    }
    if let Some(v) = session.service_hosts.get("photo_talk") {
        push_norm(v);
    }
    if let Some(list) = session.service_host_lists.get("photo_talk") {
        for v in list {
            push_norm(v);
        }
    }
    for &def in defaults {
        push_norm(def);
    }
    out
}

pub fn resolve_upload_config_candidates(session: &MobileSession) -> Vec<String> {
    resolve_upload_config_candidates_with_defaults(
        session,
        &[
            DEFAULT_PHOTO_TALK_UPLOAD_CONFIG_URL,
            DEFAULT_UPLOAD_CONFIG_URL,
        ],
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        collections::HashMap,
        net::{Ipv4Addr, Ipv6Addr},
        sync::{Arc, Mutex},
    };
    use axum::{Router, routing::get};
    use serde_json::json;
    use tokio::net::TcpListener;

    struct MockDnsMap {
        records: HashMap<String, Vec<SocketAddr>>,
    }

    impl Resolve for MockDnsMap {
        fn resolve(&self, name: Name) -> Resolving {
            let host = name.as_str().to_ascii_lowercase();
            let addrs = self.records.get(&host).cloned().unwrap_or_default();
            Box::pin(async move {
                let filtered = filter_non_sinkhole_addrs(&host, addrs)?;
                Ok(Box::new(filtered.into_iter()) as Addrs)
            })
        }
    }

    fn empty_session() -> MobileSession {
        MobileSession {
            uid: 100_000_101,
            session_key: "sk_test".into(),
            crypt_key: vec![0x11; 16],
            zcid: "1_TEST".into(),
            zcid_is_native: true,
            api_key: DEFAULT_API_KEY.into(),
            api_secret: DEFAULT_API_SECRET.into(),
            display_name: "Test".into(),
            avatar_url: String::new(),
            femc_host: DEFAULT_FEMC_HOST.into(),
            mfetch_host: DEFAULT_MFETCH_HOST.into(),
            group_api_host: DEFAULT_GROUP_API_HOST.into(),
            tapi_host: DEFAULT_TAPI_HOST.into(),
            friend_host: DEFAULT_FRIEND_HOST.into(),
            failover_url: DEFAULT_FAILOVER_HOST.into(),
            failover_url_e2ee: DEFAULT_FAILOVER_URL_E2EE.into(),
            send_to_me_id: DEFAULT_SEND_TO_ME_ID,
            group_ids: vec![],
            session_box_tokens: BTreeMap::new(),
            service_hosts: BTreeMap::new(),
            service_host_lists: BTreeMap::new(),
            service_map_synced_at_ms: 0,
            socket_servers: vec![],
            key_set_id: None,
            key_set_value: None,
            aes_public_id: None,
            aes_private_id: None,
            access_token: None,
            login_phone: None,
            expired_code: None,
            expired_reason: None,
            feed_reactions_json: None,
        }
    }

    #[test]
    fn decrypt_service_map_bin_roundtrip_and_filters_forbidden_hosts() {
        let payload = json!({
            "photo_talk": [
                "https://photo.api.zaloapp.com",
                "https://s1-wpa.chat.zalo.me",
                "https://photo2.api.zaloapp.com/"
            ],
            "group_api": ["https://group.api.zaloapp.com"],
            "friend_talk_s": ["https://friend.talk.zing.vn"],
            "SERVICE_LINK": ["https://srv.zmap.app/"]
        });
        let hex_encoded = encrypt_service_map_bin(&payload);
        let parsed = decrypt_service_map_bin(hex_encoded.as_bytes()).unwrap();
        assert_eq!(
            parsed.get("photo_talk").unwrap(),
            &vec![
                "https://photo.api.zaloapp.com".to_owned(),
                "https://photo2.api.zaloapp.com".to_owned()
            ]
        );
        assert_eq!(
            parsed.get("group_api").unwrap(),
            &vec!["https://group.api.zaloapp.com".to_owned()]
        );
        assert_eq!(
            parsed.get("friend_talk_s").unwrap(),
            &vec![DEFAULT_FRIEND_HOST.to_owned()]
        );
    }

    #[test]
    fn sinkhole_ip_and_addr_filter_rejects_v4_v6_and_mapped_zeros() {
        assert!(is_sinkhole_ip(IpAddr::V4(Ipv4Addr::UNSPECIFIED)));
        assert!(is_sinkhole_ip(IpAddr::V6(Ipv6Addr::UNSPECIFIED)));
        assert!(is_sinkhole_ip(IpAddr::V6(
            "::ffff:0.0.0.0".parse().unwrap()
        )));
        assert!(!is_sinkhole_ip(IpAddr::V4(Ipv4Addr::LOCALHOST)));
        assert!(!is_sinkhole_ip("49.213.95.89".parse().unwrap()));

        assert!(is_addrs_sinkholed(&[
            IpAddr::V4(Ipv4Addr::UNSPECIFIED),
            IpAddr::V6(Ipv6Addr::UNSPECIFIED),
        ]));
        assert!(!is_addrs_sinkholed(&[]));
        assert!(!is_addrs_sinkholed(&[
            IpAddr::V4(Ipv4Addr::UNSPECIFIED),
            IpAddr::V4(Ipv4Addr::LOCALHOST),
        ]));

        let err = filter_non_sinkhole_addrs(
            "blocked.zing.vn",
            [
                SocketAddr::new(IpAddr::V4(Ipv4Addr::UNSPECIFIED), 443),
                SocketAddr::new(IpAddr::V6(Ipv6Addr::UNSPECIFIED), 443),
            ],
        )
        .unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::AddrNotAvailable);
        assert!(err.to_string().contains("dns_sinkhole"));
    }

    #[tokio::test]
    async fn fetch_service_map_bin_fails_over_from_sinkholed_mirror_to_next_mirror() {
        let payload = json!({
            "photo_talk": ["https://photo.api.zaloapp.com"],
            "system_setting_s": ["https://setting.api.zaloapp.com"]
        });
        let hex_body = Arc::new(encrypt_service_map_bin(&payload));
        let hits = Arc::new(Mutex::new(Vec::<String>::new()));

        let body_clone = Arc::clone(&hex_body);
        let hits_clone = Arc::clone(&hits);
        let app = Router::new().route(
            "/service_map_all.bin",
            get(move |headers: axum::http::HeaderMap| {
                let body = Arc::clone(&body_clone);
                let hits = Arc::clone(&hits_clone);
                async move {
                    let host = headers
                        .get("host")
                        .and_then(|v| v.to_str().ok())
                        .unwrap_or("")
                        .to_owned();
                    hits.lock().unwrap().push(host);
                    (*body).clone()
                }
            }),
        );
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let srv = tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });

        let mut records = HashMap::new();
        records.insert(
            "sinkhole.zing.vn".to_owned(),
            vec![
                SocketAddr::new(IpAddr::V4(Ipv4Addr::UNSPECIFIED), port),
                SocketAddr::new(IpAddr::V6(Ipv6Addr::UNSPECIFIED), port),
            ],
        );
        records.insert(
            "good.zmap.local".to_owned(),
            vec![SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), port)],
        );
        let client = reqwest::Client::builder()
            .dns_resolver(Arc::new(MockDnsMap { records }))
            .build()
            .unwrap();

        let mirrors = vec![
            format!("http://sinkhole.zing.vn:{port}/service_map_all.bin"),
            format!("http://good.zmap.local:{port}/service_map_all.bin"),
        ];
        let map = fetch_service_map_bin(&client, &mirrors).await.unwrap();
        assert_eq!(
            map.get("photo_talk").unwrap(),
            &vec!["https://photo.api.zaloapp.com".to_owned()]
        );
        let recorded = hits.lock().unwrap().clone();
        assert_eq!(recorded, vec![format!("good.zmap.local:{port}")]);
        srv.abort();
    }

    #[test]
    fn extract_upload_config_urls_handles_nested_flattened_and_stringified_json() {
        let nested = json!({
            "data": {
                "settings": {
                    "uploadConfig": {
                        "api_url": "https://a-photo-cfg.zaloapp.com/api/v1/video/upload-config",
                        "api_urls": [
                            "https://s1-wpa.chat.zalo.me/bad",
                            "https://photo.api.zaloapp.com/api/v1/video/upload-config"
                        ]
                    }
                }
            }
        });
        assert_eq!(
            extract_upload_config_urls(&nested),
            vec![
                "https://a-photo-cfg.zaloapp.com/api/v1/video/upload-config".to_owned(),
                "https://photo.api.zaloapp.com/api/v1/video/upload-config".to_owned(),
            ]
        );

        let flattened = json!({
            "settings": {
                "uploadConfig@api_url": "https://uploadcfg2.zaloapp.com/api/v1/video/upload-config",
                "uploadConfig@functionV2": "{\"api_url\":\"https://uploadcfg3.zaloapp.com/api/v1/video/upload-config\"}"
            }
        });
        assert_eq!(
            extract_upload_config_urls(&flattened),
            vec![
                "https://uploadcfg2.zaloapp.com/api/v1/video/upload-config".to_owned(),
                "https://uploadcfg3.zaloapp.com/api/v1/video/upload-config".to_owned(),
            ]
        );
    }

    #[test]
    fn resolve_upload_config_candidates_priority_and_defaults() {
        let empty = empty_session();
        assert_eq!(
            resolve_upload_config_candidates(&empty),
            vec![
                DEFAULT_PHOTO_TALK_UPLOAD_CONFIG_URL.to_owned(),
                DEFAULT_UPLOAD_CONFIG_URL.to_owned(),
            ]
        );

        let mut with_map = empty_session();
        let mut incoming = BTreeMap::new();
        incoming.insert(
            "photo_talk".into(),
            vec![
                "https://photo.api.zaloapp.com".into(),
                "https://photo2.api.zaloapp.com".into(),
            ],
        );
        incoming.insert(
            "upload_config".into(),
            vec!["https://upcfg.zaloapp.com/api/v1/video/upload-config".into()],
        );
        with_map.apply_service_map(incoming, 1_700_000_000_000);
        assert_eq!(
            resolve_upload_config_candidates(&with_map),
            vec![
                "https://upcfg.zaloapp.com/api/v1/video/upload-config".to_owned(),
                "https://photo.api.zaloapp.com/api/v1/video/upload-config".to_owned(),
                "https://photo2.api.zaloapp.com/api/v1/video/upload-config".to_owned(),
                DEFAULT_UPLOAD_CONFIG_URL.to_owned(),
            ]
        );
    }
}
