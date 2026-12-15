use std::collections::HashSet;
use serde_json::{Value, json};
use crate::{
    store::first,
    zalo::{
        contacts::{ContactBook, is_valid_display_name},
        cursor::text,
    },
};

#[derive(Debug, Clone)]
pub struct NormalizedSystemEvent {
    pub text: String,
    pub meta: Value,
    pub ttl_change_ms: Option<i64>,
}

#[derive(Debug, Clone)]
struct HighlightEntry {
    text: String,
    uid: String,
    bold: bool,
}

impl HighlightEntry {
    fn to_json(&self) -> Value {
        json!({
            "text": self.text,
            "uid": self.uid,
            "bold": self.bold,
        })
    }
}

fn parsed(value: &Value) -> Value {
    value
        .as_str()
        .and_then(|s| serde_json::from_str(s).ok())
        .unwrap_or_else(|| value.clone())
}

fn first_text(value: &Value, keys: &[&str]) -> String {
    keys.iter()
        .map(|&k| text(&value[k]))
        .find(|s| !s.trim().is_empty())
        .unwrap_or_default()
}

fn parse_i64_val(v: Option<&Value>) -> Option<i64> {
    let val = v?;
    match val {
        Value::Number(n) => n
            .as_i64()
            .or_else(|| n.as_u64().and_then(|u| i64::try_from(u).ok())),
        Value::String(s) => s.trim().parse::<i64>().ok(),
        _ => None,
    }
}

fn parse_bool_val(v: Option<&Value>) -> Option<bool> {
    match v? {
        Value::Bool(b) => Some(*b),
        Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                Some(i != 0_i64)
            } else if let Some(u) = n.as_u64() {
                Some(u != 0_u64)
            } else {
                None
            }
        }
        Value::String(s) => match s.trim().to_ascii_lowercase().as_str() {
            "1" | "true" | "yes" => Some(true),
            "0" | "false" | "no" => Some(false),
            _ => None,
        },
        _ => None,
    }
}

fn is_clean_name(name: &str, id: &str) -> bool {
    let trimmed = name.trim();
    is_valid_display_name(trimmed, id)
        && trimmed != "Ai đó"
        && trimmed != "ai đó"
        && trimmed != "sendBubbleMessage"
}

fn clean_opt_name(name: &str, id: &str) -> Option<String> {
    let trimmed = name.trim();
    is_clean_name(trimmed, id).then(|| trimmed.to_owned())
}

fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468_i64;
    let era = z.div_euclid(146_097_i64);
    let doe = z.rem_euclid(146_097_i64) as u64;
    let yoe = (doe - doe / 1_460_u64 + doe / 36_524_u64 - doe / 146_096_u64) / 365_u64;
    let y = (yoe as i64) + era * 400_i64;
    let doy = doe - (365_u64 * yoe + yoe / 4_u64 - yoe / 100_u64);
    let mp = (5_u64 * doy + 2_u64) / 153_u64;
    let d = doy - (153_u64 * mp + 2_u64) / 5_u64 + 1_u64;
    let m = if mp < 10_u64 { mp + 3_u64 } else { mp - 9_u64 };
    let y = y + if m <= 2_u64 { 1_i64 } else { 0_i64 };
    (y, m as u32, d as u32)
}

fn format_vn_hm_dmy(ts: i64) -> String {
    if ts <= 0_i64 {
        return String::new();
    }
    let secs = if ts >= 100_000_000_000_i64 {
        ts.div_euclid(1_000_i64)
    } else {
        ts
    };
    let total_secs = secs.saturating_add(7_i64 * 3_600_i64);
    let days = total_secs.div_euclid(86_400_i64);
    let secs_of_day = total_secs.rem_euclid(86_400_i64);
    let hour = secs_of_day / 3_600_i64;
    let minute = (secs_of_day % 3_600_i64) / 60_i64;
    let (year, month, day) = civil_from_days(days);
    format!("{hour:02}:{minute:02} {day:02}/{month:02}/{year:04}")
}

/// Định dạng thời lượng tin nhắn tự xóa theo APK `g8n.java:19-49` + `d27.java:699-746`.
pub fn format_ttl_duration_vi(ttl_ms: i64) -> String {
    if ttl_ms <= 0_i64 {
        return "Tắt".to_owned();
    }
    const DAY_MS: i64 = 86_400_000_i64;
    const HOUR_MS: i64 = 3_600_000_i64;
    const MIN_MS: i64 = 60_000_i64;
    const SEC_MS: i64 = 1_000_i64;

    if ttl_ms % DAY_MS == 0_i64 {
        format!("{} ngày", ttl_ms / DAY_MS)
    } else if ttl_ms % HOUR_MS == 0_i64 {
        format!("{} giờ", ttl_ms / HOUR_MS)
    } else if ttl_ms % MIN_MS == 0_i64 {
        format!("{} phút", ttl_ms / MIN_MS)
    } else if ttl_ms >= DAY_MS {
        format!("{} ngày", ttl_ms / DAY_MS)
    } else if ttl_ms >= HOUR_MS {
        format!("{} giờ", ttl_ms / HOUR_MS)
    } else if ttl_ms >= MIN_MS {
        format!("{} phút", ttl_ms / MIN_MS)
    } else {
        let secs = (ttl_ms / SEC_MS).max(1_i64);
        format!("{secs} giây")
    }
}

fn normalize_ttl_number(raw: i64) -> Option<i64> {
    if raw < 0_i64 {
        return None;
    }
    if raw == 0_i64 {
        return Some(0_i64);
    }
    if matches!(
        raw,
        3_600_i64 | 43_200_i64 | 86_400_i64 | 604_800_i64 | 1_209_600_i64 | 2_592_000_i64
    ) {
        return Some(raw.saturating_mul(1_000_i64));
    }
    if raw > 2_592_000_i64 || (raw >= 1_000_i64 && raw % 1_000_i64 == 0_i64) {
        return Some(raw);
    }
    None
}

/// Trích thời lượng tự xóa (ms) từ payload hoặc chuỗi gợi ý tiếng Việt.
pub fn parse_ttl_change_ms(val: &Value, text_hint: &str) -> Option<i64> {
    let parsed_val = parsed(val);
    let sub_params = parsed(&parsed_val["params"]);
    let sub_action = parsed(&parsed_val["actionData"]);
    let sub_setting = parsed(&parsed_val["setting"]);
    let sub_extra = parsed(&parsed_val["extraInfo"]);
    let sub_custom = parsed(&sub_params["customMsg"]);
    let sub_data = parsed(&parsed_val["data"]);
    let p_action = parsed(&sub_params["actionData"]);
    let p_setting = parsed(&sub_params["setting"]);
    let p_extra = parsed(&sub_params["extraInfo"]);
    let v_act0 = parsed(&parsed(&parsed_val["actions"])[0]["actionData"]);
    let p_act0 = parsed(&parsed(&sub_params["actions"])[0]["actionData"]);

    let sources = [
        &parsed_val,
        &sub_action,
        &sub_setting,
        &sub_extra,
        &sub_params,
        &p_action,
        &p_setting,
        &p_extra,
        &sub_custom,
        &sub_data,
        &v_act0,
        &p_act0,
    ];

    for src in &sources {
        if !src.is_object() {
            continue;
        }
        if parse_i64_val(src.get("days")) == Some(0_i64) {
            return Some(0_i64);
        }
        for key in ["ttl", "newTtl", "new_ttl", "duration"] {
            if parse_i64_val(src.get(key)) == Some(0_i64) {
                return Some(0_i64);
            }
        }
    }

    let norm = text_hint.trim().to_lowercase().replace("xoá", "xóa");
    if !norm.is_empty()
        && (norm.contains("tắt tin nhắn tự xóa")
            || norm.contains("ngừng tin nhắn tự xóa")
            || norm.contains("ngưng tin nhắn tự xóa")
            || norm.contains("ngừng tự xóa")
            || norm.contains("ngưng tự xóa")
            || norm.contains("hủy tin nhắn tự xóa")
            || norm.contains("huỷ tin nhắn tự xóa")
            || norm.contains("hủy tự xóa")
            || norm.contains("huỷ tự xóa")
            || norm.contains("không tự xóa")
            || norm.contains("tắt tự xóa")
            || norm.contains("turned off disappearing")
            || norm.contains("disabled disappearing")
            || norm.contains("stopped disappearing")
            || norm.contains("stop disappearing"))
    {
        return Some(0_i64);
    }

    for src in &sources {
        if !src.is_object() {
            continue;
        }
        if let Some(days) = parse_i64_val(src.get("days"))
            && days > 0_i64
        {
            return Some(days.saturating_mul(86_400_000_i64));
        }
        for key in ["ttl", "newTtl", "new_ttl", "duration"] {
            if let Some(raw) = parse_i64_val(src.get(key))
                && raw > 0_i64
                && let Some(ms) = normalize_ttl_number(raw)
            {
                return Some(ms);
            }
        }
    }

    if norm.is_empty() {
        return None;
    }

    let words: Vec<&str> = norm.split_whitespace().collect();
    for pair in words.windows(2) {
        let Ok(n) = pair[0].parse::<i64>() else {
            continue;
        };
        if n <= 0_i64 {
            continue;
        }
        let unit = pair[1].trim_end_matches(|c: char| !c.is_alphanumeric());
        match unit {
            "ngày" | "day" | "days" => return Some(n.saturating_mul(86_400_000_i64)),
            "giờ" | "hour" | "hours" => return Some(n.saturating_mul(3_600_000_i64)),
            "phút" | "minute" | "minutes" => return Some(n.saturating_mul(60_000_i64)),
            "giây" | "second" | "seconds" => return Some(n.saturating_mul(1_000_i64)),
            _ => {}
        }
    }
    None
}

pub fn is_system_msg_type(msg_type: &str, raw: &Value, content: &Value) -> bool {
    if msg_type.starts_with("group.") {
        return true;
    }
    if matches!(
        msg_type,
        "chat.sync.theme" | "chat.ttl" | "chat.disappear" | "chat.notify" | "chat.group.event"
    ) {
        return true;
    }
    let c = parsed(content);
    let params = c.get("params").map(parsed).unwrap_or(Value::Null);
    match msg_type {
        "webchat" => {
            if parse_i64_val(raw.get("layoutType")) == Some(1_i64)
                || parse_i64_val(c.get("layoutType")) == Some(1_i64)
            {
                return true;
            }
            if !c.is_object() {
                return false;
            }
            let action = text(&c["action"]);
            if action.starts_with("msginfo")
                || action.starts_with("chat.tip")
                || action.starts_with("show.profile")
                || action.starts_with("recommened.fst")
            {
                return true;
            }
            let has_msg_obj = params.get("msg").is_some_and(Value::is_object);
            let has_meta = params.get("highLightsV2").is_some_and(|v| !v.is_null())
                || params.get("actions").is_some_and(|v| !v.is_null())
                || params.get("ttl_section").is_some_and(|v| !v.is_null())
                || c.get("ttl_section").is_some_and(|v| !v.is_null())
                || params.get("iconType").is_some_and(|v| !v.is_null())
                || c.get("iconType").is_some_and(|v| !v.is_null());
            has_msg_obj && has_meta
        }
        "chat.webcontent" | "chat.webcontent.v2" => params
            .get("customMsg")
            .map(parsed)
            .is_some_and(|v| v.is_object()),
        "chat.ecard" => {
            parse_i64_val(params.get("ecard_msg_info")) == Some(1_i64)
                || parse_bool_val(params.get("ecard_msg_info")) == Some(true)
        }
        _ => false,
    }
}

