//! Registry expressions are data compiled into the binary, never caller supplied code.
use axum::response::Response;
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use super::{bad, send, wire::Endpoint};
use crate::zalo::svc_transport;
use crate::zalo::chat::Chat;

#[derive(Deserialize)]
pub(super) struct Spec {
    endpoint: Endpoint,
    mode: String,
    danger: bool,
    args: Vec<Argument>,
    defaults: BTreeMap<String, Value>,
    params: BTreeMap<String, Value>,
    builder: Option<Builder>,
    #[serde(default = "encrypted_default")]
    encrypted: bool,
    #[serde(default)]
    query: BTreeMap<String, Value>,
    #[serde(default)]
    raw_empty_params: bool,
}
fn encrypted_default() -> bool { true }
#[derive(Deserialize)]
struct Argument { name: String, #[serde(rename="type")] kind: String, required: bool }

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Builder { Translate, TranslateSuggest, UpdateTranslateSetting, DeleteAvatar, ScanUrl }

fn thread_kind(value: &Value) -> Result<u8, Response> {
    match crate::zalo::cursor::text(value).trim().to_ascii_lowercase().as_str() {
        "" if value.is_null() || *value == "" => Ok(0),
        "0" | "user" => Ok(0),
        "1" | "group" => Ok(1),
        _ => Err(bad("type phai la 0/user hoac 1/group")),
    }
}

fn update_translate_setting(input: &Value) -> Result<Value, Response> {
    let thread_key = if input.get("threadId").is_some_and(|v| !v.is_null() && *v != "") {
        "threadId"
    } else {
        "thread_id"
    };
    let thread_id = super::id(input, thread_key)?;
    let kind = thread_kind(&input["type"])?;
    let mut settings_obj = match input.get("settings") {
        None | Some(Value::Null) => serde_json::Map::new(),
        Some(Value::String(s)) if s.trim().is_empty() => serde_json::Map::new(),
        Some(Value::Object(map)) => map.clone(),
        Some(Value::String(s)) => serde_json::from_str::<Value>(s)
            .ok()
            .filter(Value::is_object)
            .and_then(|v| v.as_object().cloned())
            .ok_or_else(|| bad("settings phai la object JSON"))?,
        Some(_) => return Err(bad("settings phai la object JSON")),
    };
    for key in ["auto", "suggest"] {
        if let Some(v) = input.get(key).filter(|v| !v.is_null() && *v != "") {
            let flag = coerce(v, "boolean").map_err(|_| bad(&format!("{key} phai la boolean")))?;
            settings_obj.insert(key.to_owned(), flag);
        }
    }
    for key in ["srcLang", "desLang"] {
        if let Some(v) = input.get(key).filter(|v| !v.is_null() && *v != "") {
            let text = v
                .as_str()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| bad(&format!("{key} phai la chuoi khac rong")))?;
            settings_obj.insert(key.to_owned(), json!(text));
        }
    }
    if settings_obj.is_empty() {
        return Err(bad("thieu settings"));
    }
    Ok(json!({"threadId": thread_id, "type": kind, "settings": Value::Object(settings_obj)}))
}

fn translate(builder: Builder, input: &Value) -> Result<Value, Response> {
    if matches!(builder, Builder::UpdateTranslateSetting) {
        return update_translate_setting(input);
    }
    if !matches!(builder, Builder::Translate | Builder::TranslateSuggest) {
        return Err(bad("builder khong hop le"));
    }
    let thread = super::id(input, "threadId")?;
    let required_text = |key| {
        let text = send::text(input, key)?;
        if text.is_empty() { Err(bad(&format!("thieu {key}"))) } else { Ok(text) }
    };
    let kind = thread_kind(&input["type"])?;
    let items = match &input["immutableItems"] {
        Value::Null => json!([]),
        Value::Array(_) => input["immutableItems"].clone(),
        Value::String(text) => serde_json::from_str::<Value>(text)
            .ok().filter(Value::is_array).ok_or_else(|| bad("immutableItems phai la danh sach JSON"))?,
        _ => return Err(bad("immutableItems phai la danh sach JSON")),
    };
    let req_id = match input.get("reqId").filter(|v| !v.is_null() && *v != "") {
        Some(_) => super::id(input, "reqId")?,
        None => format!("pcw_{}", (crate::auth::now() * 1000.0) as u64),
    };
    let mut params = json!({
        "reqId": req_id,
        "threadId": thread,
        "type": kind,
        "srcLang": required_text("srcLang")?,
        "desLang": required_text("desLang")?,
        "msg": {"text": required_text("text")?, "metadata": {"immutableItems": items}},
    });
    if matches!(builder, Builder::Translate) {
        params["msgId"] = json!(super::id(input, "msgId")?);
    }
    Ok(params)
}

