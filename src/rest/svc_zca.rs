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
enum Builder {
    Translate,
    TranslateSuggest,
    UpdateTranslateSetting,
    DeleteAvatar,
    ScanUrl,
    ReviewPendingMemberRequest,
    AddConversationLabel,
    CreateAutoReply,
    CreateTodo,
}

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

fn parse_string_list(value: &Value, err_msg: &str) -> Result<Vec<String>, Response> {
    let parse_array = |arr: &[Value]| -> Result<Vec<String>, Response> {
        let mut out = Vec::with_capacity(arr.len());
        for item in arr {
            match item {
                Value::String(s) => {
                    let t = s.trim();
                    if t.is_empty() {
                        return Err(bad(err_msg));
                    }
                    out.push(t.to_owned());
                }
                Value::Number(n) => out.push(n.to_string()),
                _ => return Err(bad(err_msg)),
            }
        }
        Ok(out)
    };
    let out = match value {
        Value::Array(arr) => parse_array(arr)?,
        Value::String(s) => {
            let s = s.trim();
            if s.is_empty() {
                Vec::new()
            } else if s.starts_with('[') {
                let arr: Vec<Value> = serde_json::from_str(s).map_err(|_| bad(err_msg))?;
                parse_array(&arr)?
            } else {
                s.split(',')
                    .map(str::trim)
                    .filter(|p| !p.is_empty())
                    .map(str::to_owned)
                    .collect()
            }
        }
        Value::Number(n) => vec![n.to_string()],
        _ => return Err(bad(err_msg)),
    };
    if out.len() > 200 {
        return Err(bad("qua_nhieu_id"));
    }
    Ok(out)
}

fn review_pending_member_request(input: &Value) -> Result<Value, Response> {
    let grid_key = ["groupId", "group_id", "thread_id", "grid"]
        .into_iter()
        .find(|&k| {
            input
                .get(k)
                .is_some_and(|v| !v.is_null() && v.as_str().is_none_or(|s| !s.trim().is_empty()))
        })
        .unwrap_or("groupId");
    let grid = super::id(input, grid_key)?;
    let payload_val = input
        .get("payload")
        .filter(|v| !v.is_null() && *v != "")
        .ok_or_else(|| bad("thieu payload"))?;
    let payload_owned: Value;
    let payload = match payload_val {
        Value::Object(_) => payload_val,
        Value::String(s) => {
            let trimmed = s.trim();
            if trimmed.is_empty() {
                return Err(bad("thieu payload"));
            }
            payload_owned = serde_json::from_str::<Value>(trimmed)
                .ok()
                .filter(Value::is_object)
                .ok_or_else(|| bad("payload phai la object JSON"))?;
            &payload_owned
        }
        _ => return Err(bad("payload phai la object JSON")),
    };
    let members_raw = payload
        .get("members")
        .filter(|v| !v.is_null() && *v != "")
        .ok_or_else(|| bad("thieu members"))?;
    let members_owned: Vec<Value>;
    let members_arr = match members_raw {
        Value::Array(arr) => arr,
        Value::String(s) => {
            let trimmed = s.trim();
            if trimmed.is_empty() {
                return Err(bad("thieu members"));
            }
            members_owned = serde_json::from_str::<Vec<Value>>(trimmed)
                .map_err(|_| bad("members phai la danh sach"))?;
            &members_owned
        }
        _ => return Err(bad("members phai la danh sach")),
    };
    let mut members = Vec::with_capacity(members_arr.len());
    for item in members_arr {
        match item {
            Value::String(s) => {
                let t = s.trim();
                if t.is_empty() {
                    return Err(bad("members khong hop le"));
                }
                members.push(t.to_owned());
            }
            Value::Number(n) => members.push(n.to_string()),
            Value::Object(obj) => {
                let uid = ["uid", "userId", "id"].iter().find_map(|k| match obj.get(*k) {
                    Some(Value::String(s)) => {
                        let t = s.trim();
                        if t.is_empty() { None } else { Some(t.to_owned()) }
                    }
                    Some(Value::Number(n)) => Some(n.to_string()),
                    _ => None,
                });
                match uid {
                    Some(u) => members.push(u),
                    None => return Err(bad("members khong hop le")),
                }
            }
            _ => return Err(bad("members khong hop le")),
        }
    }
    if members.is_empty() {
        return Err(bad("thieu members"));
    }
    if members.len() > 200 {
        return Err(bad("qua_nhieu_id"));
    }
    let approve_val = payload
        .get("isApprove")
        .filter(|v| !v.is_null() && *v != "")
        .ok_or_else(|| bad("thieu isApprove"))?;
    let approve = coerce(approve_val, "boolean")?
        .as_bool()
        .ok_or_else(|| bad("isApprove phai la boolean"))?;
    Ok(json!({"grid": grid, "members": members, "isApprove": u8::from(approve)}))
}

