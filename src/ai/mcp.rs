//! Khách hàng MCP (HTTP JSON-RPC 2.0) và gọi OpenAI `/chat/completions` có `tools`.
use std::{collections::HashSet, time::Instant};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use crate::net_guard;
use super::{
    AiCallError, MAX_BODY_BYTES, MAX_TOKENS_CAP, error_contains_blocked, sanitize_untrusted_text,
};

pub const DEFAULT_MCP_TIMEOUT_S: u64 = 15_u64;
pub const MAX_MCP_TIMEOUT_S: u64 = 60_u64;
pub const MAX_MCP_TOOLS: usize = 64_usize;
pub const MAX_TOOL_RESULT_CHARS: usize = 12_000_usize;
pub const MAX_TOOL_ROUNDS: usize = 4_usize;
pub const MAX_TOOL_CALLS_PER_ROUND: usize = 8_usize;
const MAX_MODEL_ID_CHARS: usize = 200_usize;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ToolDef {
    pub name: String,
    pub description: String,
    pub input_schema: Value,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct McpError {
    pub code: &'static str,
    pub http_status: Option<u16>,
}

impl McpError {
    pub fn new(code: &'static str) -> Self {
        Self {
            code,
            http_status: None,
        }
    }

    pub fn with_status(code: &'static str, http_status: Option<u16>) -> Self {
        Self { code, http_status }
    }
}

#[derive(Debug, Clone)]
pub struct ToolCall {
    pub id: String,
    pub name: String,
    pub arguments_raw: String,
    pub arguments: Value,
}

#[derive(Debug, Clone)]
pub struct ToolChatTurn {
    pub text: Option<String>,
    pub tool_calls: Vec<ToolCall>,
    pub raw_assistant_content: Value,
    pub model: String,
    pub latency_ms: u64,
    pub http_status: u16,
}

pub fn valid_tool_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 128_usize
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-' || b == b'.')
}

async fn post_jsonrpc(
    url_raw: &str,
    auth: Option<&str>,
    allow_private: bool,
    ralo_port: u16,
    timeout_s: u64,
    method: &str,
    params: Value,
) -> Result<Value, McpError> {
    let url_trimmed = url_raw.trim();
    let url = net_guard::validate_mcp_url(url_trimmed, ralo_port, allow_private)
        .map_err(McpError::new)?;
    let client = net_guard::build_mcp_client(&url, ralo_port, allow_private, timeout_s)
        .map_err(McpError::new)?;

    let payload = json!({
        "jsonrpc": "2.0",
        "id": 1_u64,
        "method": method,
        "params": params,
    });
    let raw = serde_json::to_vec(&payload).unwrap();
    let mut req = client
        .post(url)
        .header("Content-Type", "application/json")
        .header("Accept", "application/json")
        .body(raw);
    if let Some(token) = auth.map(str::trim).filter(|t| !t.is_empty()) {
        req = req.header("Authorization", format!("Bearer {token}"));
    }

    let resp = match req.send().await {
        Ok(r) => r,
        Err(e) => {
            let code = if e.is_timeout() {
                "mcp_het_gio"
            } else if error_contains_blocked(&e) {
                "ai_dich_bi_chan"
            } else {
                "mcp_ket_noi_loi"
            };
            return Err(McpError::new(code));
        }
    };

    let status = resp.status();
    let code = status.as_u16();
    if status.is_redirection() {
        return Err(McpError::new("ai_chuyen_huong_bi_chan"));
    }
    if code == 401_u16 || code == 403_u16 {
        return Err(McpError::with_status("mcp_xac_thuc_that_bai", Some(code)));
    }
    if !status.is_success() {
        return Err(McpError::with_status("mcp_loi_http", Some(code)));
    }

    let body = net_guard::read_response_capped(resp, MAX_BODY_BYTES)
        .await
        .map_err(|err_code| {
            let mapped = match err_code {
                "ai_het_gio" => "mcp_het_gio",
                "ai_than_qua_lon" => "mcp_than_qua_lon",
                _ => "mcp_doc_than_loi",
            };
            McpError::with_status(mapped, Some(code))
        })?;

    let parsed: Value = serde_json::from_slice(&body)
        .map_err(|_| McpError::with_status("mcp_phan_hoi_khong_hop_le", Some(code)))?;
    if parsed.get("error").is_some_and(|e| !e.is_null()) {
        return Err(McpError::with_status("mcp_loi_rpc", Some(code)));
    }

    Ok(parsed.get("result").cloned().unwrap_or(parsed))
}

pub async fn list_tools(
    url: &str,
    auth: Option<&str>,
    allow_private: bool,
    ralo_port: u16,
    timeout_s: u64,
) -> Result<Vec<ToolDef>, McpError> {
    let result = post_jsonrpc(
        url,
        auth,
        allow_private,
        ralo_port,
        timeout_s,
        "tools/list",
        json!({}),
    )
    .await?;

    let Some(arr) = result.get("tools").and_then(Value::as_array) else {
        return Err(McpError::new("mcp_phan_hoi_khong_hop_le"));
    };

    let mut seen: HashSet<String> = HashSet::new();
    let mut tools: Vec<ToolDef> = Vec::new();
    for item in arr {
        if tools.len() >= MAX_MCP_TOOLS {
            break;
        }
        let Some(raw_name) = item.get("name").and_then(Value::as_str) else {
            continue;
        };
        let name = raw_name.trim();
        if !valid_tool_name(name) || !seen.insert(name.to_owned()) {
            continue;
        }
        let raw_desc = item
            .get("description")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim();
        let description: String = sanitize_untrusted_text(raw_desc)
            .chars()
            .take(500_usize)
            .collect();
        let input_schema = item
            .get("inputSchema")
            .or_else(|| item.get("input_schema"))
            .filter(|v| v.is_object())
            .cloned()
            .unwrap_or_else(|| json!({ "type": "object", "properties": {} }));
        tools.push(ToolDef {
            name: name.to_owned(),
            description,
            input_schema,
        });
    }

    Ok(tools)
}

