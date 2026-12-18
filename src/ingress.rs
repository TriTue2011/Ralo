use std::{collections::{HashMap, HashSet, VecDeque}, sync::{Arc, Mutex, OnceLock}, time::{Duration, Instant}};
use serde_json::{Value,json};
use crate::{auth, events::EventHub, store::{self,Store,first}, webhooks::Webhooks, zalo::{contacts::{ContactBook, PLACEHOLDER_GROUP_MEMBER, is_valid_display_name, placeholder_for}, cursor::text}};

pub(crate) fn parsed(value: &Value) -> Value {
    value.as_str().and_then(|s|serde_json::from_str(s).ok()).unwrap_or_else(||value.clone())
}

fn first_text(value: &Value, keys: &[&str]) -> String {
    keys.iter().map(|key| text(&value[key])).find(|v| !v.is_empty()).unwrap_or_default()
}

fn is_http_url(s: &str) -> bool {
    let t = s.trim();
    t.starts_with("https://") || t.starts_with("http://")
}

fn first_http_url(value: &Value, keys: &[&str]) -> String {
    keys.iter()
        .map(|key| text(&value[key]))
        .find(|v| !v.is_empty() && v != "0" && is_http_url(v))
        .map(|v| v.trim().to_owned())
        .unwrap_or_default()
}

fn strip_group_id_prefix(raw: &str) -> Option<&str> {
    let trimmed = raw.trim();
    trimmed
        .strip_prefix("group_")
        .or_else(|| trimmed.strip_prefix('g'))
        .filter(|rest| !rest.is_empty() && rest.bytes().all(|b| b.is_ascii_digit()))
}

fn has_group_id_prefix(raw: &str) -> bool {
    strip_group_id_prefix(raw).is_some()
}

fn normalize_group_id(raw: &str) -> String {
    strip_group_id_prefix(raw)
        .unwrap_or_else(|| raw.trim())
        .to_owned()
}

pub(crate) const E2EE_PHOTO_TEXT: &str = "Ảnh mã hoá đầu cuối — xem trên điện thoại";

pub(crate) fn is_e2ee_flag(v: &Value) -> bool {
    ["isE2EE", "is_e2ee", "e2ee"].iter().any(|&k| match v.get(k) {
        Some(Value::Bool(b)) => *b,
        Some(Value::Number(n)) => {
            n.as_i64().is_some_and(|x| x != 0) || n.as_u64().is_some_and(|x| x != 0)
        }
        Some(Value::String(s)) => {
            matches!(s.trim().to_ascii_lowercase().as_str(), "1" | "true")
        }
        _ => false,
    })
}

fn first_media_param(sources: &[&Value], keys: &[&str]) -> Option<Value> {
    for src in sources {
        for &k in keys {
            if let Some(v) = src
                .get(k)
                .filter(|v| !v.is_null() && !matches!(v, Value::String(s) if s.trim().is_empty()))
            {
                return Some(v.clone());
            }
        }
    }
    None
}

fn first_clean_text(sources: &[&Value], keys: &[&str]) -> String {
    for src in sources {
        for &k in keys {
            let v = text(&src[k]);
            if !v.is_empty() && !crate::store::is_phone_local_media_ref(&v) {
                return v;
            }
        }
    }
    String::new()
}

fn media_sync_extract_urls(media_info: &Value) -> (String, String) {
    let ext = parsed(&media_info["mediaExtInfo"]);
    let ext_data = parsed(&ext["data"]);
    let params = parsed(&media_info["params"]);
    const FILE_KEYS: &[&str] = &[
        "oriUrl",
        "normalUrl",
        "hd",
        "hdUrl",
        "href",
        "fileUrl",
        "file_url",
        "mUrl",
        "url",
    ];
    const THUMB_KEYS: &[&str] = &["thumb", "thumbUrl", "thumb_url", "mThumb"];
    let mut file_url = String::new();
    let mut thumb_url = String::new();
    for src in [media_info, &ext, &ext_data, &params] {
        if file_url.is_empty() {
            file_url = first_http_url(src, FILE_KEYS);
        }
        if thumb_url.is_empty() {
            thumb_url = first_http_url(src, THUMB_KEYS);
        }
    }
    (file_url, thumb_url)
}

pub(crate) fn carries_media_sync(payload: &Value) -> bool {
    payload.is_object()
        && payload["msgInfo"].is_object()
        && !first(&payload["msgInfo"], &["msgType", "type"]).is_empty()
        && payload["mediaInfo"].is_object()
}

pub(crate) fn carries_actionable_media_sync(payload: &Value) -> bool {
    if !carries_media_sync(payload) {
        return false;
    }
    let (file_url, thumb_url) = media_sync_extract_urls(&payload["mediaInfo"]);
    is_e2ee_flag(&payload["msgInfo"]) || !file_url.is_empty() || !thumb_url.is_empty()
}

