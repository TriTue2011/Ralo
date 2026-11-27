use std::{collections::HashMap, sync::{Arc,Mutex}, time::{Duration,Instant}};
use serde_json::{Value,json};
use crate::{auth, events::EventHub, store::{self,Store,first}, webhooks::Webhooks, zalo::{contacts::{ContactBook, is_valid_display_name, placeholder_for}, cursor::text}};

pub fn parsed(value: &Value) -> Value {
    value.as_str().and_then(|s|serde_json::from_str(s).ok()).unwrap_or_else(||value.clone())
}

fn normalize_group_id(raw: &str) -> String {
    let trimmed = raw.trim();
    if let Some(rest) = trimmed.strip_prefix('g')
        && !rest.is_empty()
        && rest.bytes().all(|b| b.is_ascii_digit())
    {
        return rest.to_owned();
    }
    trimmed.to_owned()
}

fn seen_array_or_obj(val: &Value) -> Vec<Value> {
    let v = parsed(val);
    if let Some(arr) = v.as_array() {
        arr.iter().filter(|x| x.is_object()).cloned().collect()
    } else if v.is_object() {
        vec![v]
    } else {
        Vec::new()
    }
}

fn extract_self_seen_item(
    item: &Value,
    default_kind: &str,
    own: &str,
    explicit_self: bool,
) -> Option<(String, String, Option<f64>, Option<String>)> {
    if !item.is_object() || own.is_empty() {
        return None;
    }
    let has_group_field = !first(item, &["groupId", "group_id", "grid"]).is_empty()
        || item["isGroup"] == 1
        || item["isGroup"] == true
        || item["threadType"] == 1
        || item["threadType"] == "group"
        || item["type"] == "group";
    let kind = if default_kind == "group" || has_group_field { "group" } else { "user" };

    let mut seen_uids = Vec::new();
    for key in ["seenUids", "uids"] {
        if let Some(arr) = item[key].as_array() {
            for v in arr {
                let u = text(v);
                if !u.is_empty() {
                    seen_uids.push(u);
                }
            }
        }
    }
    let actor = if explicit_self {
        first(item, &["uidFrom", "seenUid", "fromUid", "actor"])
    } else {
        first(item, &["uidFrom", "seenUid", "fromUid", "actor", "uid"])
    };
    let is_self_flag = item["isSelf"] == true || item["is_self"] == true || item["isSelf"] == 1;
    let is_self = if !seen_uids.is_empty() {
        seen_uids.iter().any(|u| u == own || u == "0")
    } else if is_self_flag {
        true
    } else if explicit_self {
        actor.is_empty() || actor == own || actor == "0"
    } else {
        !actor.is_empty() && (actor == own || actor == "0")
    };
    if !is_self {
        return None;
    }

    let thread_id = if kind == "group" {
        normalize_group_id(&first(item, &["groupId", "group_id", "grid", "idTo", "threadId", "thread_id", "id"]))
    } else {
        ["idTo", "threadId", "thread_id", "senderId", "destId", "toUid", "id", "uid"]
            .iter()
            .map(|k| text(&item[*k]))
            .find(|v| !v.is_empty() && v != "0" && v != own)
            .unwrap_or_default()
    };
    if thread_id.is_empty() || thread_id == "0" {
        return None;
    }

    let ts = first(item, &["ts", "seenTime", "lastSeenTs", "timestamp", "time"])
        .parse::<f64>()
        .ok()
        .filter(|n| n.is_finite() && *n > 0.0);
    let msg_id = first(item, &["realMsgId", "globalMsgId", "msgId", "msg_id"]);
    let msg_id = if msg_id.is_empty() { None } else { Some(msg_id) };
    Some((kind.to_owned(), thread_id, ts, msg_id))
}

/// Trích các sự kiện «đã đọc ở thiết bị khác» của chính tài khoản `own` từ gói WS/poll Zalo.
/// Chỉ trả về khi chính mình là người đọc (`seenUids` chứa `own`, `uidFrom == own|"0"`, hoặc gói sync `mark_read` riêng),
/// KHÔNG bao giờ xoá số chưa đọc khi đối phương đọc tin của mình.
pub fn self_seen_events(data: &Value, own: &str) -> Vec<(String, String, Option<f64>, Option<String>)> {
    if own.is_empty() || !data.is_object() {
        return Vec::new();
    }
    let mut out = Vec::new();
    let mut push_unique = |entry: (String, String, Option<f64>, Option<String>)| {
        if !out.iter().any(|e: &(String, String, Option<f64>, Option<String>)| e.0 == entry.0 && e.1 == entry.1 && e.2 == entry.2 && e.3 == entry.3) {
            out.push(entry);
        }
    };

    if let Some(ws_cmd) = data["_ws_cmd"].as_u64()
        && matches!(ws_cmd, 502 | 522)
    {
        let sub = data["_ws_sub"].as_u64();
        if sub == Some(2) {
            let default_kind = if ws_cmd == 522 { "group" } else { "user" };
            let mut candidates = Vec::new();
            for key in ["data", "items", "seen", "seenMsgs", "groupSeenMsgs"] {
                candidates.extend(seen_array_or_obj(&data[key]));
            }
            if candidates.is_empty() {
                candidates.push(data.clone());
            }
            for item in candidates {
                if let Some(entry) = extract_self_seen_item(&item, default_kind, own, false) {
                    push_unique(entry);
                }
            }
        }
    }

    for (keys, default_kind) in [
        (&["seenMsgs", "seen", "userSeen", "seenUsers"][..], "user"),
        (&["groupSeenMsgs", "seenGroups", "groupSeen"][..], "group"),
    ] {
        for key in keys {
            for item in seen_array_or_obj(&data[key]) {
                if let Some(entry) = extract_self_seen_item(&item, default_kind, own, false) {
                    push_unique(entry);
                }
            }
        }
    }

    for ctrl in data["controls"].as_array().into_iter().flatten() {
        let content = &ctrl["content"];
        let act_type = first(content, &["act_type", "type"]).to_ascii_lowercase();
        let inner = parsed(&content["data"]);
        let act = {
            let a = first(&inner, &["act", "type", "action"]);
            if a.is_empty() { first(content, &["act", "type", "action"]) } else { a }
        }
        .to_ascii_lowercase();

        if matches!(act_type.as_str(), "seen" | "mark_seen" | "mark_read" | "read" | "seen_msg" | "read_msg") {
            let items = if inner.is_array() {
                seen_array_or_obj(&inner)
            } else if inner["data"].is_array() {
                seen_array_or_obj(&inner["data"])
            } else {
                vec![inner.clone()]
            };
            for item in items {
                if let Some(entry) = extract_self_seen_item(&item, "user", own, true) {
                    push_unique(entry);
                }
            }
        } else if act_type == "message" && matches!(act.as_str(), "seen" | "mark_seen" | "mark_read" | "read" | "seen_msg") {
            for item in seen_array_or_obj(&inner) {
                if let Some(entry) = extract_self_seen_item(&item, "user", own, false) {
                    push_unique(entry);
                }
            }
        } else if act_type == "group" && matches!(act.as_str(), "seen" | "mark_seen" | "mark_read") {
            for item in seen_array_or_obj(&inner) {
                if let Some(entry) = extract_self_seen_item(&item, "group", own, false) {
                    push_unique(entry);
                }
            }
        } else if matches!(act_type.as_str(), "convers" | "conversation")
            && (matches!(act.as_str(), "mark_read" | "read" | "seen" | "clear_unread")
                || inner["isUnread"] == 0
                || inner["unread"] == 0)
        {
            for (k, def_kind) in [("convsUser", "user"), ("convsGroup", "group")] {
                for item in seen_array_or_obj(&inner[k]) {
                    if let Some(entry) = extract_self_seen_item(&item, def_kind, own, true) {
                        push_unique(entry);
                    }
                }
            }
            if inner["convsUser"].is_null() && inner["convsGroup"].is_null() {
                if let Some(entry) = extract_self_seen_item(&inner, "user", own, true) {
                    push_unique(entry);
                }
            }
        }
    }
    out
}