pub async fn call_tool(
    url: &str,
    auth: Option<&str>,
    allow_private: bool,
    name: &str,
    args_json: Value,
    ralo_port: u16,
    timeout_s: u64,
) -> Result<String, McpError> {
    let trimmed_name = name.trim();
    if !valid_tool_name(trimmed_name) {
        return Err(McpError::new("mcp_ten_cong_cu_khong_hop_le"));
    }
    let arguments = if args_json.is_object() {
        args_json
    } else {
        json!({})
    };

    let result = post_jsonrpc(
        url,
        auth,
        allow_private,
        ralo_port,
        timeout_s,
        "tools/call",
        json!({
            "name": trimmed_name,
            "arguments": arguments,
        }),
    )
    .await?;

    if result.get("isError").and_then(Value::as_bool) == Some(true) {
        return Err(McpError::new("mcp_loi_cong_cu"));
    }

    let mut out = String::new();
    if let Some(content) = result.get("content").and_then(Value::as_array) {
        for item in content {
            let is_text = match item.get("type").and_then(Value::as_str) {
                None => true,
                Some(t) => t == "text",
            };
            if is_text && let Some(txt) = item.get("text").and_then(Value::as_str) {
                if !out.is_empty() {
                    out.push('\n');
                }
                out.push_str(txt);
            }
        }
    }
    if out.is_empty()
        && let Some(txt) = result.get("text").and_then(Value::as_str)
    {
        out.push_str(txt);
    }

    let cleaned: String = sanitize_untrusted_text(out.trim())
        .chars()
        .take(MAX_TOOL_RESULT_CHARS)
        .collect();
    Ok(cleaned)
}

pub fn tools_to_openai_json(tools: &[ToolDef]) -> Vec<Value> {
    tools
        .iter()
        .map(|t| {
            json!({
                "type": "function",
                "function": {
                    "name": t.name,
                    "description": t.description,
                    "parameters": t.input_schema,
                }
            })
        })
        .collect()
}

fn extract_message_text(content: &Value) -> Option<String> {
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
pub async fn chat_with_tools(
    base_url: &str,
    api_key: Option<&str>,
    model: &str,
    messages: &[Value],
    tools: &[Value],
    max_tokens: u32,
    ralo_port: u16,
    timeout_s: u64,
) -> Result<ToolChatTurn, AiCallError> {
    let base_trimmed = base_url.trim().trim_end_matches('/');
    let url = net_guard::validate_ai_url(base_trimmed, ralo_port).map_err(AiCallError::connect)?;
    let client = net_guard::build_ai_client(&url, ralo_port, timeout_s)
        .map_err(AiCallError::connect)?;
    let endpoint = format!("{base_trimmed}/chat/completions");

    let mut payload = json!({
        "model": model,
        "messages": messages,
        "temperature": 0.2_f64,
        "stream": false
    });
    if max_tokens > 0 {
        payload["max_tokens"] = json!(max_tokens.min(MAX_TOKENS_CAP));
    }
    if !tools.is_empty()
        && let Some(obj) = payload.as_object_mut()
    {
        obj.insert("tools".to_owned(), Value::Array(tools.to_vec()));
        obj.insert("tool_choice".to_owned(), json!("auto"));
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
    if code == 401_u16 || code == 403_u16 {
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

    let Some(msg) = parsed
        .get("choices")
        .and_then(Value::as_array)
        .and_then(|arr| arr.first())
        .and_then(|c| c.get("message"))
    else {
        return Err(AiCallError::at(
            "chat",
            "phan_hoi_khong_hop_le",
            true,
            Some(code),
            Some(latency_ms),
        ));
    };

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
    let raw_assistant_content = msg.get("content").cloned().unwrap_or(Value::Null);
    let text = extract_message_text(&raw_assistant_content);

    let mut tool_calls: Vec<ToolCall> = Vec::new();
    if let Some(arr) = msg.get("tool_calls").and_then(Value::as_array) {
        for (idx, item) in arr.iter().take(MAX_TOOL_CALLS_PER_ROUND).enumerate() {
            let Some(func) = item.get("function") else {
                continue;
            };
            let Some(raw_name) = func.get("name").and_then(Value::as_str) else {
                continue;
            };
            let tool_name = raw_name.trim();
            if !valid_tool_name(tool_name) {
                continue;
            }
            let id = item
                .get("id")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .unwrap_or_else(|| format!("call_{idx}"));
            let (arguments_raw, arguments) = match func.get("arguments") {
                Some(Value::String(s)) => {
                    let val = serde_json::from_str::<Value>(s).unwrap_or_else(|_| json!({}));
                    (s.clone(), val)
                }
                Some(val @ Value::Object(_)) => (val.to_string(), val.clone()),
                _ => ("{}".to_owned(), json!({})),
            };
            tool_calls.push(ToolCall {
                id,
                name: tool_name.to_owned(),
                arguments_raw,
                arguments,
            });
        }
    }

    if tool_calls.is_empty() && text.is_none() {
        return Err(AiCallError::at(
            "chat",
            "phan_hoi_rong",
            true,
            Some(code),
            Some(latency_ms),
        ));
    }

    let reply_model = parsed
        .get("model")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty() && s.chars().count() <= MAX_MODEL_ID_CHARS)
        .unwrap_or(model)
        .to_owned();

    Ok(ToolChatTurn {
        text,
        tool_calls,
        raw_assistant_content,
        model: reply_model,
        latency_ms: started.elapsed().as_millis() as u64,
        http_status: code,
    })
}
