//! Khách hàng OpenAI-compatible (`/models` và `/chat/completions`, không bao giờ gửi `tools`).
use std::time::Instant;
use serde_json::{Value, json};
use crate::net_guard;
use super::{AiCallError, MAX_BODY_BYTES, MAX_TOKENS_CAP, error_contains_blocked};

const MAX_MODELS: usize = 500;
const MAX_MODEL_ID_CHARS: usize = 200;

#[derive(Debug, Clone)]
pub struct ModelsResult {
    pub models: Vec<String>,
    pub resolved_base_url: String,
    pub http_status: u16,
    pub latency_ms: u64,
}

#[derive(Debug, Clone)]
pub struct ChatResult {
    pub text: String,
    pub model: String,
    pub latency_ms: u64,
    pub http_status: u16,
}

fn has_version_segment(path: &str) -> bool {
    let clean = path.trim_end_matches('/');
    clean.ends_with("/v1")
        || clean.ends_with("/v1beta/openai")
        || clean.contains("/v1/")
        || clean.contains("/v1beta/openai/")
}

enum ModelsOutcome {
    Ok(ModelsResult),
    NotFound,
    Err(AiCallError),
}

async fn fetch_models_once(
    base_url: &str,
    api_key: Option<&str>,
    ralo_port: u16,
    timeout_s: u64,
) -> ModelsOutcome {
    let base_trimmed = base_url.trim().trim_end_matches('/');
    let url = match net_guard::validate_ai_url(base_trimmed, ralo_port) {
        Ok(u) => u,
        Err(code) => return ModelsOutcome::Err(AiCallError::connect(code)),
    };
    let client = match net_guard::build_ai_client(&url, ralo_port, timeout_s) {
        Ok(c) => c,
        Err(code) => return ModelsOutcome::Err(AiCallError::connect(code)),
    };
    let endpoint = format!("{base_trimmed}/models");
    let started = Instant::now();
    let mut req = client.get(&endpoint).header("Accept", "application/json");
    if let Some(key) = api_key.map(str::trim).filter(|k| !k.is_empty()) {
        req = req.header("Authorization", format!("Bearer {key}"));
    }
    let resp = match req.send().await {
        Ok(r) => r,
        Err(e) => {
            let code = if e.is_timeout() {
                "ai_het_gio"
            } else if error_contains_blocked(&e) {
                "ai_dich_bi_chan"
            } else {
                "ai_ket_noi_loi"
            };
            return ModelsOutcome::Err(AiCallError::connect(code));
        }
    };
    let status = resp.status();
    let code = status.as_u16();
    if status.is_redirection() {
        return ModelsOutcome::Err(AiCallError::connect("ai_chuyen_huong_bi_chan"));
    }
    if code == 401 || code == 403 {
        return ModelsOutcome::Err(AiCallError::auth("xac_thuc_that_bai"));
    }
    if code == 404 {
        return ModelsOutcome::NotFound;
    }
    if !status.is_success() {
        return ModelsOutcome::Err(AiCallError::at("models", "nguon_ai_loi", false, None, None));
    }
    let body = match net_guard::read_response_capped(resp, MAX_BODY_BYTES).await {
        Ok(b) => b,
        Err(err_code) => {
            return ModelsOutcome::Err(AiCallError::at("models", err_code, false, None, None));
        }
    };
    let parsed: Value = match serde_json::from_slice(&body) {
        Ok(v) => v,
        Err(_) => {
            return ModelsOutcome::Err(AiCallError::at(
                "models",
                "phan_hoi_khong_hop_le",
                false,
                None,
                None,
            ));
        }
    };
    let Some(data) = parsed.get("data").and_then(Value::as_array) else {
        return ModelsOutcome::Err(AiCallError::at(
            "models",
            "phan_hoi_khong_hop_le",
            false,
            None,
            None,
        ));
    };
    let models: Vec<String> = data
        .iter()
        .filter_map(|item| item.get("id").and_then(Value::as_str))
        .map(str::trim)
        .filter(|id| !id.is_empty() && id.chars().count() <= MAX_MODEL_ID_CHARS)
        .take(MAX_MODELS)
        .map(str::to_owned)
        .collect();
    let latency_ms = started.elapsed().as_millis() as u64;
    ModelsOutcome::Ok(ModelsResult {
        models,
        resolved_base_url: base_trimmed.to_owned(),
        http_status: code,
        latency_ms,
    })
}

pub async fn list_models(
    base_url: &str,
    api_key: Option<&str>,
    ralo_port: u16,
    timeout_s: u64,
) -> Result<ModelsResult, AiCallError> {
    let base_trimmed = base_url.trim().trim_end_matches('/');
    let url = net_guard::validate_ai_url(base_trimmed, ralo_port)
        .map_err(AiCallError::connect)?;
    match fetch_models_once(base_trimmed, api_key, ralo_port, timeout_s).await {
        ModelsOutcome::Ok(res) => Ok(res),
        ModelsOutcome::Err(e) => Err(e),
        ModelsOutcome::NotFound => {
            if !has_version_segment(url.path()) {
                let fallback_base = format!("{base_trimmed}/v1");
                match fetch_models_once(&fallback_base, api_key, ralo_port, timeout_s).await {
                    ModelsOutcome::Ok(res) => Ok(res),
                    ModelsOutcome::Err(e) => Err(e),
                    ModelsOutcome::NotFound => {
                        Err(AiCallError::at("models", "nguon_ai_loi", false, None, None))
                    }
                }
            } else {
                Err(AiCallError::at("models", "nguon_ai_loi", false, None, None))
            }
        }
    }
}