fn build_custom(chat: &Chat, builder: Builder, input: &Value) -> Result<Value, Response> {
    match builder {
        Builder::DeleteAvatar => {
            let raw = input.get("photoId").filter(|v| !v.is_null() && *v != "")
                .ok_or_else(|| bad("thieu photoId"))?;
            let parse_array = |arr: &[Value]| -> Result<Vec<String>, Response> {
                let mut out = Vec::with_capacity(arr.len());
                for item in arr {
                    match item {
                        Value::String(s) => {
                            let t = s.trim();
                            if t.is_empty() { return Err(bad("photoId sai kieu")); }
                            out.push(t.to_owned());
                        }
                        Value::Number(n) => out.push(n.to_string()),
                        _ => return Err(bad("photoId sai kieu")),
                    }
                }
                Ok(out)
            };
            let ids: Vec<String> = match raw {
                Value::String(s) => {
                    let s = s.trim();
                    if s.starts_with('[') {
                        let arr: Vec<Value> = serde_json::from_str(s).map_err(|_| bad("photoId sai kieu"))?;
                        parse_array(&arr)?
                    } else {
                        s.split(',').map(str::trim).filter(|p| !p.is_empty()).map(str::to_owned).collect()
                    }
                }
                Value::Number(n) => vec![n.to_string()],
                Value::Array(arr) => parse_array(arr)?,
                _ => return Err(bad("photoId sai kieu")),
            };
            if ids.is_empty() { return Err(bad("thieu photoId")); }
            if ids.len() > 200 { return Err(bad("qua_nhieu_id")); }
            let del_photos = Value::Array(ids.into_iter().map(|id| json!({"photoId": id})).collect()).to_string();
            Ok(json!({"delPhotos": del_photos, "imei": chat.device()}))
        }
        Builder::ScanUrl => {
            let raw = send::text(input, "url")?.trim().to_owned();
            if raw.is_empty() { return Err(bad("thieu url")); }
            if raw.len() > 2048 || raw.bytes().any(|b| b < 0x20 || b == 0x7f) {
                return Err(bad("url khong hop le"));
            }
            let parsed = reqwest::Url::parse(&raw).map_err(|_| bad("url khong hop le"))?;
            if !matches!(parsed.scheme(), "http" | "https")
                || !parsed.host_str().is_some_and(|h| !h.is_empty())
                || !parsed.username().is_empty()
                || parsed.password().is_some()
            {
                return Err(bad("url chi ho tro http/https hop le"));
            }
            Ok(json!({"url": raw}))
        }
        _ => translate(builder, input),
    }
}

fn coerce(value: &Value, kind: &str) -> Result<Value, Response> {
    let wrong=||bad("tham so ZCA sai kieu");
    let compact=kind.replace(' ',"");
    let list=compact.ends_with("[]")||compact.starts_with("Array")||(value.is_array()&&compact.contains("Array<"));
    if !list&&(kind.starts_with("number")||matches!(kind,"int"|"float")) {
        if value.is_number() { return Ok(value.clone()); }
        if let Some(text)=value.as_str().map(str::trim) {
            if let Ok(n)=text.parse::<i64>() { return Ok(json!(n)); }
            if let Ok(n)=text.parse::<u64>() { return Ok(json!(n)); }
            if let Some(n)=text.parse::<f64>().ok().filter(|n|n.is_finite()) { return Ok(json!(n)); }
            if compact.contains("|string") {
                if compact.contains("Array<") && text.starts_with('[') {
                    let out:Value=serde_json::from_str(text).map_err(|_|wrong())?;
                    if !out.is_array(){return Err(wrong());}
                    return Ok(out);
                }
                return Ok(value.clone());
            }
        }
        return Err(wrong());
    }
    if !list&&kind.starts_with("boolean") {
        return match value {
            Value::Bool(_)=>Ok(value.clone()),
            Value::String(v)=>match v.trim().to_ascii_lowercase().as_str() {
                "1"|"true"|"yes"|"on" => Ok(json!(true)),
                "0"|"false"|"no"|"off" => Ok(json!(false)),
                _ => Err(wrong()),
            },
            Value::Number(n) if n.as_i64()==Some(0)||n.as_i64()==Some(1)=>Ok(json!(n.as_i64()==Some(1))),
            _=>Err(wrong()),
        };
    }
    let kind=compact;
    if let Value::String(s)=value {
        let s=s.trim();
        if list {
            if s.starts_with('['){let out:Value=serde_json::from_str(s).map_err(|_|wrong())?;if !out.is_array(){return Err(wrong());}return Ok(out);}
            return Ok(json!(s.split(',').map(str::trim).filter(|s|!s.is_empty()).collect::<Vec<_>>()));
        }
        if matches!(s.chars().next(),Some('{'|'['))&&!kind.starts_with("string") {
            return serde_json::from_str(s).map_err(|_|wrong());
        }
    }
    if list&&!value.is_array(){return Err(wrong());}
    if kind.starts_with("string")&&!list&&!value.is_string()&&!(kind.contains("|number")&&value.is_number()){return Err(wrong());}
    Ok(value.clone())
}