fn pick_localized_msg(v: &Value) -> String {
    if let Some(s) = v.as_str() {
        let t = s.trim();
        if !t.is_empty() && t != "sendBubbleMessage" {
            return t.to_owned();
        }
        return String::new();
    }
    let Some(obj) = v.as_object() else {
        return String::new();
    };
    for lang in ["vi", "en"] {
        if let Some(s) = obj.get(lang).and_then(Value::as_str) {
            let t = s.trim();
            if !t.is_empty() && t != "sendBubbleMessage" {
                return t.to_owned();
            }
        }
    }
    for val in obj.values() {
        if let Some(s) = val.as_str() {
            let t = s.trim();
            if !t.is_empty() && t != "sendBubbleMessage" {
                return t.to_owned();
            }
        }
    }
    String::new()
}

fn text_looks_like_ttl(rendered: &str, template: &str) -> bool {
    for candidate in [rendered, template] {
        let lower = candidate.to_lowercase().replace("xoá", "xóa");
        if lower.contains("tin nhắn tự xóa")
            || lower.contains("thời gian tự xóa")
            || lower.contains("tắt tự xóa")
            || lower.contains("không tự xóa")
            || lower.contains("ngừng tự xóa")
            || lower.contains("ngưng tự xóa")
            || lower.contains("disappear")
        {
            return true;
        }
    }
    false
}

fn canonicalize_uid(uid: &str, own: &str, book: Option<&ContactBook>) -> String {
    let t = uid.trim();
    if t.is_empty() || t == "0" || t == "-1" {
        return t.to_owned();
    }
    book.map_or_else(|| t.to_owned(), |b| b.canonicalize_user_id(t, own))
}

fn resolve_user_name(
    uid: &str,
    own: &str,
    book: Option<&ContactBook>,
    inline_candidates: &[&str],
) -> Option<String> {
    let raw_uid = uid.trim();
    if raw_uid.is_empty() || raw_uid == "0" {
        return None;
    }
    let canon_uid = canonicalize_uid(raw_uid, own, book);
    if !own.is_empty() && (canon_uid == own || raw_uid == own) {
        return Some("Bạn".to_owned());
    }
    if let Some(name) = book.and_then(|b| {
        b.name("user", &canon_uid)
            .or_else(|| (canon_uid != raw_uid).then(|| b.name("user", raw_uid)).flatten())
    }) {
        return Some(name);
    }
    for cand in inline_candidates {
        if let Some(name) = clean_opt_name(cand, &canon_uid)
            && is_clean_name(cand, raw_uid)
        {
            return Some(name);
        }
    }
    None
}

fn raw_text_data_container(raw: &Value) -> Option<Value> {
    let text_val = raw.get("text")?;
    let text_obj = parsed(text_val);
    let data_raw = text_obj.get("data")?;
    let data_val = parsed(data_raw);
    if data_val.as_object().is_some_and(|obj| !obj.is_empty()) {
        Some(data_val)
    } else {
        None
    }
}

fn extra_raw_containers(raw: &Value, parsed_content: &Value) -> Vec<Value> {
    let mut out = Vec::new();
    let raw_text_data = raw_text_data_container(raw);
    let candidates = [
        parsed_content.get("data"),
        parsed_content.get("extra"),
        raw_text_data.as_ref(),
        raw.get("paramsExt"),
        raw.get("extraData"),
        raw.get("propertyExt"),
        raw.get("data"),
        raw.get("params"),
        raw.get("extraInfo"),
    ];
    for val in candidates.into_iter().flatten() {
        if val.is_null() {
            continue;
        }
        let p = parsed(val);
        if p.as_object().is_some_and(|obj| !obj.is_empty()) {
            out.push(p);
        }
    }
    out
}

fn collect_group_ids(
    raw: &Value,
    parsed_content: &Value,
    params: &Value,
    extra_containers: &[Value],
    is_group: bool,
    extra_thread_id: Option<&str>,
) -> Vec<String> {
    let mut out = Vec::new();
    if let Some(tid) = extra_thread_id {
        push_unique_id(&mut out, tid);
    }
    let raw_keys: &[&str] = if is_group {
        &["idTo", "to", "groupId", "gId", "grid"]
    } else {
        &["groupId", "gId", "grid"]
    };
    for k in raw_keys {
        let val = text(&raw[*k]);
        push_unique_id(&mut out, &val);
    }
    for container in [parsed_content, params]
        .into_iter()
        .chain(extra_containers.iter())
    {
        for k in ["groupId", "gId", "grid"] {
            let val = text(&container[k]);
            push_unique_id(&mut out, &val);
        }
    }
    out
}

fn is_group_alias(candidate: &str, group_ids: &[String], book: Option<&ContactBook>) -> bool {
    let c = candidate.trim();
    if c.is_empty() || c == "0" || c == "-1" {
        return false;
    }
    group_ids
        .iter()
        .any(|g| c == g.as_str() || book.is_some_and(|b| b.is_same_group_id(c, g)))
}

fn extract_actor_id(
    parsed_content: &Value,
    params: &Value,
    raw: &Value,
    extra_containers: &[Value],
    is_group: bool,
    own: &str,
    book: Option<&ContactBook>,
    group_thread_id: Option<&str>,
) -> String {
    let group_ids = collect_group_ids(
        raw,
        parsed_content,
        params,
        extra_containers,
        is_group,
        group_thread_id,
    );
    let pick_valid = |container: &Value, keys: &[&str]| -> String {
        for k in keys {
            let v = text(&container[*k]);
            let t = v.trim();
            if t.is_empty() || t == "0" || t == "-1" || is_group_alias(t, &group_ids, book) {
                continue;
            }
            return t.to_owned();
        }
        String::new()
    };

    let mut found = String::new();
    'outer: for keys in [&["senderId", "sourceId", "actorId"][..], &["uidFrom", "fromU"][..]] {
        for container in [parsed_content, params]
            .into_iter()
            .chain(extra_containers.iter())
            .chain(std::iter::once(raw))
        {
            let cand = pick_valid(container, keys);
            if !cand.is_empty() {
                found = cand;
                break 'outer;
            }
        }
    }

    if found.is_empty() {
        String::new()
    } else {
        canonicalize_uid(&found, own, book)
    }
}

fn push_unique_id(list: &mut Vec<String>, uid: &str) {
    let t = uid.trim();
    if !t.is_empty() && t != "0" && t != "-1" && !list.iter().any(|x| x == t) {
        list.push(t.to_owned());
    }
}

fn build_meta(
    icon: &str,
    highlights: &[HighlightEntry],
    section_header: Option<&str>,
    section_pos: Option<&str>,
    action: Option<Value>,
    ttl_change_ms: Option<i64>,
    actor_id: &str,
    target_ids: &[String],
) -> Value {
    let hl_json: Vec<Value> = highlights.iter().map(HighlightEntry::to_json).collect();
    let actor_val = if actor_id.is_empty() || actor_id == "0" {
        Value::Null
    } else {
        json!(actor_id)
    };
    let mut meta = json!({
        "icon": icon,
        "highlights": hl_json,
        "section_header": section_header,
        "section_pos": section_pos,
        "action": action,
        "actor_id": actor_val,
        "target_ids": target_ids,
    });
    if let Some(ttl_ms) = ttl_change_ms {
        meta["ttl_ms"] = json!(ttl_ms);
    }
    meta
}