fn group_members_contain(inner: &Value, own: &str) -> bool {
    for key in ["updateMembers", "members", "memberIds", "uids"] {
        if let Some(arr) = inner[key].as_array() {
            for m in arr {
                let id = if m.is_object() {
                    first(m, &["id", "uid", "userId"])
                } else {
                    text(m)
                };
                if id == own {
                    return true;
                }
            }
        }
    }
    for key in ["memberId", "uid", "targetId", "removedUid"] {
        if text(&inner[key]) == own {
            return true;
        }
    }
    false
}

/// Kiểm tra một sự kiện nhóm có nghĩa là chính tài khoản `own` rời nhóm / bị xoá / nhóm giải tán (`"left"`) hay vừa vào nhóm (`"joined"`).
pub fn self_group_membership(act: &str, inner: &Value, own: &str) -> Option<&'static str> {
    if own.is_empty() {
        return None;
    }
    let act_norm = act.trim().to_ascii_lowercase();
    let has_member_list = ["updateMembers", "members", "memberIds", "uids"]
        .iter()
        .any(|k| inner[k].as_array().is_some_and(|a| !a.is_empty()));
    let actor_is_self = ["sourceId", "actorId", "uidFrom", "creatorId"]
        .iter()
        .any(|k| {
            let v = text(&inner[k]);
            !v.is_empty() && (v == own || v == "0")
        });
    match act_norm.as_str() {
        "destroy" | "disperse" | "disperse_group" | "delete" | "dissolve" | "group_disperse" => Some("left"),
        "leave" | "leave_group" | "out_group" | "member_leave" => {
            if group_members_contain(inner, own) || (!has_member_list && actor_is_self) {
                Some("left")
            } else {
                None
            }
        }
        "remove_member" | "kick" | "kick_member" | "remove_user" | "remove_mem" | "block_member" | "add_block_member" => {
            if group_members_contain(inner, own) {
                Some("left")
            } else {
                None
            }
        }
        "join" | "add_member" | "join_request" => {
            if group_members_contain(inner, own) || (!has_member_list && actor_is_self) {
                Some("joined")
            } else {
                None
            }
        }
        _ => None,
    }
}

/// Chữ giữ chỗ của tin hệ thống (chat.py `_PLACEHOLDER_TEXT`).
fn placeholder_text(msg_type: &str) -> Option<&'static str> {
    match msg_type { "chat.sticker" => Some("[Sticker]"), "chat.undo" => Some("Một tin nhắn đã được thu hồi"), _ => None }
}

/// Chữ hiển thị cho tin hệ thống theo mẫu `params.msg` của Zalo («%1$s tạo cuộc bình chọn mới: %2$s»); "" nếu không phải (không đoán).
/// Port nguyên văn `_system_text` của chat.py: %1$s = người thực hiện (dName), %2$s = đối tượng (câu hỏi/tên nhóm/…).
pub fn system_text(msg_type: &str, content: &Value, item: &Value) -> String {
    if let Some(t) = placeholder_text(msg_type) { return t.to_owned(); }
    let params = parsed(&content["params"]);
    let Some(msg) = params.get("msg").filter(|m| m.is_object()) else { return String::new(); };
    let template = ["vi","en"].iter().filter_map(|k| msg.get(*k).and_then(Value::as_str)).find(|s| !s.is_empty()).map(str::to_owned)
        .or_else(|| msg.as_object().into_iter().flat_map(|o| o.values()).filter_map(Value::as_str).find(|s| !s.is_empty()).map(str::to_owned))
        .unwrap_or_default();
    if template.is_empty() { return String::new(); }
    let actor = [text(&params["dName"]), text(&item["dName"])].into_iter().find(|s| !s.is_empty()).unwrap_or_else(|| "Ai đó".into());
    let object = ["question","groupName","title","name","text"].iter().map(|k| text(&params[*k])).find(|s| !s.is_empty()).unwrap_or_default();
    template.replace("%1$s", &actor).replace("%2$s", &object).trim().to_owned()
}

/// Bản ghi cuộc gọi Zalo tự tạo: `chat.recommended` + content {action: «recommened.calltime»|«recommened.misscall», params{callId, duration, isCaller}}.
/// `title` của Zalo chỉ là chữ giữ chỗ «sendBubbleMessage»; chữ hiển thị do CLIENT dựng từ action + duration (port `call_record_info`).
pub fn call_record_info(msg_type: &str, content: &Value) -> Option<Value> {
    if msg_type != "chat.recommended" || !content.is_object() { return None; }
    let action = text(&content["action"]);
    if action != "recommened.calltime" && action != "recommened.misscall" { return None; }
    let params = parsed(&content["params"]);
    let missed = action == "recommened.misscall";
    let duration = params["duration"].as_i64().or_else(|| text(&params["duration"]).parse::<i64>().ok()).unwrap_or(0).max(0);
    let label = if missed { "Cuộc gọi nhỡ".to_owned() } else if duration > 0 { format!("Cuộc gọi · {}:{:02}", duration / 60, duration % 60) } else { "Cuộc gọi".to_owned() };
    Some(json!({"call_id":text(&params["callId"]),"duration":duration,"missed":missed,"is_caller":params["isCaller"].as_bool().unwrap_or(false)
        || text(&params["isCaller"]) == "1" || text(&params["isCaller"]).eq_ignore_ascii_case("true"),"text":label}))
}

/// (poll_id, câu hỏi) của tin bình chọn `group.poll` (port `_poll_ref`).
pub fn poll_ref(msg_type: &str, content: &Value) -> (String, String) {
    if msg_type != "group.poll" || !content.is_object() { return (String::new(), String::new()); }
    let params = parsed(&content["params"]);
    let id = text(&params["pollId"]);
    if id.is_empty() { return (String::new(), String::new()); }
    (id, text(&params["question"]))
}

/// Tin đã lưu TRƯỚC khi app biết loại tin hệ thống (chữ giữ chỗ «sendBubbleMessage», chữ rỗng): tính lại từ `raw` (port `_heal` của message_store.py).
pub fn heal(message: &Value, own: &str) -> Value {
    let kind = message["kind"].as_str().unwrap_or("text");
    if kind != "text" && kind != "system" { return message.clone(); }
    let placeholder = message["text"] == "sendBubbleMessage";
    if (!text(&message["text"]).is_empty() && !placeholder) || (kind == "system" && !placeholder) { return message.clone(); }
    let raw = &message["raw"];
    if !raw.is_object() { return message.clone(); }
    let key = if message["thread_type"] == "group" { "groupMsgs" } else { "msgs" };
    let data = json!({ key: [raw.clone()] });
    match messages(&data, own).into_iter().next() {
        Some(n) if n["kind"] == "system" => { let mut out = message.clone(); out["text"] = n["text"].clone(); out["kind"] = json!("system"); out["call_record"] = n["call_record"].clone(); out }
        _ => message.clone(),
    }
}