fn media_sync_raw_item(data: &Value) -> Option<(&'static str, Value)> {
    if !carries_actionable_media_sync(data) {
        return None;
    }
    let msg_info = &data["msgInfo"];
    let media_info = &data["mediaInfo"];
    let glb_msg_id = first(msg_info, &["glbMsgId", "globalMsgId", "msgId"]);
    let cli_msg_id = first(msg_info, &["cliMsgId", "cliMsgID"]);
    let msg_id = if !glb_msg_id.is_empty() {
        glb_msg_id.clone()
    } else {
        cli_msg_id.clone()
    };
    if msg_id.is_empty() {
        return None;
    }
    let raw_dest = text(&msg_info["destId"]);
    let is_group = matches!(parse_i64_field(msg_info, "destType"), Some(1 | 4 | 6))
        || msg_info["isGroup"] == 1
        || msg_info["isGroup"] == true
        || has_group_id_prefix(&raw_dest);
    let kind: &'static str = if is_group { "group" } else { "user" };
    let id_to = if is_group {
        normalize_group_id(&raw_dest)
    } else {
        raw_dest
    };
    let src_id = text(&msg_info["srcId"]);
    let msg_type = first(msg_info, &["msgType", "type"]);
    let ts_val = [
        msg_info.get("ts"),
        data.get("ts"),
        msg_info.get("cliTs"),
        data.get("cliTs"),
    ]
    .into_iter()
    .flatten()
    .find(|v| !v.is_null() && text(v) != "0" && !text(v).is_empty())
    .cloned()
    .unwrap_or(Value::Null);
    let ext = parsed(&media_info["mediaExtInfo"]);
    let ext_data = parsed(&ext["data"]);
    let mi_params = parsed(&media_info["params"]);
    let mi_sources = [media_info, &ext, &ext_data, &mi_params];
    let mut params_obj = serde_json::Map::new();
    if let Some(sz) = media_info
        .get("mediaSize")
        .filter(|v| !v.is_null())
        .cloned()
        .or_else(|| first_media_param(&mi_sources, &["fileSize", "size"]))
    {
        params_obj.insert("fileSize".into(), sz);
    }
    let checksum = text(&media_info["checksum"]);
    if !checksum.is_empty() {
        params_obj.insert("checksum".into(), json!(checksum));
    }
    for (dst, keys) in [
        ("fileExt", &["fileExt", "ext"][..]),
        ("duration", &["duration"][..]),
        ("video_width", &["video_width", "width"][..]),
        ("video_height", &["video_height", "height"][..]),
    ] {
        if let Some(val) = first_media_param(&mi_sources, keys) {
            params_obj.insert(dst.into(), val);
        }
    }
    let (file_url, thumb_url) = media_sync_extract_urls(media_info);
    let mut content_obj = serde_json::Map::new();
    if !file_url.is_empty() {
        content_obj.insert("href".into(), json!(file_url));
    }
    if !thumb_url.is_empty() {
        content_obj.insert("thumb".into(), json!(thumb_url));
    }
    let title = first_clean_text(
        &[msg_info, media_info, &ext, &ext_data, &mi_params],
        &["title", "fileName", "file_name"],
    );
    if !title.is_empty() {
        content_obj.insert("title".into(), json!(title));
    }
    let description = first_clean_text(
        &[msg_info, media_info, &ext, &ext_data],
        &["description", "desc", "msg"],
    );
    if !description.is_empty() {
        content_obj.insert("description".into(), json!(description));
    }
    if !params_obj.is_empty() {
        content_obj.insert("params".into(), Value::Object(params_obj));
    }
    let e2ee_val = ["isE2EE", "is_e2ee", "e2ee"]
        .iter()
        .find_map(|&k| msg_info.get(k).filter(|v| !v.is_null()))
        .cloned()
        .unwrap_or_else(|| msg_info["isE2EE"].clone());
    let raw = json!({
        "uidFrom": src_id,
        "idTo": id_to,
        "msgId": msg_id,
        "globalMsgId": glb_msg_id,
        "cliMsgId": cli_msg_id,
        "msgType": msg_type,
        "ts": ts_val,
        "isE2EE": e2ee_val,
        "content": Value::Object(content_obj),
    });
    Some((kind, raw))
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

    let ts = first(item, &["ts", "seenTime", "lastSeenTs", "readTs", "lastReadTs", "timestamp", "time"])
        .parse::<f64>()
        .ok()
        .filter(|n| n.is_finite() && *n > 0.0);
    let msg_id = first(item, &["realMsgId", "globalMsgId", "msgId", "msg_id", "lastMsgId", "lastReadMsgId", "lastSeenMsgId"]);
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
    for source in [&data["clearUnreads"], &data["clearUnreadInfo"], &status_map["clearUnreads"], &status_map["clearUnreadInfo"]] {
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
            for source in [&data[key], &status_map[key]] {
                for item in seen_array_or_obj(source) {
                    if let Some(entry) = extract_self_seen_item(&item, default_kind, own, false) {
                        push_unique(entry);
                    }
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
    // KHÔNG dùng creatorId: Zalo luôn gửi người TẠO nhóm, không phải người làm hành động (soát 29/11: người tạo nhóm bị coi «đã rời» khi người khác rời).
    let actor_is_self = ["sourceId", "actorId", "uidFrom"]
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

fn group_control_act_to_msg_type(act: &str) -> Option<&'static str> {
    match act.trim().to_ascii_lowercase().as_str() {
        "join" | "add_member" | "invite" | "join_request" | "join_appr" => {
            Some("group.join.v2")
        }
        "leave" | "leave_group" | "out_group" | "member_leave" => Some("group.leave"),
        "remove_member" | "kick" | "kick_member" | "remove_user" | "remove_mem" => {
            Some("group.remove_member")
        }
        "add_admin" | "add_deputy" | "promote_admin" => Some("group.add.admin"),
        "remove_admin" | "remove_deputy" | "demote_admin" => Some("group.remove.admin"),
        "new_owner" | "change_owner" | "change_creator" => Some("group.change.owner"),
        "block_member" | "add_block_member" => Some("group.block"),
        "unblock_member" | "remove_block_member" => Some("group.unblock"),
        "update" | "update_info" => Some("group.update"),
        "update_name" => Some("group.update_name"),
        "update_avatar" => Some("group.update_avatar"),
        "update_setting" | "update_settings" => Some("group.update.setting"),
        "new_link" | "update_link" | "enable_link" | "disable_link" => Some("group.link"),
        "update_topic" | "pin_topic" | "pin" => Some("group.update.topic"),
        "remove_topic" | "unpin_topic" | "unpin" => Some("group.remove.topic"),
        "destroy" | "disperse" | "disperse_group" | "delete" | "dissolve" | "group_disperse" => {
            Some("group.destroy")
        }
        "reject" | "reject_join" => Some("group.reject"),
        "cancel_invite" | "invited_cancel" => Some("group.invited.cancel"),
        _ => None,
    }
}

fn group_event_family(msg_type: &str) -> &str {
    match msg_type {
        "group.join.v2" | "group.join" | "group.invite" | "group.add_member" => "join",
        "group.leave" => "leave",
        "group.force.leave.v2" | "group.force.leave" | "group.kick" | "group.remove_member" => {
            "remove_member"
        }
        "group.add.admin" => "add_admin",
        "group.remove.admin" => "remove_admin",
        "group.change.owner" | "group.new_owner" | "group.change_owner" => "change_owner",
        "group.update.block" | "group.block" | "group.unblock" => "block",
        "group.update" | "group.update_name" | "group.update_avatar" => "update",
        "group.update.setting" => "update_setting",
        "group.link" => "link",
        "group.update.topic" | "group.pin" => "topic_pin",
        "group.remove.topic" | "group.unpin" => "topic_unpin",
        "group.delete" | "group.destroy" | "group.disperse" => "destroy",
        _ => msg_type,
    }
}

fn group_system_semantic_keys(
    prefix: &str,
    group: &str,
    msg_type: &str,
    msg: &Value,
) -> Vec<String> {
    let ts_sec = msg["time"]
        .as_i64()
        .or_else(|| {
            msg["time"]
                .as_f64()
                .filter(|t| t.is_finite())
                .map(|t| t as i64)
        })
        .unwrap_or(0_i64);
    if group.is_empty() || ts_sec <= 0_i64 {
        return Vec::new();
    }
    let family = group_event_family(msg_type);
    let actor = text(&msg["system_event"]["actor_id"]);
    let actor_norm = if actor == "0" { "" } else { actor.as_str() };
    let mut targets: Vec<String> = msg["system_event"]["target_ids"]
        .as_array()
        .into_iter()
        .flatten()
        .map(text)
        .filter(|s| !s.is_empty() && s != "0")
        .collect();
    targets.sort();
    targets.dedup();
    let targets_str = targets.join(",");
    let bucket = ts_sec / 10_i64;
    let mut keys = Vec::new();
    for b in (bucket - 1_i64)..=(bucket + 1_i64) {
        keys.push(format!("{prefix}:{group}:{family}:{actor_norm}:{targets_str}:{b}"));
        if !targets.is_empty() {
            keys.push(format!("{prefix}_t:{group}:{family}:{targets_str}:{b}"));
        }
    }
    keys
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
    let msg_opt = params.get("msg").or_else(|| content.get("msg"));
    let template = match msg_opt {
        Some(msg) if msg.is_object() => ["vi", "en"]
            .iter()
            .filter_map(|k| msg.get(*k).and_then(Value::as_str))
            .find(|s| !s.is_empty())
            .map(str::to_owned)
            .or_else(|| {
                msg.as_object()
                    .into_iter()
                    .flat_map(|o| o.values())
                    .filter_map(Value::as_str)
                    .find(|s| !s.is_empty())
                    .map(str::to_owned)
            })
            .unwrap_or_default(),
        Some(Value::String(s)) if !s.trim().is_empty() => s.trim().to_owned(),
        _ => String::new(),
    };
    if template.is_empty() { return String::new(); }
    let actor = [text(&params["dName"]), text(&item["dName"])].into_iter().find(|s| !s.is_empty()).unwrap_or_else(|| "Ai đó".into());
    let object = ["question","groupName","title","name","text","ttl","duration","time","value"].iter().map(|k| text(&params[*k])).find(|s| !s.is_empty()).unwrap_or_default();
    template.replace("%1$s", &actor).replace("%2$s", &object).trim().to_owned()
}

fn is_auto_delete_text(lower: &str) -> bool {
    lower.contains("đặt thời gian tự xóa")
        || lower.contains("đặt thời gian tự xoá")
        || lower.contains("tắt tin nhắn tự xóa")
        || lower.contains("tắt tin nhắn tự xoá")
        || lower.contains("thời gian tự xóa")
        || lower.contains("thời gian tự xoá")
        || lower.contains("tin nhắn tự xóa")
        || lower.contains("tin nhắn tự xoá")
        || lower.contains("ngừng tự xóa")
        || lower.contains("ngừng tự xoá")
        || lower.contains("ngưng tự xóa")
        || lower.contains("ngưng tự xoá")
        || lower.contains("disappearing")
}

fn contains_ascii_word(haystack: &str, word: &str) -> bool {
    let bytes = haystack.as_bytes();
    let wlen = word.len();
    haystack.match_indices(word).any(|(idx, _)| {
        let left_ok = idx == 0 || !bytes[idx - 1].is_ascii_alphanumeric();
        let right_idx = idx + wlen;
        let right_ok = right_idx == bytes.len() || !bytes[right_idx].is_ascii_alphanumeric();
        left_ok && right_ok
    })
}

pub fn auto_delete_notice_info(
    msg_type: &str,
    message_kind: &str,
    content: &Value,
    raw: &Value,
    text_value: &str,
) -> Option<Value> {
    let mt_low = msg_type.trim().to_ascii_lowercase();
    let raw_mt = parse_i64_field(raw, "msgType")
        .or_else(|| parse_i64_field(raw, "cliMsgType"))
        .or_else(|| parse_i64_field(raw, "mt"));
    let is_system_msg = message_kind == "system"
        || matches!(mt_low.as_str(), "msginfo.actionlist" | "45" | "nf4")
        || mt_low.contains("autodelete")
        || mt_low.contains("auto_delete")
        || raw_mt == Some(45_i64);
    if !is_system_msg || mt_low == "chat.undo" {
        return None;
    }

    let params = parsed(&content["params"]);
    let action_low = first(content, &["action"]).to_ascii_lowercase();
    let param_action_low = first(&params, &["action", "type"]).to_ascii_lowercase();
    let text_low = text_value.to_lowercase();
    let raw_text_low = first_text(raw, &["message", "text", "body"]).to_lowercase();
    let actionlist_match = content
        .get("actionlist")
        .or_else(|| params.get("actionlist"))
        .and_then(Value::as_array)
        .is_some_and(|arr| {
            let s = Value::Array(arr.clone()).to_string().to_lowercase();
            s.contains("autodelete")
                || s.contains("auto_delete")
                || s.contains("disappearing")
                || is_auto_delete_text(&s)
        });

    let matches_signal = mt_low.contains("autodelete")
        || mt_low.contains("auto_delete")
        || action_low.contains("autodelete")
        || action_low.contains("auto_delete")
        || param_action_low.contains("autodelete")
        || param_action_low.contains("auto_delete")
        || actionlist_match
        || is_auto_delete_text(&text_low)
        || is_auto_delete_text(&raw_text_low);

    if !matches_signal {
        return None;
    }

    let has_text = |patterns: &[&str]| {
        patterns
            .iter()
            .any(|p| text_low.contains(p) || raw_text_low.contains(p))
    };
    let ttl_param = parse_i64_field(&params, "ttl").or_else(|| parse_i64_field(content, "ttl"));
    let state = if ttl_param == Some(0_i64)
        || action_low.contains("off")
        || param_action_low.contains("off")
        || has_text(&[
            "tắt",
            "ngừng",
            "ngưng",
            "huỷ",
            "hủy",
            "turned off",
            "turn off",
            "disable",
            "stopped disappearing",
            "stop disappearing",
        ])
        || contains_ascii_word(&text_low, "off")
        || contains_ascii_word(&raw_text_low, "off")
    {
        "off"
    } else if action_low.contains("change")
        || action_low.contains("update")
        || param_action_low.contains("change")
        || param_action_low.contains("update")
        || has_text(&["đổi", "thay đổi", "cập nhật", "change", "update"])
    {
        "change"
    } else {
        "on"
    };

    Some(json!({
        "state": state,
        "source": "zalo",
    }))
}

/// Bản ghi cuộc gọi Zalo tự tạo: `chat.recommended` + content {action: «recommened.calltime»|«recommened.misscall»|«recommened.groupcall», params{callId, calltype|callType, duration, isCaller}}.
/// `title` của Zalo chỉ là chữ giữ chỗ «sendBubbleMessage»; chữ hiển thị do CLIENT dựng từ action + calltype + duration (port `call_record_info`).
pub fn call_record_info(msg_type: &str, content: &Value) -> Option<Value> {
    if msg_type != "chat.recommended" || !content.is_object() { return None; }
    let action = text(&content["action"]);
    if !matches!(action.as_str(), "recommened.calltime" | "recommened.misscall" | "recommened.groupcall") {
        return None;
    }
    let params = parsed(&content["params"]);
    let call_type_num = parse_i64_field(&params, "calltype")
        .or_else(|| parse_i64_field(&params, "callType"))
        .unwrap_or(0);
    let is_video = call_type_num == 1;
    let is_group = action == "recommened.groupcall";
    let missed = action == "recommened.misscall";
    let duration = params["duration"].as_i64().or_else(|| text(&params["duration"]).parse::<i64>().ok()).unwrap_or(0).max(0);
    let label = if is_group {
        let base = if is_video { "Cuộc gọi video nhóm" } else { "Cuộc gọi nhóm" };
        if duration > 0 {
            format!("{base} · {}:{:02}", duration / 60, duration % 60)
        } else {
            base.to_owned()
        }
    } else if missed {
        if is_video { "Cuộc gọi video nhỡ".to_owned() } else { "Cuộc gọi nhỡ".to_owned() }
    } else if is_video {
        if duration > 0 {
            format!("Cuộc gọi video · {}:{:02}", duration / 60, duration % 60)
        } else {
            "Cuộc gọi video".to_owned()
        }
    } else if duration > 0 {
        format!("Cuộc gọi · {}:{:02}", duration / 60, duration % 60)
    } else {
        "Cuộc gọi".to_owned()
    };
    let call_type = if is_group { "group" } else if is_video { "video" } else { "user" };
    Some(json!({
        "call_id": text(&params["callId"]),
        "duration": duration,
        "missed": missed,
        "is_video": is_video,
        "call_type": call_type,
        "is_caller": params["isCaller"].as_bool().unwrap_or(false)
            || text(&params["isCaller"]) == "1"
            || text(&params["isCaller"]).eq_ignore_ascii_case("true"),
        "text": label
    }))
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

/// Trần số tác vụ nền «áp chủ đề hội thoại» chạy cùng lúc (mỗi tác vụ tải ảnh + ghi đĩa). Hết chỗ
/// thì bỏ qua lần đổi chủ đề đó (hiếm; không ảnh hưởng tin nhắn), thay vì `tokio::spawn` vô hạn.
const THEME_TASKS_MAX: usize = 4;
static THEME_SLOTS: std::sync::LazyLock<Arc<tokio::sync::Semaphore>> =
    std::sync::LazyLock::new(|| Arc::new(tokio::sync::Semaphore::new(THEME_TASKS_MAX)));

#[derive(Default)]
struct UnknownLogDedup {
    set: HashSet<(String, String)>,
    order: VecDeque<(String, String)>,
}

fn should_log_unknown_msg_type(msg_type: &str, msg_id: &str) -> bool {
    static DEDUP: OnceLock<Mutex<UnknownLogDedup>> = OnceLock::new();
    let mutex = DEDUP.get_or_init(|| Mutex::new(UnknownLogDedup::default()));
    let mut guard = mutex.lock().unwrap_or_else(|e| e.into_inner());
    guard.first_time((msg_type.to_owned(), msg_id.to_owned()), UNKNOWN_LOG_DEDUP_CAP)
}

impl UnknownLogDedup {
    /// true nếu khoá chưa thấy; tập luôn ≤ `cap` (đầy thì bỏ khoá cũ nhất theo thứ tự vào).
    fn first_time(&mut self, key: (String, String), cap: usize) -> bool {
        if self.set.contains(&key) {
            return false;
        }
        while self.set.len() >= cap.max(1) {
            if let Some(oldest) = self.order.pop_front() {
                self.set.remove(&oldest);
            } else {
                break;
            }
        }
        self.set.insert(key.clone());
        self.order.push_back(key);
        true
    }
}

fn is_static_webpc(url: &str) -> bool {
    url.to_ascii_lowercase().contains("/api/emoticon/sticker/webpc")
}

fn is_animated_webp_sprite_url(url: &str) -> bool {
    let lower = url.trim().to_ascii_lowercase();
    let (path, query) = lower.split_once('?').unwrap_or((lower.as_str(), ""));
    path.ends_with(".webp")
        || query
            .split('&')
            .any(|pair| pair.split('#').next().unwrap_or("") == "ext=2")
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
    let stype_num = ["type", "stickerType", "sticker_type"]
        .iter()
        .find_map(|key| parse_u64_field(&obj, key));
    let url = if !sprite_url.is_empty()
        && (ext == Some(2_u64)
            || total_frames > 1_u64
            || (total_frames <= 1_u64 && is_animated_webp_sprite_url(&sprite_url)))
    {
        sprite_url.as_str()
    } else if !sprite_url.is_empty()
        && total_frames == 0_u64
        && stype_num != Some(1_u64)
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

fn mention_entry_matches(item: &Value, uid: &str) -> bool {
    for key in ["uid", "userId", "id"] {
        let val = text(&item[key]);
        if !val.is_empty() && val != "-1" && val == uid {
            return true;
        }
    }
    false
}

pub(crate) fn message_mentions_uid(msg: &Value, uid: &str) -> bool {
    let uid = uid.trim();
    if uid.is_empty() || uid == "-1" {
        return false;
    }
    for source in [&msg["mentions"], &msg["raw"]["mentions"], &msg["raw"]["mentionInfo"]] {
        let matched = if let Some(list) = source.as_array() {
            list.iter().any(|item| mention_entry_matches(item, uid))
        } else if let Some(s) = source.as_str() {
            serde_json::from_str::<Value>(s)
                .ok()
                .as_ref()
                .and_then(Value::as_array)
                .is_some_and(|list| list.iter().any(|item| mention_entry_matches(item, uid)))
        } else {
            false
        };
        if matched {
            return true;
        }
    }
    false
}

fn extract_raw_mentions(raw: &Value) -> Value {
    if let Some(arr) = raw["mentions"].as_array().filter(|a| !a.is_empty()) {
        return Value::Array(arr.clone());
    }
    let info = &raw["mentionInfo"];
    if let Some(arr) = info.as_array().filter(|a| !a.is_empty()) {
        return Value::Array(arr.clone());
    }
    if let Some(s) = info.as_str() {
        if let Some(parsed) = serde_json::from_str::<Value>(s)
            .ok()
            .filter(|v| v.as_array().is_some_and(|a| !a.is_empty()))
        {
            return parsed;
        }
    }
    Value::Null
}

pub(crate) fn is_friend_request_message(msg: &Value) -> bool {
    let msg_type = first(&msg["raw"], &["msgType", "type"]).to_ascii_lowercase();
    let content = parsed(&msg["raw"]["content"]);
    let action = first(&content, &["action"]).to_ascii_lowercase();
    let msg_kind = msg["kind"].as_str().unwrap_or("").to_ascii_lowercase();
    matches!(
        msg_type.as_str(),
        "friend_request"
            | "chat.friend.req"
            | "chat.friend_request"
            | "friend.request"
            | "event.friend"
            | "chat.addfriend"
            | "friend.add"
            | "chat.friend"
            | "friend"
    ) || matches!(
        action.as_str(),
        "recommened.friend"
            | "recommended.friend"
            | "friend.request"
            | "friend_request"
            | "recommened.addfriend"
            | "recommended.addfriend"
    ) || msg_kind == "friend_request"
        || msg_type.contains("friend_req")
        || msg_type.contains("friendreq")
        || action.contains("friend_req")
        || action.contains("friendreq")
        || (msg_type == "chat.recommended" && action.contains("friend"))
}

/// Tin đã lưu TRƯỚC khi app biết loại tin hệ thống (chữ giữ chỗ «sendBubbleMessage», chữ rỗng): tính lại từ `raw` (port `_heal` của message_store.py).
pub fn heal(message: &Value, own: &str) -> Value {
    heal_with_book(message, own, None)
}

pub fn heal_with_book(message: &Value, own: &str, book: Option<&ContactBook>) -> Value {
    let mut out = heal_inner(message, own, book);
    heal_reply_to(&mut out);
    if out["recalled"] != true
        && out["mentions"].is_null()
        && out["raw"]["mentions"].as_array().is_some_and(|a| !a.is_empty())
    {
        out["mentions"] = out["raw"]["mentions"].clone();
    }
    out
}

fn heal_inner(message: &Value, own: &str, book: Option<&ContactBook>) -> Value {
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
    if message["recalled"] != true
        && matches!(
            message["kind"].as_str(),
            Some("photo" | "video" | "voice" | "file")
        )
    {
        let cur_fn = text(&message["file_name"]);
        let cur_txt = text(&message["text"]);
        let fn_local = crate::store::is_phone_local_media_ref(&cur_fn);
        let txt_local = crate::store::is_phone_local_media_ref(&cur_txt);
        if fn_local || txt_local {
            let mut out = message.clone();
            if fn_local {
                out["file_name"] = json!("");
            }
            if txt_local {
                out["text"] = json!("");
            }
            if text(&out["file_url"]).is_empty()
                && text(&out["thumb_url"]).is_empty()
                && out["e2ee"] != true
            {
                out["local_only"] = json!(true);
            }
            return out;
        }
    }
    if message["recalled"] == true || !raw.is_object() {
        return message.clone();
    }
    let kind = message["kind"].as_str().unwrap_or("text");
    let needs_link_list_heal = kind == "unknown"
        || (kind == "link_list" && message["items"].as_array().is_none_or(Vec::is_empty))
        || (kind == "text" && first(raw, &["msgType", "type"]).starts_with("chat.list."));
    let placeholder = message["text"] == "sendBubbleMessage";
    let needs_text_or_sys_heal = (kind == "text" || kind == "system")
        && ((text(&message["text"]).is_empty() || placeholder)
            && !(kind == "system" && !placeholder));
    let needs_sys = crate::system_events::needs_system_heal_with_book(message, book);
    if !needs_link_list_heal && !needs_text_or_sys_heal && !needs_sys {
        return message.clone();
    }
    let key = if message["thread_type"] == "group" { "groupMsgs" } else { "msgs" };
    let data = if needs_sys && crate::system_events::is_legacy_plain_webchat_system(message) {
        let mut raw_for_heal = raw.clone();
        raw_for_heal["layoutType"] = json!(1_i64);
        json!({ key: [raw_for_heal] })
    } else {
        json!({ key: [raw.clone()] })
    };
    match messages_inner(&data, own, false).into_iter().next() {
        Some(n) if n["kind"] == "link_list" && n["items"].as_array().is_some_and(|a| !a.is_empty()) => {
            let mut out = message.clone();
            out["kind"] = json!("link_list");
            out["items"] = n["items"].clone();
            let cur_txt = text(&out["text"]);
            if cur_txt.is_empty()
                || cur_txt == "sendBubbleMessage"
                || cur_txt.trim_start().starts_with('[')
                || cur_txt.trim_start().starts_with('{')
            {
                out["text"] = n["text"].clone();
            }
            if n["is_oa"] == true && out["is_oa"] != true {
                for k in ["account_kind", "is_oa", "verified"] {
                    if !n[k].is_null() {
                        out[k] = n[k].clone();
                    }
                }
            }
            out
        }
        Some(n) if n["kind"] == "system" => {
            let mut out = message.clone();
            out["text"] = n["text"].clone();
            out["kind"] = json!("system");
            out["call_record"] = n["call_record"].clone();
            out["system_event"] = n["system_event"].clone();
            out["poll_id"] = n["poll_id"].clone();
            out["poll_question"] = n["poll_question"].clone();
            out["theme"] = n["theme"].clone();
            if message["kind"].as_str() != Some("system")
                || out["sender_name"]
                    .as_str()
                    .is_some_and(crate::zalo::contacts::is_placeholder_name)
            {
                out["sender_name"] = json!("");
            }
            if n["auto_delete_notice"].is_object() {
                out["auto_delete_notice"] = n["auto_delete_notice"].clone();
            }
            let is_ttl_notice = crate::system_events::is_ttl_setting_notice(&out);
            if is_ttl_notice {
                if let Some(obj) = out.as_object_mut() {
                    obj.remove("ttl");
                }
            } else if out.get("ttl").and_then(Value::as_i64).is_none_or(|t| t <= 0_i64)
                && let Some(t) = n.get("ttl").and_then(Value::as_i64).filter(|t| *t > 0_i64)
            {
                out["ttl"] = json!(t);
            }
            if book.is_some() || (needs_sys && out["thread_type"].as_str() == Some("group")) {
                crate::system_events::resolve_system_event_names(&mut out, own, book);
            }
            out
        }
        _ => message.clone(),
    }
}

fn extract_localized_param_text(params: &Value, key: &str) -> String {
    let Some(msg) = params.get(key).and_then(|v| v.get("msg")) else {
        return String::new();
    };
    if let Some(obj) = msg.as_object() {
        for lang in ["vi", "en"] {
            if let Some(s) = obj.get(lang).and_then(Value::as_str) {
                let t = s.trim();
                if !t.is_empty() {
                    return t.to_owned();
                }
            }
        }
        for val in obj.values() {
            if let Some(s) = val.as_str() {
                let t = s.trim();
                if !t.is_empty() {
                    return t.to_owned();
                }
            }
        }
    }
    String::new()
}

fn parse_link_list_items(msg_type: &str, content: &Value) -> Option<(Vec<Value>, String)> {
    if msg_type != "chat.list.action" && !msg_type.starts_with("chat.list.") {
        return None;
    }
    let parsed_content = parsed(content);
    let single_elem: [Value; 1];
    let elems: &[Value] = if let Some(arr) = parsed_content.as_array() {
        arr.as_slice()
    } else if parsed_content.is_object() {
        if let Some(arr) = ["items", "list", "articles", "data"]
            .iter()
            .find_map(|k| {
                parsed_content
                    .get(*k)
                    .and_then(Value::as_array)
                    .filter(|a| !a.is_empty())
            })
        {
            arr.as_slice()
        } else if text(&parsed_content["type"]).trim().starts_with("l.a.") {
            single_elem = [parsed_content.clone()];
            &single_elem
        } else {
            return None;
        }
    } else {
        return None;
    };

    let mut header_item: Option<Value> = None;
    let mut header_is_full = false;
    let mut children: Vec<Value> = Vec::new();
    for elem in elems.iter().filter(|e| e.is_object()) {
        let item_params = parsed(&elem["params"]);
        let custom_title = extract_localized_param_text(&item_params, "customTitle");
        let title = if !custom_title.is_empty() {
            custom_title
        } else {
            text(&elem["title"]).trim().to_owned()
        };
        let custom_desc = extract_localized_param_text(&item_params, "customDesc");
        let description = if !custom_desc.is_empty() {
            custom_desc
        } else {
            first_text(elem, &["description", "desc"]).trim().to_owned()
        };
        let href = first_http_url(elem, &["href", "url"]);
        let mut thumb = first_http_url(elem, &["thumb", "thumbUrl", "thumb_url"]);
        let item_type = text(&elem["type"]).trim().to_owned();
        if title.is_empty() && description.is_empty() && href.is_empty() && thumb.is_empty() {
            continue;
        }
        if item_type == "l.a.header.only" || item_type == "l.a.header.full" {
            header_item = Some(json!({
                "title": title,
                "description": description,
                "href": href,
                "thumb": thumb,
                "role": "header",
            }));
            header_is_full = item_type == "l.a.header.full";
        } else {
            if !item_type.is_empty() && item_type != "l.a.child.full" {
                thumb.clear();
            }
            children.push(json!({
                "title": title,
                "description": description,
                "href": href,
                "thumb": thumb,
                "role": "child",
            }));
        }
    }

    let mut items: Vec<Value> = Vec::new();
    if header_item.is_none() && !children.is_empty() {
        let mut promoted = children.remove(0);
        promoted["role"] = json!("header");
        header_item = Some(promoted);
    }
    if let Some(h) = header_item {
        items.push(h);
    }
    if !header_is_full {
        items.extend(children);
    }
    if items.is_empty() {
        return None;
    }

    let summary = [
        text(&items[0]["title"]),
        text(&items[0]["description"]),
    ]
    .into_iter()
    .chain(items.iter().map(|it| text(&it["title"])))
    .find(|s| !s.trim().is_empty())
    .unwrap_or_else(|| "[Bản tin OA]".to_owned());

    Some((items, summary))
}

pub fn messages(data: &Value, own: &str) -> Vec<Value> {
    messages_inner(data, own, true)
}

fn normalize_raw_message(
    mut raw: Value,
    kind: &str,
    from_page: bool,
    own: &str,
    log_unknown: bool,
) -> Option<Value> {
    if from_page && raw.get("isOA").is_none() && raw.get("is_oa").is_none() {
        raw["isOA"] = json!(true);
    }
    let mut sender = text(&raw["uidFrom"]);
    let mut peer = text(&raw["idTo"]);
    let msg_type = first(&raw, &["msgType", "type"]);
    let is_sys_type = crate::system_events::is_system_msg_type(&msg_type, &raw, &raw["content"]);
    if ((sender.is_empty() || sender == "0") && (peer.is_empty() || peer == "0"))
        || (sender == "0" && !own.is_empty() && !is_sys_type)
    {
        sender = own.into();
        if peer.is_empty() || peer == "0" {
            peer = own.into();
        }
        raw["uidFrom"] = json!(sender);
        raw["idTo"] = json!(peer);
    }
    if is_sys_type && sender == "0" {
        sender.clear();
    }
    if peer == "0" && !own.is_empty() && sender == own {
        peer = own.into();
        raw["idTo"] = json!(peer);
    }
    let thread = if kind == "group" {
        if peer.is_empty() || peer == "0" {
            normalize_group_id(&sender)
        } else {
            normalize_group_id(&peer)
        }
    } else if !sender.is_empty() && sender != "0" && sender != own {
        sender.clone()
    } else if !peer.is_empty() && peer != "0" {
        peer
    } else {
        own.into()
    };
    if thread.is_empty() || thread == "0" {
        return None;
    }
    let content = &raw["content"];
    let params = parsed(&content["params"]);
    let mut text_value = if content.is_object() {
        first_text(content, &["msg", "title"])
    } else {
        first_text(&raw, &["message", "content", "text", "body"])
    };
    if msg_type == "chat.reaction" {
        return None;
    }
    let mut file_name = first(&raw, &["fileName", "file_name", "title"]);
    let message_kind = match msg_type.as_str() {
        "share.file" | "chat.file" | "file" | "sharefile" => "file",
        "chat.photo" | "chat.gif" | "chat.doodle" | "photo" | "image" => "photo",
        "chat.voice" | "voice" | "voicemp3" | "mp3" => "voice",
        "chat.video.msg" => "video",
        "chat.undo" => "system",
        "chat.sticker" => "sticker",
        _ if !file_name.is_empty() => "file",
        _ => "text",
    };
    let file_ext = first(&params, &["fileExt", "file_ext", "ext"]).to_lowercase();
    let mut saw_local_ref = false;
    if matches!(message_kind, "file" | "photo" | "voice" | "video") {
        if file_name.is_empty() {
            file_name = text(&content["title"]);
        }
        if crate::store::is_phone_local_media_ref(&file_name) {
            file_name.clear();
            saw_local_ref = true;
        }
        if crate::store::is_phone_local_media_ref(&text_value) {
            text_value.clear();
            saw_local_ref = true;
        }
        if !file_name.is_empty()
            && !file_ext.is_empty()
            && !file_name.to_lowercase().ends_with(&format!(".{file_ext}"))
        {
            file_name.push('.');
            file_name.push_str(&file_ext);
        }
        if matches!(message_kind, "photo" | "video") && content.is_object() {
            let caption = first_text(content, &["description", "msg"]);
            if crate::store::is_phone_local_media_ref(&caption) {
                saw_local_ref = true;
                if !file_name.is_empty() {
                    text_value = file_name.clone();
                }
            } else if !caption.is_empty() {
                text_value = caption;
            } else if !file_name.is_empty() {
                text_value = file_name.clone();
            }
        } else if !file_name.is_empty() {
            text_value = file_name.clone();
        }
    }
    if msg_type == "chat.undo" {
        text_value = "Một tin nhắn đã được thu hồi".into();
    }
    if msg_type == "chat.sticker"
        && (text_value.is_empty()
            || (text_value.trim_start().starts_with('{') && parsed(content).is_object()))
    {
        text_value = "[Sticker]".into();
    }
    let sticker = sticker_info(&msg_type, content);
    // Bản ghi cuộc gọi (chat.recommended): chữ do CLIENT dựng («Cuộc gọi nhỡ», «Cuộc gọi · 1:02»), KHÔNG dùng `title` giữ chỗ «sendBubbleMessage».
    let content_dict = if content.is_object() {
        content.clone()
    } else {
        json!({})
    };
    let call_record = call_record_info(&msg_type, &content_dict);
    let mut message_kind = message_kind;
    if let Some(record) = &call_record {
        message_kind = "system";
        text_value = text(&record["text"]);
    }
    let mut system_event_meta: Option<Value> = None;
    let group_thread_id = (kind == "group").then_some(thread.as_str());
    if call_record.is_none()
        && let Some(ev) = crate::system_events::normalize_system_event_with_thread(
            &msg_type,
            &raw,
            content,
            own,
            None,
            group_thread_id,
        )
    {
        message_kind = "system";
        text_value = ev.text;
        file_name.clear();
        system_event_meta = Some(ev.meta);
    }
    // Tin hệ thống khác (bình chọn mới, đổi tên nhóm…): theo mẫu params.msg; không có chữ + không đoán thì giữ nguyên.
    if system_event_meta.is_none() && text_value.is_empty() && message_kind == "text" {
        let sys = if content.is_object() || placeholder_text(&msg_type).is_some() {
            system_text(&msg_type, &content_dict, &raw)
        } else {
            String::new()
        };
        if !sys.is_empty() {
            text_value = sys;
            message_kind = "system";
        }
    }
    if text_value.is_empty() && message_kind == "text" && content.is_object() {
        text_value = first_text(content, &["description", "desc", "subTitle", "header"]);
    }
    let link_list = parse_link_list_items(&msg_type, content);
    if let Some((_, ref summary)) = link_list {
        message_kind = "link_list";
        text_value = summary.clone();
    }
    let msg_id = first(
        &raw,
        &["msgId", "msgID", "messageId", "cliMsgId", "cliMsgID", "id", "msg_id"],
    );
    // Chẩn đoán (27/11): đổi hình nền ở điện thoại sinh tin hệ thống «X đổi hình nền» ở CẢ HAI bên nhưng KHÔNG vào DB — loại tin
    // lạ, không chữ. Ghi LOẠI tin + tên trường (không giá trị) để biết đúng msgType mà tự áp hình nền.
    if text_value.is_empty() && message_kind == "text" && log_unknown {
        let dedup_id = if msg_id.is_empty() {
            format!(
                "_:{thread}:{}",
                first(&raw, &["timestamp", "createdAt", "time", "sentAt", "ts"])
            )
        } else {
            msg_id.clone()
        };
        if should_log_unknown_msg_type(&msg_type, &dedup_id) {
            let khoa_nd: Vec<String> = parsed(content)
                .as_object()
                .map(|o| o.keys().cloned().collect())
                .unwrap_or_default();
            let khoa_ts: Vec<String> = params
                .as_object()
                .map(|o| o.keys().cloned().collect())
                .unwrap_or_default();
            eprintln!("[tin] loai_la msgType={msg_type:?} msgId={msg_id:?} noi_dung={khoa_nd:?} params={khoa_ts:?}");
        }
    }
    let (poll_id, poll_question) = if message_kind == "system" {
        poll_ref(&msg_type, &content_dict)
    } else {
        (String::new(), String::new())
    };
    // Chủ đề trò chuyện (chat.sync.theme, mã 29 trên điện thoại): dòng thông báo + thông tin chủ đề để tự áp hình nền (xem theme_sync.rs).
    let theme = if msg_type == "chat.sync.theme" {
        crate::theme_sync::parse(&content)
    } else {
        None
    };
    // Có dữ liệu chủ đề ⇒ LUÔN là tin hệ thống (sao lưu điện thoại kèm chữ xem trước «… đã đổi chủ đề» nên trước đây rơi vào «text»).
    if msg_type == "chat.sync.theme" || theme.is_some() {
        if text_value.is_empty() {
            text_value = "Đã đổi chủ đề trò chuyện".into();
        }
        message_kind = "system";
    }
    let ts = first(&raw, &["timestamp", "createdAt", "time", "sentAt", "ts"])
        .parse::<f64>()
        .ok()
        .filter(|n| n.is_finite());
    let time = ts.map(|n| if n > 1e12 { (n / 1000.0) as i64 } else { n as i64 });
    let is_self = !sender.is_empty() && sender == own;
    let (url, thumb) = if message_kind == "link_list" {
        (String::new(), String::new())
    } else {
        let mut url = first_http_url(content, &["href"]);
        if url.is_empty() && matches!(message_kind, "file" | "photo" | "voice" | "video") {
            url = first_http_url(content, &["oriUrl", "normalUrl", "hd", "fileUrl", "url"]);
            if url.is_empty() {
                url = first_http_url(&params, &["hd", "oriUrl", "normalUrl", "href", "url"]);
            }
        }
        if url.is_empty() {
            url = first_http_url(&raw, &["fileUrl", "file_url", "href"]);
        }
        let mut thumb = first_http_url(content, &["thumb", "thumbUrl"]);
        if thumb.is_empty() {
            thumb = first_http_url(&params, &["thumb", "thumbUrl"]);
        }
        if thumb.is_empty() {
            thumb = first_http_url(&raw, &["thumbUrl", "thumb"]);
        }
        (url, thumb)
    };
    let auto_delete_notice =
        auto_delete_notice_info(&msg_type, message_kind, &content_dict, &raw, &text_value);
    if let Some(ref notice) = auto_delete_notice {
        message_kind = "system";
        if text_value.is_empty() {
            text_value = match notice["state"].as_str() {
                Some("off") => "Tin nhắn tự xóa đã được tắt".into(),
                Some("change") => "Thời gian tự xóa tin nhắn đã được thay đổi".into(),
                _ => "Tin nhắn tự xóa đã được bật".into(),
            };
        }
    }
    if message_kind == "text"
        && text_value.is_empty()
        && !msg_type.is_empty()
        && !matches!(msg_type.as_str(), "webchat" | "chat.text" | "text")
        && url.is_empty()
        && thumb.is_empty()
    {
        message_kind = "unknown";
    }
    let is_e2ee = is_e2ee_flag(&raw) || is_e2ee_flag(content);
    let is_e2ee_unreadable = is_e2ee
        && matches!(message_kind, "photo" | "video" | "voice" | "file")
        && url.is_empty()
        && thumb.is_empty();
    if is_e2ee_unreadable && text_value.is_empty() {
        text_value = match message_kind {
            "photo" => E2EE_PHOTO_TEXT.into(),
            "video" => "Video mã hoá đầu cuối — xem trên điện thoại".into(),
            "voice" => "Tin nhắn thoại mã hoá đầu cuối — xem trên điện thoại".into(),
            _ => "Tệp mã hoá đầu cuối — xem trên điện thoại".into(),
        };
    }
    let file_size = params
        .get("fileSize")
        .filter(|v| !v.is_null())
        .or_else(|| params.get("size").filter(|v| !v.is_null()))
        .or_else(|| params.get("file_size").filter(|v| !v.is_null()))
        .cloned()
        .unwrap_or(Value::Null);
    let is_local_only = !is_e2ee_unreadable
        && matches!(message_kind, "file" | "photo" | "voice" | "video")
        && url.is_empty()
        && thumb.is_empty()
        && (raw["localOnly"] == true
            || content["local_only"] == true
            || content["localOnly"] == true
            || saw_local_ref);
    // Trả lời trích dẫn (raw["quote"], khớp TQuote thật của Zalo — ownerId/globalMsgId/cliMsgId/msg) và nhắc tên (raw["mentions"],
    // khớp TMention — uid/pos/len/type) đi THẲNG trong gói gửi về từ Zalo, không phải tự dựng: chỉ cần trích ra cho web dùng
    // (quoteBlock()/renderText() ở app.js vốn đã chờ đúng hai trường này, chỉ chưa ai cấp dữ liệu).
    let quote = &raw["quote"];
    let reply_to = if quote.is_object() {
        reply_to_from_quote(quote)
    } else {
        Value::Null
    };
    let mentions = extract_raw_mentions(&raw);
    let ttl = parse_i64_field(&raw, "ttl")
        .filter(|n| *n > 0)
        .or_else(|| parse_i64_field(&raw, "msgTtl").filter(|n| *n > 0));
    let is_oa_list = message_kind == "link_list" && !is_self;
    let meta = crate::zalo::contacts::classify_contact_meta(&raw, false, from_page || is_oa_list);
    let mut msg = json!({"id":msg_id,
        "client_id":first(&raw,&["cliMsgId","cliMsgID"]),"global_msg_id":text(&raw["globalMsgId"]),
        "sender_id":sender,"sender_name":text(&raw["dName"]),"text":text_value,"time":time,"kind":message_kind,
        "file_name":file_name,"file_url":if url.is_empty(){Value::Null}else{json!(url)},
        "thumb_url":if thumb.is_empty(){Value::Null}else{json!(thumb)},
        "file_size":file_size,"file_ext":file_ext,
        "file_checksum":params.get("checksum").cloned().unwrap_or(Value::Null),"f_type":params.get("fType").cloned().unwrap_or(Value::Null),
        "poll_id":poll_id,"poll_question":poll_question,"theme":theme.unwrap_or(Value::Null),"call_record":call_record.clone().unwrap_or(Value::Null),"sticker":sticker.unwrap_or(Value::Null),
        "reply_to":reply_to,"mentions":mentions,
        "direction":if is_self{"out"}else{"in"},"is_self":is_self,"thread_type":kind,"thread_id":thread,"raw":raw});
    if let Some((list_items, _)) = link_list {
        msg["items"] = Value::Array(list_items);
    }
    if is_local_only {
        msg["local_only"] = json!(true);
    }
    if is_e2ee_unreadable {
        msg["e2ee"] = json!(true);
    }
    if let Some(se) = system_event_meta {
        msg["system_event"] = se;
    }
    if let Some(notice) = auto_delete_notice {
        msg["auto_delete_notice"] = notice;
    }
    if !crate::system_events::is_ttl_setting_notice(&msg)
        && let Some(t) = ttl
    {
        msg["ttl"] = json!(t);
    }
    meta.attach_to_value(&mut msg);
    Some(msg)
}

fn messages_inner(data: &Value, own: &str, log_unknown: bool) -> Vec<Value> {
    let mut out = Vec::new();
    for (key, kind, from_page) in [
        ("msgs", "user", false),
        ("pageMsgs", "user", true),
        ("groupMsgs", "group", false),
    ] {
        for raw in data[key].as_array().into_iter().flatten().filter(|v| v.is_object()) {
            if let Some(msg) = normalize_raw_message(raw.clone(), kind, from_page, own, log_unknown) {
                out.push(msg);
            }
        }
    }
    if out.is_empty()
        && let Some((kind, raw)) = media_sync_raw_item(data)
        && let Some(msg) = normalize_raw_message(raw, kind, false, own, log_unknown)
    {
        out.push(msg);
    }
    out
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct HistoryIngestTimings {
    pub parse_us: u64,
    pub enrich_us: u64,
    pub dedup_us: u64,
    pub insert_us: u64,
    pub trim_us: u64,
    pub mark_read_us: u64,
    pub total_us: u64,
    pub input_rows: usize,
    pub dups: usize,
    pub skipped_too_large: usize,
}

#[derive(Debug, Default, Clone)]
pub struct HistoryIngestStats {
    pub added: usize,
    pub enriched: usize,
    pub threads: std::collections::HashSet<(String, String)>,
    pub read_points: usize,
    pub timings: HistoryIngestTimings,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct BatchStats {
    pub messages: usize,
    pub enriched: usize,
    pub read_markers: usize,
    pub read_decreased: usize,
    pub message_changes: usize,
    message_events: usize,
    fresh_enrichments: usize,
    fresh_read_markers: usize,
    fresh_read_decreases: usize,
    pub call_events: usize,
    pub control_events: usize,
    pub reactions_extracted: usize,
    pub first_call_id: Option<u32>,
    pub first_delay_ms: Option<i64>,
}

impl BatchStats {
    pub fn fresh_event_kind(&self) -> Option<&'static str> {
        if self.call_events > 0 {
            Some("call")
        } else if self.message_events > 0 {
            Some("message")
        } else if self.control_events > 0 || self.fresh_read_decreases > 0 {
            Some("control")
        } else {
            None
        }
    }

    pub fn fresh_non_read_event_kind(&self) -> Option<&'static str> {
        if self.call_events > 0 {
            Some("call")
        } else if self.message_events > 0 {
            Some("message")
        } else if self.control_events > 0 {
            Some("control")
        } else {
            None
        }
    }

    pub fn has_any_activity(&self) -> bool {
        self.fresh_event_kind().is_some() || self.fresh_enrichments > 0 || self.fresh_read_markers > 0
    }

    pub fn has_non_read_activity(&self) -> bool {
        self.fresh_non_read_event_kind().is_some() || self.fresh_enrichments > 0
    }
}

#[derive(Default)]
struct ReadMarkerStats {
    found: usize,
    decreased: usize,
    fresh: usize,
    fresh_decreases: usize,
}

fn message_delay_ms(msg: &Value, received_at: f64) -> Option<i64> {
    let raw_ts = first(&msg["raw"], &["timestamp", "createdAt", "time", "sentAt", "ts"])
        .parse::<f64>()
        .ok()
        .filter(|n| n.is_finite() && *n > 1e9)
        .or_else(|| msg["time"].as_f64().filter(|n| n.is_finite() && *n > 1e9))?;
    let ts = if raw_ts > 1e11 { raw_ts / 1000.0 } else { raw_ts };
    Some(((received_at - ts) * 1000.0).round() as i64)
}

fn ws_message_keys(msg: &Value, kind: &str, thread: &str) -> Vec<String> {
    let change = match msg["raw"]["msgType"].as_str() {
        Some(action @ ("chat.delete" | "chat.undo")) => action,
        _ => "",
    };
    let identity = format!("{kind}|{thread}|{change}|{}", store::dedup_key(msg));
    let mut keys = vec![format!("ws_message:{}", auth::digest(&identity))];
    let client_id = first(&msg["raw"], &["cliMsgId", "cliMsgID"]);
    if !client_id.is_empty() {
        let sender = text(&msg["sender_id"]);
        let alias = format!("{kind}|{thread}|{change}|{client_id}|{sender}");
        keys.push(format!("ws_client_message:{}", auth::digest(&alias)));
    }
    keys
}

fn read_marker_key(kind: &str, thread: &str, ts: Option<f64>, msg_id: Option<&str>) -> String {
    // Cùng quy tắc với Store::mark_read_up_to: khóa theo giây, bỏ mốc vô hiệu.
    let ts = ts.filter(|t| t.is_finite() && *t > 0.0)
        .map(|t| if t > 1e12 { t / 1000.0 } else { t });
    format!("self_seen:{kind}:{thread}:{ts:?}:{msg_id:?}")
}

// Hàng đợi giữ dấu đã giải mã cả khi consumer phải chờ lâu hơn TTL của cache.
pub(crate) struct PendingWsEvents {
    counts: Arc<Mutex<HashMap<String, usize>>>,
    keys: Vec<String>,
}

impl Drop for PendingWsEvents {
    fn drop(&mut self) {
        let mut counts = self.counts.lock().unwrap();
        for key in self.keys.drain(..) {
            if let std::collections::hash_map::Entry::Occupied(mut entry) = counts.entry(key) {
                *entry.get_mut() -= 1;
                if *entry.get() == 0 {
                    entry.remove();
                }
            }
        }
    }
}

pub struct Ingress {
    pub store: Arc<Store>, pub events: Arc<EventHub>, pub hooks: Arc<Webhooks>, own: String,
    pub files:Arc<crate::zalo::file_async::FileAsync>,
    pub(crate) reactions: Arc<crate::zalo::reaction::Reactions>,
    pub(crate) voice2text: crate::zalo::voice2text::Results,
    file_downloads: Mutex<Option<tokio::sync::mpsc::Sender<crate::zalo::file_inbox::Attachment>>>,
    gate: tokio::sync::Mutex<()>, seen: Mutex<HashMap<String,Instant>>,
    pending_ws_events: Arc<Mutex<HashMap<String, usize>>>,
    read_marker_events: Mutex<HashMap<String, Instant>>,
    call_service: Mutex<Option<Arc<crate::calls::service::CallService>>>,
    phone_sync_ctrl: Mutex<Option<Arc<dyn Fn(&Value) + Send + Sync>>>,
    missing_msg_catchup: Mutex<Option<Arc<dyn Fn(String, String, Option<String>) + Send + Sync>>>,
    ttl_invalidate: Mutex<Option<Arc<dyn Fn() + Send + Sync>>>,
    // None: chưa lấy được danh bạ. Không khẳng định người lạ trong trạng thái này.
    pub friends: Mutex<Option<std::collections::HashSet<String>>>,
    contacts: Mutex<Option<Arc<ContactBook>>>,
    send2me_id: Mutex<String>,
    receipts: Mutex<Option<tokio::sync::mpsc::Sender<(String,String,Value)>>>,
    autoreply_tx: Mutex<Option<tokio::sync::mpsc::Sender<crate::ai::autoreply::IncomingMessage>>>,
}

impl Ingress {
    /// Mã tài khoản Zalo của luồng nhận này (dùng để phát sự kiện đúng tài khoản).
    pub fn account(&self) -> &str { &self.own }
    pub fn own_uid(&self) -> &str { &self.own }
    pub fn new(store: Arc<Store>,events: Arc<EventHub>,hooks: Arc<Webhooks>,own: String) -> Self {
        Self {store,events,hooks,own,files:Arc::new(crate::zalo::file_async::FileAsync::default()),gate:tokio::sync::Mutex::new(()),seen:Mutex::new(HashMap::new()),
            pending_ws_events: Arc::default(), read_marker_events: Mutex::new(HashMap::new()),call_service:Mutex::new(None),phone_sync_ctrl:Mutex::new(None),missing_msg_catchup:Mutex::new(None),friends:Mutex::new(None),contacts:Mutex::new(None),send2me_id:Mutex::new(String::new()),receipts:Mutex::new(None),autoreply_tx:Mutex::new(None),reactions:Arc::default(),voice2text:Default::default(),file_downloads:Mutex::new(None),ttl_invalidate:Mutex::new(None)}
    }
    pub(crate) fn with_reactions(mut self, dir: &std::path::Path) -> Self {
        self.reactions = Arc::new(crate::zalo::reaction::Reactions::open(dir, &self.own));
        self
    }
    pub(crate) fn with_file_downloads(mut self, sender: tokio::sync::mpsc::Sender<crate::zalo::file_inbox::Attachment>) -> Self {
        self.file_downloads = Mutex::new(Some(sender));
        self
    }
    pub(crate) fn set_file_downloads(&self, sender: Option<tokio::sync::mpsc::Sender<crate::zalo::file_inbox::Attachment>>) { *self.file_downloads.lock().unwrap() = sender; }
    pub fn set_call_service(&self, service:Arc<crate::calls::service::CallService>) { *self.call_service.lock().unwrap()=Some(service); }
    pub fn clear_call_service(&self) { *self.call_service.lock().unwrap() = None; }
    pub fn set_phone_sync_hook(&self, hook: Arc<dyn Fn(&Value) + Send + Sync>) { *self.phone_sync_ctrl.lock().unwrap() = Some(hook); }
    pub fn set_missing_msg_catchup(&self, hook: Arc<dyn Fn(String, String, Option<String>) + Send + Sync>) { *self.missing_msg_catchup.lock().unwrap() = Some(hook); }
    pub fn set_ttl_invalidate(&self, cb: Arc<dyn Fn() + Send + Sync>) { *self.ttl_invalidate.lock().unwrap() = Some(cb); }
    pub fn set_receipts(&self, sender: tokio::sync::mpsc::Sender<(String,String,Value)>) { *self.receipts.lock().unwrap()=Some(sender); }
    pub fn set_autoreply(&self, sender: tokio::sync::mpsc::Sender<crate::ai::autoreply::IncomingMessage>) { *self.autoreply_tx.lock().unwrap() = Some(sender); }
    pub fn clear_autoreply(&self) { *self.autoreply_tx.lock().unwrap() = None; }
    pub fn set_send2me_id(&self, id: &str) {
        let trimmed = id.trim().to_owned();
        *self.send2me_id.lock().unwrap() = trimmed.clone();
        if let Some(book) = self.contacts.lock().unwrap().clone() {
            book.set_send2me_id(&trimmed);
        }
    }
    pub fn send2me_id(&self) -> String {
        self.send2me_id.lock().unwrap().clone()
    }
    pub fn set_contacts(&self, book:Arc<ContactBook>) {
        let s2m = self.send2me_id.lock().unwrap().clone();
        if !s2m.is_empty() && book.send2me_id().is_empty() {
            book.set_send2me_id(&s2m);
        }
        *self.contacts.lock().unwrap()=Some(book);
    }
    pub fn contacts_ready(&self) -> bool {
        self.friends.lock().unwrap().is_some() || self.contacts.lock().unwrap().as_ref().is_some_and(|book|book.ready())
    }
    pub fn contact_status(&self, kind: &str, thread: &str) -> &'static str {
        if kind == "group" { return "group"; }
        if thread.is_empty() { return "unknown"; }
        if self.send2me_id.lock().unwrap().as_str() == thread {
            return "cloud";
        }
        if let Some(book) = self.contacts.lock().unwrap().as_ref() {
            if book.ready() {
                return book.contact_status(kind, thread, &self.own);
            }
            let status = book.contact_status(kind, thread, &self.own);
            if status != "unknown" {
                return status;
            }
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

    async fn apply_read_markers_locked(
        &self,
        events: Vec<(String, String, Option<f64>, Option<String>)>,
        trigger_catchup: bool,
    ) -> Result<ReadMarkerStats, store::Error> {
        let mut stats = ReadMarkerStats { found: events.len(), ..ReadMarkerStats::default() };
        let catchup_hook = if trigger_catchup {
            self.missing_msg_catchup.lock().unwrap().clone()
        } else {
            None
        };
        for (kind, thread, ts, msg_id) in events {
            let key = read_marker_key(&kind, &thread, ts, msg_id.as_deref());
            let skey = format!("{key}:{trigger_catchup}");
            if self.known(&skey) {
                continue;
            }
            let store = self.store.clone();
            let k = kind.clone();
            let t = thread.clone();
            let mid = msg_id.clone();
            let check_missing = trigger_catchup && catchup_hook.is_some();
            let (changed, remaining, missing) = tokio::task::spawn_blocking(move || {
                let (changed, remaining) = store.mark_read_up_to(&k, &t, ts, mid.as_deref())?;
                let missing = match mid.as_deref() {
                    Some(m) if check_missing && !m.is_empty() && m != "0" => {
                        !store.has_message_id(&k, &t, m)?
                    }
                    _ => false,
                };
                Ok::<_, store::Error>((changed, remaining, missing))
            })
            .await
            .map_err(|_| store::Error::Database)??;
            if changed || ts.is_some() || msg_id.is_none() {
                self.remember(skey);
            }
            // Keep read evidence across the silence window and across the two apply modes.
            let fresh = {
                let mut seen = self.read_marker_events.lock().unwrap();
                if seen.contains_key(&key) {
                    false
                } else {
                    if seen.len() >= 4000
                        && let Some(oldest) = seen.iter().min_by_key(|(_, at)| **at).map(|(key, _)| key.clone())
                    {
                        seen.remove(&oldest);
                    }
                    let pending_ws = self.pending_ws_events.lock().unwrap().contains_key(&key);
                    seen.insert(key, Instant::now());
                    !pending_ws
                }
            };
            stats.fresh += fresh as usize;
            if changed {
                stats.decreased += 1;
                stats.fresh_decreases += fresh as usize;
                self.events.publish_for(
                    &self.own,
                    json!({"type":"mark_seen","thread_type":kind,"thread_id":thread,"unread":remaining,"at":auth::now()}),
                );
            }
            if missing && let Some(hook) = &catchup_hook {
                let catchup_key = format!("catchup:{kind}:{thread}:{msg_id:?}");
                if !self.known(&catchup_key) {
                    self.remember(catchup_key);
                    hook(kind.clone(), thread.clone(), msg_id.clone());
                }
            }
        }
        Ok(stats)
    }

    /// Chỉ áp mốc «đã đọc» từ một lô dữ liệu (lượt bù đã đọc khi khởi động / WS kết nối lại);
    /// KHÔNG nạp tin nhắn, KHÔNG phát webhook, KHÔNG xử lý control/reaction.
    pub async fn apply_self_seen_only(&self, data: &Value) -> Result<(usize, usize), store::Error> {
        let _gate = self.gate.lock().await;
        let stats = self.apply_read_markers_locked(self_seen_events(data, &self.own), false).await?;
        Ok((stats.found, stats.decreased))
    }

    /// Áp trạng thái «đã đọc» từ payload `lastMsgs`/statusMap khi khởi động hoặc kết nối lại:
    /// kết hợp các mốc tự đọc trong `self_seen_events` với tin nhắn cuối cùng do chính mình gửi (`is_self == true`),
    /// KHÔNG nạp tin nhắn vào SQLite và KHÔNG phát webhook.
    pub async fn apply_last_msgs_read_state(&self, data: &Value) -> Result<(usize, usize), store::Error> {
        let mut events = self_seen_events(data, &self.own);
        for msg in messages_inner(data, &self.own, false) {
            if msg["is_self"] != true {
                continue;
            }
            let kind = text(&msg["thread_type"]);
            let thread = text(&msg["thread_id"]);
            let ts = first(&msg["raw"], &["timestamp", "createdAt", "time", "sentAt", "ts"])
                .parse::<f64>()
                .ok()
                .filter(|n| n.is_finite() && *n > 0.0)
                .or_else(|| msg["time"].as_f64().filter(|t| t.is_finite() && *t > 0.0));
            if !kind.is_empty()
                && !thread.is_empty()
                && ts.is_some()
                && !events.iter().any(|e| e.0 == kind && e.1 == thread && e.2 == ts && e.3.is_none())
            {
                events.push((kind, thread, ts, None));
            }
        }
        let _gate = self.gate.lock().await;
        let stats = self.apply_read_markers_locked(events, false).await?;
        Ok((stats.found, stats.decreased))
    }

    fn enrich_sender_name(&self, msg: &mut Value, book: Option<&ContactBook>) {
        if let Some(b) = book
            && !msg["raw"].is_null()
        {
            crate::system_events::remember_event_member_profiles_from_raw(&msg["raw"], b);
        }
        if msg["kind"].as_str() == Some("system") {
            let missing = crate::system_events::resolve_system_event_names(msg, &self.own, book);
            if let Some(b) = book
                && !missing.is_empty()
            {
                b.ensure_profiles(&missing);
            }
            let cur_name = text(&msg["sender_name"]);
            if cur_name.trim().is_empty() || crate::zalo::contacts::is_placeholder_name(&cur_name) {
                msg["sender_name"] = json!("");
            }
            return;
        }
        if msg["is_self"] != true {
            let sid = text(&msg["sender_id"]);
            let cur_name = text(&msg["sender_name"]);
            let is_group = msg["thread_type"].as_str() == Some("group");
            if !is_group
                && !sid.is_empty()
                && let Some(b) = book
            {
                let meta = crate::zalo::contacts::classify_contact_meta(msg, false, false);
                if !meta.is_empty() {
                    b.remember_meta(&sid, meta);
                }
            }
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

    fn enrich_sender_name_batch(
        &self,
        msg: &mut Value,
        book: Option<&ContactBook>,
        remembered: &mut std::collections::HashSet<(String, String)>,
        missing_profiles: &mut std::collections::HashSet<String>,
    ) {
        if let Some(b) = book
            && !msg["raw"].is_null()
        {
            crate::system_events::remember_event_member_profiles_from_raw(&msg["raw"], b);
        }
        if msg["kind"].as_str() == Some("system") {
            let missing = crate::system_events::resolve_system_event_names(msg, &self.own, book);
            for uid in missing {
                if missing_profiles.len() < 200 {
                    missing_profiles.insert(uid);
                }
            }
            let cur_name = text(&msg["sender_name"]);
            if cur_name.trim().is_empty() || crate::zalo::contacts::is_placeholder_name(&cur_name) {
                msg["sender_name"] = json!("");
            }
            return;
        }
        if msg["is_self"] != true {
            let sid = text(&msg["sender_id"]);
            let cur_name = text(&msg["sender_name"]);
            let is_group = msg["thread_type"].as_str() == Some("group");
            if !is_group
                && !sid.is_empty()
                && let Some(b) = book
            {
                let meta = crate::zalo::contacts::classify_contact_meta(msg, false, false);
                if !meta.is_empty() {
                    b.remember_meta(&sid, meta);
                }
            }
            if is_valid_display_name(&cur_name, &sid) {
                if let Some(b) = book
                    && remembered.insert((sid.clone(), cur_name.clone()))
                {
                    b.remember_profile(&sid, &cur_name);
                }
            } else if is_group {
                if let Some(b) = book {
                    let (name, needs_fetch) =
                        b.group_sender_display_name_cached(&sid, &self.own, &cur_name);
                    msg["sender_name"] = json!(name);
                    if needs_fetch && missing_profiles.len() < 200 {
                        missing_profiles.insert(sid);
                    }
                } else {
                    msg["sender_name"] = json!(PLACEHOLDER_GROUP_MEMBER);
                }
            } else if let Some(b) = book {
                let (name, needs_fetch) =
                    b.display_name_cached("user", &sid, &self.own, &cur_name);
                msg["sender_name"] = json!(name);
                if needs_fetch && missing_profiles.len() < 200 {
                    missing_profiles.insert(sid);
                }
            } else {
                msg["sender_name"] = json!(placeholder_for("user", self.contact_status("user", &sid)));
            }
        }
    }

    /// Nhập BẢN SAO LƯU điện thoại (lưu trữ cũ): tin cũ hơn 10 phút coi như đã đọc.
    pub async fn ingest_history(&self, data: Value) -> Result<HistoryIngestStats, store::Error> {
        self.ingest_history_with(data, true).await
    }

    /// Nhập DANH SÁCH TỪ MÁY CHỦ (get-last-msgs, cloud…): chỉ coi đã đọc tới tin mới nhất ĐÃ CÓ trong hội thoại trước lần nhập — tin mới hơn
    /// là tin đến lúc offline, phải giữ chưa đọc (soát 29/11: QR lại thì tin bạn gửi lúc offline bị coi đã đọc).
    pub async fn ingest_server_history(&self, data: Value) -> Result<HistoryIngestStats, store::Error> {
        self.ingest_history_with(data, false).await
    }

    async fn ingest_history_with(&self, data: Value, archive: bool) -> Result<HistoryIngestStats, store::Error> {
        let total_started = std::time::Instant::now();
        let book = self.contacts.lock().unwrap().clone();

        let parse_started = std::time::Instant::now();
        let parsed_msgs = messages(&data, &self.own);
        let seen_events = self_seen_events(&data, &self.own);
        drop(data);
        let parse_us = parse_started.elapsed().as_micros() as u64;

        let enrich_started = std::time::Instant::now();
        let mut remembered: HashSet<(String, String)> = HashSet::new();
        let mut missing_profiles: HashSet<String> = HashSet::new();
        let mut items: Vec<(String, String, Value)> = Vec::with_capacity(parsed_msgs.len());
        for mut msg in parsed_msgs {
            let kind = text(&msg["thread_type"]);
            let thread = text(&msg["thread_id"]);
            if kind.is_empty() || thread.is_empty() {
                continue;
            }
            if kind == "user"
                && let Some(b) = book.as_deref()
            {
                let meta = crate::zalo::contacts::classify_contact_meta(&msg, false, false);
                if !meta.is_empty() {
                    b.remember_meta(&thread, meta);
                }
            }
            self.enrich_sender_name_batch(
                &mut msg,
                book.as_deref(),
                &mut remembered,
                &mut missing_profiles,
            );
            // Thu hồi / xoá đi qua ĐỒNG BỘ: bỏ qua — đồng bộ chỉ THÊM tin mới chưa có, không sửa/xoá tin đang có trên app và không thêm bong bóng
            // rỗng (chủ máy 29/11: «đồng bộ không phải tất cả mà chỉ tin mới khác với trên app», tin thu hồi «khi đồng bộ không mất»).
            if matches!(msg["raw"]["msgType"].as_str(), Some("chat.delete") | Some("chat.undo")) {
                continue;
            }
            items.push((kind, thread, msg));
        }
        if let Some(b) = book.as_deref()
            && !missing_profiles.is_empty()
        {
            let missing_vec: Vec<String> = missing_profiles.into_iter().collect();
            b.ensure_profiles(&missing_vec);
        }
        let enrich_us = enrich_started.elapsed().as_micros() as u64;

        // Tin nhập từ LỊCH SỬ (bản sao lưu điện thoại / kéo máy chủ) không được thành «chưa đọc» — như ctdozlite
        // unread.rs `unread_unknown_is_not_fabricated_from_history`. Đo thật 28/11: nhập 12.504 tin ⇒ hội thoại cũ hiện 17, 11… chưa đọc.
        // Chỉ áp cho tin cũ hơn 10 phút để tin mới thật đến trong lúc đồng bộ vẫn giữ chưa đọc; mốc đọc không bao giờ lùi.
        let cutoff = auth::now() - 600.0;
        let known_latest: HashMap<(String, String), f64> = if archive {
            HashMap::new()
        } else {
            let threads: HashSet<(String, String)> = items.iter().map(|(k, t, _)| (k.clone(), t.clone())).collect();
            let store = self.store.clone();
            tokio::task::spawn_blocking(move || {
                threads.into_iter().filter_map(|(k, t)| store.latest_ts(&k, &t).ok().flatten().map(|ts| ((k, t), ts))).collect()
            })
            .await
            .map_err(|_| store::Error::Database)?
        };
        let mut read_upto: HashMap<(String, String), f64> = HashMap::new();
        let mut read_to_latest: HashSet<(String, String)> = HashSet::new();
        for (kind, thread, msg) in &items {
            if let Some(raw_t) = msg["time"].as_f64().filter(|t| t.is_finite() && *t > 0.0) {
                let t = if raw_t > 1e12 { raw_t / 1000.0 } else { raw_t };
                let history_read = if archive {
                    t <= cutoff
                } else {
                    known_latest.get(&(kind.clone(), thread.clone())).is_some_and(|known| t <= *known)
                };
                if history_read || msg["is_self"] == true {
                    let entry = read_upto.entry((kind.clone(), thread.clone())).or_insert(t);
                    if t > *entry {
                        *entry = t;
                    }
                }
            } else if msg["is_self"] == true {
                read_to_latest.insert((kind.clone(), thread.clone()));
            }
        }

        let input_rows = items.len();
        let store = self.store.clone();
        let _gate = self.gate.lock().await;
        let batch_res = tokio::task::spawn_blocking(move || {
            store.record_history_batch(&items, &read_upto, &read_to_latest, &seen_events)
        })
        .await
        .map_err(|_| store::Error::Database)??;

        Ok(HistoryIngestStats {
            added: batch_res.added,
            enriched: batch_res.enriched,
            threads: batch_res.threads,
            read_points: batch_res.read_points,
            timings: HistoryIngestTimings {
                parse_us,
                enrich_us,
                dedup_us: batch_res.dedup_us,
                insert_us: batch_res.insert_us,
                trim_us: batch_res.trim_us,
                mark_read_us: batch_res.mark_read_us,
                total_us: total_started.elapsed().as_micros() as u64,
                input_rows,
                dups: batch_res.dups,
                skipped_too_large: batch_res.skipped_too_large,
            },
        })
    }

    pub async fn handle(&self,data: Value) -> Result<usize,store::Error> {
        self.handle_from(data, "ingress").await
    }

    pub async fn handle_from(&self,data: Value, via: &str) -> Result<usize,store::Error> {
        self.handle_from_with_stats(data, via).await.map(|stats| stats.messages)
    }

    pub async fn handle_from_with_stats(&self, data: Value, via: &str) -> Result<BatchStats, store::Error> {
        self.handle_batch_data(data, via, Some(crate::auth::now())).await
    }

    pub(crate) fn handle_ws_at(&self, data: &Value, received_at: f64) -> Option<PendingWsEvents> {
        let message_keys: Vec<_> = messages_inner(data, &self.own, false).iter()
            .flat_map(|msg| ws_message_keys(msg, &text(&msg["thread_type"]), &text(&msg["thread_id"])))
            .collect();
        let marker_keys = self_seen_events(data, &self.own).into_iter()
            .map(|(kind, thread, ts, msg_id)| read_marker_key(&kind, &thread, ts, msg_id.as_deref()));
        let keys: Vec<_> = message_keys.iter().cloned().chain(marker_keys).collect();
        let pending = if keys.is_empty() { None } else {
            let mut counts = self.pending_ws_events.lock().unwrap();
            for key in &keys {
                *counts.entry(key.clone()).or_default() += 1;
            }
            Some(PendingWsEvents { counts: self.pending_ws_events.clone(), keys })
        };
        self.handle_call_controls_report(data, "ws", received_at);
        self.files.handle(data);
        for key in message_keys {
            self.remember(key);
        }
        pending
    }

    pub(crate) fn handle_call_controls_report(
        &self,
        data: &Value,
        via: &str,
        received_at: f64,
    ) -> crate::calls::service::CallBatchReport {
        if !data["controls"].as_array().is_some_and(|controls| !controls.is_empty()) {
            return crate::calls::service::CallBatchReport::default();
        }
        let service = self.call_service.lock().unwrap().clone();
        match service {
            Some(service) => service.handle_batch_from_at_report(data, via, received_at),
            None => crate::calls::service::CallBatchReport::default(),
        }
    }

    pub(crate) async fn handle_queued_ws(&self, data: Value) -> Result<BatchStats, store::Error> {
        self.handle_batch_data(data, "ws", None).await
    }

    #[cfg(test)]
    pub(crate) fn has_pending_ws_events_for_test(&self) -> bool {
        !self.pending_ws_events.lock().unwrap().is_empty()
    }

    #[cfg(test)]
    pub(crate) async fn lock_batch_data_for_test(&self) -> tokio::sync::MutexGuard<'_, ()> {
        self.gate.lock().await
    }

    async fn apply_conversation_ttl_event(
        &self,
        kind: &str,
        thread: &str,
        msg: &Value,
        fallback_msg: Option<&Value>,
    ) {
        fn extract_auto_delete_notice_ttl_ms(m: &Value) -> Option<i64> {
            let notice = m.get("auto_delete_notice").filter(|v| v.is_object())?;
            if notice["source"].as_str() == Some("ralo") {
                return None;
            }
            if notice["state"].as_str() == Some("off") {
                Some(0_i64)
            } else {
                notice["ttl_ms"].as_i64().filter(|&v| v >= 0_i64)
            }
        }
        let ttl_ms = msg["system_event"]["ttl_ms"]
            .as_i64()
            .or_else(|| fallback_msg.and_then(|m| m["system_event"]["ttl_ms"].as_i64()))
            .or_else(|| extract_auto_delete_notice_ttl_ms(msg))
            .or_else(|| fallback_msg.and_then(extract_auto_delete_notice_ttl_ms));
        if let Some(ttl_ms) = ttl_ms
            && ttl_ms >= 0_i64
        {
            let ttl_ts = msg["time"]
                .as_f64()
                .filter(|t| t.is_finite() && *t > 0.0)
                .or_else(|| {
                    fallback_msg.and_then(|m| {
                        m["time"].as_f64().filter(|t| t.is_finite() && *t > 0.0)
                    })
                })
                .unwrap_or_else(auth::now);
            let store = self.store.clone();
            let k = kind.to_owned();
            let t = thread.to_owned();
            if let Ok(Ok(true)) = tokio::task::spawn_blocking(move || {
                store.set_conversation_ttl(&k, &t, ttl_ms, ttl_ts)
            })
            .await
            {
                if let Some(cb) = self.ttl_invalidate.lock().unwrap().as_ref().cloned() {
                    cb();
                }
                self.events.publish_for(
                    &self.own,
                    json!({
                        "type": "auto_delete_ttl",
                        "thread_type": kind,
                        "thread_id": thread,
                        "ttl": ttl_ms,
                        "at": crate::auth::now(),
                    }),
                );
            }
        }
    }

    async fn handle_batch_data(&self, data: Value, via: &str, call_received_at: Option<f64>) -> Result<BatchStats, store::Error> {
        enum IngressWrite {
            Added,
            Enriched(Value),
            Changed(Vec<String>),
            Skip,
        }
        let batch_now = call_received_at.unwrap_or_else(auth::now);
        let mut control_events = if call_received_at.is_some() { self.files.handle(&data) } else { 0 };
        let phone_sync_hook = self.phone_sync_ctrl.lock().unwrap().clone();
        if let Some(hook) = phone_sync_hook {
            hook(&data);
        }
        let call_report = if let Some(received_at) = call_received_at {
            self.handle_call_controls_report(&data, via, received_at)
        } else {
            Default::default()
        };
        let call_service=self.call_service.lock().unwrap().clone();
        let _gate=self.gate.lock().await;
        let book=self.contacts.lock().unwrap().clone();
        let mut count=0usize;
        let mut enriched_count=0usize;
        let mut message_changes=0usize;
        let mut message_events = 0usize;
        let mut fresh_enrichments = 0usize;
        let mut first_delay_ms=call_report.delay_ms;
        for mut msg in messages(&data,&self.own) {
            if let Some(service)=&call_service
                && msg["call_record"].is_object()
                && let Some(cid)=msg["call_record"]["call_id"].as_str().and_then(|s|s.trim().parse::<u32>().ok()).filter(|id|*id>0)
            {
                service.handle_call_record(cid, msg["call_record"]["missed"] == true);
            }
            let kind=text(&msg["thread_type"]); let thread=text(&msg["thread_id"]);
            if kind == "user"
                && !thread.is_empty()
                && let Some(b) = book.as_deref()
            {
                let meta = crate::zalo::contacts::classify_contact_meta(&msg, false, false);
                if !meta.is_empty() {
                    b.remember_meta(&thread, meta);
                }
            }
            self.enrich_sender_name(&mut msg, book.as_deref());
            let group_sys_mt = if kind == "group" && msg["kind"] == "system" {
                msg["raw"]["msgType"]
                    .as_str()
                    .filter(|t| t.starts_with("group."))
                    .map(str::to_owned)
            } else {
                None
            };
            if let Some(mt) = group_sys_mt.as_deref()
                && group_system_semantic_keys("grp_ctrl_sem", &thread, mt, &msg)
                    .iter()
                    .any(|k| self.known(k))
            {
                continue;
            }
            let has_file = !text(&msg["file_url"]).is_empty();
            let has_thumb = !text(&msg["thumb_url"]).is_empty();
            let has_sticker = msg["sticker"].is_object();
            let has_e2ee = msg["e2ee"] == true;
            let has_name = !text(&msg["file_name"]).is_empty();
            let has_items = msg.get("items").and_then(Value::as_array).is_some_and(|a| !a.is_empty());
            let has_sys_targets = msg["kind"].as_str() == Some("system")
                && msg["system_event"]["target_ids"]
                    .as_array()
                    .is_some_and(|a| !a.is_empty());
            let has_sys_actor = msg["kind"].as_str() == Some("system")
                && !text(&msg["system_event"]["actor_id"]).is_empty();
            let digest = auth::digest(&format!(
                "{kind}|{thread}|{}|{}|{has_file}|{has_thumb}|{has_sticker}|{has_e2ee}|{has_name}|{has_items}|{has_sys_targets}|{has_sys_actor}",
                store::dedup_key(&msg),
                text(&msg["raw"]["msgType"])
            ));
            if self.known(&digest) { continue; }
            let store=self.store.clone(); let m=msg.clone(); let k=kind.clone(); let t=thread.clone();
            let write=match tokio::task::spawn_blocking(move || {
                let map_outcome = |res: crate::store::RecordOutcome| match res {
                    crate::store::RecordOutcome::Inserted => IngressWrite::Added,
                    crate::store::RecordOutcome::Enriched(v) => IngressWrite::Enriched(v),
                    crate::store::RecordOutcome::Duplicate => IngressWrite::Skip,
                };
                match m["raw"]["msgType"].as_str() {
                    Some("chat.delete") => Ok(IngressWrite::Changed(store.change_message(&k,&t,&m["raw"]["content"],true)?)),
                    Some("chat.undo") => {
                        let ids=store.change_message(&k,&t,&m["raw"]["content"],false)?;
                        if !ids.is_empty() {
                            Ok(IngressWrite::Changed(ids))
                        } else if store.has_ralo_auto_deleted_match(&k, std::slice::from_ref(&t), &m["raw"]["content"])? {
                            Ok(IngressWrite::Skip)
                        } else {
                            Ok(map_outcome(store.record_with_outcome(&k,&t,&m)?))
                        }
                    }
                    _ => Ok::<_,store::Error>(map_outcome(store.record_with_outcome(&k,&t,&m)?)),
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
            if !matches!(write, IngressWrite::Skip)
                && let Some(mt) = group_sys_mt.as_deref()
            {
                for k in group_system_semantic_keys("grp_msg_sem", &thread, mt, &msg) {
                    self.remember(k);
                }
            }
            let fresh = via != "ws" && !ws_message_keys(&msg, &kind, &thread).iter().any(|key| {
                self.pending_ws_events.lock().unwrap().contains_key(key) || self.known(key)
            });
            match write {
                IngressWrite::Changed(changed) => {
                    if !changed.is_empty() {
                        message_changes += 1;
                        message_events += fresh as usize;
                        if fresh && first_delay_ms.is_none() {
                            first_delay_ms = message_delay_ms(&msg, batch_now);
                        }
                        self.events.publish_for(&self.own,json!({"type":if msg["raw"]["msgType"]=="chat.delete"{"delete"}else{"recall"},"thread_type":kind,"thread_id":thread,"msg_ids":changed,"at":auth::now()}));
                    }
                    continue;
                }
                IngressWrite::Skip => continue,
                IngressWrite::Enriched(merged) => {
                    enriched_count += 1;
                    fresh_enrichments += fresh as usize;
                    self.apply_conversation_ttl_event(&kind, &thread, &merged, Some(&msg)).await;
                    let contact_status = self.contact_status(&kind, &thread);
                    let stranger = contact_status == "stranger";
                    self.events.publish_for(&self.own,json!({"type":"message","thread_type":kind,"thread_id":thread,"msg":merged,"stranger":stranger,"contact_status":contact_status,"received_at":auth::now()}));
                    continue;
                }
                IngressWrite::Added => {}
            }
            count+=1;
            message_events += fresh as usize;
            if fresh && first_delay_ms.is_none() {
                first_delay_ms = message_delay_ms(&msg, batch_now);
            }
            if msg["is_self"] == true {
                let store=self.store.clone();let k=kind.clone();let t=thread.clone();let ts=msg["time"].as_f64();
                if let Ok(Ok((true, remaining))) = tokio::task::spawn_blocking(move || store.mark_read_up_to(&k, &t, ts, None)).await {
                    self.events.publish_for(&self.own, json!({"type":"mark_seen","thread_type":kind,"thread_id":thread,"unread":remaining,"at":auth::now()}));
                }
            }
            // Chủ đề mới của hội thoại: tải ảnh (chỉ từ máy chủ ảnh Zalo) và đặt làm hình nền, rồi báo trình duyệt tải lại hình nền ngay.
            if msg["theme"].is_object() {
                let (dir,events,own,k,t,info)=(self.store.dir().to_path_buf(),self.events.clone(),self.own.clone(),kind.clone(),thread.clone(),msg["theme"].clone());
                if let Ok(permit)=THEME_SLOTS.clone().try_acquire_owned() {
                    tokio::spawn(async move {
                        let _permit=permit;
                        if let Ok(true)=crate::theme_sync::apply(&dir,&k,&t,&info).await { events.publish_for(&own,json!({"type":"wallpaper","thread_type":k,"thread_id":t})); }
                    });
                }
            }
            self.apply_conversation_ttl_event(&kind, &thread, &msg, None).await;
            if let Some(sender) = self.file_downloads.lock().unwrap().clone()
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
            if msg["is_self"] != true && msg["recalled"] != true {
                let mut notifs: Vec<(String, &'static str, String, String, String, String, String, f64)> =
                    Vec::new();
                let ts = msg["time"]
                    .as_f64()
                    .filter(|t| t.is_finite() && *t > 0.0)
                    .unwrap_or_else(auth::now);
                let msg_id = text(&msg["id"]);
                let dedup_key = store::dedup_key(&msg);
                let sender_name = text(&msg["sender_name"]);
                let preview = {
                    let t = text(&msg["text"]);
                    let raw_text = if t.is_empty() {
                        text(&msg["file_name"])
                    } else {
                        t
                    };
                    raw_text.chars().take(240).collect::<String>()
                };
                if kind == "group" && message_mentions_uid(&msg, &self.own) {
                    let group_name = book
                        .as_deref()
                        .and_then(|b| b.name("group", &thread))
                        .unwrap_or_default();
                    let title = if !sender_name.is_empty() && !group_name.is_empty() {
                        format!("{sender_name} · {group_name}")
                    } else if !sender_name.is_empty() {
                        sender_name.clone()
                    } else if !group_name.is_empty() {
                        group_name
                    } else {
                        "Nhắc đến bạn".to_owned()
                    };
                    notifs.push((
                        format!("mention:{kind}:{thread}:{dedup_key}"),
                        "mention",
                        title,
                        preview.clone(),
                        kind.clone(),
                        thread.clone(),
                        msg_id.clone(),
                        ts,
                    ));
                }
                if msg["call_record"].is_object() && msg["call_record"]["missed"] == true {
                    let call_id = text(&msg["call_record"]["call_id"]);
                    let nid = if !call_id.is_empty() {
                        format!("missed_call:{call_id}")
                    } else {
                        format!("missed_call:{kind}:{thread}:{dedup_key}")
                    };
                    let title = if !sender_name.is_empty() {
                        sender_name.clone()
                    } else {
                        "Cuộc gọi nhỡ".to_owned()
                    };
                    let body = {
                        let ct = text(&msg["call_record"]["text"]);
                        if ct.is_empty() {
                            "Cuộc gọi nhỡ".to_owned()
                        } else {
                            ct
                        }
                    };
                    notifs.push((
                        nid,
                        "missed_call",
                        title,
                        body,
                        kind.clone(),
                        thread.clone(),
                        msg_id.clone(),
                        ts,
                    ));
                }
                if is_friend_request_message(&msg) {
                    let title = if !sender_name.is_empty() {
                        sender_name.clone()
                    } else {
                        "Lời mời kết bạn".to_owned()
                    };
                    let body = if preview.is_empty() {
                        "Đã gửi lời mời kết bạn".to_owned()
                    } else {
                        preview.clone()
                    };
                    notifs.push((
                        format!("friend_request:{kind}:{thread}:{dedup_key}"),
                        "friend_request",
                        title,
                        body,
                        kind.clone(),
                        thread.clone(),
                        msg_id.clone(),
                        ts,
                    ));
                }
                if !notifs.is_empty() {
                    let store = self.store.clone();
                    let _ = tokio::task::spawn_blocking(move || {
                        for (id, nkind, title, body, ttype, tid, mid, ts) in notifs {
                            let _ = store.record_notification(
                                &id, nkind, &title, &body, &ttype, &tid, &mid, ts,
                            );
                        }
                    })
                    .await;
                }
            }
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
                // Tin tới HA MUỘN (Ralo offline rồi kéo hàng chờ về, hoặc bộ nhận vừa nối lại): HA tự quyết theo từng automation —
                // việc cần ngay đặt điều kiện tre_giay < N, việc cần cả tin muộn thì bỏ qua (chủ máy 29/11).
                let tre = msg["time"].as_f64().filter(|t| t.is_finite() && *t > 0.0)
                    .map(|t| if t > 1e12 { t / 1000.0 } else { t })
                    .map(|t| (auth::now() - t).max(0.0).round() as u64).unwrap_or(0);
                payload["tre_giay"]=json!(tre);
                payload["tu_hang_cho"]=json!(via=="phone_sync_lp");
                self.hooks.enqueue("message",payload);
                if let Some(tx) = self.autoreply_tx.lock().unwrap().clone() {
                    let _ = tx.try_send(crate::ai::autoreply::IncomingMessage {
                        account_id: self.own.clone(),
                        thread_type: kind.clone(),
                        thread_id: thread.clone(),
                        sender_id: text(&msg["sender_id"]),
                        sender_name: text(&msg["sender_name"]),
                        message_id: text(&msg["id"]),
                        kind: text(&msg["kind"]),
                        text: text(&msg["text"]),
                        is_self: false,
                        is_stranger: stranger,
                        contact_status: contact_status.to_owned(),
                        is_bot: msg["is_bot"] == true || contact_status == "bot",
                        is_oa: msg["is_oa"] == true || contact_status == "oa",
                        tre_giay: tre,
                        tu_hang_cho: via == "phone_sync_lp",
                    });
                }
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
                    control_events += 1;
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
            if self.control_event("group_event",&event,json!({"event":"group_event","type":format!("group_event.{act}"),"thread_id":group,"group_event":event})) {
                control_events += 1;
            }
            let self_membership = self_group_membership(&act, &inner, &self.own);
            match self_membership {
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
            if self_membership != Some("left")
                && let Some(mapped_mt) = group_control_act_to_msg_type(&act)
            {
                let extract_pos_ts = |v: &Value| -> Option<i64> {
                    for k in ["ts", "time", "createTime", "updateTime", "actTime"] {
                        if let Some(n) = v
                            .get(k)
                            .and_then(|x| {
                                x.as_i64()
                                    .or_else(|| x.as_u64().and_then(|u| i64::try_from(u).ok()))
                                    .or_else(|| {
                                        x.as_f64()
                                            .filter(|f| f.is_finite() && *f > 0.0_f64)
                                            .map(|f| f as i64)
                                    })
                                    .or_else(|| {
                                        x.as_str().and_then(|s| s.trim().parse::<i64>().ok())
                                    })
                            })
                            .filter(|&n| n > 0_i64)
                        {
                            return Some(n);
                        }
                    }
                    None
                };
                let first_nonzero = |v: &Value, keys: &[&str]| -> String {
                    keys.iter()
                        .map(|k| text(&v[k]))
                        .find(|s| !s.is_empty() && s != "0")
                        .unwrap_or_default()
                };
                let ev_ts = extract_pos_ts(&inner).or_else(|| extract_pos_ts(&content));
                let explicit_mid = {
                    let m =
                        first_nonzero(&inner, &["msgId", "msgID", "globalMsgId", "cliMsgId"]);
                    if m.is_empty() {
                        first_nonzero(&content, &["msgId", "msgID", "globalMsgId", "cliMsgId"])
                    } else {
                        m
                    }
                };
                let ev_actor = {
                    let a = first_nonzero(&inner, &["sourceId", "actorId", "uidFrom"]);
                    if a.is_empty() {
                        first_nonzero(&content, &["sourceId", "actorId", "uidFrom"])
                    } else {
                        a
                    }
                };
                let has_event_signal =
                    ev_ts.is_some() || !explicit_mid.is_empty() || !ev_actor.is_empty();
                if has_event_signal {
                    let mut merged_content = if inner.is_object() {
                        inner.clone()
                    } else {
                        json!({})
                    };
                    if let Some(dst) = merged_content.as_object_mut()
                        && let Some(src) = content.as_object()
                    {
                        for (k, v) in src {
                            if k != "data" && !v.is_null() && !dst.contains_key(k) {
                                dst.insert(k.clone(), v.clone());
                            }
                        }
                    }
                    let mut raw_ev = json!({
                        "msgType": mapped_mt,
                        "idTo": group,
                        "uidFrom": ev_actor,
                        "ts": ev_ts.unwrap_or_else(|| (batch_now * 1000.0_f64) as i64),
                        "content": merged_content,
                    });
                    if !explicit_mid.is_empty() {
                        raw_ev["msgId"] = json!(explicit_mid);
                    }
                    let explicit_cid = {
                        let c = first_nonzero(&inner, &["cliMsgId", "cliMsgID"]);
                        if c.is_empty() {
                            first_nonzero(&content, &["cliMsgId", "cliMsgID"])
                        } else {
                            c
                        }
                    };
                    if !explicit_cid.is_empty() {
                        raw_ev["cliMsgId"] = json!(explicit_cid);
                    }
                    let explicit_gmid = {
                        let g = first_nonzero(&inner, &["globalMsgId"]);
                        if g.is_empty() {
                            first_nonzero(&content, &["globalMsgId"])
                        } else {
                            g
                        }
                    };
                    if !explicit_gmid.is_empty() {
                        raw_ev["globalMsgId"] = json!(explicit_gmid);
                    }
                    let ev_dname = {
                        let d = first_text(
                            &inner,
                            &["sourceName", "actorName", "senderName", "dName"],
                        );
                        if d.is_empty() {
                            first_text(
                                &content,
                                &["sourceName", "actorName", "senderName", "dName"],
                            )
                        } else {
                            d
                        }
                    };
                    if !ev_dname.is_empty() {
                        raw_ev["dName"] = json!(ev_dname);
                    }
                    if let Some(mut sys_msg) =
                        messages_inner(&json!({ "groupMsgs": [raw_ev] }), &self.own, false)
                            .into_iter()
                            .next()
                    {
                        self.enrich_sender_name(&mut sys_msg, book.as_deref());
                        let sem_msg_keys =
                            group_system_semantic_keys("grp_msg_sem", &group, mapped_mt, &sys_msg);
                        let sem_ctrl_keys =
                            group_system_semantic_keys("grp_ctrl_sem", &group, mapped_mt, &sys_msg);
                        let mut is_dup = sem_msg_keys.iter().any(|k| self.known(k))
                            || sem_ctrl_keys.iter().any(|k| self.known(k));
                        if !is_dup && !explicit_mid.is_empty() {
                            let store = self.store.clone();
                            let g = group.clone();
                            let mid = explicit_mid.clone();
                            is_dup = tokio::task::spawn_blocking(move || {
                                store.has_message_id("group", &g, &mid)
                            })
                            .await
                            .ok()
                            .and_then(Result::ok)
                            .unwrap_or(false);
                        }
                        if !is_dup {
                            if text(&sys_msg["id"]).is_empty() {
                                let mut targets: Vec<String> = sys_msg["system_event"]["target_ids"]
                                    .as_array()
                                    .into_iter()
                                    .flatten()
                                    .map(text)
                                    .filter(|s| !s.is_empty())
                                    .collect();
                                targets.sort();
                                targets.dedup();
                                let syn_id = format!(
                                    "grp_ev_{}",
                                    auth::digest(&format!(
                                        "{group}|{mapped_mt}|{}|{}|{}|{}",
                                        text(&sys_msg["time"]),
                                        text(&sys_msg["system_event"]["actor_id"]),
                                        targets.join(","),
                                        text(&sys_msg["text"]),
                                    ))
                                );
                                sys_msg["id"] = json!(syn_id);
                                sys_msg["raw"]["msgId"] = json!(syn_id);
                            }
                            let store = self.store.clone();
                            let g = group.clone();
                            let m = sys_msg.clone();
                            let outcome = match tokio::task::spawn_blocking(move || {
                                store.record_with_outcome("group", &g, &m)
                            })
                            .await
                            {
                                Ok(Ok(o)) => o,
                                Ok(Err(store::Error::TooLarge)) => continue,
                                Ok(Err(e)) => return Err(e),
                                Err(_) => return Err(store::Error::Database),
                            };
                            for k in sem_ctrl_keys {
                                self.remember(k);
                            }
                            let fresh = via != "ws"
                                && !ws_message_keys(&sys_msg, "group", &group)
                                    .iter()
                                    .any(|key| {
                                        self.pending_ws_events.lock().unwrap().contains_key(key)
                                            || self.known(key)
                                    });
                            match outcome {
                                crate::store::RecordOutcome::Duplicate => {}
                                crate::store::RecordOutcome::Enriched(merged) => {
                                    enriched_count += 1;
                                    fresh_enrichments += fresh as usize;
                                    self.apply_conversation_ttl_event(
                                        "group",
                                        &group,
                                        &merged,
                                        Some(&sys_msg),
                                    )
                                    .await;
                                    let contact_status = self.contact_status("group", &group);
                                    let stranger = contact_status == "stranger";
                                    self.events.publish_for(
                                        &self.own,
                                        json!({
                                            "type": "message",
                                            "thread_type": "group",
                                            "thread_id": group,
                                            "msg": merged,
                                            "stranger": stranger,
                                            "contact_status": contact_status,
                                            "received_at": auth::now(),
                                        }),
                                    );
                                }
                                crate::store::RecordOutcome::Inserted => {
                                    count += 1;
                                    message_events += fresh as usize;
                                    if fresh && first_delay_ms.is_none() {
                                        first_delay_ms = message_delay_ms(&sys_msg, batch_now);
                                    }
                                    self.apply_conversation_ttl_event(
                                        "group",
                                        &group,
                                        &sys_msg,
                                        None,
                                    )
                                    .await;
                                    let contact_status = self.contact_status("group", &group);
                                    let stranger = contact_status == "stranger";
                                    self.events.publish_for(
                                        &self.own,
                                        json!({
                                            "type": "message",
                                            "thread_type": "group",
                                            "thread_id": group,
                                            "msg": sys_msg,
                                            "stranger": stranger,
                                            "contact_status": contact_status,
                                            "received_at": auth::now(),
                                        }),
                                    );
                                }
                            }
                        }
                    }
                }
            }
        }
        let read_stats =
            self.apply_read_markers_locked(self_seen_events(&data, &self.own), true).await?;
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
            if self.control_event_keyed(
                "reaction",
                (!rec.event_id.is_empty()).then_some(rec.event_id.as_str()),
                &event,
                payload,
            ) {
                control_events += 1;
            }
        }
        Ok(BatchStats {
            messages: count,
            enriched: enriched_count,
            read_markers: read_stats.found,
            read_decreased: read_stats.decreased,
            message_changes,
            message_events,
            fresh_enrichments,
            fresh_read_markers: read_stats.fresh,
            fresh_read_decreases: read_stats.fresh_decreases,
            call_events: call_report.fresh_events,
            control_events,
            reactions_extracted: extracted.len(),
            first_call_id: call_report.first_call_id,
            first_delay_ms,
        })
    }
    fn control_event(&self, kind: &str, event: &Value, payload: Value) -> bool {
        self.control_event_keyed(kind, None, event, payload)
    }
    fn control_event_keyed(&self, kind: &str, event_key: Option<&str>, event: &Value, mut payload: Value) -> bool {
        let key = match event_key.filter(|k| !k.is_empty()) {
            Some(id) => format!("{kind}:{id}:{}", auth::digest(&event.to_string())),
            None => format!("{kind}:{}", auth::digest(&event.to_string())),
        };
        if self.known(&key) { return false; }
        self.remember(key);
        payload["account_id"] = json!(self.own);
        payload["account"] = json!(self.own);
        payload["sent_at"] = json!(auth::now() as u64);
        self.events.publish_for(&self.own, json!({"type": kind, "data": event}));
        self.hooks.enqueue(kind, payload);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn unknown_log_dedup_is_capped_and_drops_oldest() {
        let mut dedup = UnknownLogDedup::default();
        for n in 0_usize..50_usize {
            assert!(dedup.first_time(("chat.x".to_owned(), format!("id-{n}")), 8));
            assert!(dedup.set.len() <= 8 && dedup.order.len() <= 8);
        }
        assert_eq!(dedup.set.len(), 8);
        assert!(!dedup.first_time(("chat.x".to_owned(), "id-49".to_owned()), 8), "khoá mới nhất vẫn còn");
        assert!(dedup.first_time(("chat.x".to_owned(), "id-0".to_owned()), 8), "khoá cũ nhất đã bị bỏ");
    }

    #[test]
    fn theme_background_tasks_are_capped() {
        // Không chiếm giấy phép (tránh làm test khác dùng chung static bị bỏ chủ đề): chỉ kiểm trần.
        assert!(THEME_SLOTS.available_permits() <= THEME_TASKS_MAX);
        assert_eq!(THEME_TASKS_MAX, 4);
    }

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
    fn messages_extracts_mention_info_json_string_and_ignores_empty() {
        let mention_info = json!([{"uid":"u1","pos":0,"len":5,"type":0}]).to_string();
        let override_mentions = json!([{"uid":"u2","pos":0,"len":4,"type":0}]);
        let data = json!({"groupMsgs":[
            {"uidFrom":"fake-peer","idTo":"fake-group","msgId":"mi-1","content":{"msg":"@User hi"},
                "mentionInfo": mention_info},
            {"uidFrom":"fake-peer","idTo":"fake-group","msgId":"mi-2","content":{"msg":"empty"},
                "mentionInfo": "[]"},
            {"uidFrom":"fake-peer","idTo":"fake-group","msgId":"mi-3","content":{"msg":"bad json"},
                "mentionInfo": "{invalid"},
            {"uidFrom":"fake-peer","idTo":"fake-group","msgId":"mi-4","content":{"msg":"@Override hi"},
                "mentions": override_mentions,
                "mentionInfo": json!([{"uid":"u1","pos":0,"len":5,"type":0}]).to_string()}
        ]});
        let msgs = messages(&data, "fake-own");
        assert_eq!(msgs.len(), 4);
        assert_eq!(msgs[0]["mentions"], json!([{"uid":"u1","pos":0,"len":5,"type":0}]));
        assert_eq!(msgs[1]["mentions"], Value::Null);
        assert_eq!(msgs[2]["mentions"], Value::Null);
        assert_eq!(msgs[3]["mentions"], override_mentions);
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

    #[tokio::test]
    async fn ordinary_stranger_message_does_not_create_friend_request() {
        let root = crate::test_support::Fixture::new();
        let store = Arc::new(Store::open(&root.0, "fake-own").unwrap());
        let ingress = Ingress::new(store.clone(), Arc::new(EventHub::default()),
            Webhooks::open(&root.0, &json!({})), "fake-own".into());
        *ingress.friends.lock().unwrap() = Some(Default::default());
        assert_eq!(ingress.contact_status("user", "unknown-peer"), "stranger");
        assert_eq!(ingress.handle(json!({"msgs":[{"msgId":"stranger-normal",
            "uidFrom":"unknown-peer","idTo":"fake-own","msgType":"webchat",
            "content":"Xin chào","ts":1700000001000_i64}]})).await.unwrap(), 1);
        assert_eq!(store.list_notifications(Some("friend_request"), false, 50).unwrap().0.len(), 0);
        assert_eq!(ingress.handle(json!({"msgs":[{"msgId":"actual-request",
            "uidFrom":"unknown-peer","idTo":"fake-own","msgType":"chat.friend.req",
            "content":"Kết bạn nhé","ts":1700000002000_i64}]})).await.unwrap(), 1);
        assert_eq!(store.list_notifications(Some("friend_request"), false, 50).unwrap().0.len(), 1);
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
    async fn message_webhook_carries_delay_and_backlog_flag_for_ha() {
        // 29/11: tin tới HA muộn (Ralo offline rồi kéo hàng chờ) — HA cần tre_giay + tu_hang_cho để từng automation tự quyết.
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
        let hooks = Webhooks::open(&root.0, &json!({"message_webhook_url": format!("http://{}/hook", sink.addr)}));
        let ingress = Ingress::new(store, Arc::new(EventHub::default()), hooks, "fake-own".into());
        let now = auth::now() as i64;
        ingress.handle_from(json!({"msgs":[{"msgId":"live","uidFrom":"p","idTo":"fake-own","content":"moi","ts":now*1000}]}), "ws").await.unwrap();
        ingress.handle_from(json!({"msgs":[{"msgId":"cu","uidFrom":"p","idTo":"fake-own","content":"luc offline","ts":(now-7200)*1000}]}), "phone_sync_lp").await.unwrap();
        tokio::time::timeout(Duration::from_secs(3), async {
            while received.lock().unwrap().len() < 2 { tokio::time::sleep(Duration::from_millis(10)).await; }
        }).await.unwrap();
        let p = received.lock().unwrap();
        let live = p.iter().find(|x| x["message_id"] == "live").unwrap();
        let cu = p.iter().find(|x| x["message_id"] == "cu").unwrap();
        assert!(live["tre_giay"].as_u64().unwrap() < 60, "{live}");
        assert_eq!(live["tu_hang_cho"], false);
        assert!(cu["tre_giay"].as_u64().unwrap() >= 7100, "{cu}");
        assert_eq!(cu["tu_hang_cho"], true);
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
                {"idTo": "7500000000000006113", "isGroup": 1, "lastMsgId": "8536001214894", "ts": "1795768504000", "type": 0},
                {"idTo": "fake-peer-1", "isGroup": 0, "lastMsgId": "8536001214900", "ts": 1795768505000_u64, "type": 0}
            ],
            "delivereds": [], "eesession": [], "groupMsgs": [], "groupSeens": [], "more": 0, "msgs": [], "pageMsgs": [], "seens": []
        });
        let ev = self_seen_events(&data, "fake-own");
        assert!(ev.contains(&("group".into(), "7500000000000006113".into(), Some(1795768504000.0), Some("8536001214894".into()))), "{ev:?}");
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
                    {"idTo": "g7500000000000006113", "isGroup": 1, "lastMsgId": "mg1", "ts": 1700000003000_i64, "type": 0}
                ]
            }
        });
        let ev = self_seen_events(&data, "fake-own");
        assert_eq!(ev.len(), 3, "{ev:?}");
        assert!(ev.contains(&("user".into(), "peer-1".into(), Some(1700000001000.0), Some("m1".into()))), "{ev:?}");
        // lastMsgId="0" luôn bỏ, kể cả có ts — theo ctdozlite unread.rs::merge_read_points (và test phone_sync peer-v2)
        assert!(!ev.iter().any(|e| e.1 == "zero-with-ts" || e.1 == "zero-1"), "{ev:?}");
        assert!(ev.contains(&("user".into(), "peer-2".into(), Some(1700000002000.0), Some("m2".into()))), "{ev:?}");
        assert!(ev.contains(&("group".into(), "7500000000000006113".into(), Some(1700000003000.0), Some("mg1".into()))), "{ev:?}");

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
    async fn queued_ws_message_is_known_after_recent_cache_expires() {
        let root = crate::test_support::Fixture::new();
        let store = Arc::new(Store::open(&root.0, "fake-own").unwrap());
        let hooks = Webhooks::open(&root.0, &json!({}));
        let ingress = Ingress::new(store, Arc::new(EventHub::default()), hooks, "fake-own".into());
        let batch = json!({"msgs": [{
            "msgId": "queued", "uidFrom": "peer-1", "idTo": "fake-own",
            "content": "still queued", "ts": 1700000001000_i64
        }]});
        let pending = ingress.handle_ws_at(&batch, auth::now());
        for at in ingress.seen.lock().unwrap().values_mut() {
            *at = Instant::now() - Duration::from_secs(121);
        }

        let stats = ingress.handle_from_with_stats(batch.clone(), "msg_poll").await.unwrap();
        assert_eq!(stats.messages, 1);
        assert!(!stats.has_any_activity());
        assert_eq!(ingress.handle_queued_ws(batch).await.unwrap().messages, 0);
        drop(pending);
    }

    #[tokio::test]
    async fn queued_ws_client_alias_survives_cache_expiry_until_frame_is_dropped() {
        let root = crate::test_support::Fixture::new();
        let store = Arc::new(Store::open(&root.0, "fake-own").unwrap());
        let hooks = Webhooks::open(&root.0, &json!({}));
        let ingress = Ingress::new(store, Arc::new(EventHub::default()), hooks, "fake-own".into());
        let ws_batch = json!({"msgs": [{
            "cliMsgId": "queued-client", "uidFrom": "peer-1", "idTo": "fake-own",
            "content": "still queued", "ts": 1700000001000_i64
        }]});
        let pending = ingress.handle_ws_at(&ws_batch, auth::now()).unwrap();
        for at in ingress.seen.lock().unwrap().values_mut() {
            *at = Instant::now() - Duration::from_secs(121);
        }
        let mut poll_batch = ws_batch.clone();
        poll_batch["msgs"][0]["msgId"] = json!("queued-global");

        let stats = ingress.handle_from_with_stats(poll_batch, "msg_poll").await.unwrap();
        assert_eq!(stats.messages, 1);
        assert!(!stats.has_any_activity());
        assert_eq!(ingress.store.history("user", "peer-1", 10, 0, None).unwrap().0.len(), 1);
        assert!(!ingress.pending_ws_events.lock().unwrap().is_empty());
        assert_eq!(ingress.handle_queued_ws(ws_batch).await.unwrap().messages, 0);
        let rows = ingress.store.history("user", "peer-1", 10, 0, None).unwrap().0;
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0]["id"], "queued-global");
        drop(pending);
        assert!(ingress.pending_ws_events.lock().unwrap().is_empty());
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
                {"msgId": "g1", "uidFrom": "peer-1", "idTo": "7500000000000006113", "content": "ga", "ts": 1700000004000_i64},
                {"msgId": "g2", "uidFrom": "peer-2", "idTo": "7500000000000006113", "content": "gb", "ts": 1700000005000_i64}
            ]
        })).await.unwrap();
        for _ in 0..4 {
            assert_eq!(sub.next().await["type"], "message");
        }

        let unread_of = |tid: &str| {
            store.threads().unwrap().into_iter().find(|t| t["thread_id"] == tid).unwrap()["unread"].as_u64().unwrap()
        };
        assert_eq!((unread_of("peer-1"), unread_of("7500000000000006113")), (2, 2));

        let batch = json!({
            "_ws_cmd": 524,
            "clearUnreads": [
                {"idTo": "peer-1", "isGroup": 0, "lastMsgId": "u2", "ts": 1700000002000_i64, "type": 0},
                {"idTo": "g7500000000000006113", "isGroup": 1, "lastMsgId": "g2", "ts": 1700000005000_i64, "type": 0}
            ],
            "msgs": [
                {"msgId": "u-new", "uidFrom": "peer-1", "idTo": "fake-own", "content": "ignored", "ts": 1700000009000_i64}
            ],
            "groupMsgs": [
                {"msgId": "g-new", "uidFrom": "peer-1", "idTo": "7500000000000006113", "content": "ignored-g", "ts": 1700000009000_i64}
            ]
        });

        let res = ingress.apply_self_seen_only(&batch).await.unwrap();
        assert_eq!(res, (2, 2));
        assert_eq!((unread_of("peer-1"), unread_of("7500000000000006113")), (0, 0));

        let ev1 = sub.next().await;
        let ev2 = sub.next().await;
        assert_eq!(ev1["type"], "mark_seen");
        assert_eq!(ev2["type"], "mark_seen");
        let pairs = [
            (ev1["thread_type"].as_str(), ev1["thread_id"].as_str(), ev1["unread"].as_u64()),
            (ev2["thread_type"].as_str(), ev2["thread_id"].as_str(), ev2["unread"].as_u64()),
        ];
        assert!(pairs.contains(&(Some("user"), Some("peer-1"), Some(0))), "{pairs:?}");
        assert!(pairs.contains(&(Some("group"), Some("7500000000000006113"), Some(0))), "{pairs:?}");
        assert!(tokio::time::timeout(Duration::from_millis(40), sub.next()).await.is_err());

        assert_eq!(store.history("user", "peer-1", 10, 0, None).unwrap().0.len(), 2);
        assert_eq!(store.history("group", "7500000000000006113", 10, 0, None).unwrap().0.len(), 2);
    }

    #[tokio::test]
    async fn apply_self_seen_only_retries_unknown_msg_id_after_message_arrives() {
        let root = crate::test_support::Fixture::new();
        let store = Arc::new(Store::open(&root.0, "fake-own").unwrap());
        let hub = Arc::new(EventHub::default());
        let hooks = Webhooks::open(&root.0, &json!({}));
        let ingress = Ingress::new(store.clone(), hub, hooks, "fake-own".into());

        let payload = json!({
            "clearUnreads": [{"idTo": "peer-late", "isGroup": 0, "lastMsgId": "m-late", "type": 0}]
        });
        assert_eq!(ingress.apply_self_seen_only(&payload).await.unwrap(), (1, 0));

        ingress.handle(json!({
            "msgs": [{"msgId": "m-late", "uidFrom": "peer-late", "idTo": "fake-own", "content": "late", "ts": 1700000001000_i64}]
        })).await.unwrap();
        let unread_of = |tid: &str| {
            store.threads().unwrap().into_iter().find(|t| t["thread_id"] == tid).unwrap()["unread"].as_u64().unwrap()
        };
        assert_eq!(unread_of("peer-late"), 1);

        assert_eq!(ingress.apply_self_seen_only(&payload).await.unwrap(), (1, 1));
        assert_eq!(unread_of("peer-late"), 0);
    }

    #[tokio::test]
    async fn apply_last_msgs_read_state_clears_from_status_map_and_self_last_msg_without_rewinding_or_storing() {
        let root = crate::test_support::Fixture::new();
        let store = Arc::new(Store::open(&root.0, "fake-own").unwrap());
        let hub = Arc::new(EventHub::default());
        let hooks = Webhooks::open(&root.0, &json!({}));
        let ingress = Ingress::new(store.clone(), hub.clone(), hooks, "fake-own".into());

        ingress.handle(json!({
            "msgs": [
                {"msgId": "p1-1", "uidFrom": "peer-1", "idTo": "fake-own", "content": "a", "ts": 1700000001000_i64},
                {"msgId": "p1-2", "uidFrom": "peer-1", "idTo": "fake-own", "content": "b", "ts": 1700000002000_i64},
                {"msgId": "ps-1", "uidFrom": "peer-self", "idTo": "fake-own", "content": "s", "ts": 1700000005000_i64},
                {"msgId": "k1", "uidFrom": "peer-keep", "idTo": "fake-own", "content": "k1", "ts": 1700000010000_i64},
                {"msgId": "k2", "uidFrom": "peer-keep", "idTo": "fake-own", "content": "k2", "ts": 1700000050000_i64}
            ]
        })).await.unwrap();
        assert_eq!(store.mark_read_up_to("user", "peer-keep", Some(1700000030.0), None).unwrap(), (true, 1));

        let unread_of = |tid: &str| {
            store.threads().unwrap().into_iter().find(|t| t["thread_id"] == tid).unwrap()["unread"].as_u64().unwrap()
        };
        assert_eq!((unread_of("peer-1"), unread_of("peer-self"), unread_of("peer-keep")), (2, 1, 1));

        let sub = hub.subscribe(None).unwrap();
        let res = ingress.apply_last_msgs_read_state(&json!({
            "statusMap": {
                "clearUnreads": [
                    {"idTo": "peer-1", "isGroup": 0, "ts": 1700000002000_i64, "type": 0},
                    {"idTo": "peer-keep", "isGroup": 0, "ts": 1700000010000_i64, "lastMsgId": "k1", "type": 0},
                    {"idTo": "peer-peer-only", "isGroup": 0, "lastMsgId": "0", "type": 0}
                ]
            },
            "msgs": [
                {"msgId": "ps-self", "uidFrom": "fake-own", "idTo": "peer-self", "content": "reply", "ts": 1700000009000_i64},
                {"msgId": "k-new", "uidFrom": "peer-keep", "idTo": "fake-own", "content": "new", "ts": 1700000090000_i64}
            ]
        })).await.unwrap();
        assert_eq!(res, (3, 2));
        assert_eq!((unread_of("peer-1"), unread_of("peer-self"), unread_of("peer-keep")), (0, 0, 1));
        assert_eq!(store.history("user", "peer-self", 10, 0, None).unwrap().0.len(), 1);
        assert_eq!(store.history("user", "peer-keep", 10, 0, None).unwrap().0.len(), 2);

        let ev1 = sub.next().await;
        let ev2 = sub.next().await;
        assert_eq!(ev1["type"], "mark_seen");
        assert_eq!(ev2["type"], "mark_seen");
        let pairs = [
            (ev1["thread_type"].as_str(), ev1["thread_id"].as_str(), ev1["unread"].as_u64()),
            (ev2["thread_type"].as_str(), ev2["thread_id"].as_str(), ev2["unread"].as_u64()),
        ];
        assert!(pairs.contains(&(Some("user"), Some("peer-1"), Some(0))), "{pairs:?}");
        assert!(pairs.contains(&(Some("user"), Some("peer-self"), Some(0))), "{pairs:?}");
        assert!(tokio::time::timeout(Duration::from_millis(40), sub.next()).await.is_err());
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
                {"groupId": "g7500000000000006113", "uidFrom": "peer-2", "msgId": "m-grp", "icon": "haha"}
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
        assert_eq!(events[2]["data"]["thread_id"], "7500000000000006113");
        assert_eq!(events[2]["data"]["thread_type"], 1);

        assert_eq!(
            ingress.reactions.for_thread("user", "peer-1"),
            json!({"m-in": {"peer-1": "heart"}, "m-self": {"fake-own": "like"}})
        );
        assert_eq!(
            ingress.reactions.for_thread("group", "7500000000000006113"),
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
                    "idTo": "7500000000000006113",
                    "content": {"rType": 3, "rMsg": [{"gMsgID": "998877"}]}
                }
            ]
        });
        let r_only = extract_reactions(&data_rtype_only, "fake-own");
        assert_eq!(r_only.len(), 1);
        assert_eq!((r_only[0].kind, r_only[0].thread.as_str(), r_only[0].msg_id.as_str(), r_only[0].icon.as_str()),
            ("group", "7500000000000006113", "998877", "/-strong"));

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

        let type7_sprite = sticker_info("chat.sticker", &json!({
            "id": 1111,
            "catId": 50,
            "type": 7,
            "ext": 0,
            "totalFrames": 0,
            "stickerWebpUrl": "https://api.zaloapp.com/api/emoticon/sticker/webpc?eid=1111&size=130",
            "stickerSpriteUrl": "https://zalo-api.zadn.vn/api/emoticon/sprite?eid=1111&size=130"
        })).unwrap();
        assert_eq!(
            type7_sprite["url"],
            "https://zalo-api.zadn.vn/api/emoticon/sprite?eid=1111&size=130"
        );

        let type7_ext2_query = sticker_info("chat.sticker", &json!({
            "id": 34838,
            "catId": 11190,
            "type": 7,
            "ext": 0,
            "totalFrames": 0,
            "stickerWebpUrl": "https://api.zaloapp.com/api/emoticon/sticker/webpc?eid=34838&size=130",
            "stickerSpriteUrl": "https://zalo-api.zadn.vn/api/emoticon/sprite?eid=34838&size=130&ext=2"
        })).unwrap();
        assert_eq!(
            type7_ext2_query["url"],
            "https://zalo-api.zadn.vn/api/emoticon/sprite?eid=34838&size=130&ext=2"
        );
    }

    // Soát 29/11 (code-review các thay đổi lúc Claude hết hạn mức): ba lỗi người dùng thấy được của đường nhập lịch sử.
    #[tokio::test]
    async fn server_history_keeps_offline_messages_unread_but_archive_marks_read() {
        let now = auth::now() as i64;
        let unread_of = |store: &Store, tid: &str| -> u64 {
            store.threads().unwrap().iter().find(|t| t["thread_id"] == tid).and_then(|t| t["unread"].as_u64()).unwrap_or(0)
        };
        for (archive, expected) in [(false, 1u64), (true, 0u64)] {
            let root = crate::test_support::Fixture::new();
            let store = Arc::new(Store::open(&root.0, "fake-own").unwrap());
            let ingress = Ingress::new(store.clone(), Arc::new(EventHub::default()), Webhooks::open(&root.0, &json!({})), "fake-own".into());
            // đã có tin (đã đọc) lúc now-7200; offline; bạn gửi thêm lúc now-3600 (cũ hơn 10 phút)
            ingress.handle(json!({"msgs":[{"msgId":"m-old","uidFrom":"peer-x","idTo":"fake-own","content":"cu","ts":(now-7200)*1000}]})).await.unwrap();
            store.mark_read_up_to("user", "peer-x", Some((now - 7200) as f64), None).unwrap();   // đã đọc tới tin cũ (mark_read đặt mốc = BÂY GIỜ)
            let list = json!({"msgs":[
                {"msgId":"m-old","uidFrom":"peer-x","idTo":"fake-own","content":"cu","ts":(now-7200)*1000},
                {"msgId":"m-offline","uidFrom":"peer-x","idTo":"fake-own","content":"luc offline","ts":(now-3600)*1000}]});
            if archive { ingress.ingest_history(list).await.unwrap(); } else { ingress.ingest_server_history(list).await.unwrap(); }
            assert_eq!(unread_of(&store, "peer-x"), expected, "archive={archive}");
        }
    }

    #[tokio::test]
    async fn sync_skips_recall_and_delete_keeps_originals_without_blank_rows() {
        let root = crate::test_support::Fixture::new();
        let store = Arc::new(Store::open(&root.0, "fake-own").unwrap());
        let ingress = Ingress::new(store.clone(), Arc::new(EventHub::default()), Webhooks::open(&root.0, &json!({})), "fake-own".into());
        ingress.handle(json!({"msgs":[
            {"msgId":"m-a","cliMsgId":"c-a","uidFrom":"peer-y","idTo":"fake-own","content":"bi thu hoi","ts":1700000000000i64},
            {"msgId":"m-b","cliMsgId":"c-b","uidFrom":"peer-y","idTo":"fake-own","content":"bi xoa","ts":1700000001000i64}]})).await.unwrap();
        ingress.ingest_server_history(json!({"msgs":[
            {"msgId":"m-undo","uidFrom":"peer-y","idTo":"fake-own","msgType":"chat.undo","content":{"globalMsgId":"m-a"},"ts":1700000002000i64},
            {"msgId":"m-del","uidFrom":"peer-y","idTo":"fake-own","msgType":"chat.delete","content":[{"globalDelMsgId":"m-b","clientDelMsgId":"c-b"}],"ts":1700000003000i64}]})).await.unwrap();
        // đồng bộ chỉ thêm tin mới: hai tin gốc giữ nguyên, không có bong bóng rỗng / dòng «đã thu hồi» lạc
        let (history, _) = store.history("user", "peer-y", 50, 0, None).unwrap();
        assert_eq!(history.len(), 2, "{history:?}");
        assert!(history.iter().all(|m| m["recalled"] != true && !text(&m["text"]).is_empty()), "{history:?}");
        assert!(history.iter().any(|m| m["text"] == "bi thu hoi") && history.iter().any(|m| m["text"] == "bi xoa"));
    }

    #[test]
    fn member_leave_with_own_creator_id_does_not_mark_self_left() {
        let own = "fake-own";
        // người khác rời nhóm do mình tạo: creatorId = mình nhưng sourceId = người rời ⇒ KHÔNG phải mình rời
        assert_eq!(self_group_membership("leave", &json!({"sourceId":"peer-z","creatorId":own}), own), None);
        assert_eq!(self_group_membership("member_leave", &json!({"creatorId":own}), own), None);
        // chính mình rời vẫn nhận đúng
        assert_eq!(self_group_membership("leave", &json!({"sourceId":own,"creatorId":"peer-z"}), own), Some("left"));
    }

    #[tokio::test]
    async fn ingest_history_20k_perf_and_correctness() {
        let root = crate::test_support::Fixture::new();
        let store = Arc::new(Store::open(&root.0, "fake-own").unwrap());
        let hub = Arc::new(EventHub::default());
        let hooks = Webhooks::open(&root.0, &json!({}));
        let ingress = Ingress::new(store.clone(), hub, hooks, "fake-own".into());

        let now = auth::now() as i64;
        let mut raw_msgs = Vec::with_capacity(20_000);
        for t_idx in 0_i64..50_i64 {
            let peer = format!("peer-{t_idx}");
            for j in 0_i64..400_i64 {
                let is_self = match t_idx {
                    0 | 1 => false,
                    2 => j == 399,
                    _ => j % 5 == 0,
                };
                let ts_sec = match t_idx {
                    0 => now - 3_600 - 400 + j,
                    1 => {
                        if j < 395 {
                            now - 3_600 - 400 + j
                        } else {
                            now - 30 + (j - 395)
                        }
                    }
                    2 => {
                        if j < 395 {
                            now - 3_600 - 400 + j
                        } else if j < 399 {
                            now - 60 + (j - 395)
                        } else {
                            now - 10
                        }
                    }
                    _ => {
                        if j < 390 {
                            now - 3_600 - 400 + j
                        } else {
                            now - 120 + (j - 390)
                        }
                    }
                };
                let (uid_from, id_to) = if is_self {
                    ("fake-own", peer.as_str())
                } else {
                    (peer.as_str(), "fake-own")
                };
                let mut item = json!({
                    "msgId": format!("m-{t_idx}-{j}"),
                    "cliMsgId": format!("c-{t_idx}-{j}"),
                    "uidFrom": uid_from,
                    "idTo": id_to,
                    "dName": format!("User {t_idx}"),
                    "content": format!("msg {t_idx}-{j}"),
                    "ts": ts_sec * 1000
                });
                if j == 399 || (t_idx + j) % 20 == 0 {
                    item["ttl"] = json!(86_400_000_i64);
                }
                raw_msgs.push(item);
            }
        }
        let data = json!({ "msgs": raw_msgs });

        let stats = ingress.ingest_history(data.clone()).await.unwrap();
        assert_eq!(stats.added, 20_000);
        assert_eq!(stats.threads.len(), 50);
        assert_eq!(stats.timings.input_rows, 20_000);
        assert_eq!(stats.timings.dups, 0);
        assert_eq!(stats.timings.skipped_too_large, 0);

        let elapsed_secs = stats.timings.total_us.max(1) as f64 / 1_000_000.0;
        let msgs_per_min = (stats.added as f64 / elapsed_secs) * 60.0;
        assert!(
            msgs_per_min >= 10_000.0,
            "expected >= 10_000 msgs/min, got {msgs_per_min:.1} (total_us={})",
            stats.timings.total_us
        );

        let stats_dup = ingress.ingest_history(data).await.unwrap();
        assert_eq!(stats_dup.added, 0);
        assert_eq!(stats_dup.timings.dups, 20_000);
        assert_eq!(stats_dup.timings.input_rows, 20_000);

        let threads = store.threads().unwrap();
        let find_unread = |tid: &str| -> u64 {
            threads
                .iter()
                .find(|t| t["thread_type"] == "user" && t["thread_id"] == tid)
                .and_then(|t| t["unread"].as_u64())
                .expect("thread present")
        };
        assert_eq!(find_unread("peer-0"), 0);
        assert_eq!(find_unread("peer-1"), 5);
        assert_eq!(find_unread("peer-2"), 0);

        let (history0, _) = store.history("user", "peer-0", 5, 0, None).unwrap();
        assert_eq!(history0.last().unwrap()["ttl"], 86_400_000);
    }

    #[test]
    fn photo_with_title_and_description_keeps_both_file_name_and_caption() {
        let data = json!({
            "msgs": [{
                "uidFrom": "fake-peer",
                "idTo": "fake-own",
                "msgId": "ph-cap-1",
                "msgType": "chat.photo",
                "content": {
                    "title": "IMG_2026",
                    "description": "Chuyến đi Đà Lạt",
                    "href": "https://img.example/dalat.jpg",
                    "thumb": "https://img.example/dalat_thumb.jpg",
                    "params": json!({"fileExt": "jpg", "size": 12345}).to_string()
                }
            }]
        });
        let msgs = messages(&data, "fake-own");
        assert_eq!(msgs.len(), 1);
        assert_eq!(msgs[0]["kind"], "photo");
        assert_eq!(msgs[0]["file_name"], "IMG_2026.jpg");
        assert_eq!(msgs[0]["text"], "Chuyến đi Đà Lạt");
        assert_eq!(msgs[0]["file_size"], 12345);
        assert_eq!(msgs[0]["file_ext"], "jpg");
    }

    #[test]
    fn photo_extracts_http_urls_and_rejects_local_paths_setting_local_only() {
        let data = json!({
            "msgs": [
                {
                    "uidFrom": "fake-peer",
                    "idTo": "fake-own",
                    "msgId": "ph-ori-1",
                    "msgType": "chat.photo",
                    "content": {
                        "href": "/storage/emulated/0/a.jpg",
                        "oriUrl": "https://cdn.example/ori.jpg",
                        "thumbUrl": "https://cdn.example/thumb.jpg"
                    }
                },
                {
                    "uidFrom": "fake-peer",
                    "idTo": "fake-own",
                    "msgId": "ph-hd-2",
                    "msgType": "chat.photo",
                    "content": {
                        "href": "file:///sdcard/b.jpg",
                        "params": json!({"hd": "https://cdn.example/hd.jpg", "thumbUrl": "https://cdn.example/hd_t.jpg"}).to_string()
                    }
                },
                {
                    "uidFrom": "fake-peer",
                    "idTo": "fake-own",
                    "msgId": "ph-local-3",
                    "msgType": "chat.photo",
                    "localOnly": true,
                    "content": {
                        "href": "/storage/emulated/0/a.jpg",
                        "thumb": "content://media/external/images/media/9"
                    }
                }
            ]
        });
        let msgs = messages(&data, "fake-own");
        assert_eq!(msgs.len(), 3);
        assert_eq!(msgs[0]["file_url"], "https://cdn.example/ori.jpg");
        assert_eq!(msgs[0]["thumb_url"], "https://cdn.example/thumb.jpg");
        assert!(msgs[0]["local_only"].is_null());

        assert_eq!(msgs[1]["file_url"], "https://cdn.example/hd.jpg");
        assert_eq!(msgs[1]["thumb_url"], "https://cdn.example/hd_t.jpg");
        assert!(msgs[1]["local_only"].is_null());

        assert!(msgs[2]["file_url"].is_null());
        assert!(msgs[2]["thumb_url"].is_null());
        assert_eq!(msgs[2]["local_only"], true);
    }

    #[test]
    fn heal_restores_mentions_from_raw_mentions() {
        let stored = json!({
            "id": "m-ment-1",
            "kind": "text",
            "text": "@Bình xem nè",
            "thread_type": "group",
            "mentions": null,
            "raw": {
                "msgId": "m-ment-1",
                "mentions": [{"uid": "fake-binh", "pos": 0, "len": 5, "type": 0}]
            }
        });
        let healed = heal(&stored, "fake-own");
        assert_eq!(
            healed["mentions"],
            json!([{"uid": "fake-binh", "pos": 0, "len": 5, "type": 0}])
        );

        let mut recalled = stored;
        recalled["recalled"] = json!(true);
        assert!(heal(&recalled, "fake-own")["mentions"].is_null());
    }

    #[tokio::test]
    async fn page_msgs_card_fallback_meta_propagation_and_store_cloud_oa_threads() {
        let data = json!({
            "pageMsgs": [{
                "uidFrom": "oa-99",
                "idTo": "0",
                "msgId": "oa-msg-1",
                "globalMsgId": "9001",
                "dName": "Dich Vu Cong",
                "ts": 1700000100000_i64,
                "content": {"description": "Hoa don thang 11 da san sang"}
            }],
            "msgs": [{
                "uidFrom": "bot-77",
                "idTo": "0",
                "msgId": "bot-msg-1",
                "globalMsgId": "9002",
                "dName": "Zalo Bot",
                "isZaloBot": true,
                "ts": 1700000200000_i64,
                "content": {"subTitle": "Tom tat nhanh"}
            }]
        });
        let parsed = messages(&data, "fake-own");
        assert_eq!(parsed.len(), 2);
        assert_eq!(parsed[0]["text"], "Tom tat nhanh");
        assert_eq!(parsed[0]["is_bot"], true);
        assert_eq!(parsed[0]["is_oa"], true);
        assert_eq!(parsed[0]["account_kind"], "bot");
        assert_eq!(parsed[1]["text"], "Hoa don thang 11 da san sang");
        assert_eq!(parsed[1]["is_oa"], true);
        assert_eq!(parsed[1]["account_kind"], "oa");
        assert_eq!(parsed[1]["verified"], true);

        let root = crate::test_support::Fixture::new();
        let store = Arc::new(Store::open(&root.0, "fake-own").unwrap());
        let hub = Arc::new(EventHub::default());
        let hooks = Webhooks::open(&root.0, &json!({}));
        let book = Arc::new(ContactBook::default());
        store.set_contacts(book.clone());
        let ingress = Ingress::new(store.clone(), hub, hooks, "fake-own".into());
        ingress.set_send2me_id("cloud-42");
        assert_eq!(ingress.send2me_id(), "cloud-42");
        assert_eq!(ingress.contact_status("user", "cloud-42"), "cloud");

        ingress.set_contacts(book.clone());
        assert_eq!(book.send2me_id(), "cloud-42");

        ingress.handle(data).await.unwrap();
        assert_eq!(ingress.contact_status("user", "oa-99"), "oa");
        assert_eq!(ingress.contact_status("user", "bot-77"), "bot");
        assert!(book.is_oa_or_bot("oa-99"));
        assert!(book.is_oa_or_bot("bot-77"));

        ingress.handle(json!({
            "msgs": [
                {"uidFrom": "cloud-42", "idTo": "fake-own", "msgId": "c1", "globalMsgId": "5001", "content": "ghi chu 1", "ts": 1700000300000_i64},
                {"uidFrom": "cloud-42", "idTo": "fake-own", "msgId": "c2", "globalMsgId": "5002", "content": "ghi chu 2", "ts": 1700000400000_i64}
            ]
        })).await.unwrap();

        assert_eq!(store.thread_message_count("user", "cloud-42").unwrap(), 2);
        assert_eq!(store.oldest_global_msg_id("user", "cloud-42").unwrap().as_deref(), Some("5001"));

        let threads = store.threads().unwrap();
        let cloud_row = threads.iter().find(|t| t["thread_id"] == "cloud-42").unwrap();
        assert_eq!(cloud_row["name"], crate::zalo::contacts::MY_DOCUMENTS_NAME);
        assert_eq!(cloud_row["is_cloud"], true);
        assert_eq!(cloud_row["account_kind"], "cloud");
        assert_eq!(cloud_row["unread"], 0);
        assert_eq!(cloud_row["incoming_count"], 0);

        let oa_row = threads.iter().find(|t| t["thread_id"] == "oa-99").unwrap();
        assert_eq!(oa_row["is_oa"], true);
        assert_eq!(oa_row["account_kind"], "oa");

        let bot_row = threads.iter().find(|t| t["thread_id"] == "bot-77").unwrap();
        assert_eq!(bot_row["is_bot"], true);
        assert_eq!(bot_row["account_kind"], "bot");
    }

    #[test]
    fn media_sync_620_e2ee_normalizes_user_and_group_without_leaking_secrets() {
        let payload_user = json!({
            "action": 1,
            "actionType": 2,
            "cliTs": 1795914720000i64,
            "encryptInfo": {"algoVersion": 1, "encryptKey": "secret-enc-key", "keyVersion": 1},
            "mediaInfo": {
                "checksum": "abc123",
                "mediaExtInfo": {"data": "encrypted-blob", "encryptInfo": {"algoVersion": 1}},
                "mediaSize": 204800
            },
            "msgInfo": {
                "cliMsgId": 1795914720001u64,
                "destId": "peer-e2ee-1",
                "destType": 0,
                "glbMsgId": "9000123456",
                "isE2EE": 1,
                "msgType": "chat.photo",
                "srcId": "peer-e2ee-1",
                "ts": 1795914720123i64
            },
            "noiseId": "noise-1",
            "ts": 1795914720200i64
        });
        assert!(carries_media_sync(&payload_user));
        assert!(carries_actionable_media_sync(&payload_user));

        let msgs = messages(&payload_user, "own-1");
        assert_eq!(msgs.len(), 1);
        let m = &msgs[0];
        assert_eq!(m["kind"], "photo");
        assert_eq!(m["e2ee"], true);
        assert!(m["local_only"].is_null());
        assert_eq!(m["text"], E2EE_PHOTO_TEXT);
        assert_eq!(m["global_msg_id"], "9000123456");
        assert_eq!(m["client_id"], "1795914720001");
        assert_eq!(m["file_size"], 204800);
        assert_eq!(m["file_checksum"], "abc123");
        assert_eq!(m["thread_type"], "user");
        assert_eq!(m["thread_id"], "peer-e2ee-1");
        assert_eq!(m["time"], 1795914720);
        assert!(m["raw"].get("encryptKey").is_none());
        assert!(m["raw"].get("encryptInfo").is_none());
        assert!(m["raw"].get("mediaExtInfo").is_none());
        assert!(m["raw"].get("noiseId").is_none());
        let raw_s = m["raw"].to_string();
        assert!(!raw_s.contains("secret-enc-key"));
        assert!(!raw_s.contains("mediaExtInfo"));
        assert!(!raw_s.contains("noise-1"));

        let mut payload_group = payload_user.clone();
        payload_group["msgInfo"]["destType"] = json!(1);
        payload_group["msgInfo"]["destId"] = json!("g777888999");
        let grp_msgs = messages(&payload_group, "own-1");
        assert_eq!(grp_msgs.len(), 1);
        assert_eq!(grp_msgs[0]["kind"], "photo");
        assert_eq!(grp_msgs[0]["e2ee"], true);
        assert!(grp_msgs[0]["local_only"].is_null());
        assert_eq!(grp_msgs[0]["text"], E2EE_PHOTO_TEXT);
        assert_eq!(grp_msgs[0]["global_msg_id"], "9000123456");
        assert_eq!(grp_msgs[0]["client_id"], "1795914720001");
        assert_eq!(grp_msgs[0]["file_size"], 204800);
        assert_eq!(grp_msgs[0]["file_checksum"], "abc123");
        assert_eq!(grp_msgs[0]["thread_type"], "group");
        assert_eq!(grp_msgs[0]["thread_id"], "777888999");
    }

    #[test]
    fn media_sync_620_non_e2ee_without_urls_is_ignored_and_with_urls_extracts() {
        let non_e2ee_empty = json!({
            "action": 1,
            "mediaInfo": {
                "mediaExtInfo": {"data": "encrypted-blob"},
                "mediaSize": 1024
            },
            "msgInfo": {
                "cliMsgId": 1795914720010u64,
                "destId": "peer-plain-1",
                "destType": 0,
                "glbMsgId": "9000123499",
                "isE2EE": 0,
                "msgType": "chat.photo",
                "srcId": "peer-plain-1",
                "ts": 1795914720500i64
            }
        });
        assert!(carries_media_sync(&non_e2ee_empty));
        assert!(!carries_actionable_media_sync(&non_e2ee_empty));
        assert!(messages(&non_e2ee_empty, "own-1").is_empty());

        let non_e2ee_with_urls = json!({
            "action": 1,
            "mediaInfo": {
                "mediaExtInfo": {
                    "data": {
                        "oriUrl": "https://cdn.example/p.jpg",
                        "thumb": "https://cdn.example/t.jpg"
                    }
                },
                "mediaSize": 4096
            },
            "msgInfo": {
                "cliMsgId": 1795914720011u64,
                "destId": "peer-plain-2",
                "destType": 0,
                "glbMsgId": "9000123500",
                "isE2EE": 0,
                "msgType": "chat.photo",
                "srcId": "peer-plain-2",
                "ts": 1795914720600i64
            }
        });
        assert!(carries_actionable_media_sync(&non_e2ee_with_urls));
        let msgs = messages(&non_e2ee_with_urls, "own-1");
        assert_eq!(msgs.len(), 1);
        assert_eq!(msgs[0]["kind"], "photo");
        assert_eq!(msgs[0]["file_url"], "https://cdn.example/p.jpg");
        assert_eq!(msgs[0]["thumb_url"], "https://cdn.example/t.jpg");
        assert!(msgs[0]["e2ee"].is_null());
    }

    #[test]
    fn regular_msgs_e2ee_photo_without_url_gets_e2ee_flag_and_text() {
        let data = json!({
            "msgs": [{
                "uidFrom": "peer-e2ee-2",
                "idTo": "own-1",
                "msgId": "m-e2ee-reg-1",
                "globalMsgId": "9000123600",
                "msgType": "chat.photo",
                "isE2EE": 1,
                "ts": 1795914720700i64,
                "content": {}
            }]
        });
        let msgs = messages(&data, "own-1");
        assert_eq!(msgs.len(), 1);
        assert_eq!(msgs[0]["kind"], "photo");
        assert_eq!(msgs[0]["e2ee"], true);
        assert!(msgs[0]["local_only"].is_null());
        assert_eq!(msgs[0]["text"], E2EE_PHOTO_TEXT);
    }

    #[tokio::test]
    async fn handle_from_620_e2ee_does_not_duplicate_or_overwrite_existing_photo_url() {
        let root = crate::test_support::Fixture::new();
        let store = Arc::new(Store::open(&root.0, "own-1").unwrap());
        let hub = Arc::new(EventHub::default());
        let hooks = Webhooks::open(&root.0, &json!({}));
        let ingress = Ingress::new(store.clone(), hub, hooks, "own-1".into());

        let existing = json!({
            "msgs": [{
                "uidFrom": "peer-e2ee-1",
                "idTo": "own-1",
                "msgId": "cli-orig-9000123456",
                "globalMsgId": "9000123456",
                "cliMsgId": "1795914720001",
                "msgType": "chat.photo",
                "ts": 1795914720100i64,
                "content": {
                    "oriUrl": "https://cdn.example/existing.jpg",
                    "thumbUrl": "https://cdn.example/existing_t.jpg"
                }
            }]
        });
        assert_eq!(ingress.handle_from(existing, "ws:501").await.unwrap(), 1usize);

        let sync_620 = json!({
            "action": 1,
            "actionType": 2,
            "cliTs": 1795914720000i64,
            "encryptInfo": {"algoVersion": 1, "encryptKey": "secret-enc-key", "keyVersion": 1},
            "mediaInfo": {
                "checksum": "abc123",
                "mediaExtInfo": {"data": "encrypted-blob", "encryptInfo": {"algoVersion": 1}},
                "mediaSize": 204800
            },
            "msgInfo": {
                "cliMsgId": 1795914720001u64,
                "destId": "peer-e2ee-1",
                "destType": 0,
                "glbMsgId": "9000123456",
                "isE2EE": 1,
                "msgType": "chat.photo",
                "srcId": "peer-e2ee-1",
                "ts": 1795914720123i64
            },
            "noiseId": "noise-1",
            "ts": 1795914720200i64
        });
        assert_eq!(ingress.handle_from(sync_620, "ws:620").await.unwrap(), 0usize);

        let (hist, _) = store.history("user", "peer-e2ee-1", 10, 0, None).unwrap();
        assert_eq!(hist.len(), 1usize);
        assert_eq!(hist[0]["file_url"], "https://cdn.example/existing.jpg");
        assert_eq!(hist[0]["thumb_url"], "https://cdn.example/existing_t.jpg");
        assert!(hist[0]["e2ee"].is_null());
    }

    #[tokio::test]
    async fn media_sync_620_self_video_normalizes_and_enriches_poor_backup_without_dup_or_ha_webhook() {
        use axum::{Json, Router, routing::post};
        use crate::test_support::{FakeZalo, Fixture};

        let sync_620_self = json!({
            "action": 1,
            "mediaInfo": {
                "mediaSize": 1048576,
                "mediaExtInfo": {
                    "data": {
                        "hdUrl": "https://cdn.example/clip.mp4",
                        "mThumb": "https://cdn.example/clip_thumb.jpg",
                        "fileName": "clip_holiday",
                        "fileExt": "mp4",
                        "duration": 15,
                        "width": 1280,
                        "height": 720
                    }
                }
            },
            "msgInfo": {
                "cliMsgId": 1795914800001u64,
                "destId": "peer-vid-1",
                "destType": 0,
                "glbMsgId": "9000555111",
                "isE2EE": 0,
                "msgType": "chat.video.msg",
                "srcId": "own-1",
                "ts": 1795914800123i64
            }
        });
        let parsed = messages(&sync_620_self, "own-1");
        assert_eq!(parsed.len(), 1);
        assert_eq!(parsed[0]["kind"], "video");
        assert_eq!(parsed[0]["file_url"], "https://cdn.example/clip.mp4");
        assert_eq!(parsed[0]["thumb_url"], "https://cdn.example/clip_thumb.jpg");
        assert_eq!(parsed[0]["file_size"], 1048576);
        assert_eq!(parsed[0]["file_name"], "clip_holiday.mp4");
        assert_eq!(parsed[0]["is_self"], true);

        let received = Arc::new(Mutex::new(Vec::<Value>::new()));
        let rec = received.clone();
        let sink = FakeZalo::spawn(Router::new().route("/hook", post(move |Json(body): Json<Value>| {
            let rec = rec.clone();
            async move { rec.lock().unwrap().push(body); Json(json!({"ok":true})) }
        }))).await;

        let root = Fixture::new();
        let store = Arc::new(Store::open(&root.0, "own-1").unwrap());
        let hub = Arc::new(EventHub::default());
        let sub = hub.subscribe(None).unwrap();
        let hooks = Webhooks::open(&root.0, &json!({"message_webhook_url": format!("http://{}/hook", sink.addr)}));
        let ingress = Ingress::new(store.clone(), hub, hooks, "own-1".into());

        let poor_self = json!({
            "msgs": [{
                "uidFrom": "own-1",
                "idTo": "peer-vid-1",
                "msgId": "cli-poor-1",
                "globalMsgId": "9000555111",
                "cliMsgId": "1795914800001",
                "msgType": "chat.video.msg",
                "ts": 1795914800100i64,
                "localOnly": true,
                "content": {
                    "title": "content://media/external/video/media/16648"
                }
            }]
        });
        assert_eq!(ingress.handle_from_with_stats(poor_self, "phone_sync").await.map(|s| (s.messages, s.enriched)).unwrap(), (1, 0));
        let init_ev = sub.next().await;
        assert_eq!(init_ev["type"], "message");
        assert_eq!(init_ev["msg"]["local_only"], true);

        assert_eq!(ingress.handle_from_with_stats(sync_620_self, "ws:620").await.map(|s| (s.messages, s.enriched)).unwrap(), (0, 1));
        let rich_ev = sub.next().await;
        assert_eq!(rich_ev["type"], "message");
        assert_eq!(rich_ev["msg"]["file_url"], "https://cdn.example/clip.mp4");
        assert_eq!(rich_ev["msg"]["thumb_url"], "https://cdn.example/clip_thumb.jpg");
        assert_eq!(rich_ev["msg"]["file_name"], "clip_holiday.mp4");
        assert!(rich_ev["msg"]["local_only"].is_null());

        let (hist, _) = store.history("user", "peer-vid-1", 10, 0, None).unwrap();
        assert_eq!(hist.len(), 1);
        assert_eq!(hist[0]["file_url"], "https://cdn.example/clip.mp4");
        assert_eq!(hist[0]["thumb_url"], "https://cdn.example/clip_thumb.jpg");
        assert_eq!(hist[0]["file_size"], 1048576);
        assert_eq!(hist[0]["file_name"], "clip_holiday.mp4");
        assert!(hist[0]["local_only"].is_null());

        let poor_in = messages(&json!({
            "msgs": [{
                "uidFrom": "peer-vid-2",
                "idTo": "own-1",
                "msgId": "cli-poor-in",
                "globalMsgId": "9000555222",
                "cliMsgId": "1795914800002",
                "msgType": "chat.video.msg",
                "ts": 1795914800200i64,
                "localOnly": true,
                "content": {
                    "title": "content://media/external/video/media/16649"
                }
            }]
        }), "own-1").remove(0);
        store.record("user", "peer-vid-2", &poor_in).unwrap();

        let sync_620_in = json!({
            "action": 1,
            "mediaInfo": {
                "mediaSize": 2048,
                "mediaExtInfo": {
                    "data": {
                        "hdUrl": "https://cdn.example/in.mp4",
                        "mThumb": "https://cdn.example/in_t.jpg"
                    }
                }
            },
            "msgInfo": {
                "cliMsgId": 1795914800002u64,
                "destId": "own-1",
                "destType": 0,
                "glbMsgId": "9000555222",
                "isE2EE": 0,
                "msgType": "chat.video.msg",
                "srcId": "peer-vid-2",
                "ts": 1795914800220i64
            }
        });
        assert_eq!(ingress.handle_from_with_stats(sync_620_in, "ws:620").await.map(|s| (s.messages, s.enriched)).unwrap(), (0, 1));
        let in_ev = sub.next().await;
        assert_eq!(in_ev["type"], "message");
        assert_eq!(in_ev["msg"]["file_url"], "https://cdn.example/in.mp4");

        tokio::time::sleep(Duration::from_millis(120)).await;
        assert!(received.lock().unwrap().is_empty(), "enriched messages must not trigger HA webhook: {:?}", *received.lock().unwrap());
    }

    #[tokio::test]
    async fn cmd_613_clear_unreads_triggers_missing_msg_catchup_only_when_missing_and_not_in_seen_only() {
        let root = crate::test_support::Fixture::new();
        let store = Arc::new(Store::open(&root.0, "own-1").unwrap());
        let hub = Arc::new(EventHub::default());
        let hooks = Webhooks::open(&root.0, &json!({}));
        let ingress = Ingress::new(store.clone(), hub, hooks, "own-1".into());

        let triggered = Arc::new(Mutex::new(Vec::<(String, String, Option<String>)>::new()));
        let trig = triggered.clone();
        ingress.set_missing_msg_catchup(Arc::new(move |kind, thread, msg_id| {
            trig.lock().unwrap().push((kind, thread, msg_id));
        }));

        ingress.handle(json!({
            "msgs": [{
                "uidFrom": "peer-known",
                "idTo": "own-1",
                "msgId": "m-known-1",
                "globalMsgId": "990012",
                "content": "da co",
                "ts": 1795914900000i64
            }]
        })).await.unwrap();

        let seen_only_batch = json!({
            "_ws_cmd": 613,
            "clearUnreads": [
                {"idTo": "peer-seen-only", "isGroup": 0, "lastMsgId": "990013", "ts": 1795914901000i64, "type": 0}
            ]
        });
        ingress.apply_self_seen_only(&seen_only_batch).await.unwrap();
        assert!(triggered.lock().unwrap().is_empty());

        let handle_batch = json!({
            "_ws_cmd": 613,
            "clearUnreads": [
                {"idTo": "peer-known", "isGroup": 0, "lastMsgId": "990012", "ts": 1795914900000i64, "type": 0},
                {"idTo": "peer-missing", "isGroup": 0, "lastMsgId": "990011", "ts": 1795914902000i64, "type": 0}
            ]
        });
        ingress.handle_from(handle_batch, "ws:613").await.unwrap();
        assert_eq!(
            *triggered.lock().unwrap(),
            vec![("user".to_owned(), "peer-missing".to_owned(), Some("990011".to_owned()))]
        );
    }

    #[test]
    fn normalize_and_heal_sanitize_phone_local_media_refs_but_preserve_slash_commands() {
        let data = json!({
            "msgs": [
                {
                    "uidFrom": "peer-1",
                    "idTo": "own-1",
                    "msgId": "vid-local-1",
                    "msgType": "chat.video.msg",
                    "content": {
                        "title": "content://media/external/video/media/16648",
                        "description": "content://media/external/video/media/16648"
                    }
                },
                {
                    "uidFrom": "peer-1",
                    "idTo": "own-1",
                    "msgId": "txt-cmd-1",
                    "content": {
                        "msg": "/help"
                    }
                }
            ],
            "groupMsgs": [
                {
                    "uidFrom": "peer-1",
                    "idTo": "group_7500000000000006113",
                    "msgId": "grp-cmd-1",
                    "content": "/help"
                }
            ]
        });
        let msgs = messages(&data, "own-1");
        assert_eq!(msgs.len(), 3);
        assert_eq!(msgs[0]["kind"], "video");
        assert_eq!(msgs[0]["file_name"], "");
        assert_eq!(msgs[0]["text"], "");
        assert_eq!(msgs[0]["local_only"], true);

        assert_eq!(msgs[1]["kind"], "text");
        assert_eq!(msgs[1]["text"], "/help");
        assert!(msgs[1]["local_only"].is_null());

        assert_eq!(msgs[2]["thread_type"], "group");
        assert_eq!(msgs[2]["thread_id"], "7500000000000006113");
        assert_eq!(msgs[2]["text"], "/help");

        let stored_poor = json!({
            "id": "vid-stored-1",
            "kind": "video",
            "file_name": "content://media/external/video/media/16648",
            "text": "content://media/external/video/media/16648",
            "file_url": null,
            "thumb_url": null,
            "thread_type": "user",
            "raw": {}
        });
        let healed_poor = heal(&stored_poor, "own-1");
        assert_eq!(healed_poor["file_name"], "");
        assert_eq!(healed_poor["text"], "");
        assert_eq!(healed_poor["local_only"], true);

        let stored_help = json!({
            "id": "txt-stored-1",
            "kind": "text",
            "text": "/help",
            "thread_type": "user",
            "raw": {}
        });
        assert_eq!(heal(&stored_help, "own-1"), stored_help);
    }

    #[test]
    fn call_record_video_and_group_labels_match_apk_calltype() {
        let make = |action: &str, calltype_val: Value, duration: i64, is_group: bool| {
            let item = json!({
                "uidFrom": "fake-peer",
                "idTo": if is_group { "fake-group" } else { "fake-own" },
                "msgId": "rec-v-1",
                "msgType": "chat.recommended",
                "ts": 1_700_000_000_i64,
                "content": {
                    "action": action,
                    "title": "sendBubbleMessage",
                    "params": json!({
                        "callId": "998877",
                        "calltype": calltype_val,
                        "duration": duration,
                        "isCaller": 0
                    }).to_string()
                }
            });
            if is_group {
                json!({ "groupMsgs": [item] })
            } else {
                json!({ "msgs": [item] })
            }
        };

        let video_missed = messages(&make("recommened.misscall", json!(1), 0, false), "fake-own").remove(0);
        assert_eq!(video_missed["kind"], "system");
        assert_eq!(video_missed["text"], "Cuộc gọi video nhỡ");
        assert_eq!(video_missed["call_record"]["missed"], true);
        assert_eq!(video_missed["call_record"]["is_video"], true);
        assert_eq!(video_missed["call_record"]["call_type"], "video");

        let video_done = messages(&make("recommened.calltime", json!("1"), 65, false), "fake-own").remove(0);
        assert_eq!(video_done["kind"], "system");
        assert_eq!(video_done["text"], "Cuộc gọi video · 1:05");
        assert_eq!(video_done["call_record"]["missed"], false);
        assert_eq!(video_done["call_record"]["is_video"], true);
        assert_eq!(video_done["call_record"]["call_type"], "video");

        let video_short = messages(&make("recommened.calltime", json!(1), 0, false), "fake-own").remove(0);
        assert_eq!(video_short["text"], "Cuộc gọi video");

        let grp_voice = messages(&make("recommened.groupcall", json!(0), 0, true), "fake-own").remove(0);
        assert_eq!(grp_voice["kind"], "system");
        assert_eq!(grp_voice["text"], "Cuộc gọi nhóm");
        assert_eq!(grp_voice["call_record"]["is_video"], false);
        assert_eq!(grp_voice["call_record"]["call_type"], "group");

        let grp_video = messages(&make("recommened.groupcall", json!(1), 125, true), "fake-own").remove(0);
        assert_eq!(grp_video["kind"], "system");
        assert_eq!(grp_video["text"], "Cuộc gọi video nhóm · 2:05");
        assert_eq!(grp_video["call_record"]["is_video"], true);
        assert_eq!(grp_video["call_record"]["call_type"], "group");
    }

    #[test]
    fn unknown_msg_type_without_text_normalizes_to_unknown_kind_with_raw() {
        let data = json!({
            "msgs": [
                {
                    "uidFrom": "fake-peer",
                    "idTo": "fake-own",
                    "msgId": "unk-1",
                    "msgType": "chat.alien.future",
                    "ts": 1_700_000_000_i64,
                    "content": { "customFlag": 42 }
                },
                {
                    "uidFrom": "fake-peer",
                    "idTo": "fake-own",
                    "msgId": "doodle-1",
                    "msgType": "chat.doodle",
                    "ts": 1_700_000_001_i64,
                    "content": { "href": "https://example.invalid/doodle.png" }
                }
            ]
        });
        let msgs = messages(&data, "fake-own");
        assert_eq!(msgs.len(), 2);
        assert_eq!(msgs[0]["kind"], "unknown");
        assert_eq!(msgs[0]["text"], "");
        assert_eq!(msgs[0]["raw"]["msgType"], "chat.alien.future");
        assert_eq!(msgs[0]["raw"]["content"]["customFlag"], 42);
        assert_eq!(msgs[1]["kind"], "photo");
        assert_eq!(msgs[1]["file_url"], "https://example.invalid/doodle.png");
    }

    #[test]
    fn chat_list_action_normalizes_header_and_children_for_pc_and_page_msgs() {
        let raw_item = json!({
            "msgId": "oa-list-1",
            "cliMsgId": "cli-oa-list-1",
            "uidFrom": "376669503",
            "idTo": "fake-own",
            "dName": "Zalo Video",
            "msgType": "chat.list.action",
            "ts": 1_700_000_100_000_i64,
            "content": [
                {
                    "type": "l.a.header.only",
                    "title": "Video nổi bật hôm nay",
                    "description": "Xem ngay các video thịnh hành",
                    "href": "https://zalo.me/v/video/header-1",
                    "thumb": "https://zchannel-photo-resize.zadn.vn/w480/header.jpg"
                },
                {
                    "type": "l.a.child.full",
                    "title": "Khoảnh khắc thể thao",
                    "description": "Bàn thắng đẹp nhất tuần",
                    "href": "https://zalo.me/v/video/child-1",
                    "thumb": "https://zchannel-photo-resize.zadn.vn/w320/child1.jpg"
                },
                {
                    "type": "l.a.child.full",
                    "title": "Ẩm thực đường phố",
                    "description": "Món ngon cuối tuần",
                    "href": "https://zalo.me/v/video/child-2",
                    "thumb": "https://zchannel-photo-resize.zadn.vn/w320/child2.jpg"
                }
            ]
        });

        for data in [
            json!({ "msgs": [raw_item.clone()] }),
            json!({ "pageMsgs": [raw_item.clone()] }),
        ] {
            let msgs = messages(&data, "fake-own");
            assert_eq!(msgs.len(), 1);
            let m = &msgs[0];
            assert_eq!(m["kind"], "link_list");
            assert_eq!(m["text"], "Video nổi bật hôm nay");
            assert_eq!(m["is_oa"], true);
            assert_eq!(m["account_kind"], "oa");
            assert!(m["file_url"].is_null());
            assert!(m["thumb_url"].is_null());
            assert_eq!(m["raw"]["msgType"], "chat.list.action");
            assert!(m["raw"]["content"].is_array());
            let items = m["items"].as_array().unwrap();
            assert_eq!(items.len(), 3);
            assert_eq!(items[0]["role"], "header");
            assert_eq!(items[0]["title"], "Video nổi bật hôm nay");
            assert_eq!(items[0]["description"], "Xem ngay các video thịnh hành");
            assert_eq!(items[0]["href"], "https://zalo.me/v/video/header-1");
            assert_eq!(items[0]["thumb"], "https://zchannel-photo-resize.zadn.vn/w480/header.jpg");
            assert_eq!(items[1]["role"], "child");
            assert_eq!(items[1]["title"], "Khoảnh khắc thể thao");
            assert_eq!(items[1]["href"], "https://zalo.me/v/video/child-1");
            assert_eq!(items[1]["thumb"], "https://zchannel-photo-resize.zadn.vn/w320/child1.jpg");
            assert_eq!(items[2]["role"], "child");
            assert_eq!(items[2]["title"], "Ẩm thực đường phố");
        }
    }

    #[test]
    fn chat_list_action_handles_header_full_string_content_custom_params_and_unsafe_urls() {
        let stringified_array = json!([
            {
                "type": "l.a.header.full",
                "title": "Fallback Title",
                "description": "Fallback Desc",
                "href": "javascript:alert(1)",
                "thumb": "https://zchannel-photo-resize.zadn.vn/header-full.jpg",
                "params": json!({
                    "customTitle": { "msg": { "vi": "  Tiêu đề tuỳ chỉnh  ", "en": "Custom Title" } },
                    "customDesc": { "msg": { "en": "  Custom English Desc  " } }
                }).to_string()
            },
            {
                "type": "l.a.child.full",
                "title": "Should be omitted by header.full",
                "href": "https://zalo.me/v/video/ignored",
                "thumb": "https://zchannel-photo-resize.zadn.vn/ignored.jpg"
            }
        ])
        .to_string();

        let header_full_msg = messages(
            &json!({
                "msgs": [{
                    "msgId": "oa-list-full-1",
                    "uidFrom": "376669503",
                    "idTo": "fake-own",
                    "msgType": "chat.list.action",
                    "ts": 1_700_000_200_000_i64,
                    "content": stringified_array
                }]
            }),
            "fake-own",
        )
        .remove(0);

        assert_eq!(header_full_msg["kind"], "link_list");
        assert_eq!(header_full_msg["text"], "Tiêu đề tuỳ chỉnh");
        let items = header_full_msg["items"].as_array().unwrap();
        assert_eq!(items.len(), 1);
        assert_eq!(items[0]["role"], "header");
        assert_eq!(items[0]["title"], "Tiêu đề tuỳ chỉnh");
        assert_eq!(items[0]["description"], "Custom English Desc");
        assert_eq!(items[0]["href"], "");
        assert_eq!(items[0]["thumb"], "https://zchannel-photo-resize.zadn.vn/header-full.jpg");

        let child_only_thumb_stripped = messages(
            &json!({
                "msgs": [{
                    "msgId": "oa-list-child-2",
                    "uidFrom": "376669503",
                    "idTo": "fake-own",
                    "msgType": "chat.list.action",
                    "ts": 1_700_000_201_000_i64,
                    "content": {
                        "items": [
                            {
                                "type": "l.a.header.only",
                                "title": "Bản tin",
                                "href": "https://zalo.me/v/video/h1",
                                "thumb": "data:text/html,bad"
                            },
                            {
                                "type": "l.a.child.only",
                                "title": "Mục con không ảnh",
                                "href": "https://zalo.me/v/video/c1",
                                "thumb": "https://zchannel-photo-resize.zadn.vn/should-clear.jpg"
                            }
                        ]
                    }
                }]
            }),
            "fake-own",
        )
        .remove(0);

        let items2 = child_only_thumb_stripped["items"].as_array().unwrap();
        assert_eq!(items2.len(), 2);
        assert_eq!(items2[0]["thumb"], "");
        assert_eq!(items2[1]["role"], "child");
        assert_eq!(items2[1]["thumb"], "");
    }

    #[test]
    fn stored_unknown_chat_list_action_heals_on_read_without_rewriting_db() {
        let root = crate::test_support::Fixture::new();
        let store = Store::open(&root.0, "fake-own").unwrap();
        let raw_list = json!({
            "msgId": "heal-list-1",
            "uidFrom": "376669503",
            "idTo": "fake-own",
            "msgType": "chat.list.action",
            "ts": 1_700_000_300_000_i64,
            "content": [
                {
                    "type": "l.a.header.only",
                    "title": "Tin OA đã lưu dạng unknown",
                    "description": "Tự hồi phục khi đọc",
                    "href": "https://zalo.me/v/video/heal-1",
                    "thumb": "https://zchannel-photo-resize.zadn.vn/heal-h.jpg"
                },
                {
                    "type": "l.a.child.full",
                    "title": "Tin con hồi phục",
                    "href": "https://zalo.me/v/video/heal-2",
                    "thumb": "https://zchannel-photo-resize.zadn.vn/heal-c.jpg"
                }
            ]
        });

        store
            .record(
                "user",
                "376669503",
                &json!({
                    "id": "heal-list-1",
                    "sender_id": "376669503",
                    "text": "",
                    "time": 1_700_000_300_i64,
                    "kind": "unknown",
                    "thread_type": "user",
                    "thread_id": "376669503",
                    "raw": raw_list
                }),
            )
            .unwrap();

        let (hist, _) = store.history("user", "376669503", 10, 0, None).unwrap();
        assert_eq!(hist.len(), 1);
        assert_eq!(hist[0]["kind"], "link_list");
        assert_eq!(hist[0]["text"], "Tin OA đã lưu dạng unknown");
        assert_eq!(hist[0]["is_oa"], true);
        assert_eq!(hist[0]["items"].as_array().unwrap().len(), 2);

        let threads = store.threads().unwrap();
        assert_eq!(threads.len(), 1);
        assert_eq!(threads[0]["last_text"], "Tin OA đã lưu dạng unknown");
        assert_eq!(threads[0]["is_oa"], true);

        let conn = rusqlite::Connection::open(root.0.join("messages.db")).unwrap();
        let db_msg_type: String = conn
            .query_row(
                "SELECT msg_type FROM messages WHERE thread_type='user' AND thread_id='376669503' AND msg_id='heal-list-1'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(db_msg_type, "unknown");

        let legacy_text_arr = json!([
            {
                "type": "l.a.header.only",
                "title": "Tin OA legacy dạng text",
                "description": "Lưu chuỗi JSON mảng trong text",
                "href": "https://zalo.me/v/video/legacy-1",
                "thumb": "https://zchannel-photo-resize.zadn.vn/legacy-h.jpg"
            },
            {
                "type": "l.a.child.full",
                "title": "Tin con legacy",
                "href": "https://zalo.me/v/video/legacy-2",
                "thumb": "https://zchannel-photo-resize.zadn.vn/legacy-c.jpg"
            }
        ])
        .to_string();
        store
            .record(
                "user",
                "376669504",
                &json!({
                    "id": "heal-list-legacy-text",
                    "sender_id": "376669504",
                    "text": legacy_text_arr,
                    "time": 1_700_000_310_i64,
                    "kind": "text",
                    "thread_type": "user",
                    "thread_id": "376669504",
                    "raw": {
                        "msgId": "heal-list-legacy-text",
                        "uidFrom": "376669504",
                        "idTo": "fake-own",
                        "msgType": "chat.list.action",
                        "ts": 1_700_000_310_000_i64,
                        "content": legacy_text_arr
                    }
                }),
            )
            .unwrap();
        let (hist_legacy, _) = store.history("user", "376669504", 10, 0, None).unwrap();
        assert_eq!(hist_legacy.len(), 1);
        assert_eq!(hist_legacy[0]["kind"], "link_list");
        assert_eq!(hist_legacy[0]["text"], "Tin OA legacy dạng text");
        assert_eq!(hist_legacy[0]["is_oa"], true);
        assert_eq!(hist_legacy[0]["items"].as_array().unwrap().len(), 2);
        let db_legacy_msg_type: String = conn
            .query_row(
                "SELECT msg_type FROM messages WHERE thread_type='user' AND thread_id='376669504' AND msg_id='heal-list-legacy-text'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(db_legacy_msg_type, "text");
    }

    #[tokio::test]
    async fn handle_batch_data_enriches_poor_chat_list_action_with_rich_duplicate_within_120s() {
        let root = crate::test_support::Fixture::new();
        let store = Arc::new(Store::open(&root.0, "own-1").unwrap());
        let hub = Arc::new(EventHub::default());
        let hooks = Webhooks::open(&root.0, &json!({}));
        let ingress = Ingress::new(store.clone(), hub, hooks, "own-1".into());

        let poor_batch = json!({
            "msgs": [{
                "msgId": "oa-rich-dup-1",
                "uidFrom": "376669503",
                "idTo": "own-1",
                "msgType": "chat.list.action",
                "ts": 1_700_000_400_000_i64,
                "content": {}
            }]
        });
        let s1 = ingress.handle_from_with_stats(poor_batch, "ws:test").await.unwrap();
        assert_eq!((s1.messages, s1.enriched), (1, 0));

        let rich_batch = json!({
            "msgs": [{
                "msgId": "oa-rich-dup-1",
                "uidFrom": "376669503",
                "idTo": "own-1",
                "msgType": "chat.list.action",
                "ts": 1_700_000_400_000_i64,
                "content": [
                    {
                        "type": "l.a.header.only",
                        "title": "Tin OA giàu dữ liệu",
                        "href": "https://zalo.me/v/video/rich-1",
                        "thumb": "https://zchannel-photo-resize.zadn.vn/rich-h.jpg"
                    }
                ]
            }]
        });
        let s2 = ingress.handle_from_with_stats(rich_batch, "ws:test").await.unwrap();
        assert_eq!((s2.messages, s2.enriched), (0, 1));

        let (hist, _) = store.history("user", "376669503", 10, 0, None).unwrap();
        assert_eq!(hist.len(), 1);
        assert_eq!(hist[0]["kind"], "link_list");
        assert_eq!(hist[0]["text"], "Tin OA giàu dữ liệu");
        assert_eq!(hist[0]["items"].as_array().unwrap().len(), 1);
    }

    #[test]
    fn parse_chat_list_action_keeps_all_items_beyond_50() {
        let mut elems = vec![json!({
            "type": "l.a.header.only",
            "title": "Tiêu đề chính",
            "href": "https://zalo.me/v/video/header",
            "thumb": "https://zchannel-photo-resize.zadn.vn/header.jpg"
        })];
        for i in 1_u32..=54_u32 {
            elems.push(json!({
                "type": "l.a.child.full",
                "title": format!("Bài phụ {i}"),
                "href": format!("https://zalo.me/v/video/{i}"),
                "thumb": format!("https://zchannel-photo-resize.zadn.vn/{i}.jpg")
            }));
        }
        let data = json!({
            "msgs": [{
                "msgId": "oa-list-55",
                "uidFrom": "376669503",
                "idTo": "own-1",
                "msgType": "chat.list.action",
                "ts": 1_700_000_500_000_i64,
                "content": elems
            }]
        });

        let msgs = messages(&data, "own-1");
        assert_eq!(msgs.len(), 1);
        let m = &msgs[0];
        assert_eq!(m["kind"], "link_list");
        let items = m["items"].as_array().unwrap();
        assert_eq!(items.len(), 55);
        assert_eq!(items[0]["role"], "header");
        assert_eq!(items[54]["role"], "child");
        assert_eq!(items[54]["title"], "Bài phụ 54");
    }

    #[test]
    fn system_events_normalize_msginfo_group_theme_and_strip_ttl() {
        let ttl_on = messages(
            &json!({
                "msgs": [{
                    "msgId": "sys-ttl-1",
                    "uidFrom": "own-1",
                    "idTo": "peer-1",
                    "msgType": "webchat",
                    "layoutType": 1,
                    "ttl": 86_400_000_i64,
                    "ts": 1_700_000_600_000_i64,
                    "content": {
                        "action": "msginfo.ttl",
                        "title": "sendBubbleMessage",
                        "params": json!({
                            "msg": { "vi": "%1$s đặt thời gian tự xóa là %2$s." },
                            "highLightsV2": [
                                { "uid": "own-1", "dpn": "Tôi", "type": 0 },
                                { "uid": "0", "dpn": "7 ngày", "type": 0 }
                            ],
                            "ttl_section": 1,
                            "actions": [{
                                "actionType": "action.open.setting.disappear.msg",
                                "actionLabelv2": { "vi": "Thay đổi" }
                            }]
                        }).to_string()
                    }
                }]
            }),
            "own-1",
        )
        .remove(0);

        assert_eq!(ttl_on["kind"], "system");
        assert_eq!(ttl_on["text"], "Bạn đặt thời gian tự xóa là 7 ngày.");
        assert!(ttl_on.get("ttl").is_none());
        assert_eq!(ttl_on["system_event"]["icon"], "timer");
        assert_eq!(ttl_on["system_event"]["section_header"], "TIN NHẮN TỰ XÓA");
        assert_eq!(ttl_on["system_event"]["section_pos"], "above");
        assert_eq!(ttl_on["system_event"]["ttl_ms"], 604_800_000_i64);
        assert_eq!(ttl_on["system_event"]["action"]["type"], "open_ttl_settings");
        assert_eq!(ttl_on["system_event"]["highlights"][0]["bold"], false);
        assert_eq!(ttl_on["system_event"]["highlights"][1]["bold"], true);

        let webcontent = messages(
            &json!({
                "msgs": [{
                    "msgId": "sys-wc-1",
                    "uidFrom": "0",
                    "idTo": "peer-1",
                    "msgType": "chat.webcontent.v2",
                    "ts": 1_700_000_601_000_i64,
                    "content": {
                        "params": {
                            "customMsg": {
                                "msg": { "vi": "%1$s đã gửi lời chúc đến %2$s lúc %3$s" },
                                "iconType": 15,
                                "highLightsV2": [
                                    { "uid": "222", "dpn": "Minh", "type": 0 },
                                    { "uid": "own-1", "dpn": "Tôi", "type": 0 },
                                    { "uid": "0", "type": 1, "ts": 1_700_000_000_000_i64 }
                                ]
                            }
                        }
                    }
                }]
            }),
            "own-1",
        )
        .remove(0);
        assert_eq!(webcontent["kind"], "system");
        assert_eq!(webcontent["system_event"]["icon"], "shield");
        assert!(webcontent["text"].as_str().unwrap().starts_with("Minh đã gửi lời chúc đến bạn lúc "));

        let ecard = messages(
            &json!({
                "msgs": [{
                    "msgId": "sys-ecard-1",
                    "uidFrom": "222",
                    "idTo": "own-1",
                    "msgType": "chat.ecard",
                    "ts": 1_700_000_602_000_i64,
                    "content": {
                        "params": {
                            "ecard_msg_info": 1,
                            "msg": { "vi": "%1$s đã gửi thiệp mừng" },
                            "highLightsV2": [{ "uid": "222", "dpn": "Lan", "type": 0 }]
                        }
                    }
                }]
            }),
            "own-1",
        )
        .remove(0);
        assert_eq!(ecard["kind"], "system");
        assert_eq!(ecard["text"], "Lan đã gửi thiệp mừng");

        let grp = messages(
            &json!({
                "groupMsgs": [
                    {
                        "msgId": "g-admin-1",
                        "uidFrom": "0",
                        "idTo": "grp-1",
                        "msgType": "group.add.admin",
                        "ts": 1_700_000_603_000_i64,
                        "content": {
                            "sourceId": "own-1",
                            "updateMems": [{ "id": "333", "dName": "An" }]
                        }
                    },
                    {
                        "msgId": "g-rename-1",
                        "uidFrom": "333",
                        "idTo": "grp-1",
                        "dName": "An",
                        "msgType": "group.update",
                        "ts": 1_700_000_604_000_i64,
                        "content": {
                            "extraInfo": { "updateType": 0, "groupName": "Nhóm Dev" }
                        }
                    },
                    {
                        "msgId": "g-setting-1",
                        "uidFrom": "own-1",
                        "idTo": "grp-1",
                        "msgType": "group.update.setting",
                        "ts": 1_700_000_605_000_i64,
                        "content": {
                            "setting": { "joinAppr": 1 }
                        }
                    },
                    {
                        "msgId": "g-unknown-1",
                        "uidFrom": "0",
                        "idTo": "grp-1",
                        "msgType": "group.custom.future",
                        "ts": 1_700_000_606_000_i64,
                        "content": {}
                    },
                    {
                        "msgId": "theme-1",
                        "uidFrom": "0",
                        "idTo": "grp-1",
                        "msgType": "chat.sync.theme",
                        "ts": 1_700_000_607_000_i64,
                        "content": {}
                    }
                ]
            }),
            "own-1",
        );
        assert_eq!(grp[0]["kind"], "system");
        assert_eq!(grp[0]["text"], "Bạn đã bổ nhiệm An làm phó nhóm");
        assert_eq!(grp[0]["system_event"]["icon"], "key");

        assert_eq!(grp[1]["kind"], "system");
        assert_eq!(grp[1]["text"], "An đã đổi tên nhóm thành Nhóm Dev");
        assert_eq!(grp[1]["system_event"]["icon"], "edit");

        assert_eq!(grp[2]["kind"], "system");
        assert_eq!(grp[2]["text"], "Bạn đã bật duyệt thành viên mới");
        assert_eq!(grp[2]["system_event"]["icon"], "cog");

        assert_eq!(grp[3]["kind"], "system");
        assert_eq!(grp[3]["text"], "Sự kiện nhóm");

        assert_eq!(grp[4]["kind"], "system");
        assert_eq!(grp[4]["text"], "Đã đổi chủ đề trò chuyện");
        assert_eq!(grp[4]["system_event"]["icon"], "theme");
    }

    #[test]
    fn heal_upgrades_legacy_system_and_ttl_messages_and_removes_ttl() {
        let legacy_group = json!({
            "id": "legacy-sys-1",
            "kind": "text",
            "text": "sendBubbleMessage",
            "time": 1_700_000_700_i64,
            "ttl": 86_400_000_i64,
            "thread_type": "group",
            "thread_id": "grp-1",
            "raw": {
                "msgId": "legacy-sys-1",
                "uidFrom": "222",
                "idTo": "grp-1",
                "dName": "Bình",
                "msgType": "group.join.v2",
                "ts": 1_700_000_700_000_i64,
                "ttl": 86_400_000_i64,
                "content": {
                    "sourceId": "222",
                    "updateMems": [{ "id": "333", "dName": "Chi" }]
                }
            }
        });
        let healed = heal(&legacy_group, "own-1");
        assert_eq!(healed["kind"], "system");
        assert_eq!(healed["text"], "Bình đã thêm Chi vào nhóm");
        assert!(healed["system_event"].is_object());
        // Tin hệ thống thường (`group.join.v2`) giữ TTL từ máy chủ/SQLite để tự xoá đồng bộ với cuộc trò chuyện
        // (APK: `f0h.java:1282`, `ko3.java:474,492`, `m6d.java:35`, `p6d.java:24`, `y2y.java:65`, `pzk.java:168`).
        assert_eq!(healed["ttl"], 86_400_000_i64);
        assert!(!crate::system_events::needs_system_heal(&healed));

        let legacy_ttl = json!({
            "id": "legacy-ttl-1",
            "kind": "text",
            "text": "",
            "sender_name": "Người dùng Ralo",
            "time": 1_700_000_701_i64,
            "ttl": 86_400_000_i64,
            "thread_type": "user",
            "thread_id": "peer-1",
            "raw": {
                "msgId": "legacy-ttl-1",
                "uidFrom": "peer-1",
                "idTo": "own-1",
                "dName": "Dũng",
                "msgType": "webchat",
                "layoutType": 1,
                "ttl": 86_400_000_i64,
                "ts": 1_700_000_701_000_i64,
                "content": {
                    "params": {
                        "ttl_section": 2,
                        "actions": [{ "actionType": "action.open.setting.disappear.msg" }]
                    }
                }
            }
        });
        let healed_ttl = heal(&legacy_ttl, "own-1");
        assert_eq!(healed_ttl["kind"], "system");
        assert_eq!(healed_ttl["text"], "Dũng đã tắt tin nhắn tự xóa.");
        assert_eq!(healed_ttl["sender_name"], "");
        assert_eq!(healed_ttl["system_event"]["section_header"], "ĐÃ TẮT TIN NHẮN TỰ XÓA");
        assert_eq!(healed_ttl["system_event"]["section_pos"], "below");
        assert_eq!(healed_ttl["system_event"]["ttl_ms"], 0_i64);
        // Thông báo đặt/tắt tin nhắn tự xóa không gắn TTL để không bị tự xóa (APK: `g8n.java:158-179`, `ny3.java:32`).
        assert!(healed_ttl.get("ttl").is_none());

        let seq_pct = messages(
            &json!({
                "groupMsgs": [{
                    "msgId": "seq-pct-1",
                    "uidFrom": "own-1",
                    "idTo": "grp-1",
                    "msgType": "webchat",
                    "layoutType": 1,
                    "ts": 1_700_000_702_000_i64,
                    "content": {
                        "action": "msginfo.actionlist",
                        "ttl_section": 1,
                        "params": {
                            "msg": { "vi": "%s đặt thời gian tự xóa là %s" },
                            "highLightsV2": [
                                { "uid": "own-1", "dpn": "Tôi", "type": 0 },
                                { "uid": "0", "dpn": "1 ngày", "type": 0 }
                            ],
                            "actions": [{ "actionType": "action.open.setting.disappear.msg", "actionLabel": "Thay đổi" }]
                        }
                    }
                }]
            }),
            "own-1",
        )
        .remove(0);
        assert_eq!(seq_pct["kind"], "system");
        assert_eq!(seq_pct["text"], "Bạn đặt thời gian tự xóa là 1 ngày");
        assert_eq!(seq_pct["system_event"]["ttl_ms"], 86_400_000_i64);
    }

    #[test]
    fn heal_upgrades_3015988_plain_webchat_system_and_store_recovers_from_original_event() {
        let legacy_plain = json!({
            "id": "3015988",
            "kind": "text",
            "text": "Bạn đã trở thành phó nhóm",
            "sender_name": "Nguyễn Thử",
            "time": 1_700_000_700_i64,
            "ttl": 518_400_000_i64,
            "thread_type": "group",
            "thread_id": "grp-1",
            "raw": {
                "msgId": "3015988",
                "cliMsgId": "9001",
                "uidFrom": "202",
                "idTo": "grp-1",
                "ts": 1_700_000_700_000_i64,
                "msgType": "webchat",
                "content": "Bạn đã trở thành phó nhóm",
                "dName": "Nguyễn Thử",
                "ttl": 518_400_000_i64
            }
        });
        let healed = heal(&legacy_plain, "own-1");
        assert_eq!(healed["kind"], "system");
        assert_eq!(healed["text"], "Bạn đã trở thành phó nhóm");
        assert_eq!(healed["sender_name"], "");
        assert_eq!(healed["system_event"]["icon"], "key");
        // Tin hệ thống thường (webchat plain) giữ TTL gốc; UI ẩn huy hiệu theo `ChatRow.java:3406` + `ry3.java:9148-9150` `i4()`
        // (APK TTL tin hệ thống: `ry3.java:419-421`, `y2y.java:65`, `pzk.java:168`).
        assert_eq!(healed["ttl"], 518_400_000_i64);
        assert!(!crate::system_events::needs_system_heal(&healed));

        let normal_chat = json!({
            "id": "norm-1",
            "kind": "text",
            "text": "Chào bạn",
            "sender_name": "Nguyễn Thử",
            "time": 1_700_000_700_i64,
            "ttl": 518_400_000_i64,
            "thread_type": "group",
            "thread_id": "grp-1",
            "raw": {
                "msgId": "norm-1",
                "cliMsgId": "9002",
                "uidFrom": "202",
                "idTo": "grp-1",
                "ts": 1_700_000_700_000_i64,
                "msgType": "webchat",
                "content": "Chào bạn",
                "dName": "Nguyễn Thử",
                "ttl": 518_400_000_i64
            }
        });
        let untouched = heal(&normal_chat, "own-1");
        assert_eq!(untouched["kind"], "text");
        assert_eq!(untouched["ttl"], 518_400_000_i64);

        let root = crate::test_support::Fixture::new();
        let store = Store::open(&root.0, "own-1").unwrap();
        let legacy_ttl = json!({
            "id": "3015988",
            "client_id": "9003",
            "sender_id": "202",
            "sender_name": "Nguyễn Thử",
            "text": "Nguyễn Thử đặt thời gian tự xóa là 1 ngày",
            "time": 1_700_000_701_i64,
            "kind": "text",
            "ttl": 518_400_000_i64,
            "thread_type": "group",
            "thread_id": "grp-1",
            "raw": {
                "msgId": "3015988",
                "cliMsgId": "9003",
                "uidFrom": "202",
                "idTo": "grp-1",
                "ts": 1_700_000_701_000_i64,
                "msgType": "webchat",
                "content": "Nguyễn Thử đặt thời gian tự xóa là 1 ngày",
                "dName": "Nguyễn Thử",
                "ttl": 518_400_000_i64
            }
        });
        assert!(matches!(
            store.record_with_outcome("group", "grp-1", &legacy_ttl).unwrap(),
            crate::store::RecordOutcome::Inserted
        ));
        let original_rich = messages(
            &json!({
                "groupMsgs": [{
                    "msgId": "3015988",
                    "cliMsgId": "9003",
                    "uidFrom": "202",
                    "idTo": "grp-1",
                    "dName": "Nguyễn Thử",
                    "msgType": "webchat",
                    "layoutType": 1,
                    "ttl": 518_400_000_i64,
                    "ts": 1_700_000_701_000_i64,
                    "content": {
                        "action": "msginfo.actionlist",
                        "ttl_section": 1,
                        "params": {
                            "msg": { "vi": "%s đặt thời gian tự xóa là %s" },
                            "highLightsV2": [
                                { "uid": "202", "dpn": "Nguyễn Thử", "type": 0 },
                                { "uid": "0", "dpn": "1 ngày", "type": 0 }
                            ],
                            "actions": [{
                                "actionType": "action.open.setting.disappear.msg",
                                "actionLabel": "Thay đổi"
                            }]
                        }
                    }
                }]
            }),
            "own-1",
        )
        .remove(0);
        let outcome = store
            .record_with_outcome("group", "grp-1", &original_rich)
            .unwrap();
        let crate::store::RecordOutcome::Enriched(upgraded) = outcome else {
            panic!("expected Enriched outcome, got {outcome:?}");
        };
        assert_eq!(upgraded["kind"], "system");
        assert_eq!(upgraded["raw"]["layoutType"], 1_i64);
        assert_eq!(upgraded["system_event"]["section_header"], "TIN NHẮN TỰ XÓA");
        assert_eq!(upgraded["system_event"]["action"]["label"], "Thay đổi");
        assert!(upgraded.get("ttl").is_none());

        let (hist, _) = store.history("group", "grp-1", 10, 0, None).unwrap();
        assert_eq!(hist.len(), 1);
        assert_eq!(hist[0]["kind"], "system");
        assert_eq!(hist[0]["raw"]["layoutType"], 1_i64);
        assert_eq!(hist[0]["system_event"]["section_header"], "TIN NHẮN TỰ XÓA");
        assert_eq!(hist[0]["system_event"]["action"]["label"], "Thay đổi");
        assert!(hist[0].get("ttl").is_none());
    }

    #[tokio::test]
    async fn pc_group_controls_and_603_create_system_history_and_dedup_with_group_msgs() {
        let root = crate::test_support::Fixture::new();
        let store = Arc::new(Store::open(&root.0, "own-1").unwrap());
        let hub = Arc::new(EventHub::default());
        let sub = hub.subscribe(None).unwrap();
        let hooks = Webhooks::open(&root.0, &json!({}));
        let ingress = Ingress::new(store.clone(), hub, hooks, "own-1".into());

        // Chiều 1: controls đến trước (không có msgId -> sinh id grp_ev_...), sau đó groupMsgs cùng sự kiện đến -> chống trùng
        ingress
            .handle(json!({
                "controls": [{
                    "content": {
                        "act_type": "group",
                        "data": json!({
                            "groupId": "grp-dedup-1",
                            "act": "add_admin",
                            "sourceId": "222",
                            "sourceName": "Bình",
                            "ts": 1_700_001_000_000_i64,
                            "updateMembers": [{ "id": "333", "dName": "Chi" }]
                        }).to_string()
                    }
                }]
            }))
            .await
            .unwrap();
        let ev1a = sub.next().await;
        let ev1b = sub.next().await;
        let types1 = [ev1a["type"].as_str().unwrap(), ev1b["type"].as_str().unwrap()];
        assert!(types1.contains(&"group_event") && types1.contains(&"message"), "{types1:?}");
        let msg_ev1 = if ev1a["type"] == "message" { ev1a } else { ev1b };
        assert_eq!(msg_ev1["msg"]["kind"], "system");
        assert_eq!(msg_ev1["msg"]["text"], "Bình đã bổ nhiệm Chi làm phó nhóm");
        assert!(
            msg_ev1["msg"]["id"]
                .as_str()
                .is_some_and(|s| s.starts_with("grp_ev_"))
        );

        ingress
            .handle(json!({
                "groupMsgs": [{
                    "msgId": "gm-dedup-1",
                    "uidFrom": "222",
                    "idTo": "grp-dedup-1",
                    "dName": "Bình",
                    "msgType": "group.add.admin",
                    "ts": 1_700_001_003_000_i64,
                    "content": {
                        "sourceId": "222",
                        "updateMems": [{ "id": "333", "dName": "Chi" }]
                    }
                }]
            }))
            .await
            .unwrap();
        assert!(tokio::time::timeout(Duration::from_millis(40), sub.next()).await.is_err());
        let (hist1, _) = store.history("group", "grp-dedup-1", 10, 0, None).unwrap();
        assert_eq!(hist1.len(), 1);
        assert_eq!(hist1[0]["text"], "Bình đã bổ nhiệm Chi làm phó nhóm");

        // Chiều 2: groupMsgs đến trước, sau đó cmd=603 đến -> chống trùng, không tạo tin hệ thống thứ 2
        ingress
            .handle(json!({
                "groupMsgs": [{
                    "msgId": "gm-dedup-2",
                    "uidFrom": "222",
                    "idTo": "grp-dedup-2",
                    "dName": "Bình",
                    "msgType": "group.remove.admin",
                    "ts": 1_700_002_000_000_i64,
                    "content": {
                        "sourceId": "222",
                        "updateMems": [{ "id": "333", "dName": "Chi" }]
                    }
                }]
            }))
            .await
            .unwrap();
        assert_eq!(sub.next().await["type"], "message");

        ingress
            .handle(json!({
                "_ws_cmd": 603,
                "data": {
                    "groupId": "grp-dedup-2",
                    "act": "remove_admin",
                    "sourceId": "222",
                    "sourceName": "Bình",
                    "ts": 1_700_002_002_000_i64,
                    "updateMembers": [{ "id": "333", "dName": "Chi" }]
                }
            }))
            .await
            .unwrap();
        assert_eq!(sub.next().await["type"], "group_event");
        assert!(tokio::time::timeout(Duration::from_millis(40), sub.next()).await.is_err());
        let (hist2, _) = store.history("group", "grp-dedup-2", 10, 0, None).unwrap();
        assert_eq!(hist2.len(), 1);
        assert_eq!(hist2[0]["text"], "Bình đã gỡ quyền phó nhóm của Chi");

        // cmd=603 độc lập (chưa có groupMsgs) vẫn tạo lịch sử tin hệ thống
        ingress
            .handle(json!({
                "_ws_cmd": 603,
                "data": {
                    "groupId": "grp-603-only",
                    "act": "update_name",
                    "sourceId": "222",
                    "sourceName": "Bình",
                    "ts": 1_700_003_000_000_i64,
                    "groupName": "Nhóm Mới"
                }
            }))
            .await
            .unwrap();
        let ev3a = sub.next().await;
        let ev3b = sub.next().await;
        let types3 = [ev3a["type"].as_str().unwrap(), ev3b["type"].as_str().unwrap()];
        assert!(types3.contains(&"group_event") && types3.contains(&"message"), "{types3:?}");
        let (hist3, _) = store.history("group", "grp-603-only", 10, 0, None).unwrap();
        assert_eq!(hist3.len(), 1);
        assert_eq!(hist3[0]["kind"], "system");
        assert_eq!(hist3[0]["text"], "Bình đã đổi tên nhóm thành Nhóm Mới");
    }

    #[test]
    fn group_update_description_reads_root_desc_before_extra_info() {
        let msgs = messages(
            &json!({
                "groupMsgs": [
                    {
                        "msgId": "upd-desc-1",
                        "uidFrom": "own-1",
                        "idTo": "grp-1",
                        "msgType": "group.update",
                        "ts": 1_700_000_900_000_i64,
                        "content": {
                            "sourceId": "own-1",
                            "desc": "Nội quy nhóm",
                            "extraInfo": { "updateType": 3 }
                        }
                    },
                    {
                        "msgId": "upd-desc-2",
                        "uidFrom": "own-1",
                        "idTo": "grp-1",
                        "msgType": "group.update",
                        "ts": 1_700_000_901_000_i64,
                        "content": {
                            "sourceId": "own-1",
                            "desc": "",
                            "extraInfo": { "updateType": 3 }
                        }
                    }
                ]
            }),
            "own-1",
        );
        assert_eq!(msgs[0]["kind"], "system");
        assert_eq!(msgs[0]["text"], "Bạn đã cập nhật mô tả nhóm");
        assert_eq!(msgs[1]["kind"], "system");
        assert_eq!(msgs[1]["text"], "Bạn đã xóa mô tả nhóm");
    }

    #[tokio::test]
    async fn ingress_persists_conversation_ttl_and_resolves_system_names() {
        let root = crate::test_support::Fixture::new();
        let store = Arc::new(Store::open(&root.0, "own-1").unwrap());
        let book = Arc::new(ContactBook::default());
        book.update_contacts(&json!({
            "friends": { "rows": [{ "id": "333", "name": "Hải" }] },
            "groups": { "rows": [{ "id": "grp-9", "name": "Nhóm 9" }] }
        }));
        store.set_contacts(book.clone());
        let hub = Arc::new(EventHub::default());
        let sub = hub.subscribe(None).unwrap();
        let hooks = Webhooks::open(&root.0, &json!({}));
        let ingress = Ingress::new(store.clone(), hub, hooks, "own-1".into());
        ingress.set_contacts(book);

        let batch = json!({
            "groupMsgs": [{
                "msgId": "sys-ttl-grp",
                "uidFrom": "333",
                "idTo": "grp-9",
                "msgType": "webchat",
                "layoutType": 1,
                "ts": 1_700_000_800_000_i64,
                "content": {
                    "params": {
                        "msg": { "vi": "%1$s đặt thời gian tự xóa là %2$s." },
                        "highLightsV2": [
                            { "uid": "333", "dpn": "", "type": 0 },
                            { "uid": "0", "dpn": "1 ngày", "type": 0 }
                        ],
                        "actions": [{ "actionType": "action.open.setting.disappear.msg" }]
                    }
                }
            }]
        });
        let stats = ingress.handle_from_with_stats(batch, "ws:test").await.unwrap();
        assert_eq!(stats.messages, 1);

        let ev1 = sub.next().await;
        let ev2 = sub.next().await;
        let ttl_ev = if ev1["type"] == "auto_delete_ttl" { ev1 } else { ev2 };
        assert_eq!(ttl_ev["type"], "auto_delete_ttl");
        assert_eq!(ttl_ev["thread_type"], "group");
        assert_eq!(ttl_ev["thread_id"], "grp-9");
        assert_eq!(ttl_ev["ttl"], 86_400_000_i64);

        assert_eq!(
            store.get_conversation_ttl("group", "grp-9").unwrap(),
            Some(86_400_000_i64)
        );
        let threads = store.threads().unwrap();
        assert_eq!(threads[0]["auto_delete_ttl"], 86_400_000_i64);

        let (hist, _) = store.history("group", "grp-9", 10, 0, None).unwrap();
        assert_eq!(hist[0]["kind"], "system");
        assert_eq!(hist[0]["text"], "Hải đặt thời gian tự xóa là 1 ngày.");
        assert_eq!(hist[0]["sender_name"], "");
    }

    #[test]
    fn auto_delete_system_messages_attach_auto_delete_notice() {
        let data = json!({
            "msgs": [
                {
                    "msgId": "ad-on-1",
                    "uidFrom": "peer-1",
                    "idTo": "own-1",
                    "msgType": "msginfo.actionlist",
                    "ts": 1_700_000_600_000_i64,
                    "content": {
                        "params": {
                            "dName": "An",
                            "time": "1 ngày",
                            "msg": { "vi": "%1$s đã đặt thời gian tự xóa tin nhắn là %2$s" }
                        }
                    }
                },
                {
                    "msgId": "ad-off-1",
                    "uidFrom": "peer-1",
                    "idTo": "own-1",
                    "msgType": "nf4",
                    "ts": 1_700_000_601_000_i64,
                    "content": "An đã tắt tin nhắn tự xóa"
                },
                {
                    "msgId": "ad-plain-1",
                    "uidFrom": "peer-1",
                    "idTo": "own-1",
                    "msgType": "webchat",
                    "ts": 1_700_000_602_000_i64,
                    "content": "bạn tắt tin nhắn tự xóa đi"
                }
            ]
        });
        let msgs = messages(&data, "own-1");
        assert_eq!(msgs.len(), 3);
        assert_eq!(msgs[0]["kind"], "system");
        assert_eq!(msgs[0]["auto_delete_notice"], json!({"state": "on", "source": "zalo"}));
        assert_eq!(msgs[1]["kind"], "system");
        assert_eq!(msgs[1]["auto_delete_notice"], json!({"state": "off", "source": "zalo"}));
        assert_eq!(msgs[2]["kind"], "text");
        assert!(msgs[2].get("auto_delete_notice").is_none());

        let raw_off = auto_delete_notice_info(
            "msginfo.actionlist",
            "system",
            &json!({}),
            &json!({"message": "An đã tắt tin nhắn tự xóa"}),
            "",
        );
        assert_eq!(raw_off, Some(json!({"state": "off", "source": "zalo"})));

        let raw_stop = auto_delete_notice_info(
            "nf4",
            "system",
            &json!({}),
            &json!({"text": "An đã ngừng tin nhắn tự xóa"}),
            "",
        );
        assert_eq!(raw_stop, Some(json!({"state": "off", "source": "zalo"})));

        let raw_cancel = auto_delete_notice_info(
            "nf4",
            "system",
            &json!({}),
            &json!({"body": "An đã hủy tin nhắn tự xóa"}),
            "",
        );
        assert_eq!(raw_cancel, Some(json!({"state": "off", "source": "zalo"})));

        let raw_change = auto_delete_notice_info(
            "msginfo.actionlist",
            "system",
            &json!({}),
            &json!({"message": "An đã thay đổi thời gian tự xóa tin nhắn"}),
            "",
        );
        assert_eq!(raw_change, Some(json!({"state": "change", "source": "zalo"})));

        let raw_update = auto_delete_notice_info(
            "nf4",
            "system",
            &json!({}),
            &json!({"text": "Update disappearing messages"}),
            "",
        );
        assert_eq!(raw_update, Some(json!({"state": "change", "source": "zalo"})));

        let name_with_off = auto_delete_notice_info(
            "nf4",
            "system",
            &json!({}),
            &json!({"message": "Geoff đã đặt thời gian tự xóa tin nhắn là 1 ngày"}),
            "",
        );
        assert_eq!(name_with_off, Some(json!({"state": "on", "source": "zalo"})));
    }

    fn test_mobile_contact_book(dir: &std::path::Path) -> Arc<ContactBook> {
        let id_map = Arc::new(crate::mobile::id_map::IdMapStore::open(dir));
        id_map
            .upsert_manual(
                crate::mobile::id_map::IdKind::User,
                "7000000000000000699",
                "699000111",
                None,
                1_700_000_000.0,
            )
            .unwrap();
        id_map
            .upsert_manual(
                crate::mobile::id_map::IdKind::User,
                "7000000000000000222",
                "699000222",
                None,
                1_700_000_000.0,
            )
            .unwrap();
        let book = Arc::new(ContactBook::default());
        book.set_id_map(id_map);
        book.set_own_mobile_uid("699000999");
        book.update_contacts(&json!({
            "friends": {
                "rows": [
                    { "id": "7000000000000000699", "name": "Trần Minh" },
                    { "id": "7000000000000000222", "name": "Lê Hoa" }
                ]
            },
            "groups": {
                "rows": [
                    { "id": "grp-mob-1", "name": "Nhóm Mobile" }
                ]
            }
        }));
        book
    }

    #[tokio::test]
    async fn group_add_admin_real_mobile_uid_empty_content_resolves_actor_via_id_map() {
        let root = crate::test_support::Fixture::new();
        let own_pc = "own-pc-1";
        let book = test_mobile_contact_book(&root.0);

        let batch = json!({
            "groupMsgs": [{
                "msgId": "mob-add-admin-1",
                "uidFrom": "699000111",
                "idTo": "grp-mob-1",
                "dName": "",
                "msgType": "group.add.admin",
                "ts": 1_700_001_100_000_i64,
                "content": {}
            }]
        });

        let mut msg = messages(&batch, own_pc).remove(0);
        let missing = crate::system_events::resolve_system_event_names(&mut msg, own_pc, Some(&book));
        assert_eq!(msg["kind"], "system");
        assert_eq!(msg["text"], "Trần Minh đã bổ nhiệm phó nhóm");
        assert_eq!(msg["system_event"]["actor_id"], "7000000000000000699");
        assert_eq!(msg["system_event"]["target_ids"], json!([]));
        assert_eq!(
            msg["system_event"]["highlights"],
            json!([{ "text": "Trần Minh", "uid": "7000000000000000699", "bold": true }])
        );
        assert_eq!(msg["sender_name"], "");
        assert!(missing.is_empty(), "expected no missing uids, got {missing:?}");

        let store = Arc::new(Store::open(&root.0, own_pc).unwrap());
        store.set_contacts(book.clone());
        let hub = Arc::new(EventHub::default());
        let hooks = Webhooks::open(&root.0, &json!({}));
        let ingress = Ingress::new(store.clone(), hub, hooks, own_pc.into());
        ingress.set_contacts(book);

        let stats = ingress.handle_from_with_stats(batch, "phone_sync").await.unwrap();
        assert_eq!(stats.messages, 1);
        let (hist, _) = store.history("group", "grp-mob-1", 10, 0, None).unwrap();
        assert_eq!(hist.len(), 1);
        assert_eq!(hist[0]["text"], "Trần Minh đã bổ nhiệm phó nhóm");
        assert_eq!(hist[0]["system_event"]["actor_id"], "7000000000000000699");
        assert_eq!(hist[0]["system_event"]["target_ids"], json!([]));
        assert_eq!(
            hist[0]["system_event"]["highlights"],
            json!([{ "text": "Trần Minh", "uid": "7000000000000000699", "bold": true }])
        );
        assert_eq!(hist[0]["sender_name"], "");
    }

    #[test]
    fn group_all_event_types_resolve_mobile_uid_from_and_own_mobile_uid() {
        let root = crate::test_support::Fixture::new();
        let own_pc = "own-pc-1";
        let book = test_mobile_contact_book(&root.0);

        let cases: [(&str, Value, &str, &str); 13] = [
            (
                "group.add.admin",
                json!({}),
                "Trần Minh đã bổ nhiệm phó nhóm",
                "Bạn đã bổ nhiệm phó nhóm",
            ),
            (
                "group.remove.admin",
                json!({}),
                "Trần Minh đã thay đổi quyền phó nhóm",
                "Bạn đã thay đổi quyền phó nhóm",
            ),
            (
                "group.change.owner",
                json!({}),
                "Trần Minh đã chuyển quyền trưởng nhóm",
                "Bạn đã chuyển quyền trưởng nhóm",
            ),
            (
                "group.join.v2",
                json!({}),
                "Trần Minh đã tham gia nhóm",
                "Bạn đã tham gia nhóm",
            ),
            (
                "group.leave",
                json!({}),
                "Trần Minh đã rời khỏi nhóm",
                "Bạn đã rời khỏi nhóm",
            ),
            (
                "group.force.leave.v2",
                json!({}),
                "Trần Minh đã xóa thành viên khỏi nhóm",
                "Bạn đã xóa thành viên khỏi nhóm",
            ),
            (
                "group.update.block",
                json!({}),
                "Trần Minh đã chặn thành viên",
                "Bạn đã chặn thành viên",
            ),
            (
                "group.update",
                json!({ "updateType": 0 }),
                "Trần Minh đã đổi tên nhóm",
                "Bạn đã đổi tên nhóm",
            ),
            (
                "group.update.setting",
                json!({}),
                "Trần Minh đã cập nhật cài đặt nhóm",
                "Bạn đã cập nhật cài đặt nhóm",
            ),
            (
                "group.update.topic",
                json!({}),
                "Trần Minh đã ghim tin nhắn",
                "Bạn đã ghim tin nhắn",
            ),
            (
                "group.note",
                json!({}),
                "Trần Minh đã cập nhật ghi chú nhóm",
                "Bạn đã cập nhật ghi chú nhóm",
            ),
            (
                "group.reminder",
                json!({}),
                "Trần Minh đã cập nhật nhắc hẹn nhóm",
                "Bạn đã cập nhật nhắc hẹn nhóm",
            ),
            (
                "chat.sync.theme",
                json!({}),
                "Trần Minh đã đổi chủ đề trò chuyện",
                "Bạn đã đổi chủ đề trò chuyện",
            ),
        ];

        for (idx, (msg_type, content, expected_friend, expected_own)) in cases.iter().enumerate() {
            let friend_batch = json!({
                "groupMsgs": [{
                    "msgId": format!("mob-ev-friend-{idx}"),
                    "uidFrom": "699000111",
                    "idTo": "grp-mob-1",
                    "dName": "",
                    "msgType": msg_type,
                    "ts": 1_700_001_200_000_i64 + (idx as i64) * 1_000_i64,
                    "content": content
                }]
            });
            let mut friend_msg = messages(&friend_batch, own_pc).remove(0);
            let missing_friend =
                crate::system_events::resolve_system_event_names(&mut friend_msg, own_pc, Some(&book));
            assert_eq!(friend_msg["kind"], "system", "msg_type={msg_type}");
            assert_eq!(friend_msg["text"], *expected_friend, "msg_type={msg_type}");
            assert_eq!(
                friend_msg["system_event"]["actor_id"],
                "7000000000000000699",
                "msg_type={msg_type}"
            );
            assert!(
                missing_friend.is_empty(),
                "msg_type={msg_type} missing={missing_friend:?}"
            );

            let own_batch = json!({
                "groupMsgs": [{
                    "msgId": format!("mob-ev-own-{idx}"),
                    "uidFrom": "699000999",
                    "idTo": "grp-mob-1",
                    "dName": "",
                    "msgType": msg_type,
                    "ts": 1_700_001_300_000_i64 + (idx as i64) * 1_000_i64,
                    "content": content
                }]
            });
            let mut own_msg = messages(&own_batch, own_pc).remove(0);
            let missing_own =
                crate::system_events::resolve_system_event_names(&mut own_msg, own_pc, Some(&book));
            assert_eq!(own_msg["kind"], "system", "msg_type={msg_type}");
            assert_eq!(own_msg["text"], *expected_own, "msg_type={msg_type}");
            assert_eq!(
                own_msg["system_event"]["actor_id"],
                own_pc,
                "msg_type={msg_type}"
            );
            assert!(
                missing_own.is_empty(),
                "msg_type={msg_type} missing={missing_own:?}"
            );
        }
    }

    #[test]
    fn group_event_with_full_content_and_mobile_targets_preserved() {
        let root = crate::test_support::Fixture::new();
        let own_pc = "own-pc-1";
        let book = test_mobile_contact_book(&root.0);

        let batch_self_target = json!({
            "groupMsgs": [{
                "msgId": "mob-full-self-1",
                "uidFrom": "699000111",
                "idTo": "grp-mob-1",
                "dName": "",
                "msgType": "group.add.admin",
                "ts": 1_700_001_400_000_i64,
                "content": {
                    "sourceId": "699000111",
                    "updateMems": [{ "id": "699000999" }]
                }
            }]
        });
        let mut msg_self = messages(&batch_self_target, own_pc).remove(0);
        let missing_self =
            crate::system_events::resolve_system_event_names(&mut msg_self, own_pc, Some(&book));
        assert_eq!(msg_self["text"], "Trần Minh đã bổ nhiệm bạn làm phó nhóm");
        assert_eq!(msg_self["system_event"]["actor_id"], "7000000000000000699");
        assert_eq!(msg_self["system_event"]["target_ids"], json!([own_pc]));
        assert!(missing_self.is_empty());

        let batch_other_target = json!({
            "groupMsgs": [{
                "msgId": "mob-full-other-1",
                "uidFrom": "699000111",
                "idTo": "grp-mob-1",
                "dName": "",
                "msgType": "group.add.admin",
                "ts": 1_700_001_401_000_i64,
                "content": {
                    "sourceId": "699000111",
                    "updateMems": [{ "id": "699000222" }]
                }
            }]
        });
        let mut msg_other = messages(&batch_other_target, own_pc).remove(0);
        let missing_other =
            crate::system_events::resolve_system_event_names(&mut msg_other, own_pc, Some(&book));
        assert_eq!(msg_other["text"], "Trần Minh đã bổ nhiệm Lê Hoa làm phó nhóm");
        assert_eq!(msg_other["system_event"]["actor_id"], "7000000000000000699");
        assert_eq!(
            msg_other["system_event"]["target_ids"],
            json!(["7000000000000000222"])
        );
        assert!(missing_other.is_empty());
    }

    #[test]
    fn heal_recovers_group_targets_from_params_ext_and_is_idempotent() {
        let old_msg = json!({
            "id": "heal-ext-1",
            "kind": "system",
            "text": "Đã bổ nhiệm phó nhóm",
            "sender_name": "",
            "time": 1_700_001_500_i64,
            "thread_type": "group",
            "thread_id": "grp-1",
            "system_event": {
                "icon": "key",
                "highlights": [],
                "section_header": null,
                "section_pos": null,
                "action": null,
                "actor_id": null,
                "target_ids": []
            },
            "raw": {
                "msgId": "heal-ext-1",
                "uidFrom": "222",
                "idTo": "grp-1",
                "dName": "Bình",
                "msgType": "group.add.admin",
                "ts": 1_700_001_500_000_i64,
                "content": {},
                "paramsExt": json!({
                    "updateMems": [{ "id": "333", "dName": "Chi" }]
                }).to_string()
            }
        });
        assert!(crate::system_events::needs_system_heal(&old_msg));
        let healed = heal(&old_msg, "own-1");
        assert_eq!(healed["kind"], "system");
        assert_eq!(healed["text"], "Bình đã bổ nhiệm Chi làm phó nhóm");
        assert_eq!(healed["system_event"]["target_ids"], json!(["333"]));
        assert!(!crate::system_events::needs_system_heal(&healed));

        let empty_targets_msg = json!({
            "id": "heal-empty-1",
            "kind": "system",
            "text": "Bình đã bổ nhiệm phó nhóm",
            "sender_name": "",
            "time": 1_700_001_501_i64,
            "thread_type": "group",
            "thread_id": "grp-1",
            "system_event": {
                "icon": "key",
                "highlights": [{ "text": "Bình", "uid": "222", "bold": true }],
                "section_header": null,
                "section_pos": null,
                "action": null,
                "actor_id": "222",
                "target_ids": []
            },
            "raw": {
                "msgId": "heal-empty-1",
                "uidFrom": "222",
                "idTo": "grp-1",
                "dName": "Bình",
                "msgType": "group.add.admin",
                "ts": 1_700_001_501_000_i64,
                "content": {}
            }
        });
        assert!(!crate::system_events::needs_system_heal(&empty_targets_msg));
    }

    fn test_mobile_contact_book_with_group(dir: &std::path::Path) -> Arc<ContactBook> {
        let id_map = Arc::new(crate::mobile::id_map::IdMapStore::open(dir));
        id_map
            .upsert_manual(
                crate::mobile::id_map::IdKind::User,
                "7000000000000000699",
                "699000111",
                None,
                1_700_000_000.0,
            )
            .unwrap();
        id_map
            .upsert_manual(
                crate::mobile::id_map::IdKind::User,
                "7000000000000000222",
                "699000222",
                None,
                1_700_000_000.0,
            )
            .unwrap();
        id_map
            .upsert_manual(
                crate::mobile::id_map::IdKind::Group,
                "3133000000000001234",
                "900008001",
                None,
                1_700_000_000.0,
            )
            .unwrap();
        let book = Arc::new(ContactBook::default());
        book.set_id_map(id_map);
        book.set_own_mobile_uid("699000999");
        book.update_contacts(&json!({
            "friends": {
                "rows": [
                    { "id": "7000000000000000699", "name": "Trần Minh" },
                    { "id": "7000000000000000222", "name": "Lê Hoa" }
                ]
            },
            "groups": {
                "rows": [
                    { "id": "grp-mob-1", "name": "Nhóm Mobile" },
                    { "id": "3133000000000001234", "name": "AI học hỏi" }
                ]
            }
        }));
        book
    }

    #[tokio::test]
    async fn group_add_admin_mobile_group_alias_uid_from_empty_content_leaves_actor_empty_and_uses_text_data_sender_id() {
        let root = crate::test_support::Fixture::new();
        let own_pc = "own-pc-1";
        let book = test_mobile_contact_book_with_group(&root.0);

        // Ca (a): uidFrom là mã mobile của nhóm, content rỗng -> không gán actor, không đòi profile mã nhóm.
        let batch_a = json!({
            "groupMsgs": [{
                "msgId": "mob-grp-alias-a",
                "uidFrom": "900008001",
                "idTo": "3133000000000001234",
                "dName": "AI học hỏi",
                "msgType": "group.add.admin",
                "ts": 1_700_002_000_000_i64,
                "content": {}
            }]
        });
        let mut msg_a = messages(&batch_a, own_pc).remove(0);
        let missing_a =
            crate::system_events::resolve_system_event_names(&mut msg_a, own_pc, Some(&book));
        assert_eq!(msg_a["kind"], "system");
        assert_eq!(msg_a["system_event"]["actor_id"], Value::Null);
        assert_eq!(msg_a["text"], "Đã bổ nhiệm phó nhóm");
        assert_eq!(msg_a["system_event"]["highlights"], json!([]));
        assert!(missing_a.is_empty(), "expected no missing uids, got {missing_a:?}");

        let store = Arc::new(Store::open(&root.0, own_pc).unwrap());
        store.set_contacts(book.clone());
        let hub = Arc::new(EventHub::default());
        let hooks = Webhooks::open(&root.0, &json!({}));
        let ingress = Ingress::new(store.clone(), hub, hooks, own_pc.into());
        ingress.set_contacts(book.clone());

        let stats_a = ingress.handle_from_with_stats(batch_a, "phone_sync").await.unwrap();
        assert_eq!(stats_a.messages, 1);
        let (hist_a, _) = store
            .history("group", "3133000000000001234", 10, 0, None)
            .unwrap();
        assert_eq!(hist_a.len(), 1);
        assert_eq!(hist_a[0]["kind"], "system");
        assert_eq!(hist_a[0]["system_event"]["actor_id"], Value::Null);
        assert_eq!(hist_a[0]["text"], "Đã bổ nhiệm phó nhóm");
        assert_eq!(hist_a[0]["system_event"]["highlights"], json!([]));

        // Ca (b): uidFrom là mã nhóm nhưng text.data.senderId & updateMems có đủ người gửi và mục tiêu.
        let batch_b = json!({
            "groupMsgs": [{
                "msgId": "mob-grp-alias-b",
                "uidFrom": "900008001",
                "idTo": "3133000000000001234",
                "dName": "AI học hỏi",
                "msgType": "group.add.admin",
                "ts": 1_700_002_001_000_i64,
                "content": {},
                "text": {
                    "type": "group.add.admin",
                    "data": {
                        "senderId": "699000111",
                        "updateMems": [{ "id": "699000999" }]
                    }
                }
            }]
        });
        let mut msg_b = messages(&batch_b, own_pc).remove(0);
        let missing_b =
            crate::system_events::resolve_system_event_names(&mut msg_b, own_pc, Some(&book));
        assert_eq!(msg_b["kind"], "system");
        assert_eq!(msg_b["system_event"]["actor_id"], "7000000000000000699");
        assert_eq!(msg_b["system_event"]["target_ids"], json!([own_pc]));
        assert_eq!(msg_b["text"], "Trần Minh đã bổ nhiệm bạn làm phó nhóm");
        assert_eq!(
            msg_b["system_event"]["highlights"],
            json!([
                { "text": "Trần Minh", "uid": "7000000000000000699", "bold": true },
                { "text": "bạn", "uid": own_pc, "bold": false }
            ])
        );
        assert!(missing_b.is_empty(), "expected no missing uids, got {missing_b:?}");

        let stats_b = ingress.handle_from_with_stats(batch_b, "phone_sync").await.unwrap();
        assert_eq!(stats_b.messages, 1);
        let (hist_b, _) = store
            .history("group", "3133000000000001234", 10, 0, None)
            .unwrap();
        let stored_b = hist_b
            .iter()
            .find(|m| m["id"] == "mob-grp-alias-b")
            .expect("expected mob-grp-alias-b in history");
        assert_eq!(stored_b["system_event"]["actor_id"], "7000000000000000699");
        assert_eq!(stored_b["system_event"]["target_ids"], json!([own_pc]));
        assert_eq!(stored_b["text"], "Trần Minh đã bổ nhiệm bạn làm phó nhóm");
        assert_eq!(
            stored_b["system_event"]["highlights"],
            json!([
                { "text": "Trần Minh", "uid": "7000000000000000699", "bold": true },
                { "text": "bạn", "uid": own_pc, "bold": false }
            ])
        );
    }

    #[test]
    fn heal_clears_group_alias_actor_and_recomputes_text_and_highlights() {
        let root = crate::test_support::Fixture::new();
        let own_pc = "own-pc-1";
        let book = test_mobile_contact_book_with_group(&root.0);

        // Ca (a): tin cũ lưu actor_id là mobile group alias.
        let old_a = json!({
            "id": "heal-alias-a",
            "kind": "system",
            "text": "900008001 đã bổ nhiệm phó nhóm",
            "sender_name": "",
            "time": 1_700_002_100_i64,
            "thread_type": "group",
            "thread_id": "3133000000000001234",
            "system_event": {
                "icon": "key",
                "highlights": [{ "text": "900008001", "uid": "900008001", "bold": true }],
                "section_header": null,
                "section_pos": null,
                "action": null,
                "actor_id": "900008001",
                "target_ids": []
            },
            "raw": {
                "msgId": "heal-alias-a",
                "uidFrom": "900008001",
                "idTo": "3133000000000001234",
                "dName": "AI học hỏi",
                "msgType": "group.add.admin",
                "ts": 1_700_002_100_000_i64,
                "content": {}
            }
        });
        assert!(crate::system_events::needs_system_heal_with_book(&old_a, Some(&book)));
        let healed_a = heal_with_book(&old_a, own_pc, Some(&book));
        assert_eq!(healed_a["system_event"]["actor_id"], Value::Null);
        assert_eq!(healed_a["system_event"]["highlights"], json!([]));
        assert_eq!(healed_a["text"], "Đã bổ nhiệm phó nhóm");
        assert!(!crate::system_events::needs_system_heal_with_book(&healed_a, Some(&book)));

        // Ca (b): tin cũ có actor_id == idTo (không cần ContactBook).
        let old_b = json!({
            "id": "heal-alias-b",
            "kind": "system",
            "text": "3133000000000001234 đã bổ nhiệm phó nhóm",
            "sender_name": "",
            "time": 1_700_002_101_i64,
            "thread_type": "group",
            "thread_id": "3133000000000001234",
            "system_event": {
                "icon": "key",
                "highlights": [{ "text": "3133000000000001234", "uid": "3133000000000001234", "bold": true }],
                "section_header": null,
                "section_pos": null,
                "action": null,
                "actor_id": "3133000000000001234",
                "target_ids": []
            },
            "raw": {
                "msgId": "heal-alias-b",
                "uidFrom": "3133000000000001234",
                "idTo": "3133000000000001234",
                "dName": "AI học hỏi",
                "msgType": "group.add.admin",
                "ts": 1_700_002_101_000_i64,
                "content": {}
            }
        });
        assert!(crate::system_events::needs_system_heal(&old_b));
        let healed_b = heal(&old_b, own_pc);
        assert_eq!(healed_b["system_event"]["actor_id"], Value::Null);
        assert_eq!(healed_b["system_event"]["highlights"], json!([]));
        assert_eq!(healed_b["text"], "Đã bổ nhiệm phó nhóm");
        assert!(!crate::system_events::needs_system_heal(&healed_b));

        // Ca (c): tin cũ có actor_id là alias nhóm nhưng raw.text.data.senderId có người gửi thật.
        let old_c = json!({
            "id": "heal-alias-c",
            "kind": "system",
            "text": "900008001 đã bổ nhiệm phó nhóm",
            "sender_name": "",
            "time": 1_700_002_102_i64,
            "thread_type": "group",
            "thread_id": "3133000000000001234",
            "system_event": {
                "icon": "key",
                "highlights": [{ "text": "900008001", "uid": "900008001", "bold": true }],
                "section_header": null,
                "section_pos": null,
                "action": null,
                "actor_id": "900008001",
                "target_ids": []
            },
            "raw": {
                "msgId": "heal-alias-c",
                "uidFrom": "900008001",
                "idTo": "3133000000000001234",
                "dName": "AI học hỏi",
                "msgType": "group.add.admin",
                "ts": 1_700_002_102_000_i64,
                "content": {},
                "text": {
                    "type": "group.add.admin",
                    "data": {
                        "senderId": "699000111"
                    }
                }
            }
        });
        assert!(crate::system_events::needs_system_heal_with_book(&old_c, Some(&book)));
        let healed_c = heal_with_book(&old_c, own_pc, Some(&book));
        assert_eq!(healed_c["system_event"]["actor_id"], "7000000000000000699");
        assert_eq!(healed_c["text"], "Trần Minh đã bổ nhiệm phó nhóm");
        assert_eq!(
            healed_c["system_event"]["highlights"],
            json!([{ "text": "Trần Minh", "uid": "7000000000000000699", "bold": true }])
        );
        assert!(!crate::system_events::needs_system_heal_with_book(&healed_c, Some(&book)));
        assert_eq!(heal_with_book(&healed_c, own_pc, Some(&book)), healed_c);
    }

    #[test]
    fn group_targets_only_use_update_mems_ignoring_params_ext_members_on_ingest_and_heal() {
        let root = crate::test_support::Fixture::new();
        let own_pc = "own-pc-1";
        let book = test_mobile_contact_book_with_group(&root.0);

        // Ingest: có cả content.updateMems và paramsExt.members -> chỉ nhận updateMems.
        let batch = json!({
            "groupMsgs": [{
                "msgId": "targets-update-mems-1",
                "uidFrom": "699000999",
                "idTo": "3133000000000001234",
                "dName": "",
                "msgType": "group.add.admin",
                "ts": 1_700_002_200_000_i64,
                "content": {
                    "updateMems": [{ "id": "699000222" }]
                },
                "paramsExt": json!({
                    "members": [{ "id": "699000111" }]
                }).to_string()
            }]
        });
        let mut msg = messages(&batch, own_pc).remove(0);
        let missing =
            crate::system_events::resolve_system_event_names(&mut msg, own_pc, Some(&book));
        assert!(missing.is_empty(), "expected no missing uids, got {missing:?}");
        assert_eq!(msg["system_event"]["target_ids"], json!(["7000000000000000222"]));
        assert_eq!(msg["text"], "Bạn đã bổ nhiệm Lê Hoa làm phó nhóm");
        assert!(
            !msg["system_event"]["target_ids"]
                .as_array()
                .unwrap()
                .iter()
                .any(|v| v == "7000000000000000699")
        );

        // Heal với raw.text.data.updateMems + raw.paramsExt.members -> chỉ khôi phục updateMems.
        let old_recover = json!({
            "id": "heal-targets-update-mems-1",
            "kind": "system",
            "text": "Bạn đã bổ nhiệm phó nhóm",
            "sender_name": "",
            "time": 1_700_002_201_i64,
            "thread_type": "group",
            "thread_id": "3133000000000001234",
            "system_event": {
                "icon": "key",
                "highlights": [{ "text": "Bạn", "uid": own_pc, "bold": true }],
                "section_header": null,
                "section_pos": null,
                "action": null,
                "actor_id": own_pc,
                "target_ids": []
            },
            "raw": {
                "msgId": "heal-targets-update-mems-1",
                "uidFrom": "699000999",
                "idTo": "3133000000000001234",
                "dName": "",
                "msgType": "group.add.admin",
                "ts": 1_700_002_201_000_i64,
                "content": {},
                "text": {
                    "type": "group.add.admin",
                    "data": {
                        "updateMems": [{ "id": "699000222" }]
                    }
                },
                "paramsExt": json!({
                    "members": [{ "id": "699000111" }]
                }).to_string()
            }
        });
        assert!(crate::system_events::needs_system_heal(&old_recover));
        let healed = heal_with_book(&old_recover, own_pc, Some(&book));
        assert_eq!(healed["system_event"]["target_ids"], json!(["7000000000000000222"]));
        assert_eq!(healed["text"], "Bạn đã bổ nhiệm Lê Hoa làm phó nhóm");
        assert!(!crate::system_events::needs_system_heal_with_book(&healed, Some(&book)));

        // Heal khi chỉ có raw.paramsExt.members -> không heal và target_ids vẫn rỗng.
        let old_members_only = json!({
            "id": "heal-targets-members-only-1",
            "kind": "system",
            "text": "Lê Hoa đã bổ nhiệm phó nhóm",
            "sender_name": "",
            "time": 1_700_002_202_i64,
            "thread_type": "group",
            "thread_id": "3133000000000001234",
            "system_event": {
                "icon": "key",
                "highlights": [{ "text": "Lê Hoa", "uid": "7000000000000000222", "bold": true }],
                "section_header": null,
                "section_pos": null,
                "action": null,
                "actor_id": "7000000000000000222",
                "target_ids": []
            },
            "raw": {
                "msgId": "heal-targets-members-only-1",
                "uidFrom": "7000000000000000222",
                "idTo": "3133000000000001234",
                "dName": "Lê Hoa",
                "msgType": "group.add.admin",
                "ts": 1_700_002_202_000_i64,
                "content": {},
                "paramsExt": json!({
                    "members": [{ "id": "699000111" }]
                }).to_string()
            }
        });
        assert!(!crate::system_events::needs_system_heal(&old_members_only));
        assert!(!crate::system_events::needs_system_heal_with_book(&old_members_only, Some(&book)));
        let unchanged = heal_with_book(&old_members_only, own_pc, Some(&book));
        assert_eq!(unchanged["system_event"]["target_ids"], json!([]));
    }

    #[tokio::test]
    async fn ingress_enrichment_publishes_rebuilt_system_event_text_and_highlights_over_sse() {
        let root = crate::test_support::Fixture::new();
        let own_pc = "own-pc-1";
        let book = test_mobile_contact_book_with_group(&root.0);

        let store = Arc::new(Store::open(&root.0, own_pc).unwrap());
        store.set_contacts(book.clone());
        let hub = Arc::new(EventHub::default());
        let sub = hub.subscribe(None).unwrap();
        let hooks = Webhooks::open(&root.0, &json!({}));
        let ingress = Ingress::new(store.clone(), hub, hooks, own_pc.into());
        ingress.set_contacts(book);

        let batch1 = json!({
            "groupMsgs": [{
                "msgId": "sse-sys-1",
                "uidFrom": "699000111",
                "idTo": "3133000000000001234",
                "dName": "",
                "msgType": "group.add.admin",
                "ts": 1_700_002_300_000_i64,
                "content": {}
            }]
        });
        let s1 = ingress.handle_from_with_stats(batch1, "phone_sync").await.unwrap();
        assert_eq!((s1.messages, s1.enriched), (1, 0));
        let ev1 = sub.next().await;
        assert_eq!(ev1["type"], "message");
        assert_eq!(ev1["msg"]["text"], "Trần Minh đã bổ nhiệm phó nhóm");

        let batch2 = json!({
            "groupMsgs": [{
                "msgId": "sse-sys-1",
                "uidFrom": "",
                "idTo": "3133000000000001234",
                "dName": "",
                "msgType": "group.add.admin",
                "ts": 1_700_002_300_000_i64,
                "content": {
                    "updateMems": [{ "id": "699000999" }]
                }
            }]
        });
        let s2 = ingress.handle_from_with_stats(batch2, "phone_sync").await.unwrap();
        assert_eq!((s2.messages, s2.enriched), (0, 1));

        let ev = sub.next().await;
        assert_eq!(ev["type"], "message");
        assert_eq!(ev["msg"]["text"], "Trần Minh đã bổ nhiệm bạn làm phó nhóm");
        assert_eq!(ev["msg"]["system_event"]["actor_id"], "7000000000000000699");
        assert_eq!(ev["msg"]["system_event"]["target_ids"], json!([own_pc]));
        assert_eq!(
            ev["msg"]["system_event"]["highlights"],
            json!([
                { "text": "Trần Minh", "uid": "7000000000000000699", "bold": true },
                { "text": "bạn", "uid": own_pc, "bold": false }
            ])
        );
    }

    #[tokio::test]
    async fn ingress_enrichment_merges_raw_text_data_and_persists_across_reopen() {
        let root = crate::test_support::Fixture::new();
        let own_pc = "own-pc-1";
        let book = test_mobile_contact_book_with_group(&root.0);

        let store = Arc::new(Store::open(&root.0, own_pc).unwrap());
        store.set_contacts(book.clone());
        let hub = Arc::new(EventHub::default());
        let sub = hub.subscribe(None).unwrap();
        let hooks = Webhooks::open(&root.0, &json!({}));
        let ingress = Ingress::new(store.clone(), hub, hooks, own_pc.into());
        ingress.set_contacts(book.clone());

        let batch1 = json!({
            "groupMsgs": [{
                "msgId": "sse-merge-raw-text-1",
                "uidFrom": "900008001",
                "idTo": "3133000000000001234",
                "dName": "AI học hỏi",
                "msgType": "group.add.admin",
                "ts": 1_700_002_350_000_i64,
                "content": {},
                "text": {
                    "type": "group.add.admin",
                    "data": {
                        "senderId": "699000111"
                    }
                }
            }]
        });
        let s1 = ingress.handle_from_with_stats(batch1, "phone_sync").await.unwrap();
        assert_eq!((s1.messages, s1.enriched), (1_usize, 0_usize));
        let ev1 = sub.next().await;
        assert_eq!(ev1["type"], "message");
        assert_eq!(ev1["msg"]["text"], "Trần Minh đã bổ nhiệm phó nhóm");

        let batch2 = json!({
            "groupMsgs": [{
                "msgId": "sse-merge-raw-text-1",
                "uidFrom": "900008001",
                "idTo": "3133000000000001234",
                "dName": "AI học hỏi",
                "msgType": "group.add.admin",
                "ts": 1_700_002_350_000_i64,
                "content": {},
                "text": {
                    "type": "group.add.admin",
                    "data": {
                        "updateMems": [{ "id": "699000999" }]
                    }
                }
            }]
        });
        let s2 = ingress.handle_from_with_stats(batch2, "phone_sync").await.unwrap();
        assert_eq!((s2.messages, s2.enriched), (0_usize, 1_usize));

        let ev = sub.next().await;
        assert_eq!(ev["type"], "message");
        assert_eq!(ev["msg"]["text"], "Trần Minh đã bổ nhiệm bạn làm phó nhóm");
        assert_eq!(ev["msg"]["system_event"]["actor_id"], "7000000000000000699");
        assert_eq!(ev["msg"]["system_event"]["target_ids"], json!([own_pc]));
        assert_eq!(
            ev["msg"]["system_event"]["highlights"],
            json!([
                { "text": "Trần Minh", "uid": "7000000000000000699", "bold": true },
                { "text": "bạn", "uid": own_pc, "bold": false }
            ])
        );

        drop(ingress);
        drop(store);

        let reopened = Store::open(&root.0, own_pc).unwrap();
        reopened.set_contacts(book);
        let (hist, _) = reopened
            .history("group", "3133000000000001234", 10_usize, 0_usize, None)
            .unwrap();
        assert_eq!(hist.len(), 1_usize);
        assert_eq!(hist[0]["raw"]["text"]["data"]["senderId"], "699000111");
        assert_eq!(
            hist[0]["raw"]["text"]["data"]["updateMems"],
            json!([{ "id": "699000999" }])
        );
        assert_eq!(hist[0]["text"], "Trần Minh đã bổ nhiệm bạn làm phó nhóm");
        assert_eq!(hist[0]["system_event"]["actor_id"], "7000000000000000699");
        assert_eq!(hist[0]["system_event"]["target_ids"], json!([own_pc]));
    }

    #[test]
    fn group_system_event_missing_id_to_rejects_uid_from_group_actor_on_ingest_and_heal() {
        let root = crate::test_support::Fixture::new();
        let own_pc = "own-pc-1";
        let book = test_mobile_contact_book_with_group(&root.0);

        // (a) Ingest: thiếu idTo, uidFrom là group id -> actor_id null.
        let batch = json!({
            "groupMsgs": [{
                "msgId": "missing-idto-1",
                "uidFrom": "3133000000000001234",
                "dName": "AI học hỏi",
                "msgType": "group.add.admin",
                "ts": 1_700_002_400_000_i64,
                "content": {}
            }]
        });
        let msg = messages(&batch, own_pc).remove(0);
        assert_eq!(msg["thread_id"], "3133000000000001234");
        assert_eq!(msg["system_event"]["actor_id"], Value::Null);
        assert_eq!(msg["text"], "Đã bổ nhiệm phó nhóm");

        // (b) Heal không có book: thiếu idTo, uidFrom == thread_id.
        let old_missing_idto_a = json!({
            "id": "missing-idto-heal-a",
            "kind": "system",
            "text": "3133000000000001234 đã bổ nhiệm phó nhóm",
            "sender_name": "",
            "time": 1_700_002_401_i64,
            "thread_type": "group",
            "thread_id": "3133000000000001234",
            "system_event": {
                "icon": "key",
                "highlights": [{ "text": "3133000000000001234", "uid": "3133000000000001234", "bold": true }],
                "section_header": null,
                "section_pos": null,
                "action": null,
                "actor_id": "3133000000000001234",
                "target_ids": []
            },
            "raw": {
                "msgId": "missing-idto-heal-a",
                "uidFrom": "3133000000000001234",
                "dName": "AI học hỏi",
                "msgType": "group.add.admin",
                "ts": 1_700_002_401_000_i64,
                "content": {}
            }
        });
        assert!(crate::system_events::needs_system_heal(&old_missing_idto_a));
        let healed_a = heal(&old_missing_idto_a, own_pc);
        assert_eq!(healed_a["system_event"]["actor_id"], Value::Null);
        assert_eq!(healed_a["text"], "Đã bổ nhiệm phó nhóm");
        assert!(!crate::system_events::needs_system_heal(&healed_a));

        // (c) Heal có book: thiếu idTo, uidFrom là mobile group alias.
        let old_missing_idto_b = json!({
            "id": "missing-idto-heal-b",
            "kind": "system",
            "text": "900008001 đã bổ nhiệm phó nhóm",
            "sender_name": "",
            "time": 1_700_002_402_i64,
            "thread_type": "group",
            "thread_id": "3133000000000001234",
            "system_event": {
                "icon": "key",
                "highlights": [{ "text": "900008001", "uid": "900008001", "bold": true }],
                "section_header": null,
                "section_pos": null,
                "action": null,
                "actor_id": "900008001",
                "target_ids": []
            },
            "raw": {
                "msgId": "missing-idto-heal-b",
                "uidFrom": "900008001",
                "dName": "AI học hỏi",
                "msgType": "group.add.admin",
                "ts": 1_700_002_402_000_i64,
                "content": {}
            }
        });
        assert!(crate::system_events::needs_system_heal_with_book(&old_missing_idto_b, Some(&book)));
        let healed_b = heal_with_book(&old_missing_idto_b, own_pc, Some(&book));
        assert_eq!(healed_b["system_event"]["actor_id"], Value::Null);
        assert_eq!(healed_b["text"], "Đã bổ nhiệm phó nhóm");
        assert!(!crate::system_events::needs_system_heal_with_book(&healed_b, Some(&book)));
    }

    #[test]
    fn group_targets_prefer_mobile_text_data_update_mems_and_preserve_pc_content_members() {
        let root = crate::test_support::Fixture::new();
        let own_pc = "own-pc-1";
        let book = test_mobile_contact_book_with_group(&root.0);

        // (a) Mobile có cả raw.text.data.updateMems và raw.content.updateMembers -> ưu tiên text.data.updateMems.
        let mob_batch = json!({
            "groupMsgs": [{
                "msgId": "mob-prefer-text-data-1",
                "uidFrom": "699000999",
                "idTo": "3133000000000001234",
                "dName": "",
                "msgType": "group.add.admin",
                "ts": 1_700_002_500_000_i64,
                "content": {
                    "updateMembers": [{ "id": "699000111" }]
                },
                "text": {
                    "type": "group.add.admin",
                    "data": {
                        "updateMems": [{ "id": "699000222" }]
                    }
                }
            }]
        });
        let mut mob_msg = messages(&mob_batch, own_pc).remove(0);
        let missing =
            crate::system_events::resolve_system_event_names(&mut mob_msg, own_pc, Some(&book));
        assert!(missing.is_empty(), "expected no missing uids, got {missing:?}");
        assert_eq!(mob_msg["system_event"]["target_ids"], json!(["7000000000000000222"]));
        assert_eq!(mob_msg["text"], "Bạn đã bổ nhiệm Lê Hoa làm phó nhóm");

        // (b) PC/Web chỉ có raw.content.members -> giữ nguyên target_ids khi ingest & heal.
        let pc_batch = json!({
            "groupMsgs": [{
                "msgId": "pc-content-members-1",
                "uidFrom": "111",
                "idTo": "3133000000000001234",
                "dName": "An",
                "msgType": "group.add.admin",
                "ts": 1_700_002_501_000_i64,
                "content": {
                    "members": [{ "id": "333", "dName": "Chi" }]
                }
            }]
        });
        let pc_msg = messages(&pc_batch, own_pc).remove(0);
        assert_eq!(pc_msg["system_event"]["target_ids"], json!(["333"]));
        assert_eq!(pc_msg["text"], "An đã bổ nhiệm Chi làm phó nhóm");

        let old_pc = json!({
            "id": "pc-content-members-heal-1",
            "kind": "system",
            "text": "An đã bổ nhiệm phó nhóm",
            "sender_name": "",
            "time": 1_700_002_502_i64,
            "thread_type": "group",
            "thread_id": "3133000000000001234",
            "system_event": {
                "icon": "key",
                "highlights": [{ "text": "An", "uid": "111", "bold": true }],
                "section_header": null,
                "section_pos": null,
                "action": null,
                "actor_id": "111",
                "target_ids": []
            },
            "raw": {
                "msgId": "pc-content-members-heal-1",
                "uidFrom": "111",
                "idTo": "3133000000000001234",
                "dName": "An",
                "msgType": "group.add.admin",
                "ts": 1_700_002_502_000_i64,
                "content": {
                    "members": [{ "id": "333", "dName": "Chi" }]
                }
            }
        });
        assert!(crate::system_events::needs_system_heal(&old_pc));
        let healed_pc = heal(&old_pc, own_pc);
        assert_eq!(healed_pc["system_event"]["target_ids"], json!(["333"]));
        assert_eq!(healed_pc["text"], "An đã bổ nhiệm Chi làm phó nhóm");
        assert!(!crate::system_events::needs_system_heal(&healed_pc));
    }

    #[test]
    fn group_poll_template_rejects_group_alias_in_highlights_and_group_dname_fallback() {
        let root = crate::test_support::Fixture::new();
        let own_pc = "own-pc-1";
        let book = test_mobile_contact_book_with_group(&root.0);

        // (a) highLightsV2 chứa alias nhóm + dName nhóm -> loại actor & xóa uid highlight.
        let batch_a = json!({
            "groupMsgs": [{
                "msgId": "poll-alias-a",
                "uidFrom": "900008001",
                "idTo": "3133000000000001234",
                "dName": "AI học hỏi",
                "msgType": "group.poll",
                "ts": 1_700_002_600_000_i64,
                "content": {
                    "params": json!({
                        "msg": { "vi": "%1$s tạo cuộc bình chọn mới: %2$s" },
                        "question": "Ăn gì?",
                        "highLightsV2": [{ "uid": "900008001", "dpn": "AI học hỏi" }]
                    }).to_string()
                }
            }]
        });
        let mut msg_a = messages(&batch_a, own_pc).remove(0);
        let missing_a =
            crate::system_events::resolve_system_event_names(&mut msg_a, own_pc, Some(&book));
        assert!(missing_a.is_empty(), "expected no missing uids, got {missing_a:?}");
        assert_eq!(msg_a["system_event"]["actor_id"], Value::Null);
        assert_eq!(msg_a["system_event"]["target_ids"], json!([]));
        assert_eq!(msg_a["text"], "Ai đó tạo cuộc bình chọn mới: Ăn gì?");
        assert_eq!(msg_a["system_event"]["highlights"][0]["uid"], "");

        // (b) Cùng group.poll nhưng có raw.text.data.senderId thật.
        let batch_b = json!({
            "groupMsgs": [{
                "msgId": "poll-alias-b",
                "uidFrom": "900008001",
                "idTo": "3133000000000001234",
                "dName": "AI học hỏi",
                "msgType": "group.poll",
                "ts": 1_700_002_601_000_i64,
                "content": {
                    "params": json!({
                        "msg": { "vi": "%1$s tạo cuộc bình chọn mới: %2$s" },
                        "question": "Ăn gì?",
                        "highLightsV2": [{ "uid": "900008001", "dpn": "AI học hỏi" }]
                    }).to_string()
                },
                "text": {
                    "type": "group.poll",
                    "data": {
                        "senderId": "699000111"
                    }
                }
            }]
        });
        let mut msg_b = messages(&batch_b, own_pc).remove(0);
        let missing_b =
            crate::system_events::resolve_system_event_names(&mut msg_b, own_pc, Some(&book));
        assert!(missing_b.is_empty(), "expected no missing uids, got {missing_b:?}");
        assert_eq!(msg_b["system_event"]["actor_id"], "7000000000000000699");
        assert_eq!(msg_b["text"], "Trần Minh tạo cuộc bình chọn mới: Ăn gì?");

        // (c) Không có highLightsV2, uidFrom là alias nhóm, dName là tên nhóm -> fallback "Ai đó".
        let batch_c = json!({
            "groupMsgs": [{
                "msgId": "poll-alias-c",
                "uidFrom": "900008001",
                "idTo": "3133000000000001234",
                "dName": "AI học hỏi",
                "msgType": "group.poll",
                "ts": 1_700_002_602_000_i64,
                "content": {
                    "params": json!({
                        "msg": { "vi": "%1$s tạo cuộc bình chọn mới: %2$s" },
                        "question": "Ăn gì?"
                    }).to_string()
                }
            }]
        });
        let mut msg_c = messages(&batch_c, own_pc).remove(0);
        let missing_c =
            crate::system_events::resolve_system_event_names(&mut msg_c, own_pc, Some(&book));
        assert!(missing_c.is_empty(), "expected no missing uids, got {missing_c:?}");
        assert_eq!(msg_c["system_event"]["actor_id"], Value::Null);
        assert_eq!(msg_c["text"], "Ai đó tạo cuộc bình chọn mới: Ăn gì?");
    }

    #[tokio::test]
    async fn stop_disappearing_notice_resets_ttl_invokes_invalidate_and_strips_notice_ttl() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        let root = crate::test_support::Fixture::new();
        let store = Arc::new(Store::open(&root.0, "own-1").unwrap());
        let hub = Arc::new(EventHub::default());
        let sub = hub.subscribe(None).unwrap();
        let hooks = Webhooks::open(&root.0, &json!({}));
        let ingress = Ingress::new(store.clone(), hub, hooks, "own-1".into());
        let invalidate_hits = Arc::new(AtomicUsize::new(0));
        let hits_cb = invalidate_hits.clone();
        ingress.set_ttl_invalidate(Arc::new(move || {
            hits_cb.fetch_add(1, Ordering::AcqRel);
        }));

        let cases = [
            (
                "grp-al",
                json!({
                    "groupMsgs": [{
                        "msgId": "stop-al-1",
                        "uidFrom": "own-1",
                        "idTo": "grp-al",
                        "msgType": "msginfo.actionlist",
                        "ttl": 86_400_000_i64,
                        "ts": 1_700_000_100_000_i64,
                        "content": {
                            "params": {
                                "msg": "Bạn ngừng Tin nhắn tự xóa."
                            }
                        }
                    }]
                }),
            ),
            (
                "grp-45",
                json!({
                    "groupMsgs": [{
                        "msgId": "stop-45-1",
                        "uidFrom": "own-1",
                        "idTo": "grp-45",
                        "msgType": "45",
                        "ttl": 86_400_000_i64,
                        "ts": 1_700_000_200_000_i64,
                        "content": "Bạn ngừng Tin nhắn tự xóa."
                    }]
                }),
            ),
            (
                "grp-wc",
                json!({
                    "groupMsgs": [{
                        "msgId": "stop-wc-1",
                        "uidFrom": "own-1",
                        "idTo": "grp-wc",
                        "msgType": "webchat",
                        "layoutType": 1,
                        "ttl": 86_400_000_i64,
                        "ts": 1_700_000_300_000_i64,
                        "content": "Bạn ngừng Tin nhắn tự xóa."
                    }]
                }),
            ),
            (
                "grp-sec2",
                json!({
                    "groupMsgs": [{
                        "msgId": "stop-sec2-1",
                        "uidFrom": "own-1",
                        "idTo": "grp-sec2",
                        "msgType": "webchat",
                        "layoutType": 1,
                        "ttl": 86_400_000_i64,
                        "ts": 1_700_000_400_000_i64,
                        "content": {
                            "action": "msginfo.actionlist",
                            "ttl_section": 2,
                            "params": {
                                "ttl": 86_400_000_i64,
                                "msg": { "vi": "Bạn ngừng Tin nhắn tự xóa." },
                                "actions": [{ "actionType": "action.open.setting.disappear.msg" }]
                            }
                        }
                    }]
                }),
            ),
            (
                "grp-45-ngung",
                json!({
                    "groupMsgs": [{
                        "msgId": "stop-45-ngung-1",
                        "uidFrom": "own-1",
                        "idTo": "grp-45-ngung",
                        "msgType": "45",
                        "ttl": 86_400_000_i64,
                        "ts": 1_700_000_420_000_i64,
                        "content": "Bạn ngưng Tin nhắn tự xóa."
                    }]
                }),
            ),
            (
                "grp-al-ngung",
                json!({
                    "groupMsgs": [{
                        "msgId": "stop-al-ngung-1",
                        "uidFrom": "own-1",
                        "idTo": "grp-al-ngung",
                        "msgType": "msginfo.actionlist",
                        "ttl": 86_400_000_i64,
                        "ts": 1_700_000_440_000_i64,
                        "content": {
                            "params": {
                                "msg": "Bạn ngưng Tin nhắn tự xóa."
                            }
                        }
                    }]
                }),
            ),
            (
                "grp-45-en",
                json!({
                    "groupMsgs": [{
                        "msgId": "stop-45-en-1",
                        "uidFrom": "own-1",
                        "idTo": "grp-45-en",
                        "msgType": "45",
                        "ttl": 86_400_000_i64,
                        "ts": 1_700_000_460_000_i64,
                        "content": "You stopped disappearing messages."
                    }]
                }),
            ),
            (
                "grp-al-en",
                json!({
                    "groupMsgs": [{
                        "msgId": "stop-al-en-1",
                        "uidFrom": "own-1",
                        "idTo": "grp-al-en",
                        "msgType": "msginfo.actionlist",
                        "ttl": 86_400_000_i64,
                        "ts": 1_700_000_480_000_i64,
                        "content": {
                            "params": {
                                "msg": "You stopped disappearing messages."
                            }
                        }
                    }]
                }),
            ),
            (
                "grp-wc-stale-ttl",
                json!({
                    "groupMsgs": [{
                        "msgId": "stop-wc-stale-1",
                        "uidFrom": "own-1",
                        "idTo": "grp-wc-stale-ttl",
                        "msgType": "webchat",
                        "layoutType": 1,
                        "ttl": 86_400_000_i64,
                        "ts": 1_700_000_490_000_i64,
                        "content": {
                            "action": "msginfo.actionlist",
                            "params": {
                                "ttl": 86_400_000_i64,
                                "msg": { "vi": "Bạn ngừng Tin nhắn tự xóa." },
                                "actions": [{ "actionType": "action.open.setting.disappear.msg" }]
                            }
                        }
                    }]
                }),
            ),
        ];

        for (idx, (thread_id, batch)) in cases.into_iter().enumerate() {
            assert!(
                store
                    .set_conversation_ttl("group", thread_id, 86_400_000_i64, 1_700_000_000.0)
                    .unwrap()
            );
            let stats = ingress.handle_from_with_stats(batch, "ws:test").await.unwrap();
            assert_eq!(stats.messages, 1, "thread_id={thread_id}");
            assert_eq!(
                store.get_conversation_ttl("group", thread_id).unwrap(),
                Some(0_i64),
                "thread_id={thread_id}"
            );
            assert_eq!(invalidate_hits.load(Ordering::Acquire), idx + 1);

            let ev1 = sub.next().await;
            let ev2 = sub.next().await;
            let ttl_ev = if ev1["type"] == "auto_delete_ttl" { ev1 } else { ev2 };
            assert_eq!(ttl_ev["type"], "auto_delete_ttl");
            assert_eq!(ttl_ev["thread_type"], "group");
            assert_eq!(ttl_ev["thread_id"], thread_id);
            assert_eq!(ttl_ev["ttl"], 0_i64);

            let (hist, _) = store.history("group", thread_id, 10, 0, None).unwrap();
            assert_eq!(hist[0]["kind"], "system");
            assert!(hist[0].get("ttl").is_none(), "notice must not keep ttl: {:?}", hist[0]);
            assert_eq!(hist[0]["auto_delete_notice"]["state"], "off");
            if thread_id == "grp-wc-stale-ttl" {
                assert_eq!(hist[0]["system_event"]["ttl_ms"], 0_i64);
            }
        }

        // Plain webchat lưu cũ (chưa có layoutType) được heal() nâng cấp thành thông báo hệ thống tắt tự xóa và bỏ ttl.
        let legacy_plain_stop = json!({
            "id": "stop-legacy-plain-1",
            "kind": "text",
            "text": "Bạn ngừng Tin nhắn tự xóa.",
            "sender_name": "Tôi",
            "time": 1_700_000_500_i64,
            "ttl": 86_400_000_i64,
            "thread_type": "group",
            "thread_id": "grp-legacy",
            "raw": {
                "msgId": "stop-legacy-plain-1",
                "cliMsgId": "9009",
                "uidFrom": "own-1",
                "idTo": "grp-legacy",
                "ts": 1_700_000_500_000_i64,
                "msgType": "webchat",
                "content": "Bạn ngừng Tin nhắn tự xóa.",
                "ttl": 86_400_000_i64
            }
        });
        assert!(crate::system_events::needs_system_heal(&legacy_plain_stop));
        let healed = heal(&legacy_plain_stop, "own-1");
        assert_eq!(healed["kind"], "system");
        assert_eq!(healed["system_event"]["ttl_ms"], 0_i64);
        assert_eq!(healed["auto_delete_notice"]["state"], "off");
        assert!(healed.get("ttl").is_none());
    }

    #[test]
    fn parse_ttl_change_ms_prefers_stop_text_over_stale_positive_ttl() {
        assert_eq!(
            crate::system_events::parse_ttl_change_ms(
                &json!({"ttl": 86_400_000_i64}),
                "Bạn ngừng Tin nhắn tự xóa."
            ),
            Some(0_i64)
        );
        assert_eq!(
            crate::system_events::parse_ttl_change_ms(
                &json!({"ttl": 86_400_000_i64}),
                "You stopped disappearing messages."
            ),
            Some(0_i64)
        );
        assert_eq!(
            crate::system_events::parse_ttl_change_ms(
                &json!({"days": 0_i64, "ttl": 86_400_000_i64}),
                ""
            ),
            Some(0_i64)
        );
        assert_eq!(
            crate::system_events::parse_ttl_change_ms(
                &json!({"ttl": 86_400_000_i64}),
                "Bạn đặt thời gian tự xóa là 1 ngày."
            ),
            Some(86_400_000_i64)
        );

        let raw_no_sec2 = json!({
            "msgId": "wc-no-sec2-1",
            "uidFrom": "own-1",
            "idTo": "grp-1",
            "msgType": "webchat",
            "layoutType": 1,
            "ttl": 86_400_000_i64,
            "content": {
                "action": "msginfo.actionlist",
                "params": {
                    "ttl": 86_400_000_i64,
                    "msg": { "vi": "Bạn ngừng Tin nhắn tự xóa." },
                    "actions": [{ "actionType": "action.open.setting.disappear.msg" }]
                }
            }
        });
        let ev = crate::system_events::normalize_system_event(
            "webchat",
            &raw_no_sec2,
            &raw_no_sec2["content"],
            "own-1",
            None,
        )
        .unwrap();
        assert_eq!(ev.meta["ttl_ms"], 0_i64);
    }
}