fn normalize_msg_info(
    msg_type: &str,
    raw: &Value,
    parsed_content: &Value,
    params: &Value,
    own: &str,
    book: Option<&ContactBook>,
    group_thread_id: Option<&str>,
) -> NormalizedSystemEvent {
    let info_params = if matches!(msg_type, "chat.webcontent" | "chat.webcontent.v2") {
        parsed(&params["customMsg"])
    } else if params.is_object() {
        params.clone()
    } else {
        parsed_content.clone()
    };

    let mut template = info_params
        .get("msg")
        .map(pick_localized_msg)
        .filter(|s| !s.is_empty())
        .unwrap_or_default();
    if template.is_empty() {
        template = parsed_content
            .get("msg")
            .map(pick_localized_msg)
            .filter(|s| !s.is_empty())
            .unwrap_or_default();
    }
    if template.is_empty() {
        template = [
            first_text(parsed_content, &["title"]),
            first_text(&info_params, &["title"]),
        ]
        .into_iter()
        .find(|s| !s.trim().is_empty() && s.trim() != "sendBubbleMessage")
        .unwrap_or_default();
    }
    if template.is_empty() {
        template = pick_localized_msg(parsed_content);
    }

    let extra_containers = extra_raw_containers(raw, parsed_content);
    let raw_sender_id = first(raw, &["uidFrom", "fromU", "senderId", "sourceId"]);
    let sender_id = canonicalize_uid(&raw_sender_id, own, book);
    let raw_dname = text(&raw["dName"]);

    let hl_arr_val = info_params
        .get("highLightsV2")
        .map(parsed)
        .filter(Value::is_array)
        .or_else(|| {
            parsed_content
                .get("highLightsV2")
                .map(parsed)
                .filter(Value::is_array)
        });

    let is_group = msg_type.starts_with("group.")
        || group_thread_id.is_some()
        || !first(raw, &["groupId", "gId", "grid"]).is_empty()
        || book.is_some_and(|b| b.is_known_group_id(&first(raw, &["idTo", "to"])));
    let group_ids = if is_group {
        collect_group_ids(
            raw,
            parsed_content,
            &info_params,
            &extra_containers,
            true,
            group_thread_id,
        )
    } else {
        Vec::new()
    };
    let raw_uid_from = first(raw, &["uidFrom", "fromU"]);
    let raw_uid_is_group = is_group && is_group_alias(&raw_uid_from, &group_ids, book);
    let is_group_name_or_alias = |cand: &str| -> bool {
        let t = cand.trim();
        is_group
            && !t.is_empty()
            && (is_group_alias(t, &group_ids, book)
                || book.is_some_and(|b| {
                    group_ids
                        .iter()
                        .filter_map(|gid| b.name("group", gid))
                        .any(|gname| gname.trim() == t)
                })
                || [parsed_content, &info_params]
                    .into_iter()
                    .chain(extra_containers.iter())
                    .map(|c| first_text(c, &["groupName", "gName"]))
                    .any(|gname| !gname.trim().is_empty() && gname.trim() == t))
    };
    let safe_raw_dname = if raw_uid_is_group || is_group_name_or_alias(&raw_dname) {
        ""
    } else {
        raw_dname.as_str()
    };
    let mut actor_id = extract_actor_id(
        parsed_content,
        &info_params,
        raw,
        &extra_containers,
        is_group,
        own,
        book,
        group_thread_id,
    );
    let mut target_ids: Vec<String> = Vec::new();
    let mut highlights: Vec<HighlightEntry> = Vec::new();
    let mut text_out = template.clone();

    if let Some(arr) = hl_arr_val.as_ref().and_then(Value::as_array)
        && !arr.is_empty()
    {
        let use_sequential_pct_s =
            text_out.contains("%s") && !text_out.contains("%1$s");
        let mut seq_search_from: usize = 0_usize;
        for (idx, hl) in arr.iter().enumerate() {
            let raw_uid = text(&hl["uid"]).trim().to_owned();
            let uid = canonicalize_uid(&raw_uid, own, book);
            let hl_type = parse_i64_val(hl.get("type")).unwrap_or(0_i64);
            let hl_ts = parse_i64_val(hl.get("ts"))
                .or_else(|| parse_i64_val(hl.get("time")))
                .unwrap_or(0_i64);
            let dpn = first_text(hl, &["dpn", "dName", "name", "text"]);
            let placeholder = format!("%{}$s", idx + 1);
            let hl_uid_is_group = is_group
                && (is_group_alias(&raw_uid, &group_ids, book)
                    || is_group_alias(&uid, &group_ids, book));

            let (resolved_text, resolved_uid, bold) = if !own.is_empty() && uid == own {
                let word = if idx == 0 { "Bạn" } else { "bạn" };
                (word.to_owned(), uid.clone(), false)
            } else if hl_type == 1_i64 && hl_ts > 0_i64 {
                let formatted = format_vn_hm_dmy(hl_ts);
                (formatted, String::new(), true)
            } else if hl_uid_is_group {
                if idx == 0_usize {
                    if !actor_id.is_empty() {
                        if !own.is_empty() && actor_id == own {
                            ("Bạn".to_owned(), actor_id.clone(), false)
                        } else {
                            (
                                resolve_user_name(&actor_id, own, book, &[])
                                    .unwrap_or_else(|| "Ai đó".to_owned()),
                                actor_id.clone(),
                                true,
                            )
                        }
                    } else {
                        ("Ai đó".to_owned(), String::new(), true)
                    }
                } else {
                    let clean_dpn = if dpn.trim() == raw_uid {
                        String::new()
                    } else {
                        dpn.clone()
                    };
                    (clean_dpn, String::new(), true)
                }
            } else if !uid.is_empty() && uid != "0" {
                let raw_match = if uid == sender_id || (!raw_sender_id.is_empty() && raw_uid == raw_sender_id) {
                    safe_raw_dname
                } else {
                    ""
                };
                let dpn_cand = if dpn.trim() == raw_uid { "" } else { dpn.as_str() };
                let raw_cand = if raw_match.trim() == raw_uid
                    || (!raw_sender_id.is_empty() && raw_match.trim() == raw_sender_id)
                {
                    ""
                } else {
                    raw_match
                };
                let name = resolve_user_name(&uid, own, book, &[dpn_cand, raw_cand])
                    .unwrap_or_else(|| "Ai đó".to_owned());
                (name, uid.clone(), true)
            } else {
                (dpn.clone(), String::new(), true)
            };

            if !hl_uid_is_group && !uid.is_empty() && uid != "0" {
                if idx == 0_usize && actor_id.is_empty() {
                    actor_id = uid.clone();
                } else if uid != actor_id {
                    push_unique_id(&mut target_ids, &uid);
                }
            }

            if text_out.contains(&placeholder) {
                text_out = text_out.replace(&placeholder, &resolved_text);
            } else if use_sequential_pct_s
                && let Some(rel_pos) = text_out.get(seq_search_from..).and_then(|s| s.find("%s"))
            {
                let abs_pos = seq_search_from + rel_pos;
                text_out.replace_range(abs_pos..abs_pos + 2_usize, &resolved_text);
                seq_search_from = abs_pos + resolved_text.len();
            }

            if !resolved_text.is_empty() {
                highlights.push(HighlightEntry {
                    text: resolved_text,
                    uid: resolved_uid,
                    bold,
                });
            }
        }
        // Nếu mẫu có %2$s mà highLightsV2 chỉ có 1 phần tử, thử điền từ object
        if text_out.contains("%2$s") {
            let mut obj = first_text(
                &info_params,
                &["question", "groupName", "title", "name", "text"],
            );
            if obj.is_empty() {
                obj = first_text(
                    parsed_content,
                    &["question", "groupName", "title", "name", "text"],
                );
            }
            text_out = text_out.replace("%2$s", &obj);
            if !obj.is_empty() {
                highlights.push(HighlightEntry {
                    text: obj,
                    uid: String::new(),
                    bold: true,
                });
            }
        }
    } else if !text_out.is_empty() {
        let info_dname = first_text(&info_params, &["dName", "senderName", "sourceName"]);
        let content_dname = first_text(parsed_content, &["dName", "senderName", "sourceName"]);
        let safe_info_dname = if is_group_name_or_alias(&info_dname) {
            ""
        } else {
            info_dname.as_str()
        };
        let safe_content_dname = if is_group_name_or_alias(&content_dname) {
            ""
        } else {
            content_dname.as_str()
        };
        let actor_str = if !own.is_empty() && actor_id == own {
            "Bạn".to_owned()
        } else if !actor_id.is_empty() {
            resolve_user_name(
                &actor_id,
                own,
                book,
                &[safe_info_dname, safe_content_dname, safe_raw_dname],
            )
            .unwrap_or_else(|| "Ai đó".to_owned())
        } else {
            clean_opt_name(safe_info_dname, "")
                .or_else(|| clean_opt_name(safe_content_dname, ""))
                .or_else(|| clean_opt_name(safe_raw_dname, ""))
                .unwrap_or_else(|| "Ai đó".to_owned())
        };
        let obj = first_text(
            &info_params,
            &["question", "groupName", "title", "name", "text"],
        );
        let obj = if obj.is_empty() {
            first_text(
                parsed_content,
                &["question", "groupName", "title", "name", "text"],
            )
        } else {
            obj
        };
        if text_out.contains("%1$s") {
            text_out = text_out.replace("%1$s", &actor_str);
            highlights.push(HighlightEntry {
                text: actor_str.clone(),
                uid: actor_id.clone(),
                bold: actor_str != "Bạn",
            });
        } else if text_out.contains("%s") {
            text_out = text_out.replacen("%s", &actor_str, 1);
            highlights.push(HighlightEntry {
                text: actor_str.clone(),
                uid: actor_id.clone(),
                bold: actor_str != "Bạn",
            });
        }
        if text_out.contains("%2$s") {
            text_out = text_out.replace("%2$s", &obj);
            if !obj.is_empty() {
                highlights.push(HighlightEntry {
                    text: obj,
                    uid: String::new(),
                    bold: true,
                });
            }
        } else if text_out.contains("%s") {
            text_out = text_out.replacen("%s", &obj, 1);
            if !obj.is_empty() {
                highlights.push(HighlightEntry {
                    text: obj,
                    uid: String::new(),
                    bold: true,
                });
            }
        }
    }

    text_out = text_out.trim().to_owned();

    let actions_val = info_params
        .get("actions")
        .map(parsed)
        .filter(Value::is_array)
        .or_else(|| {
            parsed_content
                .get("actions")
                .map(parsed)
                .filter(Value::is_array)
        });

    let mut action_type = String::new();
    let mut action_label = String::new();
    if let Some(act) = actions_val
        .as_ref()
        .and_then(Value::as_array)
        .and_then(|arr| arr.iter().find(|v| v.is_object()))
    {
        action_type = text(&act["actionType"]).trim().to_owned();
        let lbl_v2 = pick_localized_msg(&act["actionLabelv2"]);
        action_label = if !lbl_v2.is_empty() {
            lbl_v2
        } else {
            text(&act["actionLabel"]).trim().to_owned()
        };
    }

    let ttl_section_raw = parse_i64_val(parsed_content.get("ttl_section"))
        .or_else(|| parse_i64_val(info_params.get("ttl_section")));

    let is_ttl_event = action_type == "action.open.setting.disappear.msg"
        || matches!(ttl_section_raw, Some(1_i64 | 2_i64))
        || matches!(msg_type, "chat.ttl" | "chat.disappear")
        || text_looks_like_ttl(&text_out, &template);

    let mut ttl_change_ms: Option<i64> = None;
    let mut section_header: Option<&str> = None;
    let mut section_pos: Option<&str> = None;
    let mut action_meta: Option<Value> = None;

    if is_ttl_event {
        ttl_change_ms = if ttl_section_raw == Some(2_i64) {
            Some(0_i64)
        } else {
            parse_ttl_change_ms(&info_params, &text_out)
                .or_else(|| parse_ttl_change_ms(parsed_content, &text_out))
        };

        let ttl_section = ttl_section_raw
            .filter(|&s| s == 1_i64 || s == 2_i64)
            .or_else(|| match ttl_change_ms {
                Some(v) if v > 0_i64 => Some(1_i64),
                Some(0_i64) => Some(2_i64),
                _ => None,
            });

        if ttl_section == Some(2_i64) || ttl_change_ms == Some(0_i64) {
            section_header = Some("ĐÃ TẮT TIN NHẮN TỰ XÓA");
            section_pos = Some("below");
        } else if ttl_section == Some(1_i64) || ttl_change_ms.is_some_and(|v| v > 0_i64) {
            section_header = Some("TIN NHẮN TỰ XÓA");
            section_pos = Some("above");
        }

        let label = if action_label.is_empty() {
            "Thay đổi".to_owned()
        } else {
            action_label.clone()
        };
        action_meta = Some(json!({
            "type": "open_ttl_settings",
            "label": label,
        }));

        if text_out.is_empty() {
            let info_dname = first_text(&info_params, &["dName", "senderName", "sourceName"]);
            let actor = if !own.is_empty() && actor_id == own {
                "Bạn".to_owned()
            } else if !actor_id.is_empty() {
                resolve_user_name(&actor_id, own, book, &[&info_dname, &raw_dname])
                    .unwrap_or_else(|| "Ai đó".to_owned())
            } else {
                clean_opt_name(&info_dname, "")
                    .or_else(|| clean_opt_name(&raw_dname, ""))
                    .unwrap_or_else(|| "Ai đó".to_owned())
            };
            highlights.push(HighlightEntry {
                text: actor.clone(),
                uid: actor_id.clone(),
                bold: actor != "Bạn",
            });
            match ttl_change_ms {
                Some(ttl_ms) if ttl_ms > 0_i64 => {
                    let dur = format_ttl_duration_vi(ttl_ms);
                    highlights.push(HighlightEntry {
                        text: dur.clone(),
                        uid: String::new(),
                        bold: true,
                    });
                    text_out = format!("{actor} đặt thời gian tự xóa là {dur}.");
                }
                Some(0_i64) => {
                    text_out = format!("{actor} đã tắt tin nhắn tự xóa.");
                }
                _ => {
                    text_out = format!("{actor} đã cập nhật thời gian tự xóa.");
                }
            }
        }
    } else if !action_type.is_empty() && !action_label.is_empty() {
        action_meta = Some(json!({
            "type": action_type,
            "label": action_label,
        }));
    } else if matches!(msg_type, "group.update.topic" | "group.pin") {
        action_meta = Some(json!({
            "type": "open_pin_list",
            "label": "Xem",
        }));
    }

    if text_out.is_empty() {
        text_out = first_text(
            &info_params,
            &["description", "desc", "subTitle", "question", "name"],
        );
        if text_out.is_empty() {
            text_out = first_text(
                parsed_content,
                &["description", "desc", "subTitle", "question", "name"],
            );
        }
        if text_out.is_empty() {
            text_out = match msg_type {
                "chat.ecard" => "Thiệp điện tử".to_owned(),
                _ => "Thông báo hệ thống".to_owned(),
            };
        }
    }

    let icon_type = parse_i64_val(info_params.get("iconType"))
        .or_else(|| parse_i64_val(parsed_content.get("iconType")));

    let icon = if is_ttl_event {
        "timer"
    } else {
        match icon_type {
            Some(1_i64) => "theme",
            Some(2_i64) | Some(14_i64) => "edit",
            Some(4_i64) => "key",
            Some(7_i64) => "key_off",
            Some(9_i64) => "poll",
            Some(15_i64) => "shield",
            _ => {
                if msg_type == "group.poll" || action_type.contains("poll") {
                    "poll"
                } else if action_type.contains("calendar") || action_type.contains("reminder") {
                    "calendar"
                } else if action_type.contains("note") {
                    "note"
                } else if matches!(
                    msg_type,
                    "group.update.topic" | "group.pin" | "group.remove.topic" | "group.unpin"
                ) || action_type.contains("pin")
                {
                    "pin"
                } else if msg_type == "chat.sync.theme" {
                    "theme"
                } else if icon_type.is_none() {
                    let lower = text_out.to_lowercase();
                    if lower.contains("trở thành phó nhóm")
                        || lower.contains("trở thành trưởng nhóm")
                        || lower.contains("became a group admin")
                        || lower.contains("became the group owner")
                    {
                        "key"
                    } else if lower.contains("không còn là phó nhóm")
                        || lower.contains("gỡ quyền phó nhóm")
                        || lower.contains("no longer a group admin")
                    {
                        "key_off"
                    } else {
                        "info"
                    }
                } else {
                    "info"
                }
            }
        }
    };

    let meta = build_meta(
        icon,
        &highlights,
        section_header,
        section_pos,
        action_meta,
        ttl_change_ms,
        &actor_id,
        &target_ids,
    );

    NormalizedSystemEvent {
        text: text_out,
        meta,
        ttl_change_ms,
    }
}

