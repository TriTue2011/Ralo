use serde::Deserialize;
use serde_json::{Value, json};
use std::{collections::BTreeMap, sync::LazyLock};

use super::{bad, builders, id, ids, send, zca};
use crate::zalo::{chat::{Chat, new_client_id}, svc_transport};
pub(super) use crate::zalo::svc_transport::{Host, Method};
use axum::response::Response;

#[derive(Deserialize)]
pub(super) struct Wire {
    pub(super) endpoint: Endpoint,
    group: Option<Endpoint>,
    #[serde(default)]
    params: Value,
    group_params: Option<Value>,
    builder: Option<String>,
    #[serde(default)]
    require_confirm: bool,
    #[serde(default)]
    no_params: bool,
    #[serde(default)]
    raw_empty_params: bool,
}

impl Wire {
    pub(super) fn uses_thread(&self) -> bool {
        self.builder.is_some()
            || self.group.is_some()
            || self.group_params.is_some()
            || template_uses_thread(&self.params)
    }
}

fn template_uses_thread(v: &Value) -> bool {
    match v {
        Value::Object(map) => map.values().any(template_uses_thread),
        Value::Array(arr) => matches!(arr.first().and_then(Value::as_str), Some("thread" | "group"))
            || arr.iter().any(template_uses_thread),
        _ => false,
    }
}

#[derive(Deserialize)]
pub(super) struct Endpoint(pub(super) Method, pub(super) Host, pub(super) String);

#[derive(Deserialize)]
pub(super) struct Entry {
    pub(super) thread: String,
    pub(super) wire: Option<Wire>,
    pub(super) legacy: Option<bool>,
    #[serde(default)]
    pub(super) upload: Option<bool>,
    pub(super) manual: Option<String>,
    pub(super) zca: Option<zca::Spec>,
    pub(super) python_name: Option<String>,
    #[serde(default)]
    pub(super) native: bool,
    #[serde(default)]
    pub(super) multistep: bool,
    #[serde(default)]
    pub(super) mobile_only: bool,
}

pub(super) static ENTRIES: LazyLock<BTreeMap<String, Entry>> = LazyLock::new(|| {
    serde_json::from_str(include_str!("svc_catalog.json")).expect("M9 service catalog")
});

pub(super) async fn run_with_client_id(
    chat: &Chat,
    action: &str,
    wire: &Wire,
    input: &Value,
    thread: &str,
    is_group: bool,
) -> Result<(Value, Option<u64>), Response> {
    if wire.require_confirm
        && !matches!(input.get("confirm"), Some(Value::Bool(true)))
        && input["confirm"] != "true"
        && input["confirm"] != "1"
        && input["confirm"] != 1
    {
        return Err(bad("can confirm: true"));
    }
    let endpoint = if is_group { wire.group.as_ref().unwrap_or(&wire.endpoint) } else { &wire.endpoint };
    if wire.raw_empty_params {
        let host = endpoint.1.resolve(chat).map_err(send::upstream)?
            .ok_or_else(|| super::unavailable(action, "unsupported", "Domain dịch vụ chưa có trong service map của phiên; cần đăng nhập lại để lấy map."))?;
        return svc_transport::request_empty_aes(chat, endpoint.0, &host, &endpoint.2, &BTreeMap::new())
            .await
            .map(|data| (data, None))
            .map_err(send::upstream);
    }
    let template = if is_group { wire.group_params.as_ref().unwrap_or(&wire.params) } else { &wire.params };
    let body = if let Some(builder) = &wire.builder {
        builders::build(chat, builder, input, thread, is_group).await?
    } else if template.is_null() { json!({}) } else { evaluate(template, input, thread, chat.device())?.unwrap() };
    let cid = body.get("clientId").and_then(Value::as_u64);
    let host = endpoint.1.resolve(chat).map_err(send::upstream)?
        .ok_or_else(|| super::unavailable(action, "unsupported", "Domain dịch vụ chưa có trong service map của phiên; cần đăng nhập lại để lấy map."))?;
    svc_transport::request(chat, endpoint.0, &host, &endpoint.2,
        if wire.no_params { None } else { Some(&body) }, true, &BTreeMap::new())
        .await
        .map(|data| (data, cid))
        .map_err(send::upstream)
}

