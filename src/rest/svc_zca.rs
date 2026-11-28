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
}
fn encrypted_default() -> bool { true }
#[derive(Deserialize)]
struct Argument { name: String, #[serde(rename="type")] kind: String, required: bool }

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Builder { Translate, TranslateSuggest }

fn translate(builder: Builder, input: &Value) -> Result<Value, Response> {
    let thread = super::id(input, "threadId")?;
    let required_text = |key| {
        let text = send::text(input, key)?;
        if text.is_empty() { Err(bad(&format!("thieu {key}"))) } else { Ok(text) }
    };
    let kind = match crate::zalo::cursor::text(&input["type"]).trim().to_ascii_lowercase().as_str() {
        "" if input["type"].is_null() || input["type"] == "" => 0,
        "0" | "user" => 0,
        "1" | "group" => 1,
        _ => return Err(bad("type phai la 0/user hoac 1/group")),
    };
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