fn add_conversation_label(input: &Value) -> Result<Value, Response> {
    let text = send::text(input, "text")?.trim().to_owned();
    if text.is_empty() {
        return Err(bad("thieu text"));
    }
    let color_val = input
        .get("color")
        .filter(|v| !v.is_null() && *v != "")
        .ok_or_else(|| bad("thieu color"))?;
    let color = coerce(color_val, "number")?
        .as_i64()
        .ok_or_else(|| bad("color phai la so nguyen"))?;
    let emoji = send::text(input, "emoji")?.trim().to_owned();
    let add = match input.get("conversations").filter(|v| !v.is_null() && *v != "") {
        Some(v) => parse_string_list(v, "conversations phai la danh sach chuoi")?,
        None => Vec::new(),
    };
    let mut label_info = serde_json::Map::new();
    label_info.insert("text".to_owned(), json!(text));
    label_info.insert("color".to_owned(), json!(color));
    if !emoji.is_empty() {
        label_info.insert("emoji".to_owned(), json!(emoji));
    }
    Ok(json!({
        "labelInfo": Value::Object(label_info).to_string(),
        "add": add
    }))
}

fn create_auto_reply(input: &Value) -> Result<Value, Response> {
    let content = send::text(input, "content")?.trim().to_owned();
    if content.is_empty() {
        return Err(bad("thieu content"));
    }
    let is_enable_val = input
        .get("isEnable")
        .filter(|v| !v.is_null() && *v != "")
        .ok_or_else(|| bad("thieu isEnable"))?;
    let enable = coerce(is_enable_val, "boolean")?;
    let start_time_val = input
        .get("startTime")
        .filter(|v| !v.is_null() && *v != "")
        .ok_or_else(|| bad("thieu startTime"))?;
    let start_time = coerce(start_time_val, "number")?;
    let end_time_val = input
        .get("endTime")
        .filter(|v| !v.is_null() && *v != "")
        .ok_or_else(|| bad("thieu endTime"))?;
    let end_time = coerce(end_time_val, "number")?;
    let scope = match input.get("scope") {
        None | Some(Value::Null) => return Err(bad("thieu scope")),
        Some(Value::String(s)) => {
            let t = s.trim();
            if t.is_empty() {
                return Err(bad("thieu scope"));
            }
            json!(t)
        }
        Some(Value::Number(n)) => Value::Number(n.clone()),
        Some(_) => return Err(bad("scope khong hop le")),
    };
    let mut out = json!({
        "cliLang": "vi",
        "enable": enable,
        "content": content,
        "startTime": start_time,
        "endTime": end_time,
        "recurrence": ["RRULE:FREQ=DAILY;"],
        "scope": scope
    });
    if let Some(v) = input.get("uids").filter(|v| !v.is_null() && *v != "") {
        let uids = parse_string_list(v, "uids phai la chuoi hoac danh sach chuoi")?;
        if !uids.is_empty() {
            out["uids"] = json!(uids);
        }
    }
    Ok(out)
}