fn format_other_targets(
    others: &[(String, String)],
    self_in_targets: bool,
    highlights: &mut Vec<HighlightEntry>,
) -> String {
    let len = others.len();
    if len == 0 {
        return String::new();
    }
    let collapse = if self_in_targets { len > 3 } else { len > 4 };
    if collapse {
        let mut names = Vec::with_capacity(3);
        for (uid, name) in others.iter().take(3) {
            names.push(name.clone());
            highlights.push(HighlightEntry {
                text: name.clone(),
                uid: uid.clone(),
                bold: true,
            });
        }
        format!("{} và {} người khác", names.join(", "), len - 3)
    } else {
        let mut names = Vec::with_capacity(len);
        for (uid, name) in others {
            names.push(name.clone());
            highlights.push(HighlightEntry {
                text: name.clone(),
                uid: uid.clone(),
                bold: true,
            });
        }
        names.join(", ")
    }
}

fn is_mobile_group_event_raw(raw: &Value) -> bool {
    raw_text_data_container(raw).is_some()
        || raw.get("paramsExt").is_some_and(|v| {
            v.is_object() || v.as_str().is_some_and(|s| !s.trim().is_empty())
        })
        || raw
            .get("fromU")
            .is_some_and(|v| !v.is_null() && !text(v).trim().is_empty())
}

fn collect_group_targets_from_container(
    container: &Value,
    keys: &[&str],
    own: &str,
    book: Option<&ContactBook>,
    actor_id: &str,
    actor_name: Option<&str>,
    seen: &mut HashSet<String>,
    target_ids: &mut Vec<String>,
    others: &mut Vec<(String, String)>,
) -> bool {
    for &key in keys {
        let arr_val = container.get(key).map(parsed);
        let Some(arr) = arr_val.as_ref().and_then(Value::as_array) else {
            continue;
        };
        for item in arr {
            let (raw_uid, cand_name) = if let Some(obj) = item.as_object() {
                let id = obj
                    .get("id")
                    .or_else(|| obj.get("uid"))
                    .or_else(|| obj.get("userId"))
                    .map(text)
                    .unwrap_or_default();
                let name = ["dName", "dpn", "displayName", "zaloName", "name"]
                    .iter()
                    .filter_map(|k| obj.get(*k))
                    .map(text)
                    .find(|s| !s.trim().is_empty())
                    .unwrap_or_default();
                (id.trim().to_owned(), name)
            } else {
                (text(item).trim().to_owned(), String::new())
            };

            let uid = canonicalize_uid(&raw_uid, own, book);
            if uid.is_empty() || uid == "0" || !seen.insert(uid.clone()) {
                continue;
            }
            target_ids.push(uid.clone());
            if !own.is_empty() && uid == own {
                continue;
            }
            let actor_cand = if uid == actor_id || (!raw_uid.is_empty() && raw_uid == actor_id) {
                actor_name.unwrap_or("")
            } else {
                ""
            };
            let clean_cand = if !raw_uid.is_empty() && cand_name.trim() == raw_uid {
                ""
            } else {
                cand_name.as_str()
            };
            let resolved = resolve_user_name(&uid, own, book, &[clean_cand, actor_cand])
                .unwrap_or_else(|| "Thành viên nhóm".to_owned());
            others.push((uid, resolved));
        }
        if !target_ids.is_empty() {
            return true;
        }
    }
    false
}

fn extract_group_targets(
    parsed_content: &Value,
    params: &Value,
    extra_info: &Value,
    raw: &Value,
    extra_containers: &[Value],
    own: &str,
    book: Option<&ContactBook>,
    actor_id: &str,
    actor_name: Option<&str>,
) -> (Vec<String>, bool, Vec<(String, String)>) {
    let mut target_ids: Vec<String> = Vec::new();
    let mut others: Vec<(String, String)> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();

    let is_mobile = is_mobile_group_event_raw(raw);
    let text_data = raw_text_data_container(raw);

    // Pass 1: mobile text.data.updateMems priority
    if let Some(ref td) = text_data {
        collect_group_targets_from_container(
            td,
            &["updateMems"],
            own,
            book,
            actor_id,
            actor_name,
            &mut seen,
            &mut target_ids,
            &mut others,
        );
    }

    // Pass 2: general updateMems / updateMembers
    if target_ids.is_empty() {
        for container in [parsed_content, params, extra_info]
            .into_iter()
            .chain(extra_containers.iter())
            .chain(std::iter::once(raw))
        {
            if collect_group_targets_from_container(
                container,
                &["updateMems", "updateMembers"],
                own,
                book,
                actor_id,
                actor_name,
                &mut seen,
                &mut target_ids,
                &mut others,
            ) {
                break;
            }
        }
    }

    // Pass 3: PC/Web cd40d05 fallback members only when !is_mobile
    if target_ids.is_empty() && !is_mobile {
        for container in [parsed_content, params, extra_info] {
            if collect_group_targets_from_container(
                container,
                &["members"],
                own,
                book,
                actor_id,
                actor_name,
                &mut seen,
                &mut target_ids,
                &mut others,
            ) {
                break;
            }
        }
    }

    let self_in_targets = !own.is_empty() && target_ids.iter().any(|id| id == own);
    (target_ids, self_in_targets, others)
}

fn setting_bool_from_sources(sources: &[&Value], key: &str) -> Option<bool> {
    for src in sources {
        if let Some(b) = parse_bool_val(src.get(key)) {
            return Some(b);
        }
    }
    None
}

fn capitalize_first(s: &str) -> String {
    let mut chars = s.chars();
    match chars.next() {
        None => String::new(),
        Some(c) => format!("{}{}", c.to_uppercase(), chars.as_str()),
    }
}