pub(super) async fn run(chat: &Chat, action: &str, wire: &Wire, input: &Value, thread: &str, is_group: bool) -> Result<Value, Response> {
    run_with_client_id(chat, action, wire, input, thread, is_group).await.map(|(v, _)| v)
}

// Maps rename wire keys, arrays describe a conversion, and scalars are literal.
// None omits optional keys. This interpreter only reads templates compiled into the app.
fn evaluate(template: &Value, input: &Value, thread: &str, device: &str) -> Result<Option<Value>, Response> {
    if let Some(fields) = template.as_object() {
        let mut result = serde_json::Map::new();
        for (key, expression) in fields {
            if let Some(value) = evaluate(expression, input, thread, device)? {
                result.insert(key.clone(), value);
            }
        }
        return Ok(Some(Value::Object(result)));
    }
    let Some(expr) = template.as_array() else { return Ok(Some(template.clone())); };
    let op = expr[0].as_str().unwrap();
    let key = expr.get(1).and_then(Value::as_str).unwrap_or("");
    let mut value = input.get(key).filter(|v| !v.is_null() && *v != "");
    let required = || bad(&format!("thieu {key}"));
    let wrong_type = || bad(&format!("{key} sai kieu"));
    let number = |v: &Value| v.as_i64().or_else(|| v.as_str()?.trim().parse().ok());
    let boolean = |v: &Value| match v {
        Value::Bool(v) => Some(*v),
        Value::String(v) => match v.trim().to_ascii_lowercase().as_str() {
            "true" | "1" | "yes" | "on" => Some(true),
            "false" | "0" | "no" | "off" => Some(false),
            _ => None,
        },
        Value::Number(v) => match v.as_i64() { Some(0) => Some(false), Some(1) => Some(true), _ => None },
        _ => None,
    };
    let result = match op {
        "thread" => json!(thread),
        "imei" => json!(device),
        "client_id" => json!(new_client_id()),
        "group" => json!(expr[if input["type"] == "group" {1} else {2}]),
        "choice" => {
            let flag=input.get(key).unwrap_or(&Value::Null);
            let flag=boolean(flag).ok_or_else(wrong_type)?;
            evaluate(&expr[if flag {2} else {3}],input,thread,device)?.unwrap()
        }
        "empty_array" => json!([]),
        "optional_text" => {
            if value.is_none(){return Ok(None);}
            json!(send::text(input,key)?)
        }
        "value" => {
            if value.is_none(){expr.get(2).cloned().unwrap_or(Value::Null)}else{
                let value=value.unwrap();
                if !value.is_string()&&!value.is_number(){return Err(wrong_type());}
                value.clone()
            }
        }
        "array" => Value::Array(expr[1..].iter().map(|item| {
            evaluate(item, input, thread, device).map(|v| v.unwrap())
        }).collect::<Result<_, _>>()?),
        "json" => json!(evaluate(&expr[1], input, thread, device)?.unwrap().to_string()),
        "id" => {
            id(input, key)?;
            input[key].clone()
        }
        "text" => {
            let text = send::text(input, key)?;
            if text.trim().is_empty() && expr.len() == 2 { return Err(required()); }
            if value.is_none() { expr[2].clone() } else { json!(text) }
        }
        "phone" => {
            id(input, key)?;
            json!(phone_wire(&crate::zalo::cursor::text(&input[key])).ok_or_else(|| bad("so_dien_thoai_khong_hop_le"))?)
        }
        "optional_id" => {
            if value.is_none() { return Ok(None); }
            id(input, key)?;
            input[key].clone()
        }
        "csv" | "digits_csv" | "profile_versions" => {
            if value.is_none() {
                value = expr.get(2).and_then(Value::as_str).and_then(|alias| input.get(alias));
            }
            let mut items = ids(value.unwrap_or(&Value::Null))?;
            if items.is_empty() && expr.get(2) != Some(&Value::Bool(false)) { return Err(required()); }
            if op == "digits_csv" && items.iter().any(|s| !s.bytes().all(|b| b.is_ascii_digit())) {
                return Err(wrong_type());
            }
            if op == "profile_versions" {
                for id in &mut items { if !id.contains('_') { id.push_str("_0"); } }
            }
            json!(items)
        }
        "int" | "optional_int" | "page" => {
            if value.is_none() && op == "optional_int" { return Ok(None); }
            let raw = value.or(expr.get(2)).ok_or_else(required)?;
            if op == "page" {
                let mut n = number(raw).ok_or_else(wrong_type)?;
                let default = expr[2].as_i64().unwrap();
                let max = expr[3].as_i64().unwrap();
                n = if n == 0 { default } else { n.clamp(1, max) };
                json!(n)
            } else if let Some(n) = number(raw) {
                json!(n)
            } else {
                let u = raw.as_u64().or_else(|| raw.as_str()?.trim().parse::<u64>().ok()).ok_or_else(wrong_type)?;
                json!(u)
            }
        }
        "bool" | "bool01" | "optional_bool" => {
            if value.is_none() && op == "optional_bool" { return Ok(None); }
            let v = value.or(expr.get(2)).and_then(boolean).ok_or_else(wrong_type)?;
            if op == "bool01" { json!(u8::from(v)) } else { json!(v) }
        }
        "json_list" => {
            let value = value.ok_or_else(required)?;
            let list = if let Some(s) = value.as_str() {
                serde_json::from_str::<Value>(s).map_err(|_| wrong_type())?
            } else { value.clone() };
            if !list.is_array() { return Err(wrong_type()); }
            json!(list.to_string())
        }
        _ => unreachable!("invalid svc template operator"),
    };
    Ok(Some(result))
}