pub fn messages(data: &Value, own: &str) -> Vec<Value> {
    let mut out = Vec::new();
    for (key,kind) in [("msgs","user"),("pageMsgs","user"),("groupMsgs","group")] {
        for raw in data[key].as_array().into_iter().flatten().filter(|v|v.is_object()) {
            let mut raw=raw.clone();
            let mut sender=text(&raw["uidFrom"]); let mut peer=text(&raw["idTo"]);
            if ((sender.is_empty() || sender=="0") && (peer.is_empty() || peer=="0")) || (sender=="0" && !own.is_empty()) {
                sender=own.into(); if peer.is_empty() || peer=="0" { peer=own.into(); }
                raw["uidFrom"]=json!(sender); raw["idTo"]=json!(peer);
            }
            let thread=if kind=="group" { if peer.is_empty() { sender.clone() } else { peer } }
                else if !sender.is_empty() && sender!=own { sender.clone() } else if !peer.is_empty() { peer } else { own.into() };
            if thread.is_empty() { continue; }
            let content=&raw["content"]; let params=parsed(&content["params"]);
            let mut text_value=if content.is_object() { first(content,&["msg","title"]) } else { first(&raw,&["message","content","text","body"]) };
            let msg_type=first(&raw,&["msgType","type"]);
            let mut file_name=first(&raw,&["fileName","file_name","title"]);
            let message_kind=match msg_type.as_str() {
                "share.file"|"file"|"sharefile"=>"file", "chat.photo"|"chat.gif"|"photo"|"image"=>"photo",
                "chat.voice"|"voice"|"voicemp3"|"mp3"=>"voice", "chat.video.msg"=>"video",
                "chat.undo"|"chat.sticker"=>"system", _ if !file_name.is_empty()=>"file", _=>"text",
            };
            let file_ext=text(&params["fileExt"]).to_lowercase();
            if matches!(message_kind,"file"|"photo"|"voice"|"video") {
                if file_name.is_empty() { file_name=text(&content["title"]); }
                if !file_name.is_empty() && !file_ext.is_empty() && !file_name.to_lowercase().ends_with(&format!(".{file_ext}")) { file_name.push('.'); file_name.push_str(&file_ext); }
                if !file_name.is_empty() { text_value=file_name.clone(); }
            }
            if msg_type=="chat.undo" { text_value="Một tin nhắn đã được thu hồi".into(); }
            if msg_type=="chat.sticker" && text_value.is_empty() { text_value="[Sticker]".into(); }
            // Bản ghi cuộc gọi (chat.recommended): chữ do CLIENT dựng («Cuộc gọi nhỡ», «Cuộc gọi · 1:02»), KHÔNG dùng `title` giữ chỗ «sendBubbleMessage».
            let content_dict=if content.is_object(){content.clone()}else{json!({})};
            let call_record=call_record_info(&msg_type,&content_dict);
            let mut message_kind=message_kind;
            if let Some(record)=&call_record { message_kind="system"; text_value=text(&record["text"]); }
            // Tin hệ thống khác (bình chọn mới, đổi tên nhóm…): theo mẫu params.msg; không có chữ + không đoán thì giữ nguyên.
            if text_value.is_empty() && message_kind=="text" {
                let sys=if content.is_object()||placeholder_text(&msg_type).is_some(){system_text(&msg_type,&content_dict,&raw)}else{String::new()};
                if !sys.is_empty() { text_value=sys; message_kind="system"; }
            }
            let (poll_id,poll_question)=if message_kind=="system" { poll_ref(&msg_type,&content_dict) } else { (String::new(),String::new()) };
            // Chủ đề trò chuyện (chat.sync.theme, mã 29 trên điện thoại): dòng thông báo + thông tin chủ đề để tự áp hình nền (xem theme_sync.rs).
            let theme=if msg_type=="chat.sync.theme" { crate::theme_sync::parse(&content) } else { None };
            if theme.is_some() && text_value.is_empty() { text_value="Đã đổi chủ đề trò chuyện".into(); message_kind="system"; }
            let ts=first(&raw,&["timestamp","createdAt","time","sentAt","ts"]).parse::<f64>().ok().filter(|n|n.is_finite());
            let time=ts.map(|n|if n>1e12 { (n/1000.0) as i64 } else { n as i64 });
            let is_self=!sender.is_empty() && sender==own;
            let url=first(content,&["href"]); let url=if url.is_empty() { first(&raw,&["fileUrl","file_url","href"]) } else { url };
            let thumb=first(content,&["thumb"]); let thumb=if thumb.is_empty() { first(&raw,&["thumbUrl","thumb"]) } else { thumb };
            // Trả lời trích dẫn (raw["quote"], khớp TQuote thật của Zalo — ownerId/globalMsgId/cliMsgId/msg) và nhắc tên (raw["mentions"],
            // khớp TMention — uid/pos/len/type) đi THẲNG trong gói gửi về từ Zalo, không phải tự dựng: chỉ cần trích ra cho web dùng
            // (quoteBlock()/renderText() ở app.js vốn đã chờ đúng hai trường này, chỉ chưa ai cấp dữ liệu).
            let quote=&raw["quote"];
            let reply_to=if quote.is_object() { json!({
                "owner":text(&quote["ownerId"]),"text":text(&quote["msg"]),
                "global_msg_id":text(&quote["globalMsgId"]),"client_id":first(quote,&["cliMsgId","cliMsgID"]),
            }) } else { Value::Null };
            let mentions=if raw["mentions"].is_array() { raw["mentions"].clone() } else { Value::Null };
            let msg=json!({"id":first(&raw,&["msgId","msgID","messageId","cliMsgId","cliMsgID","id","msg_id"]),
                "client_id":first(&raw,&["cliMsgId","cliMsgID"]),"global_msg_id":text(&raw["globalMsgId"]),
                "sender_id":sender,"sender_name":text(&raw["dName"]),"text":text_value,"time":time,"kind":message_kind,
                "file_name":file_name,"file_url":if url.is_empty(){Value::Null}else{json!(url)},
                "thumb_url":if thumb.is_empty(){Value::Null}else{json!(thumb)},
                "file_size":params.get("fileSize").cloned().unwrap_or(Value::Null),"file_ext":file_ext,
                "file_checksum":params.get("checksum").cloned().unwrap_or(Value::Null),"f_type":params.get("fType").cloned().unwrap_or(Value::Null),
                "poll_id":poll_id,"poll_question":poll_question,"theme":theme.unwrap_or(Value::Null),"call_record":call_record.clone().unwrap_or(Value::Null),
                "reply_to":reply_to,"mentions":mentions,
                "direction":if is_self{"out"}else{"in"},"is_self":is_self,"thread_type":kind,"thread_id":thread,"raw":raw});
            out.push(msg);
        }
    }
    out
}

pub struct Ingress {
    pub store: Arc<Store>, pub events: Arc<EventHub>, pub hooks: Arc<Webhooks>, own: String,
    pub files:Arc<crate::zalo::file_async::FileAsync>,
    pub(crate) reactions: Arc<crate::zalo::reaction::Reactions>,
    pub(crate) voice2text: crate::zalo::voice2text::Results,
    file_downloads: Option<tokio::sync::mpsc::Sender<crate::zalo::file_inbox::Attachment>>,
    gate: tokio::sync::Mutex<()>, seen: Mutex<HashMap<String,Instant>>,
    call_service: Mutex<Option<Arc<crate::calls::service::CallService>>>,
    // None: chưa lấy được danh bạ. Không khẳng định người lạ trong trạng thái này.
    pub friends: Mutex<Option<std::collections::HashSet<String>>>,
    contacts: Mutex<Option<Arc<ContactBook>>>,
    receipts: Mutex<Option<tokio::sync::mpsc::Sender<(String,String,Value)>>>,
}