fn normalize_group_event(
    msg_type: &str,
    raw: &Value,
    parsed_content: &Value,
    params: &Value,
    own: &str,
    book: Option<&ContactBook>,
    group_thread_id: Option<&str>,
) -> NormalizedSystemEvent {
    let extra_containers = extra_raw_containers(raw, parsed_content);
    let extra_info = parsed_content
        .get("extraInfo")
        .map(parsed)
        .filter(Value::is_object)
        .or_else(|| params.get("extraInfo").map(parsed).filter(Value::is_object))
        .or_else(|| raw.get("extraInfo").map(parsed).filter(Value::is_object))
        .or_else(|| {
            extra_containers
                .iter()
                .find_map(|c| c.get("extraInfo").map(parsed).filter(Value::is_object))
        })
        .unwrap_or(Value::Null);

    let actor_id = extract_actor_id(
        parsed_content,
        params,
        raw,
        &extra_containers,
        true,
        own,
        book,
        group_thread_id,
    );
    let actor_is_self = !own.is_empty() && actor_id == own;
    let content_actor = first_text(parsed_content, &["senderName", "sourceName", "actorName", "dName"]);
    let params_actor = first_text(params, &["senderName", "sourceName", "actorName", "dName"]);
    let raw_dname = text(&raw["dName"]);
    let group_ids = collect_group_ids(
        raw,
        parsed_content,
        params,
        &extra_containers,
        true,
        group_thread_id,
    );
    let raw_uid_from = first(raw, &["uidFrom", "fromU"]);
    let raw_uid_is_group = is_group_alias(&raw_uid_from, &group_ids, book);
    let extra_actor = extra_containers
        .iter()
        .map(|c| first_text(c, &["senderName", "sourceName", "actorName"]))
        .find(|s| !s.trim().is_empty())
        .unwrap_or_default();

    let actor_name = if actor_is_self {
        Some("Bạn".to_owned())
    } else if !actor_id.is_empty() && actor_id != "0" {
        let raw_actor = first(raw, &["uidFrom", "fromU", "senderId", "sourceId"]);
        let raw_sender_id = first(raw, &["senderId", "sourceId", "actorId"]);
        let raw_uid_matches = !raw_uid_from.is_empty()
            && (raw_uid_from == actor_id
                || canonicalize_uid(&raw_uid_from, own, book) == actor_id);
        let raw_sender_matches = !raw_sender_id.is_empty()
            && !is_group_alias(&raw_sender_id, &group_ids, book)
            && (raw_sender_id == actor_id
                || canonicalize_uid(&raw_sender_id, own, book) == actor_id);
        let raw_dname_trimmed = raw_dname.trim();
        let matches_group_name = !raw_dname_trimmed.is_empty()
            && (book.is_some_and(|b| {
                group_ids
                    .iter()
                    .filter_map(|gid| b.name("group", gid))
                    .any(|gname| gname.trim() == raw_dname_trimmed)
            }) || [parsed_content, params, &extra_info]
                .into_iter()
                .chain(extra_containers.iter())
                .map(|c| first_text(c, &["groupName", "gName"]))
                .any(|gname| !gname.trim().is_empty() && gname.trim() == raw_dname_trimmed));
        let raw_match = if !raw_uid_is_group
            && !matches_group_name
            && (raw_uid_matches || raw_sender_matches)
        {
            raw_dname.as_str()
        } else {
            ""
        };
        let raw_cand = if (!raw_actor.is_empty() && raw_match.trim() == raw_actor)
            || is_group_alias(raw_match, &group_ids, book)
        {
            ""
        } else {
            raw_match
        };
        let content_cand = if (!raw_actor.is_empty() && content_actor.trim() == raw_actor)
            || is_group_alias(&content_actor, &group_ids, book)
        {
            ""
        } else {
            content_actor.as_str()
        };
        let params_cand = if (!raw_actor.is_empty() && params_actor.trim() == raw_actor)
            || is_group_alias(&params_actor, &group_ids, book)
        {
            ""
        } else {
            params_actor.as_str()
        };
        let extra_actor_cand = if (!raw_actor.is_empty() && extra_actor.trim() == raw_actor)
            || is_group_alias(&extra_actor, &group_ids, book)
        {
            ""
        } else {
            extra_actor.as_str()
        };
        resolve_user_name(
            &actor_id,
            own,
            book,
            &[content_cand, params_cand, extra_actor_cand, raw_cand],
        )
    } else {
        clean_opt_name(&content_actor, "")
            .or_else(|| clean_opt_name(&params_actor, ""))
            .or_else(|| clean_opt_name(&extra_actor, ""))
            .or_else(|| {
                (!raw_uid_is_group)
                    .then(|| clean_opt_name(&raw_dname, ""))
                    .flatten()
            })
    };

    let (mut target_ids, mut self_in_targets, mut other_targets) = extract_group_targets(
        parsed_content,
        params,
        &extra_info,
        raw,
        &extra_containers,
        own,
        book,
        &actor_id,
        actor_name.as_deref(),
    );

    let mut highlights: Vec<HighlightEntry> = Vec::new();
    let mut icon = "info";
    let mut action_meta: Option<Value> = None;

    let push_actor = |hls: &mut Vec<HighlightEntry>| {
        if let Some(ref name) = actor_name {
            hls.push(HighlightEntry {
                text: name.clone(),
                uid: actor_id.clone(),
                bold: !actor_is_self,
            });
        }
    };
    let push_self_target = |hls: &mut Vec<HighlightEntry>, word: &str| {
        hls.push(HighlightEntry {
            text: word.to_owned(),
            uid: own.to_owned(),
            bold: false,
        });
    };

    let actor_prefix = |hls: &mut Vec<HighlightEntry>| -> String {
        if let Some(ref name) = actor_name {
            hls.push(HighlightEntry {
                text: name.clone(),
                uid: actor_id.clone(),
                bold: !actor_is_self,
            });
            format!("{name} ")
        } else {
            String::new()
        }
    };

    let text_out: String = match msg_type {
        "group.add.admin" => {
            icon = "key";
            if actor_is_self && !target_ids.is_empty() {
                push_actor(&mut highlights);
                if other_targets.is_empty() {
                    "Bạn đã trở thành phó nhóm".to_owned()
                } else {
                    let others = format_other_targets(&other_targets, false, &mut highlights);
                    format!("Bạn đã bổ nhiệm {others} làm phó nhóm")
                }
            } else if self_in_targets && other_targets.is_empty() {
                if let Some(ref actor) = actor_name {
                    push_actor(&mut highlights);
                    push_self_target(&mut highlights, "bạn");
                    format!("{actor} đã bổ nhiệm bạn làm phó nhóm")
                } else {
                    push_self_target(&mut highlights, "Bạn");
                    "Bạn đã trở thành phó nhóm".to_owned()
                }
            } else if self_in_targets {
                push_actor(&mut highlights);
                push_self_target(&mut highlights, "bạn");
                let others = format_other_targets(&other_targets, true, &mut highlights);
                let prefix = if actor_is_self {
                    "Bạn đã".to_owned()
                } else if let Some(ref actor) = actor_name {
                    format!("{actor} đã")
                } else {
                    "Đã".to_owned()
                };
                format!("{prefix} bổ nhiệm bạn, {others} làm phó nhóm")
            } else if !other_targets.is_empty() {
                push_actor(&mut highlights);
                let others = format_other_targets(&other_targets, false, &mut highlights);
                if let Some(ref actor) = actor_name {
                    format!("{actor} đã bổ nhiệm {others} làm phó nhóm")
                } else {
                    format!("{others} đã được bổ nhiệm làm phó nhóm")
                }
            } else if actor_is_self {
                push_actor(&mut highlights);
                "Bạn đã bổ nhiệm phó nhóm".to_owned()
            } else if let Some(ref actor) = actor_name {
                push_actor(&mut highlights);
                format!("{actor} đã bổ nhiệm phó nhóm")
            } else {
                "Đã bổ nhiệm phó nhóm".to_owned()
            }
        }

        "group.remove.admin" => {
            icon = "key_off";
            if actor_is_self && !other_targets.is_empty() {
                push_actor(&mut highlights);
                let others = format_other_targets(&other_targets, false, &mut highlights);
                format!("Bạn đã gỡ quyền phó nhóm của {others}")
            } else if self_in_targets && other_targets.is_empty() {
                if let Some(ref actor) = actor_name {
                    push_actor(&mut highlights);
                    push_self_target(&mut highlights, "bạn");
                    format!("{actor} đã gỡ quyền phó nhóm của bạn")
                } else {
                    push_self_target(&mut highlights, "Bạn");
                    "Bạn không còn là phó nhóm".to_owned()
                }
            } else if self_in_targets {
                push_actor(&mut highlights);
                push_self_target(&mut highlights, "bạn");
                let others = format_other_targets(&other_targets, true, &mut highlights);
                let prefix = if actor_is_self {
                    "Bạn đã".to_owned()
                } else if let Some(ref actor) = actor_name {
                    format!("{actor} đã")
                } else {
                    "Đã".to_owned()
                };
                format!("{prefix} gỡ quyền phó nhóm của bạn, {others}")
            } else if !other_targets.is_empty() {
                push_actor(&mut highlights);
                let others = format_other_targets(&other_targets, false, &mut highlights);
                if let Some(ref actor) = actor_name {
                    format!("{actor} đã gỡ quyền phó nhóm của {others}")
                } else {
                    format!("{others} không còn là phó nhóm")
                }
            } else if actor_is_self {
                push_actor(&mut highlights);
                "Bạn đã thay đổi quyền phó nhóm".to_owned()
            } else if let Some(ref actor) = actor_name {
                push_actor(&mut highlights);
                format!("{actor} đã thay đổi quyền phó nhóm")
            } else {
                "Đã thay đổi quyền phó nhóm".to_owned()
            }
        }

        "group.change.owner" | "group.new_owner" | "group.change_owner" => {
            icon = "key";
            if target_ids.is_empty() {
                let raw_new_owner = [parsed_content, &extra_info, params, raw]
                    .into_iter()
                    .chain(extra_containers.iter())
                    .map(|src| first(src, &["newOwnerId", "ownerId"]))
                    .find(|s| !s.is_empty())
                    .unwrap_or_default();
                let new_owner = canonicalize_uid(&raw_new_owner, own, book);
                if !new_owner.is_empty() && new_owner != "0" && new_owner != "-1" {
                    target_ids.push(new_owner.clone());
                    if !own.is_empty() && new_owner == own {
                        self_in_targets = true;
                    } else {
                        let name = resolve_user_name(&new_owner, own, book, &[])
                            .unwrap_or_else(|| "Thành viên nhóm".to_owned());
                        other_targets.push((new_owner, name));
                    }
                }
            }
            if actor_is_self && !other_targets.is_empty() {
                push_actor(&mut highlights);
                let others = format_other_targets(&other_targets, false, &mut highlights);
                format!("Bạn đã chuyển quyền trưởng nhóm cho {others}")
            } else if self_in_targets && other_targets.is_empty() {
                push_self_target(&mut highlights, "Bạn");
                "Bạn đã trở thành trưởng nhóm".to_owned()
            } else if self_in_targets {
                push_actor(&mut highlights);
                push_self_target(&mut highlights, "bạn");
                let others = format_other_targets(&other_targets, true, &mut highlights);
                let prefix = if actor_is_self {
                    "Bạn đã".to_owned()
                } else if let Some(ref actor) = actor_name {
                    format!("{actor} đã")
                } else {
                    "Đã".to_owned()
                };
                format!("{prefix} chuyển quyền trưởng nhóm cho bạn, {others}")
            } else if !other_targets.is_empty() {
                let others = format_other_targets(&other_targets, false, &mut highlights);
                format!("{others} đã trở thành trưởng nhóm")
            } else if actor_is_self {
                push_actor(&mut highlights);
                "Bạn đã chuyển quyền trưởng nhóm".to_owned()
            } else if let Some(ref actor) = actor_name {
                push_actor(&mut highlights);
                format!("{actor} đã chuyển quyền trưởng nhóm")
            } else {
                "Đã thay đổi trưởng nhóm".to_owned()
            }
        }

        "group.join.v2" | "group.join" | "group.invite" | "group.add_member" => {
            icon = "users";
            let self_joined_via_link =
                target_ids.len() == 1 && !actor_id.is_empty() && target_ids[0] == actor_id;
            if self_joined_via_link {
                if self_in_targets {
                    push_self_target(&mut highlights, "Bạn");
                    "Bạn đã tham gia nhóm".to_owned()
                } else {
                    let others = format_other_targets(&other_targets, false, &mut highlights);
                    format!("{others} đã tham gia nhóm")
                }
            } else if actor_is_self && !other_targets.is_empty() {
                push_actor(&mut highlights);
                let others = format_other_targets(&other_targets, false, &mut highlights);
                format!("Bạn đã thêm {others} vào nhóm")
            } else if self_in_targets && other_targets.is_empty() {
                if let Some(ref actor) = actor_name {
                    push_actor(&mut highlights);
                    push_self_target(&mut highlights, "bạn");
                    format!("{actor} đã thêm bạn vào nhóm")
                } else {
                    push_self_target(&mut highlights, "Bạn");
                    "Bạn đã tham gia nhóm".to_owned()
                }
            } else if self_in_targets {
                push_actor(&mut highlights);
                push_self_target(&mut highlights, "bạn");
                let others = format_other_targets(&other_targets, true, &mut highlights);
                let prefix = if let Some(ref actor) = actor_name {
                    format!("{actor} đã")
                } else {
                    "Đã".to_owned()
                };
                format!("{prefix} thêm bạn, {others} vào nhóm")
            } else if !other_targets.is_empty() {
                push_actor(&mut highlights);
                let others = format_other_targets(&other_targets, false, &mut highlights);
                if let Some(ref actor) = actor_name {
                    format!("{actor} đã thêm {others} vào nhóm")
                } else {
                    format!("{others} đã tham gia nhóm")
                }
            } else if actor_is_self {
                push_actor(&mut highlights);
                "Bạn đã tham gia nhóm".to_owned()
            } else if let Some(ref actor) = actor_name {
                push_actor(&mut highlights);
                format!("{actor} đã tham gia nhóm")
            } else {
                "Có thành viên mới tham gia nhóm".to_owned()
            }
        }

        "group.leave" => {
            icon = "users";
            if (self_in_targets && other_targets.is_empty())
                || (target_ids.is_empty() && actor_is_self)
            {
                push_self_target(&mut highlights, "Bạn");
                "Bạn đã rời khỏi nhóm".to_owned()
            } else if self_in_targets {
                push_self_target(&mut highlights, "Bạn");
                let others = format_other_targets(&other_targets, true, &mut highlights);
                format!("Bạn, {others} đã rời khỏi nhóm")
            } else if !other_targets.is_empty() {
                let others = format_other_targets(&other_targets, false, &mut highlights);
                format!("{others} đã rời khỏi nhóm")
            } else if let Some(ref actor) = actor_name {
                push_actor(&mut highlights);
                format!("{actor} đã rời khỏi nhóm")
            } else {
                "Một thành viên đã rời khỏi nhóm".to_owned()
            }
        }

        "group.force.leave.v2" | "group.force.leave" | "group.kick" | "group.remove_member" => {
            let total_members = parse_i64_val(parsed_content.get("totalMembers"))
                .or_else(|| parse_i64_val(params.get("totalMembers")))
                .or_else(|| parse_i64_val(extra_info.get("totalMembers")));
            if total_members == Some(0_i64) {
                icon = "info";
                "Nhóm đã bị giải tán".to_owned()
            } else {
                icon = "users";
                if actor_is_self && !other_targets.is_empty() {
                    push_actor(&mut highlights);
                    let others = format_other_targets(&other_targets, false, &mut highlights);
                    format!("Bạn đã xóa {others} khỏi nhóm")
                } else if self_in_targets && other_targets.is_empty() {
                    if let Some(ref actor) = actor_name {
                        push_actor(&mut highlights);
                        push_self_target(&mut highlights, "bạn");
                        format!("{actor} đã xóa bạn khỏi nhóm")
                    } else {
                        push_self_target(&mut highlights, "Bạn");
                        "Bạn đã bị xóa khỏi nhóm".to_owned()
                    }
                } else if self_in_targets {
                    push_actor(&mut highlights);
                    push_self_target(&mut highlights, "bạn");
                    let others = format_other_targets(&other_targets, true, &mut highlights);
                    let prefix = if let Some(ref actor) = actor_name {
                        format!("{actor} đã")
                    } else {
                        "Đã".to_owned()
                    };
                    format!("{prefix} xóa bạn, {others} khỏi nhóm")
                } else if !other_targets.is_empty() {
                    push_actor(&mut highlights);
                    let others = format_other_targets(&other_targets, false, &mut highlights);
                    if let Some(ref actor) = actor_name {
                        format!("{actor} đã xóa {others} khỏi nhóm")
                    } else {
                        format!("{others} đã bị xóa khỏi nhóm")
                    }
                } else if actor_is_self {
                    push_actor(&mut highlights);
                    "Bạn đã xóa thành viên khỏi nhóm".to_owned()
                } else if let Some(ref actor) = actor_name {
                    push_actor(&mut highlights);
                    format!("{actor} đã xóa thành viên khỏi nhóm")
                } else {
                    "Đã xóa thành viên khỏi nhóm".to_owned()
                }
            }
        }

        "group.update.block" | "group.block" | "group.unblock" => {
            icon = "shield";
            let is_unblock = msg_type == "group.unblock"
                || parse_bool_val(parsed_content.get("block")) == Some(false)
                || parse_bool_val(parsed_content.get("isBlock")) == Some(false)
                || parse_bool_val(extra_info.get("block")) == Some(false)
                || parse_bool_val(extra_info.get("isBlock")) == Some(false)
                || text(&parsed_content["action"]).eq_ignore_ascii_case("unblock");
            let verb = if is_unblock { "bỏ chặn" } else { "chặn" };
            if actor_is_self && !other_targets.is_empty() {
                push_actor(&mut highlights);
                let others = format_other_targets(&other_targets, false, &mut highlights);
                format!("Bạn đã {verb} {others}")
            } else if self_in_targets && other_targets.is_empty() {
                if let Some(ref actor) = actor_name {
                    push_actor(&mut highlights);
                    push_self_target(&mut highlights, "bạn");
                    format!("{actor} đã {verb} bạn")
                } else if is_unblock {
                    push_self_target(&mut highlights, "Bạn");
                    "Bạn đã được bỏ chặn".to_owned()
                } else {
                    push_self_target(&mut highlights, "Bạn");
                    "Bạn đã bị chặn".to_owned()
                }
            } else if self_in_targets {
                push_actor(&mut highlights);
                push_self_target(&mut highlights, "bạn");
                let others = format_other_targets(&other_targets, true, &mut highlights);
                let prefix = if actor_is_self {
                    "Bạn đã".to_owned()
                } else if let Some(ref actor) = actor_name {
                    format!("{actor} đã")
                } else {
                    "Đã".to_owned()
                };
                format!("{prefix} {verb} bạn, {others}")
            } else if !other_targets.is_empty() {
                push_actor(&mut highlights);
                let others = format_other_targets(&other_targets, false, &mut highlights);
                if let Some(ref actor) = actor_name {
                    format!("{actor} đã {verb} {others}")
                } else if is_unblock {
                    format!("{others} đã được bỏ chặn")
                } else {
                    format!("{others} đã bị chặn")
                }
            } else {
                let p = actor_prefix(&mut highlights);
                capitalize_first(&format!("{p}đã {verb} thành viên"))
            }
        }

        "group.delete" | "group.destroy" | "group.disperse" => {
            icon = "info";
            "Nhóm đã bị giải tán".to_owned()
        }

        "group.update" | "group.update_name" | "group.update_avatar" => {
            let update_type = parse_i64_val(extra_info.get("updateType"))
                .or_else(|| parse_i64_val(parsed_content.get("updateType")))
                .or_else(|| parse_i64_val(params.get("updateType")))
                .or_else(|| {
                    extra_containers
                        .iter()
                        .find_map(|c| parse_i64_val(c.get("updateType")))
                });
            let group_name = [&extra_info, parsed_content, params]
                .into_iter()
                .chain(extra_containers.iter())
                .map(|src| first_text(src, &["groupName", "name", "newName"]))
                .find(|s| !s.is_empty())
                .unwrap_or_default();
            let p = actor_prefix(&mut highlights);

            let effective_type = if msg_type == "group.update_name" {
                Some(0_i64)
            } else if msg_type == "group.update_avatar" {
                Some(1_i64)
            } else if update_type.is_none() && !group_name.is_empty() {
                Some(0_i64)
            } else {
                update_type
            };

            match effective_type {
                Some(0_i64) => {
                    icon = "edit";
                    if !group_name.is_empty() {
                        highlights.push(HighlightEntry {
                            text: group_name.clone(),
                            uid: String::new(),
                            bold: true,
                        });
                        capitalize_first(&format!("{p}đã đổi tên nhóm thành {group_name}"))
                    } else {
                        capitalize_first(&format!("{p}đã đổi tên nhóm"))
                    }
                }
                Some(1_i64) => {
                    icon = "edit";
                    capitalize_first(&format!("{p}đã đổi ảnh nhóm"))
                }
                Some(2_i64) => {
                    icon = "info";
                    let vis = parse_i64_val(extra_info.get("visibility"))
                        .or_else(|| parse_i64_val(extra_info.get("display")))
                        .or_else(|| parse_i64_val(extra_info.get("type")));
                    match vis {
                        Some(0_i64) => capitalize_first(&format!(
                            "{p}đã đổi quyền hiển thị nhóm thành riêng tư"
                        )),
                        Some(1_i64) => capitalize_first(&format!(
                            "{p}đã đổi quyền hiển thị nhóm thành chỉ bạn bè"
                        )),
                        Some(2_i64) => capitalize_first(&format!(
                            "{p}đã đổi quyền hiển thị nhóm thành bất kỳ ai"
                        )),
                        _ => capitalize_first(&format!("{p}đã thay đổi quyền hiển thị nhóm")),
                    }
                }
                Some(3_i64) => {
                    icon = "edit";
                    let desc = [parsed_content, &extra_info, params]
                        .into_iter()
                        .chain(extra_containers.iter())
                        .map(|src| first_text(src, &["desc", "description"]))
                        .find(|s| !s.trim().is_empty())
                        .unwrap_or_default();
                    if desc.trim().is_empty() {
                        capitalize_first(&format!("{p}đã xóa mô tả nhóm"))
                    } else {
                        capitalize_first(&format!("{p}đã cập nhật mô tả nhóm"))
                    }
                }
                Some(4_i64) => {
                    icon = "edit";
                    capitalize_first(&format!("{p}đã xóa mô tả nhóm"))
                }
                Some(5_i64) => {
                    icon = "edit";
                    capitalize_first(&format!("{p}đã cập nhật biệt danh nhóm"))
                }
                Some(6_i64) => {
                    icon = "info";
                    capitalize_first(&format!("{p}đã cập nhật loại nhóm"))
                }
                Some(7_i64) => {
                    icon = "info";
                    capitalize_first(&format!("{p}đã cập nhật thông tin nhóm"))
                }
                _ => {
                    icon = "info";
                    capitalize_first(&format!("{p}đã cập nhật thông tin nhóm"))
                }
            }
        }

        "group.update.setting" => {
            icon = "cog";
            let setting_obj = parsed_content
                .get("setting")
                .map(parsed)
                .filter(Value::is_object)
                .or_else(|| params.get("setting").map(parsed).filter(Value::is_object))
                .or_else(|| {
                    extra_info
                        .get("setting")
                        .map(parsed)
                        .filter(Value::is_object)
                })
                .or_else(|| {
                    extra_containers
                        .iter()
                        .find_map(|c| c.get("setting").map(parsed).filter(Value::is_object))
                })
                .unwrap_or(Value::Null);
            let mut sources: Vec<&Value> = vec![&setting_obj, &extra_info, parsed_content, params];
            sources.extend(extra_containers.iter());
            let mut changes: Vec<&'static str> = Vec::new();
            let specs: [(&str, &str, &str); 11] = [
                (
                    "joinAppr",
                    "bật duyệt thành viên mới",
                    "tắt duyệt thành viên mới",
                ),
                (
                    "lockSendMsg",
                    "chỉ trưởng/phó nhóm được gửi tin nhắn",
                    "cho phép mọi thành viên gửi tin nhắn",
                ),
                (
                    "lockViewMember",
                    "ẩn danh sách thành viên với thành viên thường",
                    "hiển thị danh sách thành viên",
                ),
                (
                    "enableMsgHistory",
                    "bật xem lịch sử tin nhắn cho thành viên mới",
                    "tắt xem lịch sử tin nhắn cho thành viên mới",
                ),
                (
                    "blockName",
                    "chỉ trưởng/phó nhóm được đổi tên và ảnh nhóm",
                    "cho phép mọi thành viên đổi tên và ảnh nhóm",
                ),
                (
                    "signAdminMsg",
                    "bật đánh dấu tin nhắn từ trưởng/phó nhóm",
                    "tắt đánh dấu tin nhắn từ trưởng/phó nhóm",
                ),
                (
                    "lockCreatePost",
                    "chỉ trưởng/phó nhóm được tạo ghi chú, nhắc hẹn",
                    "cho phép mọi thành viên tạo ghi chú, nhắc hẹn",
                ),
                (
                    "lockCreatePoll",
                    "chỉ trưởng/phó nhóm được tạo bình chọn",
                    "cho phép mọi thành viên tạo bình chọn",
                ),
                (
                    "addMemberOnly",
                    "chỉ trưởng/phó nhóm được thêm thành viên",
                    "cho phép mọi thành viên thêm thành viên",
                ),
                (
                    "setTopicOnly",
                    "chỉ trưởng/phó nhóm được ghim tin nhắn",
                    "cho phép mọi thành viên ghim tin nhắn",
                ),
                (
                    "lockSetNickname",
                    "chỉ trưởng/phó nhóm được đổi biệt danh",
                    "cho phép mọi thành viên đổi biệt danh",
                ),
            ];
            for (key, on_text, off_text) in specs {
                if let Some(val) = setting_bool_from_sources(&sources, key) {
                    changes.push(if val { on_text } else { off_text });
                }
            }
            let p = actor_prefix(&mut highlights);
            if changes.len() == 1 {
                capitalize_first(&format!("{p}đã {}", changes[0]))
            } else if !changes.is_empty() {
                capitalize_first(&format!(
                    "{p}đã cập nhật cài đặt nhóm: {}",
                    changes.join(", ")
                ))
            } else {
                capitalize_first(&format!("{p}đã cập nhật cài đặt nhóm"))
            }
        }

        "group.poll" => {
            icon = "poll";
            let question = first_text(params, &["question", "title"]);
            let question = if question.is_empty() {
                first_text(parsed_content, &["question", "title"])
            } else {
                question
            };
            if !question.is_empty() && question != "sendBubbleMessage" {
                highlights.push(HighlightEntry {
                    text: question.clone(),
                    uid: String::new(),
                    bold: true,
                });
                format!("Cuộc bình chọn: {question}")
            } else {
                "Cập nhật bình chọn nhóm".to_owned()
            }
        }

        _ => {
            // Ưu tiên params.msg / msg / title / description nếu có mẫu từ server
            let has_msg_template = params.get("msg").is_some_and(|v| {
                v.is_object()
                    || v.as_str()
                        .is_some_and(|s| !s.trim().is_empty() && s.trim() != "sendBubbleMessage")
            }) || parsed_content
                .get("msg")
                .is_some_and(Value::is_object);
            if has_msg_template {
                return normalize_msg_info(
                    msg_type,
                    raw,
                    parsed_content,
                    params,
                    own,
                    book,
                    group_thread_id,
                );
            }

            let title = [
                first_text(parsed_content, &["title", "msg", "description", "desc"]),
                first_text(params, &["title", "description", "desc"]),
            ]
            .into_iter()
            .chain(
                extra_containers
                    .iter()
                    .map(|c| first_text(c, &["title", "description", "desc"])),
            )
            .find(|s| !s.trim().is_empty() && s.trim() != "sendBubbleMessage")
            .unwrap_or_default();

            let p = actor_prefix(&mut highlights);
            match msg_type {
                "group.update.topic" | "group.pin" => {
                    icon = "pin";
                    action_meta = Some(json!({
                        "type": "open_pin_list",
                        "label": "Xem",
                    }));
                    if !title.is_empty() {
                        capitalize_first(&format!("{p}đã ghim tin nhắn {title}"))
                    } else {
                        capitalize_first(&format!("{p}đã ghim tin nhắn"))
                    }
                }
                "group.remove.topic" | "group.unpin" => {
                    icon = "pin";
                    capitalize_first(&format!("{p}đã bỏ ghim tin nhắn"))
                }
                "group.note" => {
                    icon = "note";
                    if !title.is_empty() {
                        capitalize_first(&format!("{p}đã tạo ghi chú: {title}"))
                    } else {
                        capitalize_first(&format!("{p}đã cập nhật ghi chú nhóm"))
                    }
                }
                "group.reminder" => {
                    icon = "calendar";
                    if !title.is_empty() {
                        capitalize_first(&format!("{p}đã tạo nhắc hẹn: {title}"))
                    } else {
                        capitalize_first(&format!("{p}đã cập nhật nhắc hẹn nhóm"))
                    }
                }
                "group.link" => {
                    icon = "info";
                    capitalize_first(&format!("{p}đã cập nhật liên kết nhóm"))
                }
                "group.reject" => {
                    icon = "users";
                    capitalize_first(&format!("{p}đã từ chối yêu cầu tham gia nhóm"))
                }
                "group.invited.cancel" => {
                    icon = "users";
                    capitalize_first(&format!("{p}đã hủy lời mời tham gia nhóm"))
                }
                _ => {
                    icon = "info";
                    if !title.is_empty() {
                        title
                    } else if actor_is_self {
                        "Bạn đã cập nhật nhóm".to_owned()
                    } else if !p.is_empty() {
                        capitalize_first(&format!("{p}đã cập nhật nhóm"))
                    } else {
                        "Sự kiện nhóm".to_owned()
                    }
                }
            }
        }
    };

    let meta = build_meta(
        icon,
        &highlights,
        None,
        None,
        action_meta,
        None,
        &actor_id,
        &target_ids,
    );

    NormalizedSystemEvent {
        text: text_out,
        meta,
        ttl_change_ms: None,
    }
}