fn create_todo(chat: &Chat, input: &Value) -> Result<Value, Response> {
    let title = send::text(input, "title")?.trim().to_owned();
    let has_content = input.get("content").is_some_and(|v| !v.is_null());
    let content = send::text(input, "content")?.trim().to_owned();
    if title.is_empty() && content.is_empty() {
        return Err(bad("thieu title hoac content"));
    }
    let src = match input.get("src").filter(|v| !v.is_null() && *v != "") {
        Some(v) => coerce(v, "number")?,
        None => json!(-1),
    };
    let mut out = json!({
        "src": src,
        "imei": chat.device()
    });
    if !title.is_empty() {
        out["title"] = json!(title);
    }
    if has_content {
        out["content"] = json!(content);
    }
    for key in ["dueDate", "dateDefaultType", "status"] {
        if let Some(v) = input.get(key).filter(|v| !v.is_null() && *v != "") {
            out[key] = coerce(v, "number")?;
        }
    }
    for key in ["assignees", "watchers"] {
        if let Some(v) = input.get(key).filter(|v| !v.is_null() && *v != "") {
            let list = parse_string_list(v, &format!("{key} phai la danh sach chuoi"))?;
            if !list.is_empty() {
                out[key] = json!(list);
            }
        }
    }
    if let Some(v) = input.get("schedule").filter(|v| !v.is_null() && *v != "") {
        out["schedule"] = v.clone();
    }
    Ok(out)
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
        Builder::ReviewPendingMemberRequest => review_pending_member_request(input),
        Builder::AddConversationLabel => add_conversation_label(input),
        Builder::CreateAutoReply => create_auto_reply(input),
        Builder::CreateTodo => create_todo(chat, input),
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

fn parse_nonempty_topics_array(input: &Value) -> Result<Value, Response> {
    let topics_val = input
        .get("topics")
        .filter(|v| !v.is_null() && *v != "")
        .ok_or_else(|| bad("thieu topics"))?;
    match topics_val {
        Value::Array(arr) => {
            if arr.is_empty() {
                return Err(bad("thieu topics"));
            }
            Ok(Value::Array(arr.clone()))
        }
        Value::String(s) => {
            let parsed = serde_json::from_str::<Value>(s.trim())
                .ok()
                .filter(Value::is_array)
                .ok_or_else(|| bad("topics phai la danh sach JSON"))?;
            if parsed.as_array().is_none_or(Vec::is_empty) {
                return Err(bad("thieu topics"));
            }
            Ok(parsed)
        }
        _ => Err(bad("topics phai la danh sach JSON")),
    }
}

fn build_friend_pin_action(action: &str, input: &Value) -> Result<Value, Response> {
    let conv_id = super::id(input, "conversationId")?;
    let version = match input
        .get("version")
        .or_else(|| input.get("boardVersion"))
        .or_else(|| input.get("board_version"))
        .filter(|v| !v.is_null() && *v != "")
    {
        Some(v) => coerce(v, "number")?,
        None => json!(0),
    };
    if action == "pinFriendMessage" {
        let topic_val = input
            .get("topic")
            .filter(|v| !v.is_null() && *v != "")
            .ok_or_else(|| bad("thieu topic"))?;
        let topic = match topic_val {
            Value::Object(_) => topic_val.clone(),
            Value::String(s) => serde_json::from_str::<Value>(s.trim())
                .ok()
                .filter(Value::is_object)
                .ok_or_else(|| bad("topic phai la object JSON"))?,
            _ => return Err(bad("topic phai la object JSON")),
        };
        Ok(json!({
            "conversationId": conv_id,
            "topic": topic,
            "version": version,
            "lang": "vi",
        }))
    } else {
        let topics = parse_nonempty_topics_array(input)?;
        Ok(json!({
            "conversationId": conv_id,
            "topics": topics,
            "version": version,
            "lang": "vi",
        }))
    }
}

fn build_reorder_pin_topics_action(input: &Value) -> Result<Value, Response> {
    let raw_group_id = super::id(input, "groupId")?;
    let group_id = raw_group_id
        .strip_prefix("group_")
        .filter(|rest| !rest.is_empty() && rest.bytes().all(|b| b.is_ascii_digit()))
        .or_else(|| {
            raw_group_id
                .strip_prefix('g')
                .filter(|rest| !rest.is_empty() && rest.bytes().all(|b| b.is_ascii_digit()))
        })
        .unwrap_or(&raw_group_id);
    let board_version = match input
        .get("boardVersion")
        .or_else(|| input.get("board_version"))
        .or_else(|| input.get("version"))
        .filter(|v| !v.is_null() && *v != "")
    {
        Some(v) => coerce(v, "number")?,
        None => json!(0),
    };
    let topics = parse_nonempty_topics_array(input)?;
    Ok(json!({
        "groupId": group_id,
        "topics": topics,
        "boardVersion": board_version,
    }))
}

fn params(chat: &Chat, action: &str, spec: &Spec, input: &Value) -> Result<Value, Response> {
    if matches!(spec.builder, Some(Builder::DeleteAvatar | Builder::ScanUrl)) {
        return build_custom(chat, spec.builder.unwrap(), input);
    }
    if let Some(raw)=input.get("params").filter(|v|!v.is_null()&&*v!="") {
        let raw=if let Some(s)=raw.as_str(){serde_json::from_str::<Value>(s).map_err(|_|bad("params phai la JSON"))?}else{raw.clone()};
        if !raw.is_object(){return Err(bad("params phai la object JSON"));}
        if !raw.as_object().unwrap().is_empty(){return Ok(raw);}
    }
    if let Some(builder) = spec.builder { return build_custom(chat, builder, input); }
    if matches!(
        action,
        "pinFriendMessage" | "unpinFriendMessages" | "reorderFriendBoard" | "reorder_friend_board"
    ) {
        return build_friend_pin_action(action, input);
    }
    if matches!(action, "reorderPinTopics" | "reorder_pin_topics") {
        return build_reorder_pin_topics_action(input);
    }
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
                    "phones" => {
                        let raw_list = parse_string_list(v, "so_dien_thoai_khong_hop_le")?;
                        if raw_list.is_empty() {
                            return Err(bad(&format!("thieu {name}")));
                        }
                        let normalized = raw_list
                            .iter()
                            .map(|raw| {
                                super::wire::phone_wire(raw)
                                    .ok_or_else(|| bad("so_dien_thoai_khong_hop_le"))
                            })
                            .collect::<Result<Vec<String>, Response>>()?;
                        json!(normalized)
                    }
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
    let body=params(chat,action,spec,input)?;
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
