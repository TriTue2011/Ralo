use std::{collections::{HashMap, HashSet, VecDeque}, sync::{Arc, Mutex, OnceLock}, time::{Duration, Instant}};
use serde_json::{Value,json};
use crate::{auth, events::EventHub, store::{self,Store,first}, webhooks::Webhooks, zalo::{contacts::{ContactBook, PLACEHOLDER_GROUP_MEMBER, is_valid_display_name, placeholder_for}, cursor::text}};

pub fn parsed(value: &Value) -> Value {
    value.as_str().and_then(|s|serde_json::from_str(s).ok()).unwrap_or_else(||value.clone())
}

fn first_text(value: &Value, keys: &[&str]) -> String {
    keys.iter().map(|key| text(&value[key])).find(|v| !v.is_empty()).unwrap_or_default()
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

fn should_skip_clear_unread(item: &Value) -> bool {
    let is_subchat_cursor = item
        .get("type")
        .and_then(|v| v.as_i64().or_else(|| v.as_str()?.parse().ok()))
        == Some(2)
        && item.get("sct").is_some_and(|v| !v.is_null());
    let zero_last_msg = item
        .get("lastMsgId")
        .is_some_and(|v| text(v) == "0");
    is_subchat_cursor || zero_last_msg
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

#[derive(Debug, Clone, PartialEq, Eq)]
struct ReactionRecord {
    kind: &'static str,
    thread: String,
    msg_id: String,
    cli_msg_id: String,
    sender: String,
    icon: String,
    event_id: String,
}

fn parse_i64_field(value: &Value, key: &str) -> Option<i64> {
    value.get(key).and_then(|v| {
        v.as_i64().or_else(|| v.as_str().and_then(|s| s.trim().parse::<i64>().ok()))
    })
}

fn parse_u64_field(value: &Value, key: &str) -> Option<u64> {
    value.get(key).and_then(|v| {
        v.as_u64()
            .or_else(|| v.as_i64().and_then(|n| u64::try_from(n).ok()))
            .or_else(|| v.as_str().and_then(|s| s.trim().parse::<u64>().ok()))
    })
}

fn collect_reaction_envelope(
    source: &Value,
    reactions_default_kind: &'static str,
    out: &mut Vec<(&'static str, Value)>,
) {
    for (key, def_kind) in [
        ("reacts", "user"),
        ("reactGroups", "group"),
        ("reactions", reactions_default_kind),
        ("react", "user"),
        ("reactGroup", "group"),
    ] {
        for item in seen_array_or_obj(&source[key]) {
            out.push((def_kind, item));
        }
    }
}

fn extract_reactions(data: &Value, own: &str) -> Vec<ReactionRecord> {
    if !data.is_object() {
        return Vec::new();
    }
    let ws_cmd = data["_ws_cmd"].as_u64();
    let ws_sub = data["_ws_sub"].as_u64();
    let reactions_default_kind = if ws_cmd == Some(611) || (ws_cmd == Some(612) && ws_sub == Some(1)) {
        "group"
    } else {
        "user"
    };
    let mut raw_items: Vec<(&'static str, Value)> = Vec::new();
    collect_reaction_envelope(data, reactions_default_kind, &mut raw_items);

    for (key, def_kind) in [("messages", "user"), ("msgs", "user"), ("groupMsgs", "group")] {
        for item in seen_array_or_obj(&data[key]) {
            if item["msgType"].as_str() == Some("chat.reaction") {
                raw_items.push((def_kind, item));
            }
        }
    }

    for ctrl in data["controls"].as_array().into_iter().flatten() {
        let content = &ctrl["content"];
        let act_type = first(content, &["act_type", "type"]).to_ascii_lowercase();
        if matches!(act_type.as_str(), "reaction" | "react") {
            for item in seen_array_or_obj(&content["data"]) {
                raw_items.push(("user", item));
            }
        }
    }

    if raw_items.is_empty()
        && (matches!(ws_cmd, Some(610 | 611 | 612))
            || data["msgType"].as_str() == Some("chat.reaction"))
    {
        for sub_key in ["items", "data"] {
            for sub_item in seen_array_or_obj(&data[sub_key]) {
                let has_envelope = ["reacts", "reactGroups", "react", "reactGroup"]
                    .iter()
                    .any(|k| !sub_item[k].is_null())
                    || (!sub_item["reactions"].is_null()
                        && sub_item.get("uidFrom").is_none()
                        && sub_item.get("senderId").is_none()
                        && sub_item.get("content").is_none());
                if has_envelope {
                    collect_reaction_envelope(&sub_item, reactions_default_kind, &mut raw_items);
                } else {
                    raw_items.push((reactions_default_kind, sub_item));
                }
            }
        }
        if raw_items.is_empty()
            && (!data["content"].is_null()
                || !data["rMsg"].is_null()
                || data["msgType"].as_str() == Some("chat.reaction"))
        {
            raw_items.push((reactions_default_kind, data.clone()));
        }
    }

    let mut out = Vec::new();
    for (default_kind, item) in raw_items {
        let outer_content = parsed(&item["content"]);
        let nested = if outer_content.is_object() && !outer_content["params"].is_null() {
            let p = parsed(&outer_content["params"]);
            if p.is_object() { p } else { outer_content.clone() }
        } else {
            outer_content.clone()
        };
        let rmsg_arr = nested["rMsg"].as_array().or_else(|| item["rMsg"].as_array());
        let from_rmsg = rmsg_arr.is_some();
        let entries = rmsg_arr
            .or_else(|| item["reactions"].as_array())
            .cloned()
            .unwrap_or_else(|| vec![item.clone()]);

        for entry in entries {
            let mut g_mid = first(&entry, &["gMsgID", "gMsgId", "globalMsgId", "rMsgId", "msgId"]);
            if !from_rmsg && g_mid.is_empty() {
                g_mid = first(&item, &["gMsgID", "gMsgId", "globalMsgId", "rMsgId", "msgId"]);
            }
            let mut c_mid = first(&entry, &["cMsgID", "cMsgId", "cliMsgId", "cliMsgID"]);
            if !from_rmsg && c_mid.is_empty() {
                c_mid = first(&item, &["cMsgID", "cMsgId", "cliMsgId", "cliMsgID"]);
            }
            let mid = if !g_mid.is_empty() { g_mid } else { c_mid.clone() };

            let r_type = parse_i64_field(&entry, "rType")
                .or_else(|| parse_i64_field(&nested, "rType"))
                .or_else(|| parse_i64_field(&outer_content, "rType"))
                .or_else(|| parse_i64_field(&item, "rType"));
            if r_type.is_some_and(|t| t < -1) {
                continue;
            }

            let has_icon_field = [&entry, &nested, &outer_content, &item]
                .iter()
                .any(|v| v.get("rIcon").is_some() || v.get("icon").is_some());
            let icon = if r_type == Some(-1) {
                String::new()
            } else {
                let found = [&entry, &nested, &outer_content, &item]
                    .iter()
                    .map(|v| first(v, &["rIcon", "icon"]))
                    .find(|s| !s.is_empty())
                    .unwrap_or_default();
                if !found.is_empty() {
                    found
                } else if let Some(rt) = r_type {
                    if rt >= 0 {
                        crate::zalo::rich_text::REACTION_ICONS
                            .iter()
                            .find(|&&(_, code, _)| code == rt)
                            .map(|&(_, _, s)| s.to_owned())
                            .unwrap_or_default()
                    } else {
                        String::new()
                    }
                } else {
                    String::new()
                }
            };
            if icon.is_empty() && !has_icon_field && r_type != Some(-1) {
                continue;
            }

            let raw_sender = {
                let s = first_text(&entry, &["uidFrom", "senderId", "sender_id"]);
                if s.is_empty() {
                    first_text(&item, &["uidFrom", "senderId", "sender_id"])
                } else {
                    s
                }
            };
            let sender = if raw_sender == "0" && !own.is_empty() {
                own.to_owned()
            } else {
                raw_sender
            };

            let id_to = text(&item["idTo"]);
            let is_group = default_kind == "group"
                || !first(&item, &["groupId", "group_id", "grid"]).is_empty()
                || item["isGroup"] == 1
                || item["isGroup"] == true
                || item["threadType"] == 1
                || item["threadType"] == "group"
                || (id_to.len() > 1
                    && id_to.starts_with('g')
                    && id_to[1..].bytes().all(|b| b.is_ascii_digit()));
            let kind = if is_group { "group" } else { "user" };
            let thread = if kind == "group" {
                normalize_group_id(&first(&item, &["groupId", "group_id", "grid", "idTo", "threadId", "msgKey", "uidFrom"]))
            } else if !sender.is_empty() && sender != own {
                sender.clone()
            } else {
                ["idTo", "threadId", "msgKey", "uidFrom"]
                    .iter()
                    .map(|k| text(&item[*k]))
                    .find(|v| !v.is_empty() && v != "0" && v.as_str() != own)
                    .unwrap_or_else(|| own.to_owned())
            };
            if thread.is_empty() || thread == "0" || mid.is_empty() || sender.is_empty() {
                continue;
            }
            let event_id = first(&item, &["actionId", "msgId", "cliMsgId"]);
            out.push(ReactionRecord {
                kind,
                thread,
                msg_id: mid,
                cli_msg_id: c_mid,
                sender,
                icon,
                event_id,
            });
        }
    }
    out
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
    let actor_keys: &[&str] = if explicit_self {
        &["uidFrom", "seenUid", "fromUid", "actor"]
    } else {
        &["uidFrom", "seenUid", "fromUid", "actor", "uid"]
    };
    let actor = actor_keys
        .iter()
        .map(|k| text(&item[*k]))
        .find(|v| !v.is_empty())
        .unwrap_or_default();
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
    let msg_id = first(item, &["realMsgId", "globalMsgId", "msgId", "msg_id", "lastMsgId"]);
    let msg_id = if msg_id.is_empty() || msg_id == "0" { None } else { Some(msg_id) };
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

    // Gói WS 524 «clearUnreads» — Zalo báo CHÍNH tài khoản này vừa đọc hết các cuộc trò chuyện liệt kê (ở điện thoại/thiết bị khác).
    // Đo thật 27/11 19:35: đọc nhóm Smarthome trên điện thoại ⇒ cmd=524 {clearUnreads:[{idTo,isGroup,lastMsgId,ts,type}]}. Trước đây
    // máy chủ bỏ qua 524 (chỉ đoán 502/522 sub=2 — chưa từng thấy) ⇒ số chưa đọc trên web không giảm.
    let status_map = parsed(&data["statusMap"]);
    for source in [&data["clearUnreads"], &data["clearUnreadInfo"], &status_map["clearUnreads"]] {
        for item in seen_array_or_obj(source) {
            // như ctdozlite unread.rs::merge_read_points: bỏ con trỏ subchat (type=2 có sct) VÀ mốc lastMsgId="0" (không phải điểm đọc thật)
            if should_skip_clear_unread(&item) {
                continue;
            }
            if let Some(entry) = extract_self_seen_item(&item, "user", own, true)
                && (entry.2.is_some() || entry.3.is_some())
            {
                push_unique(entry);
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

const UNKNOWN_LOG_DEDUP_CAP: usize = 4096;

#[derive(Default)]
struct UnknownLogDedup {
    set: HashSet<(String, String)>,
    order: VecDeque<(String, String)>,
}

fn should_log_unknown_msg_type(msg_type: &str, msg_id: &str) -> bool {
    static DEDUP: OnceLock<Mutex<UnknownLogDedup>> = OnceLock::new();
    let mutex = DEDUP.get_or_init(|| Mutex::new(UnknownLogDedup::default()));
    let mut guard = mutex.lock().unwrap_or_else(|e| e.into_inner());
    let dedup = &mut *guard;
    let key = (msg_type.to_owned(), msg_id.to_owned());
    if dedup.set.contains(&key) {
        return false;
    }
    while dedup.set.len() >= UNKNOWN_LOG_DEDUP_CAP {
        if let Some(oldest) = dedup.order.pop_front() {
            dedup.set.remove(&oldest);
        } else {
            break;
        }
    }
    dedup.set.insert(key.clone());
    dedup.order.push_back(key);
    true
}

fn is_static_webpc(url: &str) -> bool {
    url.to_ascii_lowercase().contains("/api/emoticon/sticker/webpc")
}

pub fn sticker_info(msg_type: &str, content: &Value) -> Option<Value> {
    if msg_type != "chat.sticker" {
        return None;
    }
    let obj = parsed(content);
    let id = first(&obj, &["id", "stickerId", "sticker_id"]);
    if id.is_empty() {
        return None;
    }
    let cat_id = first(&obj, &["catId", "cateId", "cat_id", "cate_id"]);
    let stype = obj
        .get("type")
        .or_else(|| obj.get("stickerType"))
        .or_else(|| obj.get("sticker_type"))
        .cloned()
        .unwrap_or(json!(0));
    let webp_url = first(&obj, &["stickerWebpUrl", "webp_url"]);
    let sprite_url = first(&obj, &["stickerSpriteUrl", "sprite_url"]);
    let gif_url = first(&obj, &["stickerGifUrl", "gif_url"]);
    let static_url = first(&obj, &["stickerUrl", "static_url"]);
    let raw_url = first(&obj, &["url"]);
    let total_frames = ["totalFrames", "total_frames", "frames"]
        .iter()
        .find_map(|key| parse_u64_field(&obj, key))
        .unwrap_or(0_u64);
    let duration = parse_u64_field(&obj, "duration").unwrap_or(0_u64);
    let ext = parse_u64_field(&obj, "ext");
    let fkey = parse_u64_field(&obj, "fkey");
    let source = parse_u64_field(&obj, "source");
    let checksum = first(&obj, &["checksum"]);
    let version = parse_u64_field(&obj, "version");
    let url = if !sprite_url.is_empty() && (ext == Some(2_u64) || total_frames > 1_u64) {
        sprite_url.as_str()
    } else if !sprite_url.is_empty()
        && total_frames == 0_u64
        && ext.is_none()
        && (webp_url.is_empty() || is_static_webpc(&webp_url))
    {
        sprite_url.as_str()
    } else if !gif_url.is_empty() {
        gif_url.as_str()
    } else if !webp_url.is_empty() && !is_static_webpc(&webp_url) {
        webp_url.as_str()
    } else if !webp_url.is_empty() {
        webp_url.as_str()
    } else if !static_url.is_empty() {
        static_url.as_str()
    } else {
        raw_url.as_str()
    };
    let mut out = json!({
        "id": id,
        "cat_id": cat_id,
        "type": stype,
    });
    if !url.is_empty() {
        out["url"] = json!(url);
    }
    if !webp_url.is_empty() {
        out["webp_url"] = json!(webp_url.as_str());
    }
    if !sprite_url.is_empty() {
        out["sprite_url"] = json!(sprite_url.as_str());
    }
    if !gif_url.is_empty() {
        out["gif_url"] = json!(gif_url.as_str());
    }
    if !static_url.is_empty() {
        out["static_url"] = json!(static_url.as_str());
    }
    if total_frames > 0_u64 {
        out["total_frames"] = json!(total_frames);
    }
    if duration > 0_u64 {
        out["duration"] = json!(duration);
    }
    if let Some(v) = ext {
        out["ext"] = json!(v);
    }
    if let Some(v) = fkey {
        out["fkey"] = json!(v);
    }
    if let Some(v) = source {
        out["source"] = json!(v);
    }
    if !checksum.is_empty() {
        out["checksum"] = json!(checksum.as_str());
    }
    if let Some(v) = version {
        if v > 0_u64 {
            out["version"] = json!(v);
        }
    }
    Some(out)
}

fn reply_to_from_quote(quote: &Value) -> Value {
    let mut out = json!({
        "owner": text(&quote["ownerId"]),
        "text": text(&quote["msg"]),
        "global_msg_id": text(&quote["globalMsgId"]),
        "client_id": first(quote, &["cliMsgId", "cliMsgID"]),
    });
    let attach = parsed(&quote["attach"]);
    let cli_type = parse_i64_field(quote, "cliMsgType");
    let mut attach_kind = match cli_type {
        Some(31) => Some("voice"),
        Some(32) => Some("photo"),
        Some(36) => Some("sticker"),
        Some(37) => Some("photo"),
        Some(38) => Some("link"),
        Some(43) => Some("location"),
        Some(44) => Some("video"),
        Some(46) => Some("file"),
        Some(49) => Some("gif"),
        _ => None,
    };
    if attach.is_object() {
        let mut thumb = first(
            &attach,
            &["thumbUrl", "thumb", "stickerWebpUrl", "stickerSpriteUrl", "stickerUrl"],
        );
        if thumb.is_empty() && matches!(attach_kind, Some("photo" | "gif")) {
            thumb = first(&attach, &["normalUrl", "oriUrl", "href"]);
        }
        if !thumb.is_empty() {
            if attach_kind.is_none() {
                attach_kind = Some("photo");
            }
            out["thumb"] = json!(thumb);
        }
        if attach_kind.is_some() {
            let name = first(&attach, &["title", "fileName", "file_name"]);
            if !name.is_empty() {
                out["attach_name"] = json!(name);
            }
        }
        if attach_kind == Some("sticker") {
            let sid = first(&attach, &["id", "stickerId", "sticker_id"]);
            if !sid.is_empty() {
                out["sticker_id"] = json!(sid);
            }
            let cat = first(&attach, &["catId", "cateId", "cat_id", "cate_id"]);
            if !cat.is_empty() {
                out["sticker_cat_id"] = json!(cat);
            }
        }
    }
    if let Some(kind) = attach_kind {
        out["attach_kind"] = json!(kind);
    }
    out
}

fn heal_reply_to(msg: &mut Value) {
    if msg["recalled"] == true || !msg["raw"]["quote"].is_object() {
        return;
    }
    let enriched = reply_to_from_quote(&msg["raw"]["quote"]);
    if msg["reply_to"].is_object() {
        for key in ["thumb", "attach_kind", "attach_name", "sticker_id", "sticker_cat_id"] {
            if msg["reply_to"].get(key).is_none_or(Value::is_null)
                && let Some(val) = enriched.get(key).filter(|v| !v.is_null())
            {
                msg["reply_to"][key] = val.clone();
            }
        }
    } else if msg["reply_to"].is_null() {
        msg["reply_to"] = enriched;
    }
}

/// Tin đã lưu TRƯỚC khi app biết loại tin hệ thống (chữ giữ chỗ «sendBubbleMessage», chữ rỗng): tính lại từ `raw` (port `_heal` của message_store.py).
pub fn heal(message: &Value, own: &str) -> Value {
    let mut out = heal_inner(message, own);
    heal_reply_to(&mut out);
    out
}

fn heal_inner(message: &Value, own: &str) -> Value {
    let raw = &message["raw"];
    if message["recalled"] != true && raw.is_object() && first(raw, &["msgType", "type"]) == "chat.sticker" {
        let info = sticker_info("chat.sticker", &raw["content"]);
        let cur_text = text(&message["text"]);
        let bad_text = cur_text.is_empty()
            || cur_text == "sendBubbleMessage"
            || (cur_text.trim_start().starts_with('{') && parsed(&raw["content"]).is_object());
        if message["kind"].as_str() != Some("sticker")
            || (message["sticker"].is_null() && info.is_some())
            || bad_text
        {
            let mut out = message.clone();
            out["kind"] = json!("sticker");
            if bad_text {
                out["text"] = json!("[Sticker]");
            }
            if let Some(st) = info {
                out["sticker"] = st;
            }
            return out;
        }
        return message.clone();
    }
    let kind = message["kind"].as_str().unwrap_or("text");
    if kind != "text" && kind != "system" { return message.clone(); }
    let placeholder = message["text"] == "sendBubbleMessage";
    if (!text(&message["text"]).is_empty() && !placeholder) || (kind == "system" && !placeholder) { return message.clone(); }
    if !raw.is_object() { return message.clone(); }
    let key = if message["thread_type"] == "group" { "groupMsgs" } else { "msgs" };
    let data = json!({ key: [raw.clone()] });
    match messages_inner(&data, own, false).into_iter().next() {
        Some(n) if n["kind"] == "system" => { let mut out = message.clone(); out["text"] = n["text"].clone(); out["kind"] = json!("system"); out["call_record"] = n["call_record"].clone(); out }
        _ => message.clone(),
    }
}

pub fn messages(data: &Value, own: &str) -> Vec<Value> {
    messages_inner(data, own, true)
}

fn messages_inner(data: &Value, own: &str, log_unknown: bool) -> Vec<Value> {
    let mut out = Vec::new();
    for (key,kind) in [("msgs","user"),("pageMsgs","user"),("groupMsgs","group")] {
        for raw in data[key].as_array().into_iter().flatten().filter(|v|v.is_object()) {
            let mut raw=raw.clone();
            let mut sender=text(&raw["uidFrom"]); let mut peer=text(&raw["idTo"]);
            if ((sender.is_empty() || sender=="0") && (peer.is_empty() || peer=="0")) || (sender=="0" && !own.is_empty()) {
                sender=own.into(); if peer.is_empty() || peer=="0" { peer=own.into(); }
                raw["uidFrom"]=json!(sender); raw["idTo"]=json!(peer);
            }
            if peer == "0" && !own.is_empty() && sender == own {
                peer = own.into();
                raw["idTo"] = json!(peer);
            }
            let thread=if kind=="group" { if peer.is_empty() || peer=="0" { sender.clone() } else { peer } }
                else if !sender.is_empty() && sender!=own { sender.clone() } else if !peer.is_empty() && peer!="0" { peer } else { own.into() };
            if thread.is_empty() || thread=="0" { continue; }
            let content=&raw["content"]; let params=parsed(&content["params"]);
            let mut text_value=if content.is_object() { first_text(content,&["msg","title"]) } else { first_text(&raw,&["message","content","text","body"]) };
            let msg_type=first(&raw,&["msgType","type"]);
            if msg_type == "chat.reaction" { continue; }
            let mut file_name=first(&raw,&["fileName","file_name","title"]);
            let message_kind=match msg_type.as_str() {
                "share.file"|"file"|"sharefile"=>"file", "chat.photo"|"chat.gif"|"photo"|"image"=>"photo",
                "chat.voice"|"voice"|"voicemp3"|"mp3"=>"voice", "chat.video.msg"=>"video",
                "chat.undo"=>"system", "chat.sticker"=>"sticker", _ if !file_name.is_empty()=>"file", _=>"text",
            };
            let file_ext=text(&params["fileExt"]).to_lowercase();
            if matches!(message_kind,"file"|"photo"|"voice"|"video") {
                if file_name.is_empty() { file_name=text(&content["title"]); }
                if !file_name.is_empty() && !file_ext.is_empty() && !file_name.to_lowercase().ends_with(&format!(".{file_ext}")) { file_name.push('.'); file_name.push_str(&file_ext); }
                if !file_name.is_empty() { text_value=file_name.clone(); }
            }
            if msg_type=="chat.undo" { text_value="Một tin nhắn đã được thu hồi".into(); }
            if msg_type=="chat.sticker" && (text_value.is_empty() || (text_value.trim_start().starts_with('{') && parsed(content).is_object())) { text_value="[Sticker]".into(); }
            let sticker = sticker_info(&msg_type, content);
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
            let msg_id = first(&raw, &["msgId", "msgID", "messageId", "cliMsgId", "cliMsgID", "id", "msg_id"]);
            // Chẩn đoán (27/11): đổi hình nền ở điện thoại sinh tin hệ thống «X đổi hình nền» ở CẢ HAI bên nhưng KHÔNG vào DB — loại tin
            // lạ, không chữ. Ghi LOẠI tin + tên trường (không giá trị) để biết đúng msgType mà tự áp hình nền.
            if text_value.is_empty() && message_kind == "text" && log_unknown {
                let dedup_id = if msg_id.is_empty() {
                    format!("_:{thread}:{}", first(&raw, &["timestamp", "createdAt", "time", "sentAt", "ts"]))
                } else {
                    msg_id.clone()
                };
                if should_log_unknown_msg_type(&msg_type, &dedup_id) {
                    let khoa_nd: Vec<String> = parsed(content).as_object().map(|o| o.keys().cloned().collect()).unwrap_or_default();
                    let khoa_ts: Vec<String> = params.as_object().map(|o| o.keys().cloned().collect()).unwrap_or_default();
                    eprintln!("[tin] loai_la msgType={msg_type:?} msgId={msg_id:?} noi_dung={khoa_nd:?} params={khoa_ts:?}");
                }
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
            let quote = &raw["quote"];
            let reply_to = if quote.is_object() {
                reply_to_from_quote(quote)
            } else {
                Value::Null
            };
            let mentions=if raw["mentions"].is_array() { raw["mentions"].clone() } else { Value::Null };
            let msg=json!({"id":msg_id,
                "client_id":first(&raw,&["cliMsgId","cliMsgID"]),"global_msg_id":text(&raw["globalMsgId"]),
                "sender_id":sender,"sender_name":text(&raw["dName"]),"text":text_value,"time":time,"kind":message_kind,
                "file_name":file_name,"file_url":if url.is_empty(){Value::Null}else{json!(url)},
                "thumb_url":if thumb.is_empty(){Value::Null}else{json!(thumb)},
                "file_size":params.get("fileSize").cloned().unwrap_or(Value::Null),"file_ext":file_ext,
                "file_checksum":params.get("checksum").cloned().unwrap_or(Value::Null),"f_type":params.get("fType").cloned().unwrap_or(Value::Null),
                "poll_id":poll_id,"poll_question":poll_question,"theme":theme.unwrap_or(Value::Null),"call_record":call_record.clone().unwrap_or(Value::Null),"sticker":sticker.unwrap_or(Value::Null),
                "reply_to":reply_to,"mentions":mentions,
                "direction":if is_self{"out"}else{"in"},"is_self":is_self,"thread_type":kind,"thread_id":thread,"raw":raw});
            out.push(msg);
        }
    }
    out
}

pub struct HistoryIngestStats {
    pub added: usize,
    pub threads: std::collections::HashSet<(String, String)>,
    pub read_points: usize,
}

pub struct Ingress {
    pub store: Arc<Store>, pub events: Arc<EventHub>, pub hooks: Arc<Webhooks>, own: String,
    pub files:Arc<crate::zalo::file_async::FileAsync>,
    pub(crate) reactions: Arc<crate::zalo::reaction::Reactions>,
    pub(crate) voice2text: crate::zalo::voice2text::Results,
    file_downloads: Option<tokio::sync::mpsc::Sender<crate::zalo::file_inbox::Attachment>>,
    gate: tokio::sync::Mutex<()>, seen: Mutex<HashMap<String,Instant>>,
    call_service: Mutex<Option<Arc<crate::calls::service::CallService>>>,
    phone_sync_ctrl: Mutex<Option<Arc<dyn Fn(&Value) + Send + Sync>>>,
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
            call_service:Mutex::new(None),phone_sync_ctrl:Mutex::new(None),friends:Mutex::new(None),contacts:Mutex::new(None),receipts:Mutex::new(None),reactions:Arc::default(),voice2text:Default::default(),file_downloads:None}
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
    pub fn set_phone_sync_hook(&self, hook: Arc<dyn Fn(&Value) + Send + Sync>) { *self.phone_sync_ctrl.lock().unwrap() = Some(hook); }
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

    async fn apply_self_seen_locked(&self, data: &Value) -> Result<(usize, usize), store::Error> {
        let events = self_seen_events(data, &self.own);
        let found = events.len();
        let mut decreased = 0usize;
        for (kind, thread, ts, msg_id) in events {
            let skey = format!("self_seen:{kind}:{thread}:{ts:?}:{msg_id:?}");
            if self.known(&skey) { continue; }
            let store = self.store.clone();
            let k = kind.clone();
            let t = thread.clone();
            let mid = msg_id.clone();
            let (changed, remaining) = tokio::task::spawn_blocking(move || store.mark_read_up_to(&k, &t, ts, mid.as_deref()))
                .await
                .map_err(|_| store::Error::Database)??;
            self.remember(skey);
            if changed {
                decreased += 1;
                self.events.publish_for(&self.own, json!({"type":"mark_seen","thread_type":kind,"thread_id":thread,"unread":remaining,"at":auth::now()}));
            }
        }
        Ok((found, decreased))
    }

    /// Chỉ áp mốc «đã đọc» từ một lô dữ liệu (lượt bù đã đọc khi khởi động / WS kết nối lại);
    /// KHÔNG nạp tin nhắn, KHÔNG phát webhook, KHÔNG xử lý control/reaction.
    pub async fn apply_self_seen_only(&self, data: &Value) -> Result<(usize, usize), store::Error> {
        let _gate = self.gate.lock().await;
        self.apply_self_seen_locked(data).await
    }

    fn enrich_sender_name(&self, msg: &mut Value, book: Option<&ContactBook>) {
        if msg["is_self"] != true {
            let sid = text(&msg["sender_id"]);
            let cur_name = text(&msg["sender_name"]);
            let is_group = msg["thread_type"].as_str() == Some("group");
            if is_valid_display_name(&cur_name, &sid) {
                if let Some(b) = book {
                    b.remember_profile(&sid, &cur_name);
                }
            } else if is_group {
                if let Some(b) = book {
                    msg["sender_name"] = json!(b.group_sender_display_name(&sid, &self.own, &cur_name));
                } else {
                    msg["sender_name"] = json!(PLACEHOLDER_GROUP_MEMBER);
                }
            } else if let Some(b) = book {
                msg["sender_name"] = json!(b.display_name("user", &sid, &self.own, &cur_name));
            } else {
                msg["sender_name"] = json!(placeholder_for("user", self.contact_status("user", &sid)));
            }
        }
    }

    pub async fn ingest_history(&self, data: Value) -> Result<HistoryIngestStats, store::Error> {
        let _gate = self.gate.lock().await;
        let book = self.contacts.lock().unwrap().clone();
        let mut items = Vec::new();
        for mut msg in messages(&data, &self.own) {
            self.enrich_sender_name(&mut msg, book.as_deref());
            let kind = text(&msg["thread_type"]);
            let thread = text(&msg["thread_id"]);
            if kind.is_empty() || thread.is_empty() {
                continue;
            }
            items.push((kind, thread, msg));
        }
        let seen_events = self_seen_events(&data, &self.own);
        let store = self.store.clone();
        tokio::task::spawn_blocking(move || {
            let mut added = 0usize;
            let mut threads = std::collections::HashSet::new();
            // Tin nhập từ LỊCH SỬ (bản sao lưu điện thoại / kéo máy chủ) không được thành «chưa đọc» — như ctdozlite
            // unread.rs `unread_unknown_is_not_fabricated_from_history`. Đo thật 28/11: nhập 12.504 tin ⇒ hội thoại cũ hiện 17, 11… chưa đọc.
            // Chỉ áp cho tin cũ hơn 10 phút để tin mới thật đến trong lúc đồng bộ vẫn giữ chưa đọc; mốc đọc không bao giờ lùi.
            let cutoff = auth::now() - 600.0;
            let mut read_upto: std::collections::HashMap<(String, String), f64> = std::collections::HashMap::new();
            for (kind, thread, msg) in items {
                if let Some(t) = msg["time"].as_f64().filter(|t| *t <= cutoff) {
                    let e = read_upto.entry((kind.clone(), thread.clone())).or_insert(t);
                    if t > *e { *e = t; }
                }
                let fresh = store.record(&kind, &thread, &msg)?;
                if fresh {
                    added += 1;
                    threads.insert((kind.clone(), thread.clone()));
                }
                if msg["is_self"] == true {
                    let ts = msg["time"].as_f64();
                    if fresh || ts.is_some() {
                        let _ = store.mark_read_up_to(&kind, &thread, ts, None);
                    }
                }
            }
            for ((kind, thread), t) in read_upto {
                let _ = store.mark_read_up_to(&kind, &thread, Some(t), None);
            }
            let mut read_points = 0usize;
            for (kind, thread, ts, msg_id) in seen_events {
                if store.mark_read_up_to(&kind, &thread, ts, msg_id.as_deref()).is_ok() {
                    read_points += 1;
                }
            }
            Ok(HistoryIngestStats { added, threads, read_points })
        })
        .await
        .map_err(|_| store::Error::Database)?
    }

    pub async fn handle(&self,data: Value) -> Result<usize,store::Error> {
        self.handle_from(data, "ingress").await
    }

    pub async fn handle_from(&self,data: Value, via: &str) -> Result<usize,store::Error> {
        self.files.handle(&data);
        let phone_sync_hook = self.phone_sync_ctrl.lock().unwrap().clone();
        if let Some(hook) = phone_sync_hook {
            hook(&data);
        }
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
            self.enrich_sender_name(&mut msg, book.as_deref());
            let kind=text(&msg["thread_type"]); let thread=text(&msg["thread_id"]);
            let digest=auth::digest(&format!("{kind}|{thread}|{}|{}",store::dedup_key(&msg),text(&msg["raw"]["msgType"])));
            if self.known(&digest) { continue; }
            let store=self.store.clone(); let m=msg.clone(); let k=kind.clone(); let t=thread.clone();
            let (fresh,changed)=match tokio::task::spawn_blocking(move || {
                match m["raw"]["msgType"].as_str() {
                    Some("chat.delete") => Ok((false,store.change_message(&k,&t,&m["raw"]["content"],true)?)),
                    Some("chat.undo") => {let ids=store.change_message(&k,&t,&m["raw"]["content"],false)?;if !ids.is_empty(){Ok((false,ids))}else{Ok((store.record(&k,&t,&m)?,Vec::new()))}}
                    _=>Ok::<_,store::Error>((store.record(&k,&t,&m)?,Vec::new())),
                }
            }).await {
                Ok(Ok(res)) => res,
                Ok(Err(store::Error::TooLarge)) => {
                    eprintln!("[tin] bo_qua_tin_qua_lon thread={kind}:{thread} id={}", text(&msg["id"]));
                    self.remember(digest);
                    continue;
                }
                Ok(Err(e)) => return Err(e),
                Err(_) => return Err(store::Error::Database),
            };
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
        let _ = self.apply_self_seen_locked(&data).await?;
        let mut extracted = extract_reactions(&data, &self.own);
        for rec in &mut extracted {
            if rec.msg_id == rec.cli_msg_id && !rec.cli_msg_id.is_empty() {
                let store = self.store.clone();
                let kind = rec.kind.to_owned();
                let thread = rec.thread.clone();
                let cli = rec.cli_msg_id.clone();
                if let Ok(Ok(Some(resolved))) = tokio::task::spawn_blocking(move || store.resolve_msg_id(&kind, &thread, &cli)).await {
                    rec.msg_id = resolved;
                }
            }
        }
        let ws_cmd = data["_ws_cmd"].as_u64();
        let nguon = ws_cmd.map(|c| format!("ws:{c}")).unwrap_or_else(|| via.to_owned());
        if !extracted.is_empty() || matches!(ws_cmd, Some(610 | 611 | 612)) {
            eprintln!("[cam_xuc] nguon={nguon} so_muc={}", extracted.len());
        }
        if ws_cmd == Some(612) && extracted.is_empty() {
            static LOGGED_EMPTY_612: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
            if !LOGGED_EMPTY_612.swap(true, std::sync::atomic::Ordering::Relaxed) {
                eprintln!("[cam_xuc] cau_truc cmd=612 sub={} {}", data["_ws_sub"].as_u64().unwrap_or(0), crate::zalo::ws::cau_truc(&data, 0));
            }
        }
        let rows: Vec<crate::zalo::reaction::Row> = extracted
            .iter()
            .map(|rec| [rec.kind.into(), rec.thread.clone(), rec.msg_id.clone(), rec.sender.clone(), rec.icon.clone()])
            .collect();
        if !rows.is_empty() {
            let store = self.reactions.clone();
            let _ = tokio::task::spawn_blocking(move || store.update(rows)).await;
        }
        for rec in &extracted {
            let mut event = json!({
                "thread_id": rec.thread,
                "message_id": rec.msg_id,
                "sender_id": rec.sender,
                "icon": rec.icon,
                "thread_type": if rec.kind == "group" { 1 } else { 0 },
            });
            if !rec.cli_msg_id.is_empty() {
                event["cli_msg_id"] = json!(rec.cli_msg_id);
            }
            let mut payload = event.clone();
            payload["event"] = json!("reaction");
            payload["type"] = json!("reaction.received");
            self.control_event_keyed(
                "reaction",
                (!rec.event_id.is_empty()).then_some(rec.event_id.as_str()),
                &event,
                payload,
            );
        }
        Ok(count)
    }
    fn control_event(&self, kind: &str, event: &Value, payload: Value) {
        self.control_event_keyed(kind, None, event, payload);
    }
    fn control_event_keyed(&self, kind: &str, event_key: Option<&str>, event: &Value, mut payload: Value) {
        let key = match event_key.filter(|k| !k.is_empty()) {
            Some(id) => format!("{kind}:{id}:{}", auth::digest(&event.to_string())),
            None => format!("{kind}:{}", auth::digest(&event.to_string())),
        };
        if self.known(&key) { return; }
        self.remember(key);
        payload["account_id"] = json!(self.own);
        payload["account"] = json!(self.own);
        payload["sent_at"] = json!(auth::now() as u64);
        self.events.publish_for(&self.own, json!({"type": kind, "data": event}));
        self.hooks.enqueue(kind, payload);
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
        assert_eq!((msgs[2]["kind"].as_str(), msgs[2]["text"].as_str()), (Some("sticker"), Some("[Sticker]")));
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

    #[test]
    fn quote_attach_extracts_thumb_and_kind_for_media_quotes() {
        let data = json!({"groupMsgs":[
            {"uidFrom":"fake-peer","idTo":"fake-group","msgId":"q-photo","content":{"msg":"xem ảnh"},
                "quote":{"ownerId":"fake-binh","globalMsgId":"g1","cliMsgId":"c1","msg":"","cliMsgType":32,
                    "attach":json!({"thumbUrl":"https://img.example/thumb.jpg","oriUrl":"https://img.example/ori.jpg"}).to_string()}},
            {"uidFrom":"fake-peer","idTo":"fake-group","msgId":"q-photo-fb","content":{"msg":"ảnh ori"},
                "quote":{"ownerId":"fake-binh","globalMsgId":"g2","cliMsgId":"c2","msg":"","cliMsgType":32,
                    "attach":json!({"oriUrl":"https://img.example/only-ori.jpg"}).to_string()}},
            {"uidFrom":"fake-peer","idTo":"fake-group","msgId":"q-video","content":{"msg":"xem video"},
                "quote":{"ownerId":"fake-binh","globalMsgId":"g3","cliMsgId":"c3","msg":"","cliMsgType":44,
                    "attach":json!({"thumb":"https://vid.example/poster.jpg","href":"https://vid.example/clip.mp4","title":"clip.mp4"}).to_string()}},
            {"uidFrom":"fake-peer","idTo":"fake-group","msgId":"q-file","content":{"msg":"xem file"},
                "quote":{"ownerId":"fake-binh","globalMsgId":"g4","cliMsgId":"c4","msg":"","cliMsgType":46,
                    "attach":json!({"href":"https://file.example/doc.pdf","title":"doc.pdf"}).to_string()}},
            {"uidFrom":"fake-peer","idTo":"fake-group","msgId":"q-sticker","content":{"msg":"sticker"},
                "quote":{"ownerId":"fake-binh","globalMsgId":"g5","cliMsgId":"c5","msg":"","cliMsgType":36,
                    "attach":json!({"id":123,"catId":45,"stickerWebpUrl":"https://stk.example/123.webp"}).to_string()}},
            {"uidFrom":"fake-peer","idTo":"fake-group","msgId":"q-gif","content":{"msg":"gif"},
                "quote":{"ownerId":"fake-binh","globalMsgId":"g6","cliMsgId":"c6","msg":"","cliMsgType":49,
                    "attach":json!({"href":"https://gif.example/anim.gif"}).to_string()}}
        ]});
        let msgs = messages(&data, "fake-own");
        assert_eq!(msgs.len(), 6);

        assert_eq!(msgs[0]["reply_to"]["attach_kind"], "photo");
        assert_eq!(msgs[0]["reply_to"]["thumb"], "https://img.example/thumb.jpg");

        assert_eq!(msgs[1]["reply_to"]["attach_kind"], "photo");
        assert_eq!(msgs[1]["reply_to"]["thumb"], "https://img.example/only-ori.jpg");

        assert_eq!(msgs[2]["reply_to"]["attach_kind"], "video");
        assert_eq!(msgs[2]["reply_to"]["thumb"], "https://vid.example/poster.jpg");
        assert_eq!(msgs[2]["reply_to"]["attach_name"], "clip.mp4");

        assert_eq!(msgs[3]["reply_to"]["attach_kind"], "file");
        assert_eq!(msgs[3]["reply_to"]["attach_name"], "doc.pdf");
        assert!(msgs[3]["reply_to"]["thumb"].is_null(), "{}", msgs[3]["reply_to"]);

        assert_eq!(msgs[4]["reply_to"]["attach_kind"], "sticker");
        assert_eq!(msgs[4]["reply_to"]["sticker_id"], "123");
        assert_eq!(msgs[4]["reply_to"]["sticker_cat_id"], "45");
        assert_eq!(msgs[4]["reply_to"]["thumb"], "https://stk.example/123.webp");

        assert_eq!(msgs[5]["reply_to"]["attach_kind"], "gif");
        assert_eq!(msgs[5]["reply_to"]["thumb"], "https://gif.example/anim.gif");
    }

    #[test]
    fn heal_enriches_stored_quote_reply_to_with_thumb_and_kind() {
        let quote = json!({
            "ownerId": "fake-binh",
            "globalMsgId": "g10",
            "cliMsgId": "c10",
            "msg": "",
            "cliMsgType": 32,
            "attach": json!({"thumbUrl": "https://img.example/t.jpg", "oriUrl": "https://img.example/o.jpg"}).to_string()
        });
        let stored = json!({
            "id": "m10",
            "kind": "text",
            "text": "đây nè",
            "thread_type": "group",
            "reply_to": {
                "owner": "fake-binh",
                "text": "",
                "global_msg_id": "g10",
                "client_id": "c10"
            },
            "raw": {"quote": quote}
        });
        let healed = heal(&stored, "fake-own");
        assert_eq!(healed["reply_to"]["thumb"], "https://img.example/t.jpg");
        assert_eq!(healed["reply_to"]["attach_kind"], "photo");
        assert_eq!(healed["reply_to"]["owner"], "fake-binh");
        assert_eq!(healed["reply_to"]["global_msg_id"], "g10");

        let mut recalled = stored;
        recalled["recalled"] = json!(true);
        assert_eq!(heal(&recalled, "fake-own"), recalled);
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

    #[test]
    fn ws_524_clear_unreads_from_phone_marks_threads_read() {
        // Cấu trúc đúng như gói thật bắt được 27/11 19:35 (đọc nhóm trên điện thoại), giá trị giả.
        let data = serde_json::json!({
            "_ws_cmd": 524, "_ws_sub": 0,
            "clearUnreads": [
                {"idTo": "7953696368991176113", "isGroup": 1, "lastMsgId": "8536001214894", "ts": "1795768504000", "type": 0},
                {"idTo": "fake-peer-1", "isGroup": 0, "lastMsgId": "8536001214900", "ts": 1795768505000_u64, "type": 0}
            ],
            "delivereds": [], "eesession": [], "groupMsgs": [], "groupSeens": [], "more": 0, "msgs": [], "pageMsgs": [], "seens": []
        });
        let ev = self_seen_events(&data, "fake-own");
        assert!(ev.contains(&("group".into(), "7953696368991176113".into(), Some(1795768504000.0), Some("8536001214894".into()))), "{ev:?}");
        assert!(ev.contains(&("user".into(), "fake-peer-1".into(), Some(1795768505000.0), Some("8536001214900".into()))), "{ev:?}");
        assert_eq!(ev.len(), 2);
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

    #[test]
    fn self_seen_events_reads_clear_unread_variants_and_ignores_subchat_and_zero() {
        let data = json!({
            "clearUnreads": [
                {"idTo": "peer-1", "isGroup": 0, "lastMsgId": "m1", "ts": 1700000001000_i64, "type": 0},
                {"idTo": "sub-1", "isGroup": 0, "lastMsgId": "m-sub1", "ts": 1700000001100_i64, "type": 2, "sct": 1},
                {"idTo": "sub-2", "isGroup": 0, "lastMsgId": "m-sub2", "ts": 1700000001200_i64, "type": "2", "sct": 1},
                {"idTo": "zero-1", "isGroup": 0, "lastMsgId": "0", "type": 0},
                {"idTo": "zero-with-ts", "isGroup": 0, "lastMsgId": "0", "ts": 1700000001300_i64, "type": 0}
            ],
            "clearUnreadInfo": [
                {"idTo": "peer-2", "isGroup": 0, "lastMsgId": "m2", "ts": 1700000002000_i64, "type": 0}
            ],
            "statusMap": {
                "clearUnreads": [
                    {"idTo": "g7953696368991176113", "isGroup": 1, "lastMsgId": "mg1", "ts": 1700000003000_i64, "type": 0}
                ]
            }
        });
        let ev = self_seen_events(&data, "fake-own");
        assert_eq!(ev.len(), 3, "{ev:?}");
        assert!(ev.contains(&("user".into(), "peer-1".into(), Some(1700000001000.0), Some("m1".into()))), "{ev:?}");
        // lastMsgId="0" luôn bỏ, kể cả có ts — theo ctdozlite unread.rs::merge_read_points (và test phone_sync peer-v2)
        assert!(!ev.iter().any(|e| e.1 == "zero-with-ts" || e.1 == "zero-1"), "{ev:?}");
        assert!(ev.contains(&("user".into(), "peer-2".into(), Some(1700000002000.0), Some("m2".into()))), "{ev:?}");
        assert!(ev.contains(&("group".into(), "7953696368991176113".into(), Some(1700000003000.0), Some("mg1".into()))), "{ev:?}");

        let data_str = json!({
            "statusMap": json!({
                "clearUnreads": [
                    {"idTo": "peer-3", "isGroup": 0, "lastMsgId": "m3", "ts": 1700000004000_i64, "type": 0}
                ]
            }).to_string()
        });
        let ev_str = self_seen_events(&data_str, "fake-own");
        assert_eq!(ev_str, vec![("user".into(), "peer-3".into(), Some(1700000004000.0), Some("m3".into()))]);
    }

    #[tokio::test]
    async fn apply_self_seen_only_clears_unread_emits_mark_seen_and_ignores_messages() {
        let root = crate::test_support::Fixture::new();
        let store = Arc::new(Store::open(&root.0, "fake-own").unwrap());
        let hub = Arc::new(EventHub::default());
        let sub = hub.subscribe(None).unwrap();
        let hooks = Webhooks::open(&root.0, &json!({}));
        let ingress = Ingress::new(store.clone(), hub, hooks, "fake-own".into());

        ingress.handle(json!({
            "msgs": [
                {"msgId": "u1", "uidFrom": "peer-1", "idTo": "fake-own", "content": "a", "ts": 1700000001000_i64},
                {"msgId": "u2", "uidFrom": "peer-1", "idTo": "fake-own", "content": "b", "ts": 1700000002000_i64}
            ],
            "groupMsgs": [
                {"msgId": "g1", "uidFrom": "peer-1", "idTo": "7953696368991176113", "content": "ga", "ts": 1700000004000_i64},
                {"msgId": "g2", "uidFrom": "peer-2", "idTo": "7953696368991176113", "content": "gb", "ts": 1700000005000_i64}
            ]
        })).await.unwrap();
        for _ in 0..4 {
            assert_eq!(sub.next().await["type"], "message");
        }

        let unread_of = |tid: &str| {
            store.threads().unwrap().into_iter().find(|t| t["thread_id"] == tid).unwrap()["unread"].as_u64().unwrap()
        };
        assert_eq!((unread_of("peer-1"), unread_of("7953696368991176113")), (2, 2));

        let batch = json!({
            "_ws_cmd": 524,
            "clearUnreads": [
                {"idTo": "peer-1", "isGroup": 0, "lastMsgId": "u2", "ts": 1700000002000_i64, "type": 0},
                {"idTo": "g7953696368991176113", "isGroup": 1, "lastMsgId": "g2", "ts": 1700000005000_i64, "type": 0}
            ],
            "msgs": [
                {"msgId": "u-new", "uidFrom": "peer-1", "idTo": "fake-own", "content": "ignored", "ts": 1700000009000_i64}
            ],
            "groupMsgs": [
                {"msgId": "g-new", "uidFrom": "peer-1", "idTo": "7953696368991176113", "content": "ignored-g", "ts": 1700000009000_i64}
            ]
        });

        let res = ingress.apply_self_seen_only(&batch).await.unwrap();
        assert_eq!(res, (2, 2));
        assert_eq!((unread_of("peer-1"), unread_of("7953696368991176113")), (0, 0));

        let ev1 = sub.next().await;
        let ev2 = sub.next().await;
        assert_eq!(ev1["type"], "mark_seen");
        assert_eq!(ev2["type"], "mark_seen");
        let pairs = [
            (ev1["thread_type"].as_str(), ev1["thread_id"].as_str(), ev1["unread"].as_u64()),
            (ev2["thread_type"].as_str(), ev2["thread_id"].as_str(), ev2["unread"].as_u64()),
        ];
        assert!(pairs.contains(&(Some("user"), Some("peer-1"), Some(0))), "{pairs:?}");
        assert!(pairs.contains(&(Some("group"), Some("7953696368991176113"), Some(0))), "{pairs:?}");
        assert!(tokio::time::timeout(Duration::from_millis(40), sub.next()).await.is_err());

        assert_eq!(store.history("user", "peer-1", 10, 0, None).unwrap().0.len(), 2);
        assert_eq!(store.history("group", "7953696368991176113", 10, 0, None).unwrap().0.len(), 2);
    }

    #[tokio::test]
    async fn too_large_message_is_skipped_without_blocking_rest_of_batch_or_read_sync() {
        let root = crate::test_support::Fixture::new();
        let store = Arc::new(Store::open(&root.0, "fake-own").unwrap());
        let hub = Arc::new(EventHub::default());
        let hooks = Webhooks::open(&root.0, &json!({}));
        let ingress = Ingress::new(store.clone(), hub, hooks, "fake-own".into());

        ingress.handle(json!({
            "msgs": [{"msgId": "m-unread", "uidFrom": "peer-1", "idTo": "fake-own", "content": "unread", "ts": 1700000000000_i64}]
        })).await.unwrap();

        let huge = "x".repeat(300 * 1024);
        let batch = json!({
            "msgs": [
                {"msgId": "m-huge", "uidFrom": "peer-1", "idTo": "fake-own", "content": huge, "ts": 1700000001000_i64},
                {"msgId": "m-ok", "uidFrom": "peer-1", "idTo": "fake-own", "content": "ok", "ts": 1700000002000_i64}
            ],
            "clearUnreads": [
                {"idTo": "peer-1", "isGroup": 0, "lastMsgId": "m-ok", "ts": 1700000002000_i64, "type": 0}
            ]
        });
        assert_eq!(ingress.handle(batch.clone()).await.unwrap(), 1);
        let (history, _) = store.history("user", "peer-1", 10, 0, None).unwrap();
        assert!(history.iter().any(|m| m["id"] == "m-ok"));
        assert!(!history.iter().any(|m| m["id"] == "m-huge"));
        let unread = store.threads().unwrap().into_iter().find(|t| t["thread_id"] == "peer-1").unwrap()["unread"].as_u64().unwrap();
        assert_eq!(unread, 0);
        assert_eq!(ingress.handle(batch).await.unwrap(), 0);
    }

    #[tokio::test]
    async fn self_seen_with_zero_uid_and_retry_after_db_error_both_apply() {
        let root = crate::test_support::Fixture::new();
        let store = Arc::new(Store::open(&root.0, "fake-own").unwrap());
        let hub = Arc::new(EventHub::default());
        let hooks = Webhooks::open(&root.0, &json!({}));
        let ingress = Ingress::new(store.clone(), hub, hooks, "fake-own".into());

        ingress.handle(json!({
            "msgs": [
                {"msgId": "u1", "uidFrom": "peer-1", "idTo": "fake-own", "content": "a", "ts": 1700000001000_i64},
                {"msgId": "u2", "uidFrom": "peer-2", "idTo": "fake-own", "content": "b", "ts": 1700000002000_i64}
            ]
        })).await.unwrap();
        let unread_of = |tid: &str| {
            store.threads().unwrap().into_iter().find(|t| t["thread_id"] == tid).unwrap()["unread"].as_u64().unwrap()
        };
        assert_eq!((unread_of("peer-1"), unread_of("peer-2")), (1, 1));

        let seen_zero = json!({
            "_ws_cmd": 502, "_ws_sub": 2,
            "items": [{"uidFrom": "0", "idTo": "peer-1", "ts": 1700000001000_i64}]
        });
        assert_eq!(ingress.apply_self_seen_only(&seen_zero).await.unwrap(), (1, 1));
        assert_eq!(unread_of("peer-1"), 0);

        let conn = rusqlite::Connection::open(root.0.join("messages.db")).unwrap();
        conn.execute("DROP TABLE reads", []).unwrap();
        let retry_seen = json!({
            "_ws_cmd": 502, "_ws_sub": 2,
            "items": [{"uidFrom": "0", "idTo": "peer-2", "ts": 1700000002000_i64}]
        });
        assert!(ingress.apply_self_seen_only(&retry_seen).await.is_err());

        conn.execute_batch("CREATE TABLE IF NOT EXISTS reads (thread_type TEXT NOT NULL, thread_id TEXT NOT NULL, ts REAL NOT NULL DEFAULT 0, PRIMARY KEY (thread_type, thread_id));").unwrap();
        drop(conn);

        assert_eq!(ingress.apply_self_seen_only(&retry_seen).await.unwrap(), (1, 1));
        assert_eq!(unread_of("peer-2"), 0);
    }

    #[tokio::test]
    async fn reactions_resolve_incoming_peer_self_zero_and_group_prefix() {
        let root = crate::test_support::Fixture::new();
        let store = Arc::new(Store::open(&root.0, "fake-own").unwrap());
        let hub = Arc::new(EventHub::default());
        let sub = hub.subscribe(None).unwrap();
        let hooks = Webhooks::open(&root.0, &json!({}));
        let ingress = Ingress::new(store, hub, hooks, "fake-own".into()).with_reactions(&root.0);

        ingress.handle(json!({
            "reacts": [
                {"uidFrom": "peer-1", "idTo": "fake-own", "content": {"rMsg": [{"rMsgId": "m-in", "rIcon": "heart"}]}},
                {"uidFrom": "0", "idTo": "peer-1", "content": {"rMsg": [{"rMsgId": "m-self", "rIcon": "like"}]}}
            ],
            "reactGroups": [
                {"groupId": "g7953696368991176113", "uidFrom": "peer-2", "msgId": "m-grp", "icon": "haha"}
            ]
        })).await.unwrap();

        let events = [sub.next().await, sub.next().await, sub.next().await];
        for ev in &events {
            assert_eq!(ev["type"], "reaction");
        }
        assert_eq!(events[0]["data"]["thread_id"], "peer-1");
        assert_eq!(events[0]["data"]["sender_id"], "peer-1");
        assert_eq!(events[1]["data"]["thread_id"], "peer-1");
        assert_eq!(events[1]["data"]["sender_id"], "fake-own");
        assert_eq!(events[2]["data"]["thread_id"], "7953696368991176113");
        assert_eq!(events[2]["data"]["thread_type"], 1);

        assert_eq!(
            ingress.reactions.for_thread("user", "peer-1"),
            json!({"m-in": {"peer-1": "heart"}, "m-self": {"fake-own": "like"}})
        );
        assert_eq!(
            ingress.reactions.for_thread("group", "7953696368991176113"),
            json!({"m-grp": {"peer-2": "haha"}})
        );
    }

    #[test]
    fn messages_preserves_literal_zero_text_and_normalizes_self_zero_peer() {
        let data = json!({
            "msgs": [
                {"uidFrom": "peer-1", "idTo": "fake-own", "msgId": "m-str-zero", "content": "0"},
                {"uidFrom": "peer-1", "idTo": "fake-own", "msgId": "m-obj-zero", "content": {"msg": "0"}},
                {"uidFrom": "fake-own", "idTo": "0", "msgId": "m-self-zero-peer", "content": "note"}
            ]
        });
        let msgs = messages(&data, "fake-own");
        assert_eq!(msgs.len(), 3);
        assert_eq!(msgs[0]["text"], "0");
        assert_eq!(msgs[0]["thread_id"], "peer-1");
        assert_eq!(msgs[1]["text"], "0");
        assert_eq!(msgs[1]["thread_id"], "peer-1");
        assert_eq!(msgs[2]["thread_id"], "fake-own");
        assert_eq!(msgs[2]["is_self"], true);
        assert_eq!(msgs[2]["text"], "note");
    }

    #[test]
    fn unknown_msg_type_logs_once_per_type_and_msg_id_and_heal_never_logs() {
        assert!(should_log_unknown_msg_type("chat.list.action", "test-loai-la-dedup-1"));
        assert!(!should_log_unknown_msg_type("chat.list.action", "test-loai-la-dedup-1"));
        assert!(should_log_unknown_msg_type("chat.list.action", "test-loai-la-dedup-2"));
        assert!(should_log_unknown_msg_type("chat.webcontent", "test-loai-la-dedup-1"));

        let root = crate::test_support::Fixture::new();
        let store = Store::open(&root.0, "fake-own").unwrap();
        let raw_list = json!({
            "msgId": "test-heal-list-action-1",
            "uidFrom": "fake-peer-1",
            "idTo": "fake-own",
            "msgType": "chat.list.action",
            "content": {"title": ""},
            "ts": 1700000001000_i64
        });
        let raw_web = json!({
            "msgId": "test-heal-webcontent-1",
            "uidFrom": "fake-peer-2",
            "idTo": "fake-own",
            "msgType": "chat.webcontent",
            "content": {"title": ""},
            "ts": 1700000002000_i64
        });
        store.record("user", "fake-peer-1", &json!({
            "id": "test-heal-list-action-1",
            "sender_id": "fake-peer-1",
            "text": "",
            "time": 1700000001_i64,
            "kind": "text",
            "thread_type": "user",
            "thread_id": "fake-peer-1",
            "raw": raw_list.clone()
        })).unwrap();
        store.record("user", "fake-peer-2", &json!({
            "id": "test-heal-webcontent-1",
            "sender_id": "fake-peer-2",
            "text": "",
            "time": 1700000002_i64,
            "kind": "text",
            "thread_type": "user",
            "thread_id": "fake-peer-2",
            "raw": raw_web.clone()
        })).unwrap();

        for _ in 0..3 {
            assert_eq!(store.threads().unwrap().len(), 2);
            assert_eq!(store.history("user", "fake-peer-1", 10, 0, None).unwrap().0.len(), 1);
            assert_eq!(store.history("user", "fake-peer-2", 10, 0, None).unwrap().0.len(), 1);
        }

        // heal() không ghi log nên cặp (chat.list.action, test-heal-list-action-1) vẫn chưa vào dedup
        assert!(should_log_unknown_msg_type("chat.list.action", "test-heal-list-action-1"));

        // Khi ingest thật qua messages(), chỉ ghi log đúng 1 lần cho (chat.webcontent, test-heal-webcontent-1)
        let data = json!({ "msgs": [raw_list, raw_web] });
        assert_eq!(messages(&data, "fake-own").len(), 2);
        assert_eq!(messages(&data, "fake-own").len(), 2);
        assert!(!should_log_unknown_msg_type("chat.webcontent", "test-heal-webcontent-1"));
    }

    #[tokio::test]
    async fn group_sender_name_uses_top_members_or_group_member_placeholder_while_user_keeps_stranger() {
        let root = crate::test_support::Fixture::new();
        let store = Arc::new(Store::open(&root.0, "fake-own").unwrap());
        let hub = Arc::new(EventHub::default());
        let sub = hub.subscribe(None).unwrap();
        let hooks = Webhooks::open(&root.0, &json!({}));
        let ingress = Ingress::new(store.clone(), hub, hooks, "fake-own".into());
        let book = Arc::new(ContactBook::default());
        book.update_contacts(&json!({
            "friends": {"rows": [{"id": "fake-friend", "name": "Ban Be"}]},
            "groups": {"rows": [{
                "id": "fake-group",
                "name": "Nhom Chung",
                "top_members": [{"id": "member-top", "name": "Thanh Vien Top"}]
            }]}
        }));
        ingress.set_contacts(book);

        ingress.handle(json!({
            "groupMsgs": [
                {"msgId": "gm-top", "uidFrom": "member-top", "idTo": "fake-group", "content": "chao nhom", "ts": 1700000001000_i64},
                {"msgId": "gm-unknown", "uidFrom": "unknown-uid", "idTo": "fake-group", "content": "ai day", "ts": 1700000002000_i64}
            ],
            "msgs": [
                {"msgId": "dm-stranger", "uidFrom": "fake-stranger", "idTo": "fake-own", "content": "xin chao", "ts": 1700000003000_i64}
            ]
        })).await.unwrap();

        let ev_stranger = sub.next().await;
        let ev_top = sub.next().await;
        let ev_unknown = sub.next().await;
        assert_eq!(ev_stranger["msg"]["sender_name"], "Người lạ");
        assert_eq!(ev_top["msg"]["sender_name"], "Thanh Vien Top");
        assert_eq!(ev_unknown["msg"]["sender_name"], "Thành viên nhóm");
        assert_ne!(ev_unknown["msg"]["sender_name"], "Người lạ");

        let (group_history, _) = store.history("group", "fake-group", 10, 0, None).unwrap();
        assert_eq!(group_history[0]["sender_name"], "Thanh Vien Top");
        assert_eq!(group_history[1]["sender_name"], "Thành viên nhóm");
        let (user_history, _) = store.history("user", "fake-stranger", 10, 0, None).unwrap();
        assert_eq!(user_history[0]["sender_name"], "Người lạ");
    }

    #[test]
    fn extract_reactions_parses_real_ws_612_ctdozlite_and_subtype_variants() {
        // 1) Mẫu WS 612 thật từ ctdozlite: uidFrom="0", content JSON string, rMsg chứa gMsgID + cMsgID
        let data_612 = json!({
            "_ws_cmd": 612,
            "_ws_sub": 0,
            "reacts": [
                {
                    "actionId": "8460483923587",
                    "cliMsgId": "c8460483923587",
                    "idTo": "7602591761395115371",
                    "msgId": "8460483923587",
                    "msgType": "chat.reaction",
                    "ts": "1793984355844",
                    "uidFrom": "0",
                    "content": "{\"rIcon\":\":-h\",\"rMsg\":[{\"cMsgID\":1793984341063,\"gMsgID\":\"8460448471161\",\"msgType\":5}],\"rType\":20,\"source\":6}"
                },
                {
                    "actionId": "8460483923588",
                    "idTo": "0",
                    "msgId": "8460483923588",
                    "msgType": "chat.reaction",
                    "uidFrom": "2006620018766825736",
                    "content": "{\"rIcon\":\"/-heart\",\"rMsg\":[{\"cMsgID\":1793984341001,\"gMsgID\":\"8537370937379\",\"msgType\":1}],\"rType\":5,\"source\":6}"
                }
            ],
            "reactGroups": []
        });
        let recs = extract_reactions(&data_612, "fake-own");
        assert_eq!(recs.len(), 2);
        assert_eq!(recs[0], ReactionRecord {
            kind: "user",
            thread: "7602591761395115371".into(),
            msg_id: "8460448471161".into(),
            cli_msg_id: "1793984341063".into(),
            sender: "fake-own".into(),
            icon: ":-h".into(),
            event_id: "8460483923587".into(),
        });
        assert_eq!(recs[1], ReactionRecord {
            kind: "user",
            thread: "2006620018766825736".into(),
            msg_id: "8537370937379".into(),
            cli_msg_id: "1793984341001".into(),
            sender: "2006620018766825736".into(),
            icon: "/-heart".into(),
            event_id: "8460483923588".into(),
        });

        // 2) Gói chỉ có rType (không có rIcon) ở nhóm cmd=612 sub=1
        let data_rtype_only = json!({
            "_ws_cmd": 612,
            "_ws_sub": 1,
            "reactions": [
                {
                    "actionId": "ev-rt3",
                    "uidFrom": "peer-9",
                    "idTo": "7953696368991176113",
                    "content": {"rType": 3, "rMsg": [{"gMsgID": "998877"}]}
                }
            ]
        });
        let r_only = extract_reactions(&data_rtype_only, "fake-own");
        assert_eq!(r_only.len(), 1);
        assert_eq!((r_only[0].kind, r_only[0].thread.as_str(), r_only[0].msg_id.as_str(), r_only[0].icon.as_str()),
            ("group", "7953696368991176113", "998877", "/-strong"));

        // 3) Gói gỡ rType=-1 (icon rỗng) và rType < -1 bị bỏ qua
        let data_remove = json!({
            "reacts": [
                {"actionId": "ev-rem", "uidFrom": "peer-1", "idTo": "0", "content": {"rType": -1, "rIcon": "/-heart", "rMsg": [{"gMsgID": "m1"}]}},
                {"actionId": "ev-bad", "uidFrom": "peer-1", "idTo": "0", "content": {"rType": -2, "rMsg": [{"gMsgID": "m2"}]}}
            ]
        });
        let r_rem = extract_reactions(&data_remove, "fake-own");
        assert_eq!(r_rem.len(), 1);
        assert_eq!((r_rem[0].msg_id.as_str(), r_rem[0].icon.as_str()), ("m1", ""));

        // 4) Gói messages chat.reaction dùng content.params + msgKey, và messages() không lưu thành tin rỗng
        let msg_reaction = json!({
            "messages": [
                {
                    "msgType": "chat.reaction",
                    "msgKey": "peer-msgkey",
                    "uidFrom": "peer-msgkey",
                    "cliMsgId": "12",
                    "content": {"params": "{\"rType\":5,\"rMsg\":[{\"gMsgID\":\"42\"}]}"}
                }
            ],
            "msgs": [
                {
                    "msgType": "chat.reaction",
                    "msgKey": "peer-msgkey-2",
                    "uidFrom": "peer-msgkey-2",
                    "msgId": "99",
                    "content": {"params": "{\"rType\":0,\"rMsg\":[{\"gMsgID\":\"43\"}]}"}
                }
            ]
        });
        assert!(messages(&msg_reaction, "fake-own").is_empty(), "chat.reaction không được thành tin nhắn rỗng");
        let r_msg = extract_reactions(&msg_reaction, "fake-own");
        assert_eq!(r_msg.len(), 2);
        assert_eq!((r_msg[0].thread.as_str(), r_msg[0].msg_id.as_str(), r_msg[0].icon.as_str(), r_msg[0].event_id.as_str()),
            ("peer-msgkey", "42", "/-heart", "12"));
        assert_eq!((r_msg[1].thread.as_str(), r_msg[1].msg_id.as_str(), r_msg[1].icon.as_str(), r_msg[1].event_id.as_str()),
            ("peer-msgkey-2", "43", ":>", "99"));

        // 5) Gói 612 rỗng không crash
        let empty_612 = json!({"_ws_cmd": 612, "_ws_sub": 0, "reacts": [], "reactGroups": []});
        assert!(extract_reactions(&empty_612, "fake-own").is_empty());
    }

    #[tokio::test]
    async fn ingress_handle_resolves_cmsgid_updates_db_before_sse_and_allows_readd_with_new_event_id() {
        let root = crate::test_support::Fixture::new();
        let store = Arc::new(Store::open(&root.0, "fake-own").unwrap());
        let hub = Arc::new(EventHub::default());
        let sub = hub.subscribe(None).unwrap();
        let hooks = Webhooks::open(&root.0, &json!({}));
        let ingress = Ingress::new(store.clone(), hub, hooks, "fake-own".into()).with_reactions(&root.0);

        store.record("user", "peer-1", &json!({
            "id": "8537370937379",
            "client_id": "1793984341063",
            "sender_id": "peer-1",
            "text": "tin goc",
            "time": 1700000000.0,
            "is_self": false,
            "raw": {"msgId": "8537370937379", "cliMsgId": 1793984341063_u64}
        })).unwrap();

        // Gói chỉ có cMsgID (gMsgID="0") -> tra DB ra 8537370937379, ghi DB trước khi phát SSE
        ingress.handle_from(json!({
            "_ws_cmd": 612,
            "_ws_sub": 0,
            "reacts": [{
                "actionId": "ev-1",
                "msgId": "ev-1",
                "uidFrom": "peer-1",
                "idTo": "0",
                "msgType": "chat.reaction",
                "content": "{\"rIcon\":\"/-heart\",\"rType\":5,\"rMsg\":[{\"gMsgID\":\"0\",\"cMsgID\":1793984341063}]}"
            }]
        }), "ws").await.unwrap();

        let ev1 = sub.next().await;
        assert_eq!(ev1["type"], "reaction");
        assert_eq!(ev1["data"]["message_id"], "8537370937379");
        assert_eq!(ev1["data"]["cli_msg_id"], "1793984341063");
        assert_eq!(ev1["data"]["icon"], "/-heart");
        assert_eq!(
            ingress.reactions.for_thread("user", "peer-1"),
            json!({"8537370937379": {"peer-1": "/-heart"}})
        );

        // Gỡ cảm xúc (rType=-1)
        ingress.handle_from(json!({
            "_ws_cmd": 612,
            "_ws_sub": 0,
            "reacts": [{
                "actionId": "ev-2",
                "msgId": "ev-2",
                "uidFrom": "peer-1",
                "idTo": "0",
                "content": {"rType": -1, "rMsg": [{"gMsgID": "8537370937379", "cMsgID": "1793984341063"}]}
            }]
        }), "ws").await.unwrap();
        let ev2 = sub.next().await;
        assert_eq!(ev2["data"]["icon"], "");
        assert_eq!(ingress.reactions.for_thread("user", "peer-1"), json!({}));

        // Thả lại cùng cảm xúc với actionId mới -> vẫn phát SSE và lưu DB
        ingress.handle_from(json!({
            "_ws_cmd": 612,
            "_ws_sub": 0,
            "reacts": [{
                "actionId": "ev-3",
                "msgId": "ev-3",
                "uidFrom": "peer-1",
                "idTo": "0",
                "content": {"rIcon": "/-heart", "rType": 5, "rMsg": [{"gMsgID": "8537370937379", "cMsgID": "1793984341063"}]}
            }]
        }), "ws").await.unwrap();
        let ev3 = sub.next().await;
        assert_eq!(ev3["data"]["icon"], "/-heart");
        assert_eq!(
            ingress.reactions.for_thread("user", "peer-1"),
            json!({"8537370937379": {"peer-1": "/-heart"}})
        );

        // Gói 612 rỗng không crash và không phát sự kiện
        assert_eq!(ingress.handle_from(json!({"_ws_cmd": 612, "_ws_sub": 0, "reacts": [], "reactGroups": []}), "ws").await.unwrap(), 0);
        assert!(tokio::time::timeout(Duration::from_millis(30), sub.next()).await.is_err());
    }

    #[tokio::test]
    async fn sticker_messages_preserve_metadata_ingest_history_and_heal_legacy_rows() {
        let content_obj = json!({"catId": 100, "id": 54321, "type": 1});
        let content_str = r#"{"catId":100,"id":54321,"type":1}"#;
        let expected_sticker = json!({"id": "54321", "cat_id": "100", "type": 1});
        let data = json!({
            "msgs": [
                {
                    "uidFrom": "fake-peer",
                    "idTo": "fake-own",
                    "msgId": "st-obj",
                    "msgType": "chat.sticker",
                    "ts": 1700000001000_i64,
                    "content": content_obj.clone()
                },
                {
                    "uidFrom": "fake-peer",
                    "idTo": "fake-own",
                    "msgId": "st-str",
                    "msgType": "chat.sticker",
                    "ts": 1700000002000_i64,
                    "content": content_str
                }
            ]
        });

        let parsed_msgs = messages(&data, "fake-own");
        assert_eq!(parsed_msgs.len(), 2);
        assert_eq!(parsed_msgs[0]["kind"], "sticker");
        assert_eq!(parsed_msgs[0]["text"], "[Sticker]");
        assert_eq!(parsed_msgs[0]["raw"]["content"], content_obj);
        assert_eq!(parsed_msgs[0]["sticker"], expected_sticker);
        assert_eq!(parsed_msgs[1]["kind"], "sticker");
        assert_eq!(parsed_msgs[1]["text"], "[Sticker]");
        assert_eq!(parsed_msgs[1]["raw"]["content"], content_str);
        assert_eq!(parsed_msgs[1]["sticker"], expected_sticker);

        let root = crate::test_support::Fixture::new();
        let store = Arc::new(Store::open(&root.0, "fake-own").unwrap());
        let hub = Arc::new(EventHub::default());
        let hooks = Webhooks::open(&root.0, &json!({}));
        let ingress = Ingress::new(store.clone(), hub, hooks, "fake-own".into());
        let stats = ingress.ingest_history(data).await.unwrap();
        assert_eq!(stats.added, 2);

        let (history, _) = store.history("user", "fake-peer", 10, 0, None).unwrap();
        assert_eq!(history.len(), 2);
        assert_eq!(history[0]["kind"], "sticker");
        assert_eq!(history[0]["raw"]["content"], content_obj);
        assert_eq!(history[0]["sticker"], expected_sticker);
        assert_eq!(history[1]["kind"], "sticker");
        assert_eq!(history[1]["raw"]["content"], content_str);
        assert_eq!(history[1]["sticker"], expected_sticker);

        let legacy_obj = json!({
            "id": "legacy-st-obj",
            "kind": "system",
            "text": "",
            "sticker": Value::Null,
            "raw": {"msgType": "chat.sticker", "content": content_obj}
        });
        let healed_obj = heal(&legacy_obj, "fake-own");
        assert_eq!(healed_obj["kind"], "sticker");
        assert_eq!(healed_obj["text"], "[Sticker]");
        assert_eq!(healed_obj["sticker"], expected_sticker);

        let legacy_str = json!({
            "id": "legacy-st-str",
            "kind": "system",
            "text": content_str,
            "sticker": Value::Null,
            "raw": {"msgType": "chat.sticker", "content": content_str}
        });
        let healed_str = heal(&legacy_str, "fake-own");
        assert_eq!(healed_str["kind"], "sticker");
        assert_eq!(healed_str["text"], "[Sticker]");
        assert_eq!(healed_str["sticker"], expected_sticker);

        let recalled = json!({
            "id": "legacy-st-recalled",
            "kind": "system",
            "text": "Một tin nhắn đã được thu hồi",
            "recalled": true,
            "sticker": Value::Null,
            "raw": {"msgType": "chat.sticker", "content": content_str}
        });
        let healed_recalled = heal(&recalled, "fake-own");
        assert_eq!(healed_recalled["recalled"], true);
        assert_eq!(healed_recalled["kind"], "system");
        assert_eq!(healed_recalled["text"], "Một tin nhắn đã được thu hồi");
        assert!(healed_recalled["sticker"].is_null());
    }

    #[test]
    fn sticker_info_matches_zalo_pc_url_priority_and_optional_fields() {
        let ext_webp = sticker_info("chat.sticker", &json!({
            "id": 101,
            "catId": 9,
            "type": 2,
            "ext": 2,
            "fkey": 77,
            "source": 3,
            "version": 4,
            "totalFrames": 0,
            "checksum": "abc123",
            "stickerWebpUrl": "https://api.zaloapp.com/api/emoticon/sticker/webpc?eid=101&size=130",
            "stickerSpriteUrl": "https://zalo-api.zadn.vn/api/emoticon/sprite?eid=101&size=130&ext=2"
        })).unwrap();
        assert_eq!(ext_webp["url"], "https://zalo-api.zadn.vn/api/emoticon/sprite?eid=101&size=130&ext=2");
        assert_eq!(ext_webp["ext"], 2);
        assert_eq!(ext_webp["fkey"], 77);
        assert_eq!(ext_webp["source"], 3);
        assert_eq!(ext_webp["version"], 4);
        assert_eq!(ext_webp["checksum"], "abc123");

        let sprite_sheet = sticker_info("chat.sticker", &json!({
            "id": 102,
            "catId": 9,
            "type": 3,
            "ext": 0,
            "totalFrames": 16,
            "duration": 100,
            "stickerWebpUrl": "https://zalo-api.zadn.vn/emoticon/thumb/102.webp",
            "stickerSpriteUrl": "https://zalo-api.zadn.vn/api/emoticon/sprite?eid=102&size=130"
        })).unwrap();
        assert_eq!(sprite_sheet["url"], "https://zalo-api.zadn.vn/api/emoticon/sprite?eid=102&size=130");
        assert_eq!(sprite_sheet["ext"], 0);
        assert_eq!(sprite_sheet["total_frames"], 16);
        assert_eq!(sprite_sheet["duration"], 100);

        let static_only = sticker_info("chat.sticker", &json!({
            "id": 103,
            "catId": 9,
            "type": 1,
            "ext": 0,
            "version": 0,
            "totalFrames": 1,
            "stickerWebpUrl": "https://zalo-api.zadn.vn/emoticon/static/103.webp",
            "stickerSpriteUrl": "https://zalo-api.zadn.vn/api/emoticon/sprite?eid=103&size=130"
        })).unwrap();
        assert_eq!(static_only["url"], "https://zalo-api.zadn.vn/emoticon/static/103.webp");
        assert!(static_only.get("version").is_none());

        let gif_fallback = sticker_info("chat.sticker", &json!({
            "id": 104,
            "catId": 9,
            "type": 1,
            "ext": 0,
            "totalFrames": 1,
            "stickerGifUrl": "https://zalo-api.zadn.vn/emoticon/104.gif",
            "stickerWebpUrl": "https://zalo-api.zadn.vn/emoticon/static/104.webp"
        })).unwrap();
        assert_eq!(gif_fallback["url"], "https://zalo-api.zadn.vn/emoticon/104.gif");
        assert_eq!(gif_fallback["gif_url"], "https://zalo-api.zadn.vn/emoticon/104.gif");
    }
}