fn normalize_theme_event(
    raw: &Value,
    parsed_content: &Value,
    params: &Value,
    own: &str,
    book: Option<&ContactBook>,
    group_thread_id: Option<&str>,
) -> NormalizedSystemEvent {
    let extra_containers = extra_raw_containers(raw, parsed_content);
    let is_group = group_thread_id.is_some()
        || !first(raw, &["groupId", "gId", "grid"]).is_empty()
        || book.is_some_and(|b| b.is_known_group_id(&first(raw, &["idTo", "to"])));
    let actor_id = extract_actor_id(
        parsed_content,
        params,
        raw,
        &extra_containers,
        is_group,
        own,
        book,
        group_thread_id,
    );
    let actor_is_self = !own.is_empty() && actor_id == own;
    let content_dname = first_text(parsed_content, &["senderName", "sourceName", "dName"]);
    let raw_dname = text(&raw["dName"]);

    let mut highlights: Vec<HighlightEntry> = Vec::new();
    let text_out = if actor_is_self {
        highlights.push(HighlightEntry {
            text: "Bạn".to_owned(),
            uid: actor_id.clone(),
            bold: false,
        });
        "Bạn đã đổi chủ đề trò chuyện".to_owned()
    } else if !actor_id.is_empty() && actor_id != "0" {
        if let Some(name) = resolve_user_name(&actor_id, own, book, &[&content_dname, &raw_dname]) {
            highlights.push(HighlightEntry {
                text: name.clone(),
                uid: actor_id.clone(),
                bold: true,
            });
            format!("{name} đã đổi chủ đề trò chuyện")
        } else {
            "Đã đổi chủ đề trò chuyện".to_owned()
        }
    } else {
        "Đã đổi chủ đề trò chuyện".to_owned()
    };

    let meta = build_meta(
        "theme",
        &highlights,
        None,
        None,
        None,
        None,
        &actor_id,
        &[],
    );

    NormalizedSystemEvent {
        text: text_out,
        meta,
        ttl_change_ms: None,
    }
}