fn extract_chat_text(parsed: &Value) -> Option<String> {
    let content = parsed
        .get("choices")
        .and_then(Value::as_array)
        .and_then(|arr| arr.first())
        .and_then(|c| c.get("message"))
        .and_then(|m| m.get("content"))?;
    if let Some(s) = content.as_str() {
        let trimmed = s.trim();
        if !trimmed.is_empty() {
            return Some(trimmed.to_owned());
        }
        return None;
    }
    if let Some(parts) = content.as_array() {
        let mut out = String::new();
        for p in parts {
            if let Some(t) = p.get("text").and_then(Value::as_str) {
                out.push_str(t);
            }
        }
        let trimmed = out.trim();
        if !trimmed.is_empty() {
            return Some(trimmed.to_owned());
        }
    }
    None
}

/// Mô hình dừng vì hết `max_tokens` (finish_reason=length) ⇒ lỗi `phan_hoi_bi_cat`, không bao giờ gửi câu cụt
/// (19/12 thật: tự trả lời dừng giữa chữ «**Thi»). Người dùng tăng «Giới hạn token» của nguồn AI, như LLM trên HA.
pub async fn chat(
    base_url: &str,
    api_key: Option<&str>,
    model: &str,
    system: &str,
    user: &str,
    max_tokens: u32,
    ralo_port: u16,
    timeout_s: u64,
) -> Result<ChatResult, AiCallError> {
    let base_trimmed = base_url.trim().trim_end_matches('/');
    let url = net_guard::validate_ai_url(base_trimmed, ralo_port)
        .map_err(AiCallError::connect)?;
    let client = net_guard::build_ai_client(&url, ralo_port, timeout_s)
        .map_err(AiCallError::connect)?;
    let endpoint = format!("{base_trimmed}/chat/completions");
    let mut payload = json!({
        "model": model,
        "messages": [
            {"role": "system", "content": system},
            {"role": "user", "content": user}
        ],
        "temperature": 0.2,
        "stream": false
    });
    if max_tokens > 0 {
        payload["max_tokens"] = json!(max_tokens.min(MAX_TOKENS_CAP));
    }
    let raw = serde_json::to_vec(&payload).unwrap();
    let started = Instant::now();
    let mut req = client
        .post(&endpoint)
        .header("Content-Type", "application/json")
        .header("Accept", "application/json")
        .body(raw);
    if let Some(key) = api_key.map(str::trim).filter(|k| !k.is_empty()) {
        req = req.header("Authorization", format!("Bearer {key}"));
    }
    let resp = match req.send().await {
        Ok(r) => r,
        Err(e) => {
            if e.is_timeout() {
                return Err(AiCallError::at(
                    "chat",
                    "ai_het_gio",
                    false,
                    None,
                    Some(started.elapsed().as_millis() as u64),
                ));
            }
            let code = if error_contains_blocked(&e) {
                "ai_dich_bi_chan"
            } else {
                "ai_ket_noi_loi"
            };
            return Err(AiCallError::connect(code));
        }
    };
    let status = resp.status();
    let code = status.as_u16();
    let latency_ms = started.elapsed().as_millis() as u64;
    if status.is_redirection() {
        return Err(AiCallError::connect("ai_chuyen_huong_bi_chan"));
    }
    if code == 401 || code == 403 {
        return Err(AiCallError::auth("xac_thuc_that_bai"));
    }
    if !status.is_success() {
        return Err(AiCallError::at(
            "chat",
            "nguon_ai_loi",
            true,
            Some(code),
            Some(latency_ms),
        ));
    }
    let body = net_guard::read_response_capped(resp, MAX_BODY_BYTES)
        .await
        .map_err(|err_code| {
            AiCallError::at("chat", err_code, true, Some(code), Some(latency_ms))
        })?;
    let parsed: Value = serde_json::from_slice(&body).map_err(|_| {
        AiCallError::at(
            "chat",
            "phan_hoi_khong_hop_le",
            true,
            Some(code),
            Some(latency_ms),
        )
    })?;
    if parsed
        .get("choices")
        .and_then(Value::as_array)
        .and_then(|arr| arr.first())
        .and_then(|c| c.get("finish_reason"))
        .and_then(Value::as_str)
        == Some("length")
    {
        return Err(AiCallError::at("chat", "phan_hoi_bi_cat", true, Some(code), Some(latency_ms)));
    }
    let text = extract_chat_text(&parsed).ok_or_else(|| {
        AiCallError::at("chat", "phan_hoi_rong", true, Some(code), Some(latency_ms))
    })?;
    let reply_model = parsed
        .get("model")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty() && s.chars().count() <= MAX_MODEL_ID_CHARS)
        .unwrap_or(model)
        .to_owned();
    Ok(ChatResult {
        text,
        model: reply_model,
        latency_ms: started.elapsed().as_millis() as u64,
        http_status: code,
    })
}
