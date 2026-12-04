//! Service gateway transport; policy, session encryption and decoding stay in their owners.
use std::{collections::BTreeMap, time::Duration};
use serde::Deserialize;
use serde_json::Value;
use super::{chat::{Chat, Error}, crypto, http};

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub(crate) enum Method { Get, Post, PostQuery }

#[derive(Deserialize)]
#[serde(untagged)]
pub(crate) enum Host {
    Pc(String),
    Service { service: String, fallback: Option<String> },
}

impl Host {
    pub(crate) fn resolve(&self, chat: &Chat) -> Result<Option<String>, Error> {
        let raw = match self {
            Self::Pc(name) => Some(match name.as_str() {
                "chat" => super::chat::CHAT,
                "group" => super::chat::GROUP,
                "file" => super::chat::FILES,
                "friend" => "https://tt-friend-wpa.chat.zalo.me",
                "profile" => "https://profile-wpa.zalo.me",
                "alias" => "https://alias-wpa.api.zalo.me",
                "convers" => "https://tt-convers-wpa.chat.zalo.me",
                "board" => "https://groupboard-wpa.api.zalo.me",
                "sticker" => "https://sticker-wpa.zalo.me",
                "label" => "https://label-wpa.api.zalo.me",
                "auth" => "https://wpa.zalo.me",
                _ => return Err(Error::Protocol("dich_vu_khong_hop_le")),
            }),
            Self::Service { service, fallback } => chat.session.service(service)
                .filter(|s| !s.trim().is_empty()).or(fallback.as_deref()),
        };
        let Some(raw) = raw else { return Ok(None); };
        if matches!(self, Self::Pc(_)) {
            return Ok(Some(raw.to_owned()));
        }
        let host = if raw.contains("://") { raw.trim().to_owned() } else { format!("https://{}", raw.trim()) };
        let url = chat.endpoints.server_url(&host)?;
        if url.path() != "/" || url.query().is_some() || url.fragment().is_some() {
            return Err(Error::Http(http::Error::BlockedUrl));
        }
        Ok(Some(host.trim_end_matches('/').to_owned()))
    }
}

async fn send_wire(
    chat: &Chat,
    method: Method,
    mut url: reqwest::Url,
    encoded: Option<String>,
    headers: &[(&str, &str)],
) -> Result<(reqwest::StatusCode, Value), Error> {
    let form = if matches!(method, Method::Post) {
        encoded
            .map(|enc| {
                format!(
                    "params={}",
                    percent_encoding::utf8_percent_encode(&enc, percent_encoding::NON_ALPHANUMERIC)
                )
            })
            .unwrap_or_default()
    } else {
        if let Some(enc) = encoded {
            url.query_pairs_mut().append_pair("params", &enc);
        }
        String::new()
    };
    let timeout = Duration::from_secs(30);
    let res = if headers.is_empty() {
        if matches!(method, Method::Get) {
            chat.http.get_json(url, timeout).await?
        } else {
            chat.http.post_form(url, form, timeout).await?
        }
    } else {
        // Biến thể *_with_headers không tự gắn Origin (send_origin=false) — gắn tay
        // đúng giá trị get_json/post_form vẫn gửi để chỉ THÊM header, không đổi gì khác.
        let mut all = headers.to_vec();
        all.push(("origin", "https://chat.zalo.me"));
        if matches!(method, Method::Get) {
            chat.http.get_json_with_headers(url, &all, timeout).await?
        } else {
            chat.http.post_form_with_headers(url, form, &all, timeout).await?
        }
    };
    Ok(res)
}

pub(crate) async fn request(chat: &Chat, method: Method, host: &str, path: &str,
    params: Option<&Value>, encrypted: bool, query: &BTreeMap<String, Value>) -> Result<Value, Error> {
    chat.active()?;
    let mut url = chat.url(host, path)?;
    for (key, value) in query {
        url.query_pairs_mut().append_pair(key, &scalar(value));
    }
    let encoded = if encrypted {
        params.map(|p| crypto::session_encrypt(chat.session.encryption_key(), p)).transpose()?
    } else {
        if let Some(params) = params.and_then(Value::as_object) {
            for (key, value) in params {
                if value.is_string() || value.is_number() || value.is_boolean() {
                    url.query_pairs_mut().append_pair(key, &scalar(value));
                }
            }
        }
        None
    };
    let (status, payload) = send_wire(chat, method, url, encoded, &[]).await?;
    chat.decode(status, payload)
}