fn params(chat: &Chat, spec: &Spec, input: &Value) -> Result<Value, Response> {
    if matches!(spec.builder, Some(Builder::DeleteAvatar | Builder::ScanUrl)) {
        return build_custom(chat, spec.builder.unwrap(), input);
    }
    if let Some(raw)=input.get("params").filter(|v|!v.is_null()&&*v!="") {
        let raw=if let Some(s)=raw.as_str(){serde_json::from_str::<Value>(s).map_err(|_|bad("params phai la JSON"))?}else{raw.clone()};
        if !raw.is_object(){return Err(bad("params phai la object JSON"));}
        if !raw.as_object().unwrap().is_empty(){return Ok(raw);}
    }
    if let Some(builder) = spec.builder { return translate(builder, input); }
    if spec.mode=="raw" {return Err(bad("can params JSON theo registry ZCA"));}
    for arg in &spec.args {
        if arg.required&&input.get(&arg.name).is_none_or(|v|v.is_null()||v==""){return Err(bad(&format!("thieu {}",arg.name)));}
    }
    let mut out=json!({});
    for (key,expr) in &spec.params {
        let op=expr[0].as_str().unwrap();let name=expr.get(1).and_then(Value::as_str).unwrap_or("");
        let value=input.get(name).filter(|v|!v.is_null()&&*v!="");
        let arg_kind = spec.args.iter().find(|a| a.name == name).map_or("", |a| a.kind.as_str());
        let v=match op {
            "lit"=>Some(expr[1].clone()),"now"=>Some(json!((crate::auth::now()*1000.0) as u64)),
            "ctx"=>Some(match name{"imei"=>json!(chat.device()),"uid"=>json!(chat.own()),"language"=>json!("vi"),_=>Value::Null}),
            "arg"=>match value {
                Some(v)=>Some(coerce(v,arg_kind)?),
                None=>expr.get(2).cloned().or_else(||spec.defaults.get(name).cloned()),
            },
            "arg_or_ctx" => {
                let fallback_ctx = expr.get(2).and_then(Value::as_str).unwrap_or("");
                match value {
                    Some(v) => Some(coerce(v, arg_kind)?),
                    None => Some(match fallback_ctx {
                        "uid" => json!(chat.own()),
                        "imei" => json!(chat.device()),
                        "language" => json!("vi"),
                        _ => Value::Null,
                    }),
                }
            }
            "raw" => {
                // Raw la bieu thuc JS; chi ho tro dang `<truong>.replace(/^<tien-to>/, '<thay-the>')`,
                // vd grid = groupId "g123" -> "123". Dang khac bao loi thay vi bo qua lang le.
                let raw_unsupported = || bad(&format!("raw chua ho tro: {name}"));
                let Some((field, rest)) = name.split_once(".replace(") else { return Err(raw_unsupported()); };
                let Some(rest) = rest.strip_suffix(')') else { return Err(raw_unsupported()); };
                let Some((pattern, replacement)) = rest.split_once(", ") else { return Err(raw_unsupported()); };
                let Some(prefix) = pattern.strip_prefix("/^").and_then(|p| p.strip_suffix('/')) else { return Err(raw_unsupported()); };
                if prefix.is_empty() || !prefix.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-') { return Err(raw_unsupported()); }
                let Some(replacement) = replacement.strip_prefix('"').and_then(|r| r.strip_suffix('"')).or_else(|| replacement.strip_prefix('\'').and_then(|r| r.strip_suffix('\''))) else { return Err(raw_unsupported()); };
                if replacement.contains('\\') { return Err(raw_unsupported()); }
                match input.get(field).filter(|v| !v.is_null() && *v != "") {
                    None => None,
                    Some(v) => {
                        let text = v.as_str().map(str::to_owned).unwrap_or_else(|| v.to_string());
                        Some(json!(if let Some(stripped) = text.strip_prefix(prefix) { format!("{replacement}{stripped}") } else { text }))
                    }
                }
            }
            _=>match value {
                None=>None,Some(v)=>Some(match op {
                    "bool01"=>json!(u8::from(coerce(v,"boolean")?.as_bool().unwrap())),
                    "num"=>coerce(v,"number")?,
                    "str"=>{
                        let v=coerce(v,if arg_kind.is_empty(){"string"}else{arg_kind})?;
                        json!(v.as_str().map(str::to_owned).unwrap_or_else(||v.to_string()))
                    },
                    "json"=>json!(coerce(v,arg_kind)?.to_string()),
                    "join"=>if let Some(items)=v.as_array(){json!(items.iter().map(|v|v.as_str().map(str::to_owned).ok_or_else(||bad("join can chuoi"))).collect::<Result<Vec<_>,_>>()?.join(","))}else{json!(send::text(input,name)?)},
                    _=>unreachable!("validated registry expression"),
                }),
            },
        };
        if let Some(v)=v{if !v.is_null(){out[key]=v;}}
    }
    Ok(out)
}