/// Chuẩn hoá số điện thoại ĐÚNG như Zalo PC trước khi gọi `/api/friend/profile/get` (cmd 11420):
/// PC luôn gửi chuỗi chỉ gồm chữ số, có mã quốc gia, không `+` — `autoSelectConversationByPhone` /
/// `_searchPhoneNumber` đổi `0xxx` → `84xxx` (compact-app-pc ≈ @7193054, @13148434), còn tìm kiếm
/// chung lấy `countryCallingCode + phone` (`getPhoneObjFromText` ≈ @20303016). Gửi nguyên `0xxx`
/// thì Zalo trả inner error_code=219. Bỏ khoảng trắng/dấu chấm/gạch/ngoặc; `+` hoặc `00` đầu là
/// tiền tố quốc tế; `0` đầu là số nội địa Việt Nam. Trả `None` nếu còn ký tự khác chữ số hoặc độ dài
/// ngoài 8–15 chữ số (E.164).
pub(super) fn phone_wire(raw: &str) -> Option<String> {
    let digits: String = raw.chars().filter(|c: &char| !matches!(*c, ' ' | '\u{a0}' | '.' | '-' | '(' | ')')).collect();
    let wire = if let Some(rest) = digits.strip_prefix('+') {
        rest.to_owned()
    } else if let Some(rest) = digits.strip_prefix("00") {
        rest.to_owned()
    } else if let Some(rest) = digits.strip_prefix('0') {
        format!("84{rest}")
    } else {
        digits
    };
    ((8..=15).contains(&wire.len()) && wire.bytes().all(|b| b.is_ascii_digit())).then_some(wire)
}

#[cfg(test)]
mod phone_tests {
    use super::phone_wire;

    #[test]
    fn phone_wire_matches_pc_normalisation() {
        // Số giả (không phải số thật): dạng nội địa, quốc tế, có dấu phân cách — đều ra 84 + 9 số.
        for raw in ["0900000000", "+84900000000", "84900000000", "0084900000000", "090 000 0000", "(090) 000.00-00"] {
            assert_eq!(phone_wire(raw).as_deref(), Some("84900000000"), "{raw}");
        }
        // Số nước ngoài có `+` giữ nguyên mã quốc gia.
        assert_eq!(phone_wire("+1 202 000 0000").as_deref(), Some("12020000000"));
        for bad in ["", "0", "+", "09000abc00", "0900000000000000000", "1234567"] {
            assert_eq!(phone_wire(bad), None, "{bad}");
        }
    }
}