pub(crate) async fn request_empty_aes(
    chat: &Chat,
    method: Method,
    host: &str,
    path: &str,
    query: &BTreeMap<String, Value>,
) -> Result<Value, Error> {
    chat.active()?;
    let mut url = chat.url(host, path)?;
    for (key, value) in query {
        url.query_pairs_mut().append_pair(key, &scalar(value));
    }
    let enc = crypto::session_encrypt_bytes(chat.session.encryption_key(), b"")?;
    let (status, payload) = send_wire(chat, method, url, Some(enc), &[]).await?;
    chat.decode(status, payload)
}

/// Gọi dịch vụ Cloud bằng khoá riêng (enk của viewer key) theo định dạng PC `98yS`
/// (IV 16 byte ngẫu nhiên gắn đầu bản mã AES-CBC-PKCS7): mã hoá `params` và giải mã trả lời
/// bằng `raw_key`; `headers` mang viewer key như PC (`cloud-viewer-key` / `zfamily-viewer-key`).
/// `params = None` ⇒ không gửi `params` (PC gọi các lệnh đọc Cloud chỉ với zpw_ver/zpw_type).
pub(crate) async fn request_with_key(
    chat: &Chat,
    method: Method,
    host: &str,
    path: &str,
    params: Option<&Value>,
    raw_key: Option<&str>,
    headers: &[(&str, &str)],
) -> Result<Value, Error> {
    chat.active()?;
    let url = chat.url(host, path)?;
    let key = raw_key
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| chat.session.encryption_key());
    let encoded = params
        .map(|p| crypto::encrypt_cloud_with_key(key, p))
        .transpose()?;
    let (status, payload) = send_wire(chat, method, url, encoded, headers).await?;
    if status != reqwest::StatusCode::OK {
        return Err(Error::Status(status.as_u16()));
    }
    Ok(crypto::decrypt_cloud_with_key(&payload, key)?)
}

// urllib.urlencode renders booleans as Python's True/False.
fn scalar(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        Value::Bool(true) => "True".into(),
        Value::Bool(false) => "False".into(),
        _ => value.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex, atomic::AtomicBool};
    use axum::{Json, Router, extract::Request, routing::any};
    use serde_json::json;
    use super::*;
    use crate::{
        test_support::FakeZalo,
        zalo::{file_async::FileAsync, http::{ZaloEndpoints, ZaloHttp}, session::Session},
    };

    #[tokio::test]
    async fn post_unencrypted_sends_http_post_with_query_params() {
        let seen = Arc::new(Mutex::new(Vec::<(String, String)>::new()));
        let log = seen.clone();
        let fake = FakeZalo::spawn(Router::new().route("/svc", any(move |req: Request| {
            let log = log.clone();
            async move {
                log.lock().unwrap().push((
                    req.method().as_str().to_owned(),
                    req.uri().query().unwrap_or("").to_owned(),
                ));
                Json(json!({"error_code": 0, "data": {"ok": true}}))
            }
        }))).await;
        let endpoints = ZaloEndpoints::loopback(fake.addr);
        let http = Arc::new(ZaloHttp::new(endpoints.clone(), "fake-agent").unwrap());
        let session: Session = serde_json::from_value(json!({
            "uid": "u1", "zpw_sek": "fake-cookie", "client": "web"
        })).unwrap();
        let chat = Chat::new(
            http,
            endpoints,
            session,
            (30, 695),
            Arc::new(AtomicBool::new(true)),
            Arc::new(FileAsync::default()),
        );
        let params = json!({"foo": "bar", "flag": true});
        let res = request(&chat, Method::Post, "https://chat-wpa.zalo.me", "/svc", Some(&params), false, &BTreeMap::new())
            .await
            .unwrap();
        assert_eq!(res, json!({"ok": true}));
        let captured = seen.lock().unwrap();
        assert_eq!(captured.len(), 1);
        assert_eq!(captured[0].0, "POST");
        assert!(captured[0].1.contains("foo=bar"));
        assert!(captured[0].1.contains("flag=True"));
    }
}