pub(super) async fn run(chat: &Chat, action: &str, spec: &Spec, input: &Value) -> Result<Value, Response> {
    if spec.danger&&!matches!(input.get("confirm"),Some(Value::Bool(true)))&&input["confirm"]!="true"&&input["confirm"]!="1"&&input["confirm"]!=1 {
        return Err(bad("can confirm: true"));
    }
    let has_raw_params = input
        .get("params")
        .is_some_and(|v| !v.is_null() && *v != "" && !v.as_object().is_some_and(|m| m.is_empty()));
    if spec.raw_empty_params && !has_raw_params {
        let host = spec.endpoint.1.resolve(chat).map_err(send::upstream)?
            .ok_or_else(|| super::unavailable(action, "unsupported", "Domain dịch vụ chưa có trong service map của phiên; cần đăng nhập lại để lấy map."))?;
        return svc_transport::request_empty_aes(chat, spec.endpoint.0, &host, &spec.endpoint.2, &spec.query)
            .await
            .map_err(send::upstream);
    }
    let body=params(chat,spec,input)?;
    let host = spec.endpoint.1.resolve(chat).map_err(send::upstream)?
        .ok_or_else(|| super::unavailable(action, "unsupported", "Domain dịch vụ chưa có trong service map của phiên; cần đăng nhập lại để lấy map."))?;
    let result = svc_transport::request(chat, spec.endpoint.0, &host, &spec.endpoint.2, Some(&body), spec.encrypted, &spec.query).await;
    // Bảng tin nhóm chưa có tin ghim (265) hoặc nhóm đã rời / không có quyền xem bảng tin: Zalo trả lỗi nghiệp vụ inner/outer
    // (không phải lỗi mạng, xác thực 600/401/403/-69, hay giới hạn 429) ⇒ trả danh sách rỗng 200 thay 502 để không đỏ console.
    if spec.endpoint.2 == PIN_LIST_PATH
        && matches!(&result, Err(err) if is_pin_list_empty_or_inaccessible(err))
    {
        return Ok(serde_json::json!({"items": []}));
    }
    result.map_err(send::upstream)
}
const PIN_LIST_PATH: &str = "/api/board/pin/list";

fn is_pin_list_empty_or_inaccessible(err: &crate::zalo::chat::Error) -> bool {
    match err {
        crate::zalo::chat::Error::Crypto(
            crate::zalo::crypto::Error::Inner(Some(code))
            | crate::zalo::crypto::Error::Outer(Some(code)),
        ) => !matches!(*code, -69 | 401 | 403 | 429 | 600),
        _ => false,
    }
}
