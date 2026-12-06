//! Khách hàng Home Assistant Conversation API (`/api/` và `/api/conversation/process`).
use std::time::Instant;
use reqwest::{Client, Url};
use serde_json::{Value, json};
use crate::net_guard;
use super::{AiCallError, MAX_BODY_BYTES, error_contains_blocked, openai::ChatResult};

pub const SUPERVISOR_BASE: &str = "http://supervisor/core";

#[derive(Debug, Clone)]
pub struct HaCheckResult {
    pub http_status: u16,
    pub latency_ms: u64,
}

pub fn supervisor_token() -> Option<String> {
    std::env::var("SUPERVISOR_TOKEN")
        .ok()
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
}

pub fn is_supervisor_url(raw: &str) -> bool {
    let Ok(url) = Url::parse(raw.trim()) else {
        return false;
    };
    url.scheme() == "http"
        && url
            .host_str()
            .is_some_and(|h| h.eq_ignore_ascii_case("supervisor"))
        && url.port().is_none()
        && matches!(url.path(), "/core" | "/core/")
        && url.username().is_empty()
        && url.password().is_none()
        && url.query().is_none()
        && url.fragment().is_none()
}

pub fn validate_agent_id(agent_id: &str) -> Result<String, &'static str> {
    let trimmed = agent_id.trim();
    if trimmed.is_empty() {
        return Err("ha_thieu_agent_id");
    }
    if trimmed.eq_ignore_ascii_case("conversation.home_assistant") {
        return Err("ha_agent_khong_an_toan");
    }
    if trimmed.chars().count() > 200 || trimmed.chars().any(char::is_control) {
        return Err("ha_agent_khong_hop_le");
    }
    Ok(trimmed.to_owned())
}

pub fn resolve_ha_client_and_token(
    base_url: &str,
    manual_token: Option<&str>,
    supervisor_tok: Option<&str>,
    ralo_port: u16,
    timeout_s: u64,
) -> Result<(Client, String, Option<String>), &'static str> {
    let trimmed = base_url.trim().trim_end_matches('/');
    if is_supervisor_url(trimmed) {
        let tok = supervisor_tok
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .ok_or("ha_thieu_supervisor_token")?;
        let client = net_guard::build_supervisor_client(timeout_s)?;
        Ok((client, SUPERVISOR_BASE.to_owned(), Some(tok)))
    } else {
        let url = net_guard::validate_ai_url(trimmed, ralo_port)?;
        let client = net_guard::build_ai_client(&url, ralo_port, timeout_s)?;
        let tok = manual_token
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        Ok((client, trimmed.to_owned(), tok))
    }
}

fn is_non_empty_success_field(val: Option<&Value>) -> bool {
    let Some(s) = val else {
        return false;
    };
    match s {
        Value::Array(a) => !a.is_empty(),
        Value::Object(o) => !o.is_empty(),
        Value::String(st) => !st.trim().is_empty(),
        Value::Bool(b) => *b,
        Value::Number(_) => true,
        Value::Null => false,
    }
}

pub async fn check_api_with(
    base_url: &str,
    manual_token: Option<&str>,
    supervisor_tok: Option<&str>,
    ralo_port: u16,
    timeout_s: u64,
) -> Result<HaCheckResult, AiCallError> {
    let (client, resolved_base, tok) =
        resolve_ha_client_and_token(base_url, manual_token, supervisor_tok, ralo_port, timeout_s)
            .map_err(AiCallError::connect)?;
    let endpoint = format!("{resolved_base}/api/");
    let started = Instant::now();
    let mut req = client.get(&endpoint).header("Accept", "application/json");
    if let Some(ref key) = tok {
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
        return Err(AiCallError::connect("nguon_ai_loi"));
    }
    let body = net_guard::read_response_capped(resp, MAX_BODY_BYTES)
        .await
        .map_err(|err_code| AiCallError::at("connect", err_code, false, None, None))?;
    let parsed: Value = serde_json::from_slice(&body)
        .map_err(|_| AiCallError::at("connect", "phan_hoi_khong_hop_le", false, None, None))?;
    if !parsed.is_object() {
        return Err(AiCallError::at(
            "connect",
            "phan_hoi_khong_hop_le",
            false,
            None,
            None,
        ));
    }
    Ok(HaCheckResult {
        http_status: code,
        latency_ms,
    })
}

pub async fn check_api(
    base_url: &str,
    manual_token: Option<&str>,
    ralo_port: u16,
    timeout_s: u64,
) -> Result<HaCheckResult, AiCallError> {
    let sup = supervisor_token();
    check_api_with(base_url, manual_token, sup.as_deref(), ralo_port, timeout_s).await
}

pub async fn process_with(
    base_url: &str,
    manual_token: Option<&str>,
    supervisor_tok: Option<&str>,
    agent_id: &str,
    prompt: &str,
    conversation_id: Option<&str>,
    ralo_port: u16,
    timeout_s: u64,
) -> Result<ChatResult, AiCallError> {
    let valid_agent = validate_agent_id(agent_id).map_err(AiCallError::connect)?;
    let (client, resolved_base, tok) =
        resolve_ha_client_and_token(base_url, manual_token, supervisor_tok, ralo_port, timeout_s)
            .map_err(AiCallError::connect)?;
    let endpoint = format!("{resolved_base}/api/conversation/process");
    let mut payload = json!({
        "text": prompt,
        "language": "vi",
        "agent_id": valid_agent,
    });
    if let Some(cid) = conversation_id.filter(|s| !s.trim().is_empty()) {
        payload["conversation_id"] = json!(cid.trim());
    }
    let raw = serde_json::to_vec(&payload).unwrap();
    let started = Instant::now();
    let mut req = client
        .post(&endpoint)
        .header("Content-Type", "application/json")
        .header("Accept", "application/json")
        .body(raw);
    if let Some(ref key) = tok {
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
    let resp_obj = &parsed["response"];
    let response_type = resp_obj["response_type"].as_str().unwrap_or("");
    let success_non_empty = is_non_empty_success_field(
        resp_obj.get("data").and_then(|d| d.get("success")),
    );
    if response_type == "action_done" || success_non_empty {
        return Err(AiCallError::action_done(code, latency_ms));
    }
    let speech = resp_obj["speech"]["plain"]["speech"]
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| {
            AiCallError::at("chat", "phan_hoi_rong", true, Some(code), Some(latency_ms))
        })?;
    Ok(ChatResult {
        text: speech.to_owned(),
        model: valid_agent,
        latency_ms: started.elapsed().as_millis() as u64,
        http_status: code,
    })
}

pub async fn process(
    base_url: &str,
    manual_token: Option<&str>,
    agent_id: &str,
    prompt: &str,
    conversation_id: Option<&str>,
    ralo_port: u16,
    timeout_s: u64,
) -> Result<ChatResult, AiCallError> {
    let sup = supervisor_token();
    process_with(
        base_url,
        manual_token,
        sup.as_deref(),
        agent_id,
        prompt,
        conversation_id,
        ralo_port,
        timeout_s,
    )
    .await
}