pub fn normalize_system_event(
    msg_type: &str,
    raw: &Value,
    content: &Value,
    own: &str,
    book: Option<&ContactBook>,
) -> Option<NormalizedSystemEvent> {
    normalize_system_event_with_thread(msg_type, raw, content, own, book, None)
}

pub fn normalize_system_event_with_thread(
    msg_type: &str,
    raw: &Value,
    content: &Value,
    own: &str,
    book: Option<&ContactBook>,
    group_thread_id: Option<&str>,
) -> Option<NormalizedSystemEvent> {
    if !is_system_msg_type(msg_type, raw, content) {
        return None;
    }

    let parsed_content = parsed(content);
    let params = parsed_content
        .get("params")
        .map(parsed)
        .unwrap_or(Value::Null);

    if msg_type == "chat.sync.theme" {
        return Some(normalize_theme_event(
            raw,
            &parsed_content,
            &params,
            own,
            book,
            group_thread_id,
        ));
    }

    let is_poll_template = msg_type == "group.poll"
        && params.get("msg").is_some_and(|v| {
            v.is_object()
                || v.as_str()
                    .is_some_and(|s| !s.trim().is_empty() && s.trim() != "sendBubbleMessage")
        });

    let use_msg_info = msg_type == "webchat"
        || matches!(msg_type, "chat.webcontent" | "chat.webcontent.v2" | "chat.ecard")
        || matches!(
            msg_type,
            "chat.ttl" | "chat.disappear" | "chat.notify" | "chat.group.event"
        )
        || is_poll_template;

    if use_msg_info {
        Some(normalize_msg_info(
            msg_type,
            raw,
            &parsed_content,
            &params,
            own,
            book,
            group_thread_id,
        ))
    } else if msg_type.starts_with("group.") {
        Some(normalize_group_event(
            msg_type,
            raw,
            &parsed_content,
            &params,
            own,
            book,
            group_thread_id,
        ))
    } else {
        None
    }
}

fn remember_member_entry(uid: &str, item: &Value, book: &ContactBook) {
    let uid = uid.trim();
    if uid.is_empty() || uid == "0" || uid == "-1" {
        return;
    }
    let name = first_text(item, &["dName", "dpn", "displayName", "zaloName", "name"]);
    if is_clean_name(&name, uid) {
        book.remember_profile(uid, name.trim());
    }
    let avt = first_text(item, &["avatar", "avt", "fullAvt", "avatarUrl"]);
    if !avt.is_empty() {
        book.remember_avatar(uid, &avt);
    }
}

fn scan_profile_container(container: &Value, book: &ContactBook) {
    let val = parsed(container);
    if let Some(arr) = val.as_array() {
        for item in arr {
            if item.is_object() {
                let uid = first(item, &["id", "uid", "userId"]);
                remember_member_entry(&uid, item, book);
            }
        }
    } else if let Some(obj) = val.as_object() {
        for (k, item) in obj {
            if item.is_object() {
                let uid = first(item, &["id", "uid", "userId"]);
                let eff_uid = if uid.is_empty() { k.as_str() } else { uid.as_str() };
                remember_member_entry(eff_uid, item, book);
            }
        }
    }
}

const PROFILE_MEMBER_KEYS: [&str; 5] = [
    "updateMems",
    "updateMembers",
    "currentMems",
    "highLightsV2",
    "simpleInfos",
];

fn scan_profile_keys_in_obj(obj: &Value, book: &ContactBook) {
    if !obj.is_object() {
        return;
    }
    for key in PROFILE_MEMBER_KEYS {
        if let Some(v) = obj.get(key) {
            scan_profile_container(v, book);
        }
    }
}

pub fn remember_event_member_profiles(content: &Value, book: &ContactBook) {
    let c = parsed(content);
    if !c.is_object() {
        return;
    }
    let params = c.get("params").map(parsed).unwrap_or(Value::Null);
    let custom = params.get("customMsg").map(parsed).unwrap_or(Value::Null);
    let data = c.get("data").map(parsed).unwrap_or(Value::Null);
    let extra = c.get("extra").map(parsed).unwrap_or(Value::Null);

    for src in [&c, &params, &custom, &data, &extra] {
        scan_profile_keys_in_obj(src, book);
    }
}

pub fn remember_event_member_profiles_from_raw(raw: &Value, book: &ContactBook) {
    if !raw.is_object() {
        return;
    }
    if let Some(content) = raw.get("content")
        && !content.is_null()
    {
        remember_event_member_profiles(content, book);
    }
    scan_profile_keys_in_obj(raw, book);
    if let Some(text_data) = raw_text_data_container(raw) {
        scan_profile_keys_in_obj(&text_data, book);
    }
    for container_key in [
        "params",
        "paramsExt",
        "extraData",
        "propertyExt",
        "data",
        "extraInfo",
    ] {
        if let Some(v) = raw.get(container_key)
            && !v.is_null()
        {
            let p = parsed(v);
            scan_profile_keys_in_obj(&p, book);
        }
    }
}

pub fn resolve_system_event_names(
    msg: &mut Value,
    own: &str,
    book: Option<&ContactBook>,
) -> Vec<String> {
    if msg["kind"].as_str() != Some("system") || !msg["raw"].is_object() {
        return Vec::new();
    }
    if let Some(b) = book {
        remember_event_member_profiles_from_raw(&msg["raw"], b);
    }

    let raw = msg["raw"].clone();
    let msg_type = first(&raw, &["msgType", "type"]);
    let group_thread_id = (msg["thread_type"].as_str() == Some("group"))
        .then(|| msg["thread_id"].as_str())
        .flatten()
        .map(str::to_owned);
    if let Some(ev) = normalize_system_event_with_thread(
        &msg_type,
        &raw,
        &raw["content"],
        own,
        book,
        group_thread_id.as_deref(),
    ) {
        msg["text"] = json!(ev.text);
        msg["system_event"] = ev.meta;
    }
    if let Some(cur_sender) = msg["sender_name"].as_str()
        && crate::zalo::contacts::is_placeholder_name(cur_sender)
    {
        msg["sender_name"] = json!("");
    }

    let mut missing: Vec<String> = Vec::new();
    let mut check_uid = |uid: &str| {
        let t = canonicalize_uid(uid, own, book);
        if t.is_empty() || t == "0" || t == "-1" || (!own.is_empty() && t == own) {
            return;
        }
        let known = book.is_some_and(|b| b.name("user", &t).is_some());
        if !known && !missing.iter().any(|x| x == &t) {
            missing.push(t);
        }
    };

    let actor_id = text(&msg["system_event"]["actor_id"]);
    check_uid(&actor_id);
    if let Some(targets) = msg["system_event"]["target_ids"].as_array() {
        for t in targets {
            let uid = text(t);
            check_uid(&uid);
        }
    }

    let c = parsed(&raw["content"]);
    let params = c.get("params").map(parsed).unwrap_or(Value::Null);
    let custom = params.get("customMsg").map(parsed).unwrap_or(Value::Null);
    let is_group = msg_type.starts_with("group.")
        || group_thread_id.is_some()
        || !first(&raw, &["groupId", "gId", "grid"]).is_empty()
        || book.is_some_and(|b| b.is_known_group_id(&first(&raw, &["idTo", "to"])));
    let extra_containers = extra_raw_containers(&raw, &c);
    let group_ids = if is_group {
        collect_group_ids(
            &raw,
            &c,
            &params,
            &extra_containers,
            true,
            group_thread_id.as_deref(),
        )
    } else {
        Vec::new()
    };
    for src in [&c, &params, &custom] {
        let hl_val = src.get("highLightsV2").map(parsed);
        if let Some(arr) = hl_val.as_ref().and_then(Value::as_array) {
            for hl in arr {
                if parse_i64_val(hl.get("type")).unwrap_or(0_i64) == 1_i64 {
                    continue;
                }
                let uid = text(&hl["uid"]);
                if is_group && is_group_alias(&uid, &group_ids, book) {
                    continue;
                }
                check_uid(&uid);
            }
        }
    }

    missing
}