impl Ingress {
    /// Mã tài khoản Zalo của luồng nhận này (dùng để phát sự kiện đúng tài khoản).
    pub fn account(&self) -> &str { &self.own }
    pub fn new(store: Arc<Store>,events: Arc<EventHub>,hooks: Arc<Webhooks>,own: String) -> Self {
        Self {store,events,hooks,own,files:Arc::new(crate::zalo::file_async::FileAsync::default()),gate:tokio::sync::Mutex::new(()),seen:Mutex::new(HashMap::new()),
            call_service:Mutex::new(None),friends:Mutex::new(None),contacts:Mutex::new(None),receipts:Mutex::new(None),reactions:Arc::default(),voice2text:Default::default(),file_downloads:None}
    }
    pub(crate) fn with_reactions(mut self, dir: &std::path::Path) -> Self {
        self.reactions = Arc::new(crate::zalo::reaction::Reactions::open(dir, &self.own));
        self
    }
    pub(crate) fn with_file_downloads(mut self, sender: tokio::sync::mpsc::Sender<crate::zalo::file_inbox::Attachment>) -> Self {
        self.file_downloads = Some(sender);
        self
    }
    pub fn set_call_service(&self, service:Arc<crate::calls::service::CallService>) { *self.call_service.lock().unwrap()=Some(service); }
    pub fn set_receipts(&self, sender: tokio::sync::mpsc::Sender<(String,String,Value)>) { *self.receipts.lock().unwrap()=Some(sender); }
    pub fn set_contacts(&self, book:Arc<ContactBook>) { *self.contacts.lock().unwrap()=Some(book); }
    pub fn contacts_ready(&self) -> bool {
        self.friends.lock().unwrap().is_some() || self.contacts.lock().unwrap().as_ref().is_some_and(|book|book.ready())
    }
    pub fn contact_status(&self, kind: &str, thread: &str) -> &'static str {
        if kind == "group" { return "group"; }
        if thread.is_empty() { return "unknown"; }
        if let Some(book) = self.contacts.lock().unwrap().as_ref()
            && book.ready() {
            return book.contact_status(kind, thread, &self.own);
        }
        if let Some(ids) = self.friends.lock().unwrap().as_ref() {
            return if thread == self.own || ids.contains(thread) { "friend" } else { "stranger" };
        }
        "unknown"
    }
    fn known(&self,key: &str) -> bool {
        self.seen.lock().unwrap().get(key).is_some_and(|t|t.elapsed()<Duration::from_secs(120))
    }
    fn remember(&self,key: String) {
        let mut seen=self.seen.lock().unwrap(); seen.retain(|_,t|t.elapsed()<Duration::from_secs(120));
        if seen.len()>=4000 { if let Some(oldest)=seen.iter().min_by_key(|(_,t)|**t).map(|(key,_)|key.clone()) { seen.remove(&oldest); } }
        seen.insert(key,Instant::now());
    }
    pub fn stranger(&self,kind: &str,thread: &str) -> bool {
        self.contact_status(kind, thread) == "stranger"
    }

    pub async fn handle(&self,data: Value) -> Result<usize,store::Error> {
        self.handle_from(data, "ingress").await
    }

    pub async fn handle_from(&self,data: Value, via: &str) -> Result<usize,store::Error> {
        self.files.handle(&data);
        let call_service=self.call_service.lock().unwrap().clone();
        if let Some(service)=&call_service { service.handle_batch_from(&data, via); }
        let _gate=self.gate.lock().await;
        let book=self.contacts.lock().unwrap().clone();
        let mut count=0;
        for mut msg in messages(&data,&self.own) {
            if let Some(service)=&call_service
                && msg["call_record"].is_object()
                && let Some(cid)=msg["call_record"]["call_id"].as_str().and_then(|s|s.trim().parse::<u32>().ok()).filter(|id|*id>0)
            {
                service.handle_call_record(cid, msg["call_record"]["missed"] == true);
            }
            if msg["is_self"] != true {
                let sid = text(&msg["sender_id"]);
                let cur_name = text(&msg["sender_name"]);
                if is_valid_display_name(&cur_name, &sid) {
                    if let Some(b) = &book {
                        b.remember_profile(&sid, &cur_name);
                    }
                } else if let Some(b) = &book {
                    msg["sender_name"] = json!(b.display_name("user", &sid, &self.own, &cur_name));
                } else {
                    msg["sender_name"] = json!(placeholder_for("user", self.contact_status("user", &sid)));
                }
            }
            let kind=text(&msg["thread_type"]); let thread=text(&msg["thread_id"]);
            let digest=auth::digest(&format!("{kind}|{thread}|{}|{}",store::dedup_key(&msg),text(&msg["raw"]["msgType"])));
            if self.known(&digest) { continue; }
            let store=self.store.clone(); let m=msg.clone(); let k=kind.clone(); let t=thread.clone();
            let (fresh,changed)=tokio::task::spawn_blocking(move || {
                match m["raw"]["msgType"].as_str() {
                    Some("chat.delete") => Ok((false,store.change_message(&k,&t,&m["raw"]["content"],true)?)),
                    Some("chat.undo") => {let ids=store.change_message(&k,&t,&m["raw"]["content"],false)?;if !ids.is_empty(){Ok((false,ids))}else{Ok((store.record(&k,&t,&m)?,Vec::new()))}}
                    _=>Ok::<_,store::Error>((store.record(&k,&t,&m)?,Vec::new())),
                }
            }).await.map_err(|_|store::Error::Database)??;
            self.remember(digest);
            if !changed.is_empty(){self.events.publish_for(&self.own,json!({"type":if msg["raw"]["msgType"]=="chat.delete"{"delete"}else{"recall"},"thread_type":kind,"thread_id":thread,"msg_ids":changed,"at":auth::now()}));}
            if !fresh { continue; }
            count+=1;
            if msg["is_self"] == true {
                let store=self.store.clone();let k=kind.clone();let t=thread.clone();let ts=msg["time"].as_f64();
                if let Ok(Ok((true, remaining))) = tokio::task::spawn_blocking(move || store.mark_read_up_to(&k, &t, ts, None)).await {
                    self.events.publish_for(&self.own, json!({"type":"mark_seen","thread_type":kind,"thread_id":thread,"unread":remaining,"at":auth::now()}));
                }
            }
            // Chủ đề mới của hội thoại: tải ảnh (chỉ từ máy chủ ảnh Zalo) và đặt làm hình nền, rồi báo trình duyệt tải lại hình nền ngay.
            if msg["theme"].is_object() {
                let (dir,events,own,k,t,info)=(self.store.dir().to_path_buf(),self.events.clone(),self.own.clone(),kind.clone(),thread.clone(),msg["theme"].clone());
                tokio::spawn(async move {
                    if let Ok(true)=crate::theme_sync::apply(&dir,&k,&t,&info).await { events.publish_for(&own,json!({"type":"wallpaper","thread_type":k,"thread_id":t})); }
                });
            }
            if let Some(sender) = &self.file_downloads
                && let Some(file) = crate::zalo::file_inbox::Attachment::from_message(&kind, &thread, &text(&msg["id"]), msg.clone())
                && file.auto_download(&self.store.retention()) {
                let _ = sender.try_send(file);
            }
            // «Đã nhận» như Zalo PC / bản Python (_ReceiptBatcher): tin đến từ người khác, có đủ msgId + cliMsgId. ZALO_PC_AUTO_DELIVERED=0 tắt.
            if msg["is_self"]!=true && (msg["raw"]["msgId"].is_string() || msg["raw"]["msgId"].is_number()) && !msg["raw"]["cliMsgId"].is_null()
                && std::env::var("ZALO_PC_AUTO_DELIVERED").map_or(true,|v|v!="0") {
                if let Some(tx)=self.receipts.lock().unwrap().as_ref() { let _=tx.try_send((kind.clone(),thread.clone(),msg["raw"].clone())); }
            }
            let contact_status = self.contact_status(&kind, &thread);
            let stranger = contact_status == "stranger";
            self.events.publish_for(&self.own,json!({"type":"message","thread_type":kind,"thread_id":thread,"msg":msg,"stranger":stranger,"contact_status":contact_status,"received_at":auth::now()}));
            // Bản ghi cuộc gọi đã có sự kiện call.*; đẩy sang HA sẽ khiến trợ lý AI «trả lời» nó (server.py:2334 của bản Python).
            if msg["is_self"]!=true && msg["call_record"].is_null() {
                let mut payload=json!({"event":"message","type":"message.received","account_id":self.own,"account":self.own,"sent_at":auth::now() as u64,
                    "thread_id":thread,"thread_type":if kind=="group"{1}else{0},"sender_id":msg["sender_id"],"message_id":msg["id"],
                    "content":msg["text"],"is_self":false,"sender_name":msg["sender_name"],"zalo_time":msg["time"],"received_at":auth::now(),"is_stranger":stranger,"contact_status":contact_status,"kind":msg["kind"]});
                for (from,to) in [("cliMsgId","cli_msg_id"),("uidFrom","uid_from"),("ts","msg_ts"),("msgType","zalo_msg_type")] {
                    if !msg["raw"][from].is_null() { payload[to]=json!(text(&msg["raw"][from])); }
                }
                for key in ["file_url","file_name","file_ext","file_size"] { if !msg[key].is_null() && msg[key]!="" { payload[key]=msg[key].clone(); } }
                if msg["kind"]=="voice" { payload["voice_url"]=msg["file_url"].clone(); }
                self.hooks.enqueue("message",payload);
            }
        }
        if count>0 { eprintln!("[tin] {} nhận {count} tin mới (tài khoản {})", auth::now() as u64, self.own); }
        let mut group_items: Vec<(Value, Value)> = Vec::new();
        for ctrl in data["controls"].as_array().into_iter().flatten() {
            let content=&ctrl["content"];
            if content["act_type"] == "voice2text" {
                if let Some(mut payload) = self.voice2text.record(&parsed(&content["data"])) {
                    payload["event"] = json!("voice2text");
                    payload["type"] = json!("voice2text.result");
                    payload["account_id"] = json!(self.own);
                    payload["account"] = json!(self.own);
                    payload["sent_at"] = json!(auth::now() as u64);
                    self.hooks.enqueue("message", payload);
                }
                continue;
            }
            if content["act_type"]!="group" { continue; }
            group_items.push((parsed(&content["data"]), content.clone()));
        }
        if data["_ws_cmd"].as_u64() == Some(603) {
            for key in ["groupEvents", "items", "data"] {
                for item in seen_array_or_obj(&data[key]) {
                    let inner = if item["data"].is_object() || item["data"].is_string() { parsed(&item["data"]) } else { item.clone() };
                    group_items.push((inner, item));
                }
            }
            if group_items.is_empty() {
                group_items.push((data.clone(), data.clone()));
            }
        }
        for (inner, content) in group_items {
            let group=first(&inner,&["groupId","group_id","grid","idTo"]); let group=if group.is_empty(){first(&content,&["groupId","group_id","grid","idTo"])}else{group};
            let act=first(&inner,&["act","type"]); let act=if act.is_empty(){first(&content,&["act","type"])}else{act};
            if group.is_empty() || act.is_empty(){continue;}
            let group=normalize_group_id(&group);
            let event=json!({"threadId":group,"group_id":group,"type":act,"act":act,"data":if inner.is_object(){inner.clone()}else{content.clone()}});
            self.control_event("group_event",&event,json!({"event":"group_event","type":format!("group_event.{act}"),"thread_id":group,"group_event":event}));
            match self_group_membership(&act, &inner, &self.own) {
                Some("left") => {
                    let store = self.store.clone();
                    let g = group.clone();
                    let _ = tokio::task::spawn_blocking(move || store.mark_group_left(&g)).await;
                    if let Some(b) = &book { b.remove_group(&group); }
                    let rkey = format!("thread_removed:group:{group}:{act}");
                    if !self.known(&rkey) {
                        self.remember(rkey);
                        self.events.publish_for(&self.own, json!({"type":"thread_removed","thread_type":"group","thread_id":group,"reason":act,"at":auth::now()}));
                    }
                }
                Some("joined") => {
                    let store = self.store.clone();
                    let g = group.clone();
                    let _ = tokio::task::spawn_blocking(move || store.unmark_group_left(&g)).await;
                    if let Some(b) = &book { b.add_group(&group, &first(&inner, &["groupName", "name"])); }
                }
                _ => {}
            }
        }
        for (kind, thread, ts, msg_id) in self_seen_events(&data, &self.own) {
            let skey = format!("self_seen:{kind}:{thread}:{ts:?}:{msg_id:?}");
            if self.known(&skey) { continue; }
            self.remember(skey);
            let store = self.store.clone();
            let k = kind.clone();
            let t = thread.clone();
            let mid = msg_id.clone();
            let (changed, remaining) = tokio::task::spawn_blocking(move || store.mark_read_up_to(&k, &t, ts, mid.as_deref()))
                .await
                .map_err(|_| store::Error::Database)??;
            if changed {
                self.events.publish_for(&self.own, json!({"type":"mark_seen","thread_type":kind,"thread_id":thread,"unread":remaining,"at":auth::now()}));
            }
        }
        let mut reactions = Vec::new();
        for key in ["reactions","reacts","reactGroups"] {
            for item in data[key].as_array().into_iter().flatten() {
                let thread=first(item,&["idTo","uidFrom","threadId","groupId"]);
                let nested=parsed(&item["content"]);
                let entries=nested["rMsg"].as_array().or_else(||item["reactions"].as_array()).cloned().unwrap_or_else(||vec![item.clone()]);
                for entry in entries {
                    let mid=first(&entry,&["rMsgId","msgId"]); let mid=if mid.is_empty(){first(item,&["rMsgId","msgId"])}else{mid};
                    let sender=first(&entry,&["uidFrom"]); let sender=if sender.is_empty(){first(item,&["uidFrom"])}else{sender};
                    let icon=first(&entry,&["rIcon","icon"]); let icon=if icon.is_empty(){first(item,&["rIcon","icon"])}else{icon};
                    if thread.is_empty() || mid.is_empty() || sender.is_empty(){continue;}
                    let kind = if key == "reactGroups" { "group" } else { "user" };
                    reactions.push([kind.into(), thread.clone(), mid.clone(), sender.clone(), icon.clone()]);
                    let event=json!({"thread_id":thread,"message_id":mid,"sender_id":sender,"icon":icon,"thread_type":if key=="reactGroups"{1}else{0}});
                    let mut payload=event.clone(); payload["event"]=json!("reaction");payload["type"]=json!("reaction.received");
                    self.control_event("reaction",&event,payload);
                }
            }
        }
        if !reactions.is_empty() {
            let store = self.reactions.clone();
            let _ = tokio::task::spawn_blocking(move || store.update(reactions)).await;
        }
        Ok(count)
    }
    fn control_event(&self,kind: &str,event: &Value,mut payload: Value) {
        let key=format!("{kind}:{}",auth::digest(&event.to_string())); if self.known(&key){return;}
        self.remember(key);payload["account_id"]=json!(self.own);payload["account"]=json!(self.own);payload["sent_at"]=json!(auth::now() as u64);
        self.events.publish_for(&self.own,json!({"type":kind,"data":event}));self.hooks.enqueue(kind,payload);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn python_message_shapes_self_page_group_media_and_timestamp() {
        let data=json!({"msgs":[{"uidFrom":"0","idTo":"fake-peer","msgId":"fake-out","content":"fake-self","ts":"1700000000123"}],
            "pageMsgs":[{"uidFrom":"fake-page","idTo":"0","msgId":"fake-page-id","content":{"msg":"fake-page-message"}}],
            "groupMsgs":[{"uidFrom":"fake-peer","idTo":"fake-group","msgId":"fake-group-id","msgType":"share.file","content":{"title":"fake-file","href":"https://example.invalid/fake","params":"{\"fileExt\":\"txt\",\"fileSize\":4}"}}]});
        let msgs=messages(&data,"fake-own"); assert_eq!(msgs.len(),3); assert_eq!(msgs[0]["is_self"],true);assert_eq!(msgs[0]["thread_id"],"fake-peer");assert_eq!(msgs[0]["time"],1700000000);
        assert_eq!(msgs[1]["thread_id"],"fake-page");assert_eq!(msgs[2]["thread_type"],"group"); assert_eq!(msgs[2]["file_name"],"fake-file.txt");
    }

    fn call_record(action: &str, duration: i64) -> Value {
        json!({"msgs":[{"uidFrom":"fake-peer","idTo":"fake-own","msgId":"rec-1","msgType":"chat.recommended","ts":1700000000,
            "content":{"action":action,"title":"sendBubbleMessage","params":json!({"callId":"1304883739","calltype":0,"duration":duration,"isCaller":0}).to_string()}}]})
    }

    /// Bản ghi cuộc gọi (chat.recommended) KHÔNG hiện chữ giữ chỗ «sendBubbleMessage» (chủ máy 22/11: WebUI hiện chữ thô + AI của HA trả lời nó).
    #[test]
    fn call_records_show_client_built_text_not_the_placeholder_title() {
        let missed = messages(&call_record("recommened.misscall", 0), "fake-own").remove(0);
        assert_eq!((missed["kind"].as_str(), missed["text"].as_str()), (Some("system"), Some("Cuộc gọi nhỡ")), "{missed}");
        assert_eq!(missed["call_record"]["missed"], true);
        assert_eq!(missed["call_record"]["call_id"], "1304883739");
        let done = messages(&call_record("recommened.calltime", 62), "fake-own").remove(0);
        assert_eq!((done["kind"].as_str(), done["text"].as_str()), (Some("system"), Some("Cuộc gọi · 1:02")), "{done}");
        let short = messages(&call_record("recommened.calltime", 0), "fake-own").remove(0);
        assert_eq!(short["text"], "Cuộc gọi");
        // Hành động lạ ⇒ không đoán: vẫn là tin thường với chữ của Zalo.
        let other = messages(&call_record("recommened.khac", 5), "fake-own").remove(0);
        assert_eq!((other["kind"].as_str(), other["call_record"].is_null()), (Some("text"), true));
    }

    #[test]
    fn system_messages_use_the_params_msg_template_and_polls_expose_their_id() {
        let data = json!({"groupMsgs":[
            {"uidFrom":"fake-peer","idTo":"fake-group","msgId":"p1","msgType":"group.poll","dName":"An","content":{"params":
                json!({"msg":{"vi":"%1$s tạo cuộc bình chọn mới: %2$s","en":"%1$s created a poll: %2$s"},"question":"Ăn gì?","pollId":"9"}).to_string()}},
            {"uidFrom":"fake-peer","idTo":"fake-group","msgId":"p2","msgType":"group.undo-x","content":{"params":json!({"msg":{"en":"Only English %1$s"},"dName":"Bình"}).to_string()}},
            {"uidFrom":"fake-peer","idTo":"fake-group","msgId":"p3","msgType":"chat.sticker","content":{}},
            {"uidFrom":"fake-peer","idTo":"fake-group","msgId":"p4","content":{"msg":"tin thường"}},
        ]});
        let msgs = messages(&data, "fake-own");
        assert_eq!((msgs[0]["kind"].as_str(), msgs[0]["text"].as_str()), (Some("system"), Some("An tạo cuộc bình chọn mới: Ăn gì?")), "{}", msgs[0]);
        assert_eq!((msgs[0]["poll_id"].as_str(), msgs[0]["poll_question"].as_str()), (Some("9"), Some("Ăn gì?")));
        assert_eq!((msgs[1]["kind"].as_str(), msgs[1]["text"].as_str()), (Some("system"), Some("Only English Bình")));
        assert_eq!((msgs[2]["kind"].as_str(), msgs[2]["text"].as_str()), (Some("system"), Some("[Sticker]")));
        assert_eq!((msgs[3]["kind"].as_str(), msgs[3]["text"].as_str()), (Some("text"), Some("tin thường")), "tin thường không bị đổi");
    }

    /// quote/mentions đi THẲNG trong gói Zalo thật (khớp TQuote/TMention của zca-js) — chỉ cần trích ra làm reply_to/mentions
    /// cho web, không tự dựng field lạ. Tin không trả lời/không nhắc tên thì cả hai phải là null, không phải mảng/object rỗng.
    #[test]
    fn quote_and_mentions_pass_through_from_the_raw_zalo_packet() {
        let data = json!({"groupMsgs":[
            {"uidFrom":"fake-peer","idTo":"fake-group","msgId":"m1","dName":"An","content":{"msg":"@Bình xem cái này"},
                "mentions":[{"uid":"fake-binh","pos":0,"len":5,"type":0}],
                "quote":{"ownerId":"fake-binh","globalMsgId":"g9","cliMsgId":"c9","msg":"Tin gốc","cliMsgType":1,"ts":1,"attach":"","fromD":"","ttl":0}},
            {"uidFrom":"fake-peer","idTo":"fake-group","msgId":"m2","content":{"msg":"không trả lời ai"}},
        ]});
        let msgs = messages(&data, "fake-own");
        assert_eq!(msgs[0]["mentions"], json!([{"uid":"fake-binh","pos":0,"len":5,"type":0}]));
        assert_eq!(msgs[0]["reply_to"], json!({"owner":"fake-binh","text":"Tin gốc","global_msg_id":"g9","client_id":"c9"}));
        assert!(msgs[1]["mentions"].is_null(), "{}", msgs[1]);
        assert!(msgs[1]["reply_to"].is_null(), "{}", msgs[1]);
    }

    /// Tin đã LƯU trước khi app biết loại tin này («sendBubbleMessage» trong kho): đọc lại phải tự sửa, kể cả bản xem trước của danh sách hội thoại.
    #[test]
    fn stored_placeholder_messages_heal_on_read_including_the_thread_preview() {
        let root = crate::test_support::Fixture::new();
        let store = Store::open(&root.0, "fake-own").unwrap();
        let mut old = messages(&call_record("recommened.misscall", 0), "fake-own").remove(0);
        old["kind"] = json!("text"); old["text"] = json!("sendBubbleMessage"); old["call_record"] = Value::Null;      // dạng đã lưu bởi bản cũ
        store.record("user", "fake-peer", &old).unwrap();
        let (history, _) = store.history("user", "fake-peer", 10, 0, None).unwrap();
        assert_eq!((history[0]["kind"].as_str(), history[0]["text"].as_str()), (Some("system"), Some("Cuộc gọi nhỡ")), "{}", history[0]);
        let threads = store.threads().unwrap();
        assert_eq!(threads[0]["last_text"], "Cuộc gọi nhỡ", "bản xem trước hội thoại cũng phải sửa");
        // Tin thường không bị đụng.
        let plain = json!({"id":"x","kind":"text","text":"xin chào","thread_type":"user","raw":{}});
        assert_eq!(heal(&plain, "fake-own"), plain);
    }

    /// Bản ghi cuộc gọi vẫn tới WebUI (sự kiện «message») nhưng KHÔNG đẩy sang HA qua webhook (nếu không trợ lý AI «trả lời» nó).
    #[tokio::test]
    async fn call_records_reach_the_ui_but_not_the_home_assistant_webhook() {
        use axum::{Json, Router, routing::post};
        use crate::test_support::{FakeZalo, Fixture};
        let received = Arc::new(Mutex::new(Vec::<Value>::new()));
        let rec = received.clone();
        let sink = FakeZalo::spawn(Router::new().route("/hook", post(move |Json(body): Json<Value>| {
            let rec = rec.clone();
            async move { rec.lock().unwrap().push(body); Json(json!({"ok":true})) }
        }))).await;
        let root = Fixture::new();
        let store = Arc::new(Store::open(&root.0, "fake-own").unwrap());
        let hub = Arc::new(EventHub::default()); let sub = hub.subscribe(None).unwrap();
        let hooks = Webhooks::open(&root.0, &json!({"message_webhook_url": format!("http://{}/hook", sink.addr)}));
        let ingress = Ingress::new(store, hub, hooks, "fake-own".into());
        ingress.handle(call_record("recommened.misscall", 0)).await.unwrap();
        let event = sub.next().await;
        assert_eq!((event["type"].as_str(), event["msg"]["text"].as_str()), (Some("message"), Some("Cuộc gọi nhỡ")), "{event}");
        ingress.handle(json!({"msgs":[{"uidFrom":"fake-peer","idTo":"fake-own","msgId":"normal-1","content":"xin chào","ts":1700000001}]})).await.unwrap();
        tokio::time::sleep(Duration::from_millis(400)).await;
        let bodies = received.lock().unwrap().clone();
        assert!(bodies.iter().all(|b| b["content"] != "Cuộc gọi nhỡ" && b["zalo_msg_type"] != "chat.recommended"), "bản ghi cuộc gọi bị đẩy sang HA: {bodies:?}");
        assert!(bodies.iter().any(|b| b["content"] == "xin chào"), "tin thường vẫn phải tới HA: {bodies:?}");
    }

    #[tokio::test]
    async fn recall_delete_control_and_reaction_dedup_preserve_python_events() {
        let root=crate::test_support::Fixture::new();let store=Arc::new(Store::open(&root.0,"fake-own").unwrap());
        let hub=Arc::new(EventHub::default());let sub=hub.subscribe(None).unwrap();let hooks=Webhooks::open(&root.0,&json!({}));
        let ingress=Ingress::new(store.clone(),hub,hooks,"fake-own".into());
        ingress.handle(json!({"msgs":[{"msgId":"fake-original","cliMsgId":"fake-client","uidFrom":"fake-peer","idTo":"fake-own","content":"fake-private-text","ts":1700000000}]})).await.unwrap();
        assert_eq!(sub.next().await["type"],"message");
        let recall=json!({"msgs":[{"msgId":"fake-original","uidFrom":"fake-peer","idTo":"fake-own","msgType":"chat.undo","content":{"globalMsgId":"fake-original"}}]});
        ingress.handle(recall.clone()).await.unwrap();ingress.handle(recall).await.unwrap();
        assert_eq!(sub.next().await["type"],"recall");let (history,_)=store.history("user","fake-peer",50,0,None).unwrap();
        assert_eq!(history.len(),1);assert_eq!(history[0]["recalled"],true);assert!(!history[0].to_string().contains("fake-private-text"));
        let delete=json!({"msgs":[{"msgId":"fake-delete-event","uidFrom":"fake-peer","idTo":"fake-own","msgType":"chat.delete","content":[{"globalDelMsgId":"fake-original","clientDelMsgId":"fake-client"}]}]});
        ingress.handle(delete.clone()).await.unwrap();ingress.handle(delete).await.unwrap();
        assert_eq!(sub.next().await["type"],"delete");assert_eq!(store.usage().unwrap()["messages"],0);
        let controls=json!({"controls":[{"content":{"act_type":"group","data":"{\"groupId\":\"fake-group\",\"act\":\"join\"}"}}],
            "reacts":[{"uidFrom":"fake-peer","idTo":"0","content":"{\"rMsg\":[{\"rMsgId\":\"fake-message\",\"rIcon\":\"fake-icon\"}]}"}]});
        for _ in 0..3{ingress.handle(controls.clone()).await.unwrap();}
        assert_eq!(sub.next().await["type"],"group_event");assert_eq!(sub.next().await["type"],"reaction");
        assert!(tokio::time::timeout(Duration::from_millis(30),sub.next()).await.is_err());
    }

    #[tokio::test]
    async fn message_webhook_carries_real_contact_status_friend_stranger_group_and_unknown() {
        use axum::{Json, Router, routing::post};
        use crate::test_support::{FakeZalo, Fixture};

        let received = Arc::new(Mutex::new(Vec::<Value>::new()));
        let rec = received.clone();
        let sink = FakeZalo::spawn(Router::new().route("/hook", post(move |Json(body): Json<Value>| {
            let rec = rec.clone();
            async move { rec.lock().unwrap().push(body); Json(json!({"ok":true})) }
        }))).await;

        let root = Fixture::new();
        let store = Arc::new(Store::open(&root.0, "fake-own").unwrap());
        let hub = Arc::new(EventHub::default());
        let hooks = Webhooks::open(&root.0, &json!({"message_webhook_url": format!("http://{}/hook", sink.addr)}));
        let ingress = Ingress::new(store, hub, hooks, "fake-own".into());
        let book = Arc::new(ContactBook::default());
        ingress.set_contacts(book.clone());

        // Chưa nạp danh bạ -> "unknown"
        ingress.handle(json!({"msgs":[{"msgId":"m0","uidFrom":"fake-u0","idTo":"fake-own","content":"hi0","ts":1700000001}]})).await.unwrap();
        // Nạp danh bạ gồm friend và group
        book.update_contacts(&json!({
            "friends": {"rows": [{"id": "fake-friend", "name": "Ban Be A"}]},
            "groups": {"rows": [{"id": "fake-group", "name": "Nhom Chung"}]}
        }));
        ingress.handle(json!({
            "msgs": [
                {"msgId":"m1","uidFrom":"fake-friend","idTo":"fake-own","content":"hi1","ts":1700000002},
                {"msgId":"m2","uidFrom":"fake-stranger","idTo":"fake-own","content":"hi2","ts":1700000003}
            ],
            "groupMsgs": [
                {"msgId":"m3","uidFrom":"fake-friend","idTo":"fake-group","content":"hi3","ts":1700000004}
            ]
        })).await.unwrap();

        tokio::time::timeout(Duration::from_secs(3), async {
            while received.lock().unwrap().len() < 4 { tokio::time::sleep(Duration::from_millis(10)).await; }
        }).await.unwrap();

        let payloads = received.lock().unwrap();
        assert_eq!(payloads[0]["contact_status"], "unknown");
        assert_eq!(payloads[0]["sender_name"], "Người dùng Ralo");
        assert_eq!(payloads[1]["contact_status"], "friend");
        assert_eq!(payloads[1]["sender_name"], "Ban Be A");
        assert_eq!(payloads[2]["contact_status"], "stranger");
        assert_eq!(payloads[2]["sender_name"], "Người lạ");
        assert_eq!(payloads[3]["contact_status"], "group");
        drop(payloads);

        book.remember_profile("fake-stranger", "Khach La Mau");
        ingress.handle(json!({
            "msgs": [{"msgId":"m4","uidFrom":"fake-stranger","idTo":"fake-own","content":"hi4","ts":1700000005}]
        })).await.unwrap();
        tokio::time::timeout(Duration::from_secs(3), async {
            while received.lock().unwrap().len() < 5 { tokio::time::sleep(Duration::from_millis(10)).await; }
        }).await.unwrap();
        assert_eq!(received.lock().unwrap()[4]["sender_name"], "Khach La Mau");
    }

    #[tokio::test]
    async fn receipts_channel_is_bounded_and_drops_on_full() {
        let root = crate::test_support::Fixture::new();
        let store = Arc::new(Store::open(&root.0, "fake-own").unwrap());
        let events = Arc::new(EventHub::default());
        let hooks = Webhooks::open(&root.0, &json!({}));
        let ingress = Ingress::new(store, events, hooks, "fake-own".into());
        let (tx, mut rx) = tokio::sync::mpsc::channel(1);
        ingress.set_receipts(tx);

        ingress.handle(json!({"msgs":[{"msgId":"m1","cliMsgId":101,"uidFrom":"sender1","idTo":"fake-own","content":"c1","ts":1700000001}]})).await.unwrap();
        ingress.handle(json!({"msgs":[{"msgId":"m2","cliMsgId":102,"uidFrom":"sender2","idTo":"fake-own","content":"c2","ts":1700000002}]})).await.unwrap();

        let rec1 = rx.recv().await.unwrap();
        assert_eq!(rec1.0, "user");
        assert_eq!(rec1.1, "sender1");
        assert!(rx.try_recv().is_err());
    }

    #[tokio::test]
    async fn phone_seen_events_and_self_reply_clear_unread_and_emit_mark_seen_while_peer_seen_does_not() {
        let root = crate::test_support::Fixture::new();
        let store = Arc::new(Store::open(&root.0, "fake-own").unwrap());
        let hub = Arc::new(EventHub::default());
        let sub = hub.subscribe(None).unwrap();
        let hooks = Webhooks::open(&root.0, &json!({}));
        let ingress = Ingress::new(store.clone(), hub, hooks, "fake-own".into());

        // Có 2 tin chưa đọc ở 1-1 peer-1, 2 tin ở nhóm grp-1, và 1 tin ở peer-2
        ingress.handle(json!({
            "msgs": [
                {"msgId":"u1","uidFrom":"peer-1","idTo":"fake-own","content":"a","ts":1700000001000i64},
                {"msgId":"u2","uidFrom":"peer-1","idTo":"fake-own","content":"b","ts":1700000002000i64},
                {"msgId":"p1","uidFrom":"peer-2","idTo":"fake-own","content":"c","ts":1700000003000i64}
            ],
            "groupMsgs": [
                {"msgId":"g1","uidFrom":"peer-1","idTo":"grp-1","content":"ga","ts":1700000004000i64},
                {"msgId":"g2","uidFrom":"peer-2","idTo":"grp-1","content":"gb","ts":1700000005000i64}
            ]
        })).await.unwrap();
        for _ in 0..5 { assert_eq!(sub.next().await["type"], "message"); }

        // 1) Đối phương đọc tin của mình -> KHÔNG được hạ unread của mình
        ingress.handle(json!({
            "_ws_cmd": 502, "_ws_sub": 2,
            "items": [{"uidFrom": "peer-1", "idTo": "fake-own", "seenUids": ["peer-1"], "ts": 1700000009000i64}],
            "groupSeenMsgs": [{"groupId": "grp-1", "seenUids": ["peer-2"], "ts": 1700000009000i64}]
        })).await.unwrap();
        assert!(tokio::time::timeout(Duration::from_millis(40), sub.next()).await.is_err());
        let unread_of = |tid: &str| store.threads().unwrap().into_iter().find(|t| t["thread_id"] == tid).unwrap()["unread"].as_u64().unwrap();
        assert_eq!((unread_of("peer-1"), unread_of("grp-1"), unread_of("peer-2")), (2, 2, 1));

        // 2) Chính mình xem trên điện thoại (WS 502/2 & 522/2) -> hạ reads + unread + phát SSE mark_seen
        ingress.handle(json!({
            "_ws_cmd": 502, "_ws_sub": 2,
            "items": [{"idTo": "peer-1", "seenUids": ["fake-own"], "ts": 1700000002000i64}]
        })).await.unwrap();
        let ev1 = sub.next().await;
        assert_eq!((ev1["type"].as_str(), ev1["thread_type"].as_str(), ev1["thread_id"].as_str(), ev1["unread"].as_u64()),
            (Some("mark_seen"), Some("user"), Some("peer-1"), Some(0)));

        ingress.handle(json!({
            "_ws_cmd": 522, "_ws_sub": 2,
            "groupId": "grp-1", "seenUids": ["fake-own"], "ts": 1700000005000i64
        })).await.unwrap();
        let ev2 = sub.next().await;
        assert_eq!((ev2["type"].as_str(), ev2["thread_type"].as_str(), ev2["thread_id"].as_str(), ev2["unread"].as_u64()),
            (Some("mark_seen"), Some("group"), Some("grp-1"), Some(0)));

        // 3) Chính mình nhắn trả lời từ điện thoại ở peer-2 -> tự đánh dấu đã đọc tin cũ của peer-2
        ingress.handle(json!({
            "msgs": [{"msgId":"p-self","uidFrom":"fake-own","idTo":"peer-2","content":"ok","ts":1700000006000i64}]
        })).await.unwrap();
        let ev3a = sub.next().await;
        let ev3b = sub.next().await;
        let types = [ev3a["type"].as_str().unwrap(), ev3b["type"].as_str().unwrap()];
        assert!(types.contains(&"mark_seen") && types.contains(&"message"), "{types:?}");
        assert_eq!((unread_of("peer-1"), unread_of("grp-1"), unread_of("peer-2")), (0, 0, 0));
    }

    #[tokio::test]
    async fn group_leave_remove_and_disperse_hide_group_keep_db_messages_and_emit_thread_removed() {
        let root = crate::test_support::Fixture::new();
        let store = Arc::new(Store::open(&root.0, "fake-own").unwrap());
        let hub = Arc::new(EventHub::default());
        let sub = hub.subscribe(None).unwrap();
        let hooks = Webhooks::open(&root.0, &json!({}));
        let ingress = Ingress::new(store.clone(), hub, hooks, "fake-own".into());
        let book = Arc::new(ContactBook::default());
        book.update_contacts(&json!({
            "friends": {"rows": []},
            "groups": {"rows": [{"id": "7207174697869896661", "name": "Nhóm Zalo"}]}
        }));
        ingress.set_contacts(book.clone());

        ingress.handle(json!({
            "groupMsgs": [
                {"msgId":"m1","uidFrom":"peer-1","idTo":"7207174697869896661","content":"tin cu 1","ts":1700000001000i64},
                {"msgId":"m2","uidFrom":"peer-1","idTo":"7207174697869896661","content":"tin cu 2","ts":1700000002000i64}
            ]
        })).await.unwrap();
        assert_eq!(sub.next().await["type"], "message");
        assert_eq!(sub.next().await["type"], "message");

        // Thành viên khác rời nhóm -> nhóm vẫn còn trong danh sách
        ingress.handle(json!({
            "controls": [{"content": {"act_type": "group", "data": json!({"groupId":"7207174697869896661","act":"leave","updateMembers":[{"id":"peer-1"}]}).to_string()}}]
        })).await.unwrap();
        assert_eq!(sub.next().await["type"], "group_event");
        assert!(tokio::time::timeout(Duration::from_millis(40), sub.next()).await.is_err());
        assert!(store.threads().unwrap().iter().any(|t| t["thread_id"] == "7207174697869896661"));

        // Chính mình bị xoá khỏi nhóm (remove_member) -> ẩn khỏi danh sách, KHÔNG xoá DB tin cũ, phát SSE thread_removed
        ingress.handle(json!({
            "controls": [{"content": {"act_type": "group", "data": json!({"groupId":"g7207174697869896661","act":"remove_member","updateMembers":[{"id":"fake-own"}]}).to_string()}}]
        })).await.unwrap();
        let e1 = sub.next().await;
        let e2 = sub.next().await;
        let removed = if e1["type"] == "thread_removed" { e1 } else { e2 };
        assert_eq!((removed["type"].as_str(), removed["thread_type"].as_str(), removed["thread_id"].as_str()),
            (Some("thread_removed"), Some("group"), Some("7207174697869896661")));
        assert!(!store.threads().unwrap().iter().any(|t| t["thread_id"] == "7207174697869896661"));
        assert!(!book.has_group("7207174697869896661"));
        assert_eq!(store.history("group", "7207174697869896661", 10, 0, None).unwrap().0.len(), 2, "không xoá DB tin cũ");

        // Vào lại nhóm -> hiện lại trong danh sách
        ingress.handle(json!({
            "_ws_cmd": 603,
            "data": {"groupId": "7207174697869896661", "act": "join", "groupName": "Nhóm Zalo", "updateMembers": [{"id": "fake-own"}]}
        })).await.unwrap();
        assert_eq!(sub.next().await["type"], "group_event");
        assert!(store.threads().unwrap().iter().any(|t| t["thread_id"] == "7207174697869896661"));
        assert!(book.has_group("7207174697869896661"));
    }
}