pub fn is_legacy_plain_webchat_system_text(s: &str) -> bool {
    if s.contains('\n') || s.contains('\r') || s.chars().count() > 140_usize {
        return false;
    }
    let norm = s
        .trim()
        .trim_end_matches('.')
        .trim()
        .to_lowercase()
        .replace("xoá", "xóa");
    if matches!(
        norm.as_str(),
        "bạn đã trở thành phó nhóm"
            | "bạn đã trở thành trưởng nhóm"
            | "bạn không còn là phó nhóm"
            | "bạn đã bị gỡ quyền phó nhóm"
            | "đã đổi chủ đề trò chuyện"
            | "nhóm đã bị giải tán"
            | "you became a group admin"
            | "you became the group owner"
            | "you are no longer a group admin"
    ) {
        return true;
    }
    let valid_subject = |subj: &str| -> bool {
        let t = subj.trim();
        !t.is_empty()
            && t.chars().count() <= 60_usize
            && !t.contains('.')
            && !t.contains('!')
            && !t.contains('?')
    };
    for suffix in [
        " đã tắt tin nhắn tự xóa",
        " tắt tin nhắn tự xóa",
        " đã ngừng tin nhắn tự xóa",
        " ngừng tin nhắn tự xóa",
        " đã ngưng tin nhắn tự xóa",
        " ngưng tin nhắn tự xóa",
        " đã ngừng tự xóa",
        " ngừng tự xóa",
    ] {
        if let Some(subj) = norm.strip_suffix(suffix)
            && valid_subject(subj)
        {
            return true;
        }
    }
    for marker in [" đã đặt thời gian tự xóa là ", " đặt thời gian tự xóa là "] {
        if let Some((subj, rest)) = norm.split_once(marker)
            && valid_subject(subj)
        {
            let parts: Vec<&str> = rest.split_whitespace().collect();
            if parts.len() == 2_usize
                && parts[0].bytes().all(|b| b.is_ascii_digit())
                && parts[0].parse::<u64>().is_ok_and(|n| n > 0_u64)
                && matches!(parts[1], "ngày" | "giờ" | "phút" | "giây")
            {
                return true;
            }
        }
    }
    false
}

pub fn is_legacy_plain_webchat_system(message: &Value) -> bool {
    message["recalled"] != true
        && message["raw"].is_object()
        && first(&message["raw"], &["msgType", "type"]) == "webchat"
        && message["raw"].get("layoutType").is_none_or(Value::is_null)
        && message["raw"]
            .get("content")
            .and_then(Value::as_str)
            .is_some_and(is_legacy_plain_webchat_system_text)
}

fn container_has_group_targets_for_keys(container: &Value, keys: &[&str]) -> bool {
    if !container.is_object() {
        return false;
    }
    for &key in keys {
        let Some(arr_raw) = container.get(key) else {
            continue;
        };
        let arr_val = parsed(arr_raw);
        let Some(arr) = arr_val.as_array() else {
            continue;
        };
        for item in arr {
            let uid = if let Some(obj) = item.as_object() {
                obj.get("id")
                    .or_else(|| obj.get("uid"))
                    .or_else(|| obj.get("userId"))
                    .map(text)
                    .unwrap_or_default()
            } else {
                text(item)
            };
            let t = uid.trim();
            if !t.is_empty() && t != "0" {
                return true;
            }
        }
    }
    false
}

pub(crate) fn raw_has_group_targets(raw: &Value) -> bool {
    let text_data = raw_text_data_container(raw);
    if let Some(ref td) = text_data
        && container_has_group_targets_for_keys(td, &["updateMems"])
    {
        return true;
    }
    if container_has_group_targets_for_keys(raw, &["updateMems", "updateMembers"]) {
        return true;
    }
    if let Some(ref td) = text_data
        && container_has_group_targets_for_keys(td, &["updateMems", "updateMembers"])
    {
        return true;
    }
    let parsed_content = raw
        .get("content")
        .filter(|v| !v.is_null())
        .map(parsed)
        .unwrap_or(Value::Null);
    if container_has_group_targets_for_keys(&parsed_content, &["updateMems", "updateMembers"]) {
        return true;
    }
    for sub in [
        parsed_content.get("params"),
        parsed_content.get("extraInfo"),
        parsed_content.get("data"),
        parsed_content.get("extra"),
        raw.get("params"),
        raw.get("paramsExt"),
        raw.get("extraData"),
        raw.get("propertyExt"),
        raw.get("data"),
        raw.get("extraInfo"),
    ]
    .into_iter()
    .flatten()
    {
        if sub.is_null() {
            continue;
        }
        let p = parsed(sub);
        if container_has_group_targets_for_keys(&p, &["updateMems", "updateMembers"]) {
            return true;
        }
    }
    if !is_mobile_group_event_raw(raw) {
        if container_has_group_targets_for_keys(&parsed_content, &["members"]) {
            return true;
        }
        for sub in [parsed_content.get("params"), parsed_content.get("extraInfo")]
            .into_iter()
            .flatten()
        {
            if sub.is_null() {
                continue;
            }
            let p = parsed(sub);
            if container_has_group_targets_for_keys(&p, &["members"]) {
                return true;
            }
        }
    }
    false
}

fn group_event_uses_msg_info(msg_type: &str, content: &Value) -> bool {
    if !msg_type.starts_with("group.") {
        return false;
    }
    let parsed_content = parsed(content);
    let params = parsed_content
        .get("params")
        .map(parsed)
        .unwrap_or(Value::Null);
    let has_msg_obj = |v: &Value| {
        v.is_object()
            || v.as_str()
                .is_some_and(|s| !s.trim().is_empty() && s.trim() != "sendBubbleMessage")
    };
    if msg_type == "group.poll" {
        return params.get("msg").is_some_and(has_msg_obj);
    }
    if matches!(
        msg_type,
        "group.add.admin"
            | "group.remove.admin"
            | "group.change.owner"
            | "group.new_owner"
            | "group.change_owner"
            | "group.join.v2"
            | "group.join"
            | "group.invite"
            | "group.add_member"
            | "group.leave"
            | "group.force.leave.v2"
            | "group.force.leave"
            | "group.kick"
            | "group.remove_member"
            | "group.update.block"
            | "group.block"
            | "group.unblock"
            | "group.delete"
            | "group.destroy"
            | "group.disperse"
            | "group.update"
            | "group.update_name"
            | "group.update_avatar"
            | "group.update.setting"
    ) {
        return false;
    }
    params.get("msg").is_some_and(has_msg_obj)
        || parsed_content.get("msg").is_some_and(Value::is_object)
}

/// Chỉ thông báo đặt/tắt tự xoá mới không có TTL và không tự xoá (APK `g8n.java:158-179`, `ny3.java:32`).
/// Mọi tin hệ thống khác giữ TTL gốc từ máy chủ/SQLite và hết hạn theo `pzk.java:168`.
pub fn is_ttl_setting_notice(message: &Value) -> bool {
    message["kind"].as_str() == Some("system")
        && (message["auto_delete_notice"].is_object()
            || message["system_event"]["ttl_ms"].is_i64()
            || message["system_event"]["action"]["type"].as_str() == Some("open_ttl_settings"))
}

pub fn needs_system_heal(message: &Value) -> bool {
    needs_system_heal_with_book(message, None)
}

pub fn needs_system_heal_with_book(message: &Value, book: Option<&ContactBook>) -> bool {
    if message["recalled"] == true || !message["raw"].is_object() {
        return false;
    }
    let raw = &message["raw"];
    let msg_type = first(raw, &["msgType", "type"]);
    let is_sys =
        is_system_msg_type(&msg_type, raw, &raw["content"]) || is_legacy_plain_webchat_system(message);
    if !is_sys {
        return false;
    }
    let txt = text(&message["text"]);
    if message["kind"].as_str() != Some("system")
        || message["system_event"].is_null()
        || txt.trim().is_empty()
        || txt.trim() == "sendBubbleMessage"
        || (is_ttl_setting_notice(message) && message.get("ttl").is_some())
    {
        return true;
    }
    if msg_type.starts_with("group.") || message["thread_type"].as_str() == Some("group") {
        let actor_id = text(&message["system_event"]["actor_id"]);
        let actor_trimmed = actor_id.trim();
        if !actor_trimmed.is_empty() && actor_trimmed != "0" {
            let parsed_content = parsed(&raw["content"]);
            let params = parsed_content
                .get("params")
                .map(parsed)
                .unwrap_or(Value::Null);
            let extra_containers = extra_raw_containers(raw, &parsed_content);
            let thread_id = (message["thread_type"].as_str() == Some("group"))
                .then(|| message["thread_id"].as_str())
                .flatten();
            let group_ids = collect_group_ids(
                raw,
                &parsed_content,
                &params,
                &extra_containers,
                true,
                thread_id,
            );
            if is_group_alias(&actor_id, &group_ids, book) {
                return true;
            }
        }
    }
    msg_type.starts_with("group.")
        && !group_event_uses_msg_info(&msg_type, &raw["content"])
        && message["system_event"]["target_ids"]
            .as_array()
            .is_none_or(Vec::is_empty)
        && raw_has_group_targets(raw)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn group_pin_and_unpin_events_use_pin_icon_and_open_pin_list_action() {
        let pin_with_title = normalize_system_event(
            "group.update.topic",
            &json!({
                "uidFrom": "222",
                "dName": "An"
            }),
            &json!({
                "title": "Họp 9h sáng"
            }),
            "100",
            None,
        )
        .unwrap();
        assert_eq!(pin_with_title.text, "An đã ghim tin nhắn Họp 9h sáng");
        assert_eq!(pin_with_title.meta["icon"], "pin");
        assert_eq!(
            pin_with_title.meta["action"],
            json!({"type": "open_pin_list", "label": "Xem"})
        );

        let pin_without_title = normalize_system_event(
            "group.pin",
            &json!({
                "uidFrom": "100"
            }),
            &json!({}),
            "100",
            None,
        )
        .unwrap();
        assert_eq!(pin_without_title.text, "Bạn đã ghim tin nhắn");
        assert_eq!(pin_without_title.meta["icon"], "pin");
        assert_eq!(
            pin_without_title.meta["action"],
            json!({"type": "open_pin_list", "label": "Xem"})
        );

        let unpin_ev = normalize_system_event(
            "group.remove.topic",
            &json!({
                "uidFrom": "222",
                "dName": "Bình"
            }),
            &json!({}),
            "100",
            None,
        )
        .unwrap();
        assert_eq!(unpin_ev.text, "Bình đã bỏ ghim tin nhắn");
        assert_eq!(unpin_ev.meta["icon"], "pin");
        assert!(unpin_ev.meta["action"].is_null());

        let unpin_alt = normalize_system_event(
            "group.unpin",
            &json!({
                "uidFrom": "100"
            }),
            &json!({}),
            "100",
            None,
        )
        .unwrap();
        assert_eq!(unpin_alt.text, "Bạn đã bỏ ghim tin nhắn");
        assert_eq!(unpin_alt.meta["icon"], "pin");
        assert!(unpin_alt.meta["action"].is_null());

        let pin_template = normalize_system_event(
            "group.update.topic",
            &json!({
                "uidFrom": "222",
                "dName": "An"
            }),
            &json!({
                "params": {
                    "msg": { "vi": "%1$s đã ghim tin nhắn" },
                    "highLightsV2": [{ "uid": "222", "dpn": "An", "type": 0 }]
                }
            }),
            "100",
            None,
        )
        .unwrap();
        assert_eq!(pin_template.text, "An đã ghim tin nhắn");
        assert_eq!(pin_template.meta["icon"], "pin");
        assert_eq!(
            pin_template.meta["action"],
            json!({"type": "open_pin_list", "label": "Xem"})
        );
    }
}
