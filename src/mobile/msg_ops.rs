//! Native iOS 261002 message ops, link preview, mfetch cloud history, quick messages, quote/forward TLV builders, and media filtering.

use std::collections::HashSet;

use serde_json::{Value, json};

use crate::mobile::{
    chat::wire_server_msg_type,
    constants::{CLIENT_TYPE_IOS, CLIENT_VERSION_IOS},
    crypto::aes_cbc_encrypt,
    login::MobileError,
    svc_common::PacketBuf,
};

// ---------------------------------------------------------------------------
// 1. Socket command constants (exact Java/Swift source references)
// ---------------------------------------------------------------------------

pub const CMD_PARSE_LINK: i16 = 1793;
pub const SUBCMD_PARSE_LINK: i8 = 1; // g1v.java:4102-4145, xri.java:309-360

pub const CMD_GET_QUICK_MESSAGE: i16 = 2085;
pub const SUBCMD_GET_QUICK_MESSAGE: i8 = 0; // g1v.java:5127-5161, nm4.java:816-859

pub const CMD_ADD_QUICK_MESSAGE: i16 = 2086;
pub const SUBCMD_ADD_QUICK_MESSAGE: i8 = 0; // ulk.java:96-158, tlk.java:19-25

pub const CMD_UPDATE_QUICK_MESSAGE: i16 = 2087;
pub const SUBCMD_UPDATE_QUICK_MESSAGE: i8 = 0; // ulk.java:222-284, tlk.java:33-39

pub const CMD_REMOVE_QUICK_MESSAGE: i16 = 2088;
pub const SUBCMD_REMOVE_QUICK_MESSAGE: i8 = 0; // g1v.java:2296-2330

pub const CMD_GET_GROUP_MSG_STATUS: i16 = 2131; // java-bad-dex3/sources/defpackage/vmo.java:1074-1150, kdk.java:6-34, sak.java:59-64
pub const SUBCMD_GET_GROUP_MSG_STATUS: i8 = 0;

pub const CMD_VOICE2TEXT: i16 = 760; // sus.java:34
pub const SUBCMD_VOICE2TEXT: i8 = 0; // td1.h() default
pub const VOICE2TEXT_TIMEOUT_MS: u64 = 30_000; // sus.java:35
pub const VOICE2TEXT_HTTP_FALLBACK_PATH: &str = "/api/v1/recognize/url";

pub const CMD_GET_DIRECT_MSG_STATUS: i16 = 2132; // java-bad-dex3/sources/defpackage/vmo.java:1003-1071, td1.java:24-45, sak.java:54-58
pub const SUBCMD_GET_DIRECT_MSG_STATUS: i8 = 0;

pub const CMD_GROUP_CLOUD_MSG: i16 = 1853; // g1v.java:2332-2372, edk.java:24-76
pub const CMD_GROUP_CLOUD_MSG_OLD: i16 = 1854; // g1v.java:2446-2486, edk.java:24-76
pub const SUBCMD_GROUP_CLOUD_MSG: i8 = 2;
pub const CLOUD_USER_TYPE_SINGLE: u8 = 5;
pub const CLOUD_USER_TYPE_GROUP: u8 = 6;
pub const CLOUD_LOAD_BACKWARD: u8 = 0;
pub const CLOUD_LOAD_FORWARD: u8 = 1;
pub const CLOUD_LOAD_JUMP: u8 = 2;

const MSG_STATUS_EXT_JSON: &str = r#"{"last_reason_pull":0}"#;

const ONE_TO_ONE_EXT_JSON: &str = r#"{"emoji":{"content":0},"shouldParseLinkOrContact":1}"#;

// ---------------------------------------------------------------------------
// 2. Random IV / tracking helpers
// ---------------------------------------------------------------------------

/// Generates a random 16-byte AES-CBC IV and 32-char lowercase hex tracking ID.
pub fn random_iv_and_tracking() -> Result<([u8; 16], String), MobileError> {
    let mut iv = [0_u8; 16];
    getrandom::fill(&mut iv)
        .map_err(|_| MobileError::Crypto("Không tạo được IV ngẫu nhiên".into()))?;
    let mut tracking = String::with_capacity(32);
    for b in iv {
        use std::fmt::Write as _;
        let _ = write!(&mut tracking, "{b:02x}");
    }
    Ok((iv, tracking))
}

// ---------------------------------------------------------------------------
// 3. Link parsing (`cmd = 1793, sub_cmd = 1`)
// ---------------------------------------------------------------------------

/// Normalizes a link URL by prefixing `https://` when scheme is omitted (`xri.java:195-197`)
/// and rejecting non-HTTP(S) schemes.
pub fn normalize_link_url(raw: &str) -> Result<String, MobileError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(MobileError::InvalidArgument("thieu link".into()));
    }
    let normalized = if trimmed.starts_with("//") {
        format!("https:{trimmed}")
    } else if let Some(idx) = trimmed.find("://") {
        let scheme = &trimmed[..idx];
        if !scheme.eq_ignore_ascii_case("http") && !scheme.eq_ignore_ascii_case("https") {
            return Err(MobileError::InvalidArgument(
                "link chi ho tro http hoac https".into(),
            ));
        }
        trimmed.to_owned()
    } else {
        let lower = trimmed.to_ascii_lowercase();
        if lower.starts_with("javascript:")
            || lower.starts_with("data:")
            || lower.starts_with("file:")
            || lower.starts_with("vbscript:")
        {
            return Err(MobileError::InvalidArgument(
                "link chi ho tro http hoac https".into(),
            ));
        }
        format!("https://{trimmed}")
    };
    let parsed = reqwest::Url::parse(&normalized)
        .map_err(|_| MobileError::InvalidArgument("link khong hop le".into()))?;
    if !matches!(parsed.scheme(), "http" | "https") || parsed.host_str().is_none() {
        return Err(MobileError::InvalidArgument("link khong hop le".into()));
    }
    Ok(normalized)
}

/// Builds `cmd = 1793, sub_cmd = 1` binary params (`g1v.java:4102-4145`, `xri.java:309-360`):
/// `i16LE(0) || u8(1) || i32LE(CLIENT_VERSION_IOS) || i16LE(retry_count) || write_str_i32("{\"source\":0}") || write_str_u16(url) || i16LE(1)`.
pub fn build_parse_link_params(url: &str, retry_count: i16) -> Result<Vec<u8>, MobileError> {
    let normalized = normalize_link_url(url)?;
    let mut buf = PacketBuf::new();
    buf.write_i16(0)
        .write_u8(1)
        .write_i32(CLIENT_VERSION_IOS)
        .write_i16(retry_count);
    buf.write_str_i32(r#"{"source":0}"#)?;
    buf.write_str_u16(&normalized)?;
    buf.write_i16(1);
    Ok(buf.into_vec())
}

#[derive(Debug, Clone, PartialEq)]
pub struct Voice2TextReply {
    pub file_id: i64,
    pub text: String,
    pub asr: Option<Value>,
}

/// Builds `cmd = 760, sub_cmd = 0` binary params (`sus.java:16-30`, `at10.java:61-74`).
pub fn build_voice2text_params(url: &str, file_id: i64, lang: u8) -> Result<Vec<u8>, MobileError> {
    let trimmed = url.trim();
    let valid = (trimmed.starts_with("http://") || trimmed.starts_with("https://"))
        && reqwest::Url::parse(trimmed).is_ok_and(|u| u.host_str().is_some());
    if !valid {
        return Err(MobileError::InvalidArgument(
            "can url tep ghi am (http/https)".into(),
        ));
    }
    if file_id <= 0 {
        return Err(MobileError::InvalidArgument(
            "file_id phai la so nguyen duong".into(),
        ));
    }
    if lang > 2 {
        return Err(MobileError::InvalidArgument(
            "lang khong hop le (vi/en/my)".into(),
        ));
    }
    let mut buf = PacketBuf::new();
    buf.write_u8(CLIENT_TYPE_IOS)
        .write_i32(CLIENT_VERSION_IOS)
        .write_i32(0)
        .write_u8(lang)
        .write_u8(0);
    let payload = serde_json::to_string(&json!({
        "url": trimmed,
        "fileId": file_id,
    }))
    .map_err(|_| MobileError::InvalidArgument("khong dong goi duoc payload voice2text".into()))?;
    buf.write_str_i32(&payload)?;
    Ok(buf.into_vec())
}

/// Parses cmd = 760, sub_cmd = 0 response JSON, verifying cliFileId is present and matches expected_file_id.
pub fn parse_voice2text_response(
    data: &Value,
    expected_file_id: i64,
) -> Result<Voice2TextReply, MobileError> {
    let obj = data.as_object().ok_or_else(|| MobileError::Server {
        code: 0,
        message: "may chu tra du lieu voice2text khong hop le".into(),
    })?;
    let file_id = match obj.get("cliFileId").filter(|v| !v.is_null()) {
        Some(v) => {
            let id = v
                .as_i64()
                .or_else(|| v.as_str().and_then(|s| s.trim().parse::<i64>().ok()));
            match id {
                Some(id) if id >= 0 && id == expected_file_id => id,
                _ => {
                    return Err(MobileError::Server {
                        code: 0,
                        message: "cliFileId khong khop".into(),
                    });
                }
            }
        }
        None => {
            return Err(MobileError::Server {
                code: 0,
                message: "thieu cliFileId".into(),
            });
        }
    };
    let text = obj
        .get("text")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_owned();
    let asr = obj.get("asr").filter(|v| !v.is_null()).cloned();
    Ok(Voice2TextReply { file_id, text, asr })
}

// ---------------------------------------------------------------------------
// 4. Group cloud history / offline / jump / path (`mfetch` & `preload`)
// ---------------------------------------------------------------------------

pub const MFETCH_LOAD_BACKWARD: i64 = 1; // eck.java:1228

pub const MY_CLOUD_FEMC_PATH: &str = "/api/cm/femc";
pub const MY_CLOUD_TRACKING_MANUAL: i32 = 0;
pub const MY_CLOUD_TRACKING_AUTO: i32 = 1;

/// Builds inner JSON payload for `{femc_host}/api/cm/femc` (Cloud history).
pub fn build_my_cloud_femc_payload(
    last_cli_msg_id: i64,
    last_global_msg_id: i64,
    tracking_source: i32,
) -> Value {
    json!({
        "clientLanguage": "0",
        "trackingSource": tracking_source.max(0).to_string(),
        "data": json!({
            "lastClientMsgId": last_cli_msg_id.max(0),
            "lastGlobalMsgId": last_global_msg_id.max(0),
        }).to_string(),
    })
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MfetchGroupRange {
    pub gid: i64,
    pub from_gmi: i64,
    pub from_cmi: i64,
    pub to_gmi: i64,
    pub to_cmi: i64,
    pub load: i64,
}

/// Builds inner JSON payload for `{mfetch_host}/api/cm/mfetch` (`r3e.java:308`, `ZolaClient.swift:1844-1879`).
pub fn build_mfetch_payload(entries: &[MfetchGroupRange]) -> Result<Value, MobileError> {
    if entries.is_empty() {
        return Err(MobileError::InvalidArgument("thieu group_id".into()));
    }
    let mut g_ids = Vec::with_capacity(entries.len());
    for entry in entries {
        if entry.gid <= 0 {
            return Err(MobileError::InvalidArgument(
                "group_id phai la so nguyen duong".into(),
            ));
        }
        g_ids.push(json!({
            "gId": entry.gid.to_string(),
            "fGmi": entry.from_gmi,
            "fCmi": entry.from_cmi,
            "tGmi": entry.to_gmi,
            "tCmi": entry.to_cmi,
            "load": entry.load,
        }));
    }
    Ok(json!({
        "data": json!({ "gIds": g_ids }).to_string(),
    }))
}

const MSG_ID_KEYS: &[&str] = &["globalMsgId", "id", "msgId", "gmi", "global_msg_id", "msg_id"];

/// Builds `cmd = 1853/1854, sub_cmd = 2` binary params (`g1v.java:2332-2372, 2446-2486`, `edk.java:24-76`).
pub fn build_group_cloud_msg_params(
    group_id: i32,
    last_cli_msg_id: i64,
    last_global_msg_id: i64,
    user_type: u8,
    load_type: u8,
    source: u8,
) -> Result<Vec<u8>, MobileError> {
    if group_id <= 0 {
        return Err(MobileError::InvalidArgument(
            "group_id phai la so nguyen duong".into(),
        ));
    }
    let mut buf = PacketBuf::new();
    buf.write_u8(CLIENT_TYPE_IOS)
        .write_i32(CLIENT_VERSION_IOS);
    buf.write_str_i32("")?;
    buf.write_u8(0) // clientLanguage = 0 (vi)
        .write_u8(source)
        .write_i32(group_id)
        .write_i64(last_cli_msg_id.max(0))
        .write_i64(last_global_msg_id.max(0))
        .write_u8(user_type)
        .write_u8(load_type);
    Ok(buf.into_vec())
}

fn normalize_msg_id_token(v: &Value) -> Option<String> {
    match v {
        Value::Number(n) => n
            .as_u64()
            .filter(|&u| u > 0)
            .or_else(|| n.as_i64().filter(|&i| i > 0).map(|i| i as u64))
            .map(|u| u.to_string()),
        Value::String(s) => {
            let trimmed = s.trim();
            if !trimmed.is_empty() && trimmed.bytes().all(|b| b.is_ascii_digit()) {
                trimmed
                    .parse::<u64>()
                    .ok()
                    .filter(|&u| u > 0)
                    .map(|u| u.to_string())
            } else {
                None
            }
        }
        _ => None,
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct CloudHistoryPage {
    pub messages: Vec<Value>,
    pub msg_ids: Vec<String>,
    pub last_cli_msg_id: i64,
    pub last_global_msg_id: i64,
    pub has_more: bool,
    pub is_old: bool,
    pub error_code: i32,
}

fn value_non_empty_id(v: &Value) -> Option<String> {
    match v {
        Value::String(s) => {
            let trimmed = s.trim();
            if !trimmed.is_empty() && trimmed != "0" {
                Some(trimmed.to_owned())
            } else {
                None
            }
        }
        Value::Number(n) => n
            .as_u64()
            .filter(|&u| u > 0)
            .or_else(|| n.as_i64().filter(|&i| i > 0).map(|i| i as u64))
            .map(|u| u.to_string()),
        _ => None,
    }
}

fn obj_gid_token(obj: &Value) -> Option<String> {
    ["gid", "gId", "groupId", "group_id"]
        .iter()
        .find_map(|k| obj.get(*k).and_then(value_non_empty_id))
        .or_else(|| {
            // APK ztz.java:346 carries target group in text.data.to.
            ["to", "idTo", "toUid"]
                .iter()
                .find_map(|k| obj.get(*k).and_then(value_non_empty_id))
        })
}

fn item_gid_token(item: &Value) -> Option<String> {
    obj_gid_token(item)
        .or_else(|| item.get("text").and_then(|t| t.get("data")).and_then(obj_gid_token))
        .or_else(|| item.get("data").and_then(obj_gid_token))
}

fn item_matches_filter_gid(item: &Value, filter_gid: Option<&str>, allow_missing: bool) -> bool {
    let Some(fg) = filter_gid.map(str::trim).filter(|s| !s.is_empty()) else {
        return true;
    };
    match item_gid_token(item) {
        Some(item_gid) => item_gid == fg,
        None => allow_missing,
    }
}

fn push_msg_id_from_obj(
    obj: &Value,
    filter_gid: Option<&str>,
    out: &mut Vec<String>,
    seen: &mut HashSet<String>,
) {
    if !obj.is_object() {
        return;
    }
    if let Some(fg) = filter_gid.map(str::trim).filter(|s| !s.is_empty())
        && let Some(g) = obj_gid_token(obj)
        && g != fg
    {
        return;
    }
    if let Some(tok) = MSG_ID_KEYS
        .iter()
        .find_map(|k| obj.get(*k).and_then(normalize_msg_id_token))
        && seen.insert(tok.clone())
    {
        out.push(tok);
    }
}

fn collect_msg_ids_from_item(
    item: &Value,
    filter_gid: Option<&str>,
    allow_missing: bool,
    out: &mut Vec<String>,
    seen: &mut HashSet<String>,
) {
    if !item_matches_filter_gid(item, filter_gid, allow_missing) {
        return;
    }
    push_msg_id_from_obj(item, filter_gid, out, seen);
    if let Some(inner) = item
        .get("text")
        .and_then(|t| t.get("data"))
        .filter(|d| d.is_object())
    {
        push_msg_id_from_obj(inner, filter_gid, out, seen);
    }
    if let Some(inner) = item.get("data").filter(|d| d.is_object()) {
        push_msg_id_from_obj(inner, filter_gid, out, seen);
    }
}

/// Extracts positive numeric message IDs from cloud / mfetch / offline history payloads.
pub fn extract_msg_ids_from_history_value(val: &Value, filter_gid: Option<&str>) -> Vec<String> {
    let root = val.get("data").filter(|d| d.is_object()).unwrap_or(val);
    let mut out = Vec::new();
    let mut seen = HashSet::new();

    for key in ["msg", "msgs", "messages", "lastMsgs"] {
        if let Some(arr) = root.get(key).and_then(Value::as_array) {
            for item in arr {
                collect_msg_ids_from_item(item, filter_gid, false, &mut out, &mut seen);
            }
        }
    }

    if let Some(groups) = root.get("groupMessages").and_then(Value::as_array) {
        for entry in groups {
            if !item_matches_filter_gid(entry, filter_gid, false) {
                continue;
            }
            if let Some(arr) = entry.get("messages").and_then(Value::as_array) {
                for item in arr {
                    collect_msg_ids_from_item(item, filter_gid, true, &mut out, &mut seen);
                }
            }
        }
    }

    out
}

fn json_opt_i64_field(v: &Value, keys: &[&str]) -> Option<i64> {
    keys.iter().find_map(|k| {
        v.get(*k).and_then(|val| {
            val.as_i64()
                .or_else(|| val.as_u64().and_then(|u| i64::try_from(u).ok()))
                .or_else(|| val.as_str().and_then(|s| s.trim().parse::<i64>().ok()))
        })
    })
}

fn json_bool_field(v: &Value, keys: &[&str]) -> Option<bool> {
    keys.iter().find_map(|k| {
        v.get(*k).and_then(|val| match val {
            Value::Bool(b) => Some(*b),
            Value::Number(n) => n
                .as_i64()
                .map(|i| i != 0)
                .or_else(|| n.as_u64().map(|u| u != 0)),
            Value::String(s) => {
                let t = s.trim();
                if t.eq_ignore_ascii_case("true") {
                    Some(true)
                } else if t.eq_ignore_ascii_case("false") {
                    Some(false)
                } else {
                    t.parse::<i64>().ok().map(|i| i != 0)
                }
            }
            _ => None,
        })
    })
}

/// Parses a `1853/1854` cloud history response page (`e`/`error_code`, `hasMore`, `isOld`, cursors, `messages`, `msg_ids`).
pub fn parse_cloud_history_page(val: &Value) -> CloudHistoryPage {
    let inner = val.get("data").filter(|d| d.is_object());
    let error_code = json_opt_i64_field(val, &["e", "error_code"])
        .filter(|&n| n != 0)
        .or_else(|| {
            inner
                .and_then(|d| json_opt_i64_field(d, &["e", "error_code"]))
                .filter(|&n| n != 0)
        })
        .or_else(|| json_opt_i64_field(val, &["e", "error_code"]))
        .or_else(|| inner.and_then(|d| json_opt_i64_field(d, &["e", "error_code"])))
        .and_then(|n| i32::try_from(n).ok())
        .unwrap_or(0);
    let has_more = inner
        .and_then(|d| json_bool_field(d, &["hasMore"]))
        .or_else(|| json_bool_field(val, &["hasMore"]))
        .unwrap_or(false);
    let is_old = inner
        .and_then(|d| json_bool_field(d, &["isOld"]))
        .or_else(|| json_bool_field(val, &["isOld"]))
        .unwrap_or(false);
    let last_cli_msg_id = inner
        .and_then(|d| json_opt_i64_field(d, &["lastClientMsgId"]))
        .or_else(|| json_opt_i64_field(val, &["lastClientMsgId"]))
        .unwrap_or(0);
    let last_global_msg_id = inner
        .and_then(|d| json_opt_i64_field(d, &["lastMsgId", "lastGlobalMsgId"]))
        .or_else(|| json_opt_i64_field(val, &["lastMsgId", "lastGlobalMsgId"]))
        .unwrap_or(0);
    let messages = inner
        .and_then(|d| {
            ["msg", "msgs", "messages"]
                .iter()
                .find_map(|k| d.get(*k).and_then(Value::as_array))
        })
        .or_else(|| {
            ["msg", "msgs", "messages"]
                .iter()
                .find_map(|k| val.get(*k).and_then(Value::as_array))
        })
        .cloned()
        .unwrap_or_default();
    let msg_ids = extract_msg_ids_from_history_value(val, None);

    CloudHistoryPage {
        messages,
        msg_ids,
        last_cli_msg_id,
        last_global_msg_id,
        has_more,
        is_old,
        error_code,
    }
}

/// Parses a group page from an `mfetch` response, returning `(msg_ids, has_more, next_gmi, next_cmi)`.
pub fn parse_mfetch_group_page(val: &Value, gid: &str) -> (Vec<String>, bool, i64, i64) {
    let msg_ids = extract_msg_ids_from_history_value(val, Some(gid));
    let root = val.get("data").filter(|d| d.is_object()).unwrap_or(val);
    let fg = gid.trim();
    let target = root
        .get("groupMessages")
        .and_then(Value::as_array)
        .and_then(|arr| {
            arr.iter()
                .find(|entry| !fg.is_empty() && item_gid_token(entry).as_deref() == Some(fg))
        })
        .unwrap_or(root);

    let has_more = json_bool_field(target, &["hasMore"])
        .or_else(|| json_bool_field(root, &["hasMore"]))
        .unwrap_or(false);
    let mut next_gmi = json_opt_i64_field(target, &["lastMsgId", "nextGmi", "fGmi"])
        .or_else(|| json_opt_i64_field(root, &["lastMsgId", "nextGmi", "fGmi"]))
        .unwrap_or(0);
    let next_cmi = json_opt_i64_field(target, &["lastClientMsgId", "nextCmi", "fCmi"])
        .or_else(|| json_opt_i64_field(root, &["lastClientMsgId", "nextCmi", "fCmi"]))
        .unwrap_or(0);

    if has_more && next_gmi <= 0 {
        next_gmi = msg_ids
            .iter()
            .filter_map(|id| id.parse::<u64>().ok())
            .filter(|&u| u > 0)
            .filter_map(|u| i64::try_from(u).ok())
            .min()
            .unwrap_or(0);
    }

    (msg_ids, has_more, next_gmi, next_cmi)
}

/// Builds inner JSON payload for preload offline group messages (`hck.java:164-179`).
pub fn build_preload_groups_payload(group_ids: &[i64]) -> Result<Value, MobileError> {
    if group_ids.is_empty() {
        return Err(MobileError::InvalidArgument("thieu group_id".into()));
    }
    let mut groups = Vec::with_capacity(group_ids.len());
    for &gid in group_ids {
        if gid <= 0 {
            return Err(MobileError::InvalidArgument(
                "group_id phai la so nguyen duong".into(),
            ));
        }
        groups.push(json!({
            "gid": gid,
            "glbMsgId": 0,
            "tsJoinGroup": 0,
        }));
    }
    Ok(json!({
        "data": json!({
            "loadType": 0,
            "group": groups,
        })
        .to_string(),
    }))
}

// ---------------------------------------------------------------------------
// 5. Quick messages (`cmd = 2085..2088, sub_cmd = 0`)
// ---------------------------------------------------------------------------

/// `cmd = 2085, sub_cmd = 0` (`g1v.java:5127-5161`, `nm4.java:816-859`).
pub fn build_get_quick_message_params(version: i64) -> Result<Vec<u8>, MobileError> {
    let mut buf = PacketBuf::new();
    buf.write_u8(CLIENT_TYPE_IOS)
        .write_i32(CLIENT_VERSION_IOS);
    buf.write_str_i32("")?;
    buf.write_u8(0).write_u8(0).write_i64(version);
    Ok(buf.into_vec())
}

/// `cmd = 2086, sub_cmd = 0` (`ulk.java:96-158`, `tlk.java:19-25`).
pub fn build_add_quick_message_params(
    keyword: &str,
    message: &str,
    media_type: i32,
    media_json: &str,
) -> Result<Vec<u8>, MobileError> {
    let kw = keyword.trim();
    let msg = message.trim();
    if kw.is_empty() {
        return Err(MobileError::InvalidArgument("thieu keyword".into()));
    }
    if msg.is_empty() {
        return Err(MobileError::InvalidArgument("thieu title".into()));
    }
    let content_json = json!({ "title": msg }).to_string();
    let mut buf = PacketBuf::new();
    buf.write_u8(CLIENT_TYPE_IOS)
        .write_i32(CLIENT_VERSION_IOS);
    buf.write_str_i32("")?;
    buf.write_u8(0).write_u8(0);
    buf.write_str_i32(kw)?;
    buf.write_i32(media_type);
    buf.write_str_i32(&content_json)?;
    buf.write_str_i32(media_json)?;
    Ok(buf.into_vec())
}

/// `cmd = 2087, sub_cmd = 0` (`ulk.java:222-284`, `tlk.java:33-39`).
pub fn build_update_quick_message_params(
    item_id: i64,
    keyword: &str,
    message: &str,
    media_type: i32,
    media_json: &str,
) -> Result<Vec<u8>, MobileError> {
    if item_id <= 0 {
        return Err(MobileError::InvalidArgument(
            "item_id phai la so nguyen duong".into(),
        ));
    }
    let content_json = json!({ "title": message.trim() }).to_string();
    let mut buf = PacketBuf::new();
    buf.write_u8(CLIENT_TYPE_IOS)
        .write_i32(CLIENT_VERSION_IOS);
    buf.write_str_i32("")?;
    buf.write_u8(0).write_u8(0).write_i64(item_id);
    buf.write_str_i32(keyword.trim())?;
    buf.write_i32(media_type);
    buf.write_str_i32(&content_json)?;
    buf.write_str_i32(media_json)?;
    Ok(buf.into_vec())
}

/// `cmd = 2088, sub_cmd = 0` (`g1v.java:2296-2330`).
pub fn build_remove_quick_message_params(item_id: i64) -> Result<Vec<u8>, MobileError> {
    if item_id <= 0 {
        return Err(MobileError::InvalidArgument(
            "item_id phai la so nguyen duong".into(),
        ));
    }
    let mut buf = PacketBuf::new();
    buf.write_u8(CLIENT_TYPE_IOS)
        .write_i32(CLIENT_VERSION_IOS);
    buf.write_str_i32("")?;
    buf.write_u8(0).write_u8(0).write_i64(item_id);
    Ok(buf.into_vec())
}

// ---------------------------------------------------------------------------
// 6. Quote & Forward chat frame builders (`113/41` 1-1, `207/1` group)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
pub struct QuoteData<'a> {
    pub owner_id: i32,
    pub cli_msg_id: i64,
    pub global_msg_id: i64,
    pub ts_ms: i64,
    pub qmsg_type: &'a str,
    pub qmsg: &'a str,
    pub attach_json: &'a str,
    pub qmsg_ttl: i64,
}

/// Resolves numeric `i16` wire server message type from either string `msgType` or numeric fallback.
pub fn resolve_qmsg_wire_type(msg_type: &str, numeric_fallback: Option<i16>) -> i16 {
    let trimmed = msg_type.trim();
    if !trimmed.is_empty() {
        if let Ok(n) = trimmed.parse::<i16>() {
            return n;
        }
        return wire_server_msg_type(trimmed) as i16;
    }
    numeric_fallback.unwrap_or(1)
}

fn write_quote_tag2(buf: &mut PacketBuf, quote: &QuoteData<'_>, wire_mt: i16) -> Result<(), MobileError> {
    buf.write_u8(2)
        .write_i32(quote.owner_id)
        .write_i64(quote.cli_msg_id)
        .write_i64(quote.global_msg_id)
        .write_i64(quote.ts_ms)
        .write_i16(wire_mt);
    buf.write_str_u16(quote.qmsg)?;
    buf.write_str_u16(quote.attach_json)?;
    buf.write_i64(quote.qmsg_ttl);
    Ok(())
}

fn write_mentions_tag11(
    buf: &mut PacketBuf,
    text: &str,
    mentions: &[Value],
) -> Result<(), MobileError> {
    let count = u16::try_from(mentions.len())
        .map_err(|_| MobileError::InvalidArgument("Qua nhieu mention".into()))?;
    let utf16_len = text.encode_utf16().count();
    buf.write_u8(11).write_u16(count);
    for m in mentions {
        let pos = m["pos"]
            .as_i64()
            .or_else(|| m["pos"].as_str().and_then(|s| s.trim().parse().ok()))
            .ok_or_else(|| MobileError::InvalidArgument("mention thieu pos".into()))?;
        let len = m["len"]
            .as_i64()
            .or_else(|| m["len"].as_str().and_then(|s| s.trim().parse().ok()))
            .ok_or_else(|| MobileError::InvalidArgument("mention thieu len".into()))?;
        let uid = m["uid"]
            .as_i64()
            .or_else(|| m["uid"].as_str().and_then(|s| s.trim().parse().ok()))
            .unwrap_or(0);
        let mtype = m["type"]
            .as_i64()
            .or_else(|| m["type"].as_str().and_then(|s| s.trim().parse().ok()))
            .unwrap_or(if uid == -1 { 1 } else { 0 });
        if pos < 0 || len <= 0 {
            return Err(MobileError::InvalidArgument(
                "mention pos/len khong hop le".into(),
            ));
        }
        let pos_i16 = i16::try_from(pos)
            .map_err(|_| MobileError::InvalidArgument("mention pos vuot gioi han".into()))?;
        let len_i16 = i16::try_from(len)
            .map_err(|_| MobileError::InvalidArgument("mention len vuot gioi han".into()))?;
        let end = (pos as usize)
            .checked_add(len as usize)
            .filter(|e| *e <= utf16_len);
        if end.is_none() {
            return Err(MobileError::InvalidArgument(
                "mention vuot do dai tin nhan".into(),
            ));
        }
        let mtype_i8 = i8::try_from(mtype)
            .map_err(|_| MobileError::InvalidArgument("mention type khong hop le".into()))?;
        buf.write_i8(mtype_i8).write_i16(pos_i16).write_i16(len_i16);
        if mtype_i8 == 0 {
            let uid32 = u32::try_from(uid)
                .ok()
                .filter(|&v| v > 0)
                .ok_or_else(|| MobileError::InvalidArgument("mention uid khong hop le".into()))?;
            buf.write_i32(uid32 as i32);
        }
    }
    Ok(())
}

/// Builds 1-1 encrypted quote body (`cmd = 113, sub_cmd = 41`, `ZolaCrypto.swift:798-815`).
#[allow(clippy::too_many_arguments)]
pub fn build_quote_1to1_body(
    text: &str,
    key: &[u8],
    iv: &[u8; 16],
    cid: i64,
    tracking: &str,
    quote: &QuoteData<'_>,
    wire_mt: i16,
    reply_ttl_ms: i64,
) -> Result<Vec<u8>, MobileError> {
    if !matches!(key.len(), 16 | 32) || text.is_empty() || tracking.len() != 32 {
        return Err(MobileError::InvalidArgument(
            "Gói trích dẫn 1-1 không hợp lệ".into(),
        ));
    }
    if tracking.bytes().any(|b| b == b'"' || b == b'\\') {
        return Err(MobileError::InvalidArgument(
            "Tracking không hợp lệ".into(),
        ));
    }
    let ct = aes_cbc_encrypt(key, iv, text.as_bytes())?;
    let ct_len = u16::try_from(ct.len())
        .map_err(|_| MobileError::InvalidArgument("Tin nhắn quá dài".into()))?;
    let reference = format!(
        "{{\"id\":\"{tracking}\",\"ts\":{cid},\"logSrcType\":5,\"fwLvl\":0}}"
    );
    let prop_count = if reply_ttl_ms > 0 { 4_u8 } else { 3_u8 };

    let mut buf = PacketBuf::new();
    buf.write_i16(41).write_u8(prop_count);
    buf.write_u8(7)
        .write_u8(0)
        .write_i64(-1)
        .write_i32(1);
    buf.write_str_i32(ONE_TO_ONE_EXT_JSON)?;
    buf.write_u8(5).write_i32(3);
    buf.write_str_i32(&reference)?;
    write_quote_tag2(&mut buf, quote, wire_mt)?;
    if reply_ttl_ms > 0 {
        buf.write_u8(8).write_i64(reply_ttl_ms);
    }
    buf.write_u8(1)
        .write_bytes(iv)
        .write_u16(ct_len)
        .write_bytes(&ct);
    Ok(buf.into_vec())
}

/// Builds group quote body (`cmd = 207, sub_cmd = 1`, `ZolaCrypto.swift:921-1035`).
pub fn build_quote_group_body(
    text: &str,
    quote: &QuoteData<'_>,
    wire_mt: i16,
    mentions: &[Value],
    reply_ttl_ms: i64,
) -> Result<Vec<u8>, MobileError> {
    if text.is_empty() {
        return Err(MobileError::InvalidArgument("text rong".into()));
    }
    let mut prop_count = 1_u8;
    if !mentions.is_empty() {
        prop_count = prop_count
            .checked_add(1)
            .ok_or_else(|| MobileError::InvalidArgument("Qua nhieu thuoc tinh".into()))?;
    }
    if reply_ttl_ms > 0 {
        prop_count = prop_count
            .checked_add(1)
            .ok_or_else(|| MobileError::InvalidArgument("Qua nhieu thuoc tinh".into()))?;
    }

    let mut buf = PacketBuf::new();
    buf.write_i16(1).write_u8(prop_count);
    if !mentions.is_empty() {
        write_mentions_tag11(&mut buf, text, mentions)?;
    }
    write_quote_tag2(&mut buf, quote, wire_mt)?;
    if reply_ttl_ms > 0 {
        buf.write_u8(8).write_i64(reply_ttl_ms);
    }
    buf.write_bytes(text.as_bytes());
    Ok(buf.into_vec())
}

/// Builds 1-1 encrypted forward body (`cmd = 113, sub_cmd = 41`, `wy3.java:112-138`, `ZolaCrypto.swift:1003-1011`).
pub fn build_forward_1to1_body(
    message: &str,
    key: &[u8],
    iv: &[u8; 16],
    ref_json: &str,
    ttl_ms: i64,
) -> Result<Vec<u8>, MobileError> {
    if !matches!(key.len(), 16 | 32) || message.is_empty() || ref_json.is_empty() {
        return Err(MobileError::InvalidArgument(
            "Gói chuyển tiếp 1-1 không hợp lệ".into(),
        ));
    }
    let ct = aes_cbc_encrypt(key, iv, message.as_bytes())?;
    let ct_len = u16::try_from(ct.len())
        .map_err(|_| MobileError::InvalidArgument("Tin nhắn quá dài".into()))?;
    let prop_count = if ttl_ms > 0 { 3_u8 } else { 2_u8 };

    let mut buf = PacketBuf::new();
    buf.write_i16(41).write_u8(prop_count);
    buf.write_u8(7)
        .write_u8(0)
        .write_i64(-1)
        .write_i32(1);
    buf.write_str_i32(ONE_TO_ONE_EXT_JSON)?;
    buf.write_u8(5).write_i32(3);
    buf.write_str_i32(ref_json)?;
    if ttl_ms > 0 {
        buf.write_u8(8).write_i64(ttl_ms);
    }
    buf.write_u8(1)
        .write_bytes(iv)
        .write_u16(ct_len)
        .write_bytes(&ct);
    Ok(buf.into_vec())
}

/// Builds group forward body (`cmd = 207, sub_cmd = 1`, `g1v.java:1027-1044`, `ZolaCrypto.swift:1003-1011`).
pub fn build_forward_group_body(
    message: &str,
    ref_json: &str,
    ttl_ms: i64,
) -> Result<Vec<u8>, MobileError> {
    if message.is_empty() || ref_json.is_empty() {
        return Err(MobileError::InvalidArgument(
            "Gói chuyển tiếp nhóm không hợp lệ".into(),
        ));
    }
    let prop_count = if ttl_ms > 0 { 2_u8 } else { 1_u8 };
    let mut buf = PacketBuf::new();
    buf.write_i16(1).write_u8(prop_count);
    buf.write_u8(5).write_i32(3);
    buf.write_str_i32(ref_json)?;
    if ttl_ms > 0 {
        buf.write_u8(8).write_i64(ttl_ms);
    }
    buf.write_bytes(message.as_bytes());
    Ok(buf.into_vec())
}

// ---------------------------------------------------------------------------
// 7. Delivered ACK & Local Media Store filtering
// ---------------------------------------------------------------------------

pub fn json_i64_field(v: &Value, keys: &[&str]) -> i64 {
    keys.iter()
        .find_map(|k| {
            v.get(*k).and_then(|val| {
                val.as_i64()
                    .or_else(|| val.as_u64().and_then(|u| i64::try_from(u).ok()))
                    .or_else(|| val.as_str().and_then(|s| s.trim().parse::<i64>().ok()))
            })
        })
        .unwrap_or(0)
}

/// Builds delivered items array (`seen: 0`) from local store history, falling back to numeric `msg_ids`.
pub fn build_delivered_items_from_history(
    is_group: bool,
    tid: i64,
    own_uid: i64,
    history: &[Value],
    msg_ids: &[String],
) -> Vec<Value> {
    let mut raws: Vec<Value> = history
        .iter()
        .rev()
        .filter(|m| {
            m["is_self"] != true
                && m["direction"] != "out"
                && m["raw"].is_object()
                && (msg_ids.is_empty()
                    || msg_ids.iter().any(|mid| {
                        [&m["id"], &m["raw"]["msgId"], &m["raw"]["cliMsgId"]]
                            .iter()
                            .any(|v| crate::zalo::cursor::text(v) == *mid)
                    }))
        })
        .take(50)
        .map(|m| m["raw"].clone())
        .collect();
    raws.reverse();

    let mut items: Vec<Value> = raws
        .iter()
        .filter_map(|raw| {
            let gmi = json_i64_field(raw, &["msgId", "globalMsgId", "gmi", "id"]);
            if gmi <= 0 {
                return None;
            }
            let cmi = json_i64_field(raw, &["cliMsgId", "cmi"]);
            let si = json_i64_field(raw, &["uidFrom", "fromUid", "si"]);
            let di = if is_group {
                tid
            } else {
                let d = json_i64_field(raw, &["idTo", "toUid", "di"]);
                if d > 0 { d } else { own_uid }
            };
            let ts = json_i64_field(raw, &["ts", "sendDttm"]);
            let mt_str = raw["msgType"].as_str().unwrap_or("webchat");
            let mt = wire_server_msg_type(mt_str);
            let mut item = json!({
                "gmi": gmi,
                "cmi": cmi,
                "fromDI": 0,
                "ts": ts,
                "si": if si > 0 { si } else { tid },
                "cmd": if is_group { 201 } else { 101 },
                "mt": mt,
                "at": if is_group { 3 } else { 5 },
                "di": di,
            });
            if !is_group {
                item["st"] = json!(5);
            }
            Some(item)
        })
        .collect();

    if items.is_empty() {
        for raw_id in msg_ids.iter().take(50) {
            if let Ok(gmi) = raw_id.trim().parse::<i64>()
                && gmi > 0
            {
                let mut item = json!({
                    "gmi": gmi,
                    "cmi": 0,
                    "fromDI": 0,
                    "ts": 0,
                    "si": tid,
                    "cmd": if is_group { 201 } else { 101 },
                    "mt": 1,
                    "at": if is_group { 3 } else { 5 },
                    "di": if is_group { tid } else { own_uid },
                });
                if !is_group {
                    item["st"] = json!(5);
                }
                items.push(item);
            }
        }
    }
    items
}

/// Encodes `{"data": items, "seen": 0}` (`ZolaCrypto.swift:1891-1923`, `cfg.java:682-704`, `pc.java:380-405`).
pub fn build_delivered_ack_body(items: &[Value]) -> Result<Vec<u8>, MobileError> {
    if items.is_empty() {
        return Err(MobileError::InvalidArgument("thieu msg_ids".into()));
    }
    serde_json::to_vec(&json!({ "data": items, "seen": 0 }))
        .map_err(|e| MobileError::InvalidArgument(format!("Loi ma hoa delivered: {e}")))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum MediaFilter {
    All,
    PhotoOrVideo,
    Photo,
    Video,
    File,
    Voice,
    Link,
}

impl MediaFilter {
    fn parse(raw: Option<&str>) -> Result<Self, MobileError> {
        let Some(val) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
            return Ok(Self::All);
        };
        match val.to_ascii_lowercase().as_str() {
            "all" => Ok(Self::All),
            "media" => Ok(Self::PhotoOrVideo),
            "photo" | "image" | "photos" | "images" => Ok(Self::Photo),
            "video" | "videos" => Ok(Self::Video),
            "file" | "files" => Ok(Self::File),
            "voice" | "audio" => Ok(Self::Voice),
            "link" | "links" => Ok(Self::Link),
            _ => Err(MobileError::InvalidArgument(format!(
                "media_type khong hop le: {val}"
            ))),
        }
    }
}

/// Filters normalized messages from local `Store::history` by media kind (`otf.java:1086,1188`, `ZolaMessageStore.swift:115`).
pub fn filter_conversation_media(
    history: &[Value],
    media_type: Option<&str>,
    limit: usize,
) -> Result<Vec<Value>, MobileError> {
    let filter = MediaFilter::parse(media_type)?;
    if limit == 0 {
        return Ok(Vec::new());
    }
    let mut items = Vec::new();
    for m in history.iter().rev() {
        if m.get("recalled") == Some(&Value::Bool(true)) {
            continue;
        }
        let kind = m.get("kind").and_then(Value::as_str).unwrap_or("");
        if kind == "system" {
            continue;
        }
        let raw_mt = m
            .pointer("/raw/msgType")
            .and_then(Value::as_str)
            .unwrap_or("");
        let is_photo =
            kind == "photo" || matches!(raw_mt, "chat.photo" | "chat.gif" | "photo" | "image");
        let is_video = kind == "video" || raw_mt == "chat.video.msg";
        let is_file =
            kind == "file" || matches!(raw_mt, "share.file" | "file" | "sharefile");
        let is_voice =
            kind == "voice" || matches!(raw_mt, "chat.voice" | "voice" | "voicemp3" | "mp3");
        let text_has_url = m
            .get("text")
            .and_then(Value::as_str)
            .is_some_and(|s| s.contains("https://") || s.contains("http://"));
        let raw_has_link = matches!(
            raw_mt,
            "chat.link" | "chat.recommended" | "chat.webcontent" | "chat.webcontent.v2"
        ) || m
            .pointer("/raw/content/href")
            .and_then(Value::as_str)
            .is_some_and(|s| {
                (s.starts_with("http://") || s.starts_with("https://"))
                    && !is_photo
                    && !is_video
                    && !is_file
                    && !is_voice
            });
        let is_link = !is_photo && !is_video && !is_file && !is_voice && (text_has_url || raw_has_link);

        let matched = match filter {
            MediaFilter::All => is_photo || is_video || is_file || is_voice || is_link,
            MediaFilter::PhotoOrVideo => is_photo || is_video,
            MediaFilter::Photo => is_photo,
            MediaFilter::Video => is_video,
            MediaFilter::File => is_file,
            MediaFilter::Voice => is_voice,
            MediaFilter::Link => is_link,
        };
        if matched {
            items.push(m.clone());
            if items.len() >= limit {
                break;
            }
        }
    }
    Ok(items)
}

// ---------------------------------------------------------------------------
// 8. Message status queries (`cmd = 2131, 2132, sub_cmd = 0`)
// ---------------------------------------------------------------------------

/// `cmd = 2132, sub_cmd = 0` (`java-bad-dex3/sources/defpackage/vmo.java:1050-1069`).
pub fn build_get_direct_message_status_params(uids: &[i32]) -> Result<Vec<u8>, MobileError> {
    if uids.is_empty() {
        return Err(MobileError::InvalidArgument("thieu data".into()));
    }
    if uids.len() > 200 {
        return Err(MobileError::InvalidArgument("qua_nhieu_id".into()));
    }
    let mut buf = PacketBuf::new();
    buf.write_u8(CLIENT_TYPE_IOS)
        .write_i32(CLIENT_VERSION_IOS);
    buf.write_str_i32(MSG_STATUS_EXT_JSON)?;
    buf.write_u8(0).write_u8(0);
    buf.write_i32(uids.len() as i32);
    for &uid in uids {
        buf.write_i32(uid);
    }
    Ok(buf.into_vec())
}

/// `cmd = 2131, sub_cmd = 0` (`java-bad-dex3/sources/defpackage/vmo.java:1123-1148`).
pub fn build_get_group_message_status_params(
    items: &[(i32, Vec<i32>)],
) -> Result<Vec<u8>, MobileError> {
    if items.is_empty() {
        return Err(MobileError::InvalidArgument("thieu groupIdOrItems".into()));
    }
    if items.len() > 200 {
        return Err(MobileError::InvalidArgument("qua_nhieu_id".into()));
    }
    let mut buf = PacketBuf::new();
    buf.write_u8(CLIENT_TYPE_IOS)
        .write_i32(CLIENT_VERSION_IOS);
    buf.write_str_i32(MSG_STATUS_EXT_JSON)?;
    buf.write_u8(0).write_u8(0);
    buf.write_i32(items.len() as i32);
    for (gid, members) in items {
        let member_count = i32::try_from(members.len())
            .map_err(|_| MobileError::InvalidArgument("qua_nhieu_id".into()))?;
        buf.write_i32(*gid).write_i32(member_count);
        for &m in members {
            buf.write_i32(m);
        }
    }
    Ok(buf.into_vec())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn build_group_cloud_msg_params_matches_g1v_wire_layout() {
        let bytes = build_group_cloud_msg_params(
            9001,
            123456,
            789012,
            CLOUD_USER_TYPE_GROUP,
            CLOUD_LOAD_BACKWARD,
            1,
        )
        .unwrap();
        let mut expected = Vec::new();
        expected.push(CLIENT_TYPE_IOS);
        expected.extend_from_slice(&CLIENT_VERSION_IOS.to_le_bytes());
        expected.extend_from_slice(&0_i32.to_le_bytes()); // ""
        expected.push(0); // clientLanguage = 0 (vi)
        expected.push(1); // source
        expected.extend_from_slice(&9001_i32.to_le_bytes());
        expected.extend_from_slice(&123456_i64.to_le_bytes());
        expected.extend_from_slice(&789012_i64.to_le_bytes());
        expected.push(CLOUD_USER_TYPE_GROUP);
        expected.push(CLOUD_LOAD_BACKWARD);
        assert_eq!(bytes, expected);

        let clamped = build_group_cloud_msg_params(
            42,
            -10,
            -99,
            CLOUD_USER_TYPE_SINGLE,
            CLOUD_LOAD_JUMP,
            3,
        )
        .unwrap();
        assert_eq!(clamped.len(), 33);
        assert_eq!(&clamped[15..23], &0_i64.to_le_bytes());
        assert_eq!(&clamped[23..31], &0_i64.to_le_bytes());
        assert_eq!(clamped[31], CLOUD_USER_TYPE_SINGLE);
        assert_eq!(clamped[32], CLOUD_LOAD_JUMP);

        assert!(build_group_cloud_msg_params(0, 1, 1, 6, 0, 1).is_err());
        assert!(build_group_cloud_msg_params(-5, 1, 1, 6, 0, 1).is_err());
    }

    #[test]
    fn parse_cloud_history_page_handles_normal_and_is_old_empty_transition() {
        let normal = json!({
            "e": 0,
            "data": {
                "hasMore": false,
                "isOld": 0,
                "lastClientMsgId": "111",
                "lastMsgId": 222,
                "msg": [
                    { "text": { "type": "chat.text", "data": { "id": 1001, "msg": "hi" } } },
                    { "globalMsgId": "1002" }
                ]
            }
        });
        let page = parse_cloud_history_page(&normal);
        assert_eq!(page.error_code, 0);
        assert!(!page.has_more);
        assert!(!page.is_old);
        assert_eq!(page.last_cli_msg_id, 111);
        assert_eq!(page.last_global_msg_id, 222);
        assert_eq!(page.messages.len(), 2);
        assert_eq!(page.msg_ids, vec!["1001", "1002"]);

        let transition = json!({
            "error_code": 0,
            "msg": [],
            "hasMore": true,
            "isOld": 1,
            "lastClientMsgId": 500,
            "lastMsgId": 600
        });
        let trans_page = parse_cloud_history_page(&transition);
        assert_eq!(trans_page.error_code, 0);
        assert!(trans_page.messages.is_empty());
        assert!(trans_page.msg_ids.is_empty());
        assert!(trans_page.has_more);
        assert!(trans_page.is_old);
        assert_eq!(trans_page.last_cli_msg_id, 500);
        assert_eq!(trans_page.last_global_msg_id, 600);
    }

    #[test]
    fn extract_msg_ids_from_history_value_dedupes_and_filters_by_gid() {
        let payload = json!({
            "data": {
                "msg": [
                    { "text": { "type": "chat.text", "data": { "id": "200" } } },
                    { "globalMsgId": 200 },
                    { "id": 0 },
                    { "msgId": "abc" },
                    { "data": { "msg_id": "201" } }
                ],
                "lastMsgs": [
                    { "gid": "9001", "gmi": 300 },
                    { "text": { "type": "chat.text", "data": { "to": "9001", "id": "310" } } },
                    { "gid": "9002", "gmi": 301 },
                    { "text": { "type": "chat.text", "data": { "to": 9002, "globalMsgId": "311" } } }
                ],
                "groupMessages": [
                    {
                        "gId": 9001,
                        "messages": [
                            { "global_msg_id": "400" },
                            { "id": 400 }
                        ]
                    },
                    {
                        "groupId": "9002",
                        "messages": [
                            { "globalMsgId": 401 }
                        ]
                    }
                ]
            }
        });

        assert_eq!(
            extract_msg_ids_from_history_value(&payload, Some("9001")),
            vec!["300", "310", "400"]
        );
        assert_eq!(
            extract_msg_ids_from_history_value(&payload, Some("9002")),
            vec!["301", "311", "401"]
        );
        assert_eq!(
            extract_msg_ids_from_history_value(&payload, None),
            vec!["200", "201", "300", "310", "301", "311", "400", "401"]
        );
    }

    #[test]
    fn extract_msg_ids_preload_routes_by_text_data_to_and_rejects_missing_gid() {
        let preload = json!({
            "data": {
                "lastMsgs": [
                    {
                        "text": {
                            "type": "chat.text",
                            "data": { "to": "9001", "id": "5001", "msg": "g1" }
                        }
                    },
                    {
                        "text": {
                            "type": "chat.text",
                            "data": { "to": 9002, "globalMsgId": 5002, "msg": "g2" }
                        }
                    },
                    {
                        "text": {
                            "type": "chat.text",
                            "data": { "id": "5003", "msg": "missing_gid" }
                        }
                    }
                ]
            }
        });

        assert_eq!(
            extract_msg_ids_from_history_value(&preload, Some("9001")),
            vec!["5001"]
        );
        assert_eq!(
            extract_msg_ids_from_history_value(&preload, Some("9002")),
            vec!["5002"]
        );
        assert_eq!(
            extract_msg_ids_from_history_value(&preload, None),
            vec!["5001", "5002", "5003"]
        );
    }

    #[test]
    fn parse_mfetch_group_page_computes_min_fallback_when_next_gmi_missing() {
        let val = json!({
            "data": {
                "groupMessages": [
                    {
                        "gid": "9001",
                        "hasMore": 1,
                        "lastMsgId": 0,
                        "lastClientMsgId": 88,
                        "messages": [
                            { "globalMsgId": "500" },
                            { "msgId": 350 },
                            { "id": "420" }
                        ]
                    },
                    {
                        "gid": "9002",
                        "hasMore": false,
                        "lastMsgId": 100,
                        "messages": [
                            { "globalMsgId": 99 }
                        ]
                    }
                ]
            }
        });
        assert_eq!(
            parse_mfetch_group_page(&val, "9001"),
            (vec!["500".into(), "350".into(), "420".into()], true, 350, 88)
        );
        assert_eq!(
            parse_mfetch_group_page(&val, "9002"),
            (vec!["99".into()], false, 100, 0)
        );
    }

    #[test]
    fn build_preload_groups_payload_validates_and_serializes() {
        let payload = build_preload_groups_payload(&[9001, 9002]).unwrap();
        let inner: Value = serde_json::from_str(payload["data"].as_str().unwrap()).unwrap();
        assert_eq!(
            inner,
            json!({
                "loadType": 0,
                "group": [
                    { "gid": 9001, "glbMsgId": 0, "tsJoinGroup": 0 },
                    { "gid": 9002, "glbMsgId": 0, "tsJoinGroup": 0 }
                ]
            })
        );
        assert!(build_preload_groups_payload(&[]).is_err());
        assert!(build_preload_groups_payload(&[9001, 0]).is_err());
        assert!(build_preload_groups_payload(&[-1]).is_err());
    }

    #[test]
    fn build_my_cloud_femc_payload_formats_first_and_next_pages() {
        let first = build_my_cloud_femc_payload(0, 0, MY_CLOUD_TRACKING_MANUAL);
        assert_eq!(first["clientLanguage"], "0");
        assert_eq!(first["trackingSource"], "0");
        let first_inner: Value = serde_json::from_str(first["data"].as_str().unwrap()).unwrap();
        assert_eq!(
            first_inner,
            json!({
                "lastClientMsgId": 0,
                "lastGlobalMsgId": 0,
            })
        );

        let next = build_my_cloud_femc_payload(456_i64, 789_i64, MY_CLOUD_TRACKING_AUTO);
        assert_eq!(next["clientLanguage"], "0");
        assert_eq!(next["trackingSource"], "1");
        let next_inner: Value = serde_json::from_str(next["data"].as_str().unwrap()).unwrap();
        assert_eq!(
            next_inner,
            json!({
                "lastClientMsgId": 456,
                "lastGlobalMsgId": 789,
            })
        );

        let clamped = build_my_cloud_femc_payload(-5_i64, -10_i64, -2);
        assert_eq!(clamped["trackingSource"], "0");
        let clamped_inner: Value =
            serde_json::from_str(clamped["data"].as_str().unwrap()).unwrap();
        assert_eq!(
            clamped_inner,
            json!({
                "lastClientMsgId": 0,
                "lastGlobalMsgId": 0,
            })
        );
    }

    #[test]
    fn parse_cloud_history_page_reads_last_global_msg_id_alias() {
        let val = json!({
            "error_code": 0,
            "data": {
                "hasMore": true,
                "lastClientMsgId": "111",
                "lastGlobalMsgId": "222",
                "msg": [
                    { "globalMsgId": "333", "cliMsgId": "444", "msg": "ghi chu" }
                ]
            }
        });
        let page = parse_cloud_history_page(&val);
        assert_eq!(page.error_code, 0);
        assert!(page.has_more);
        assert_eq!(page.last_cli_msg_id, 111);
        assert_eq!(page.last_global_msg_id, 222);
        assert_eq!(page.messages.len(), 1);
        assert_eq!(page.msg_ids, vec!["333"]);
    }

    #[test]
    fn build_voice2text_params_formats_15_byte_header_and_json_for_langs() {
        for lang in [0_u8, 1_u8, 2_u8] {
            let bytes = build_voice2text_params(
                "  https://example.invalid/voice.aac  ",
                12345_i64,
                lang,
            )
            .unwrap();
            assert_eq!(bytes[0], CLIENT_TYPE_IOS);
            assert_eq!(&bytes[1..5], &CLIENT_VERSION_IOS.to_le_bytes());
            assert_eq!(&bytes[5..9], &0_i32.to_le_bytes());
            assert_eq!(bytes[9], lang);
            assert_eq!(bytes[10], 0);
            let json_len = i32::from_le_bytes(bytes[11..15].try_into().unwrap()) as usize;
            assert_eq!(bytes.len(), 15 + json_len);
            let payload: Value = serde_json::from_slice(&bytes[15..]).unwrap();
            assert_eq!(
                payload,
                json!({
                    "url": "https://example.invalid/voice.aac",
                    "fileId": 12345_i64,
                })
            );
        }
    }

    #[test]
    fn build_voice2text_params_rejects_invalid_inputs() {
        assert!(build_voice2text_params("file:///tmp/a.aac", 1_i64, 0).is_err());
        assert!(build_voice2text_params("", 1_i64, 0).is_err());
        assert!(build_voice2text_params("https://", 1_i64, 0).is_err());
        assert!(build_voice2text_params("https://example.invalid/a.aac", 0_i64, 0).is_err());
        assert!(build_voice2text_params("https://example.invalid/a.aac", -5_i64, 0).is_err());
        assert!(build_voice2text_params("https://example.invalid/a.aac", 1_i64, 3).is_err());
    }

    #[test]
    fn parse_voice2text_response_validates_file_id_and_extracts_fields() {
        let matched = parse_voice2text_response(
            &json!({
                "cliFileId": "42",
                "text": "  xin chao  ",
                "asr": { "lang": "vi", "confidence": 0.95 }
            }),
            42_i64,
        )
        .unwrap();
        assert_eq!(
            matched,
            Voice2TextReply {
                file_id: 42_i64,
                text: "xin chao".to_owned(),
                asr: Some(json!({ "lang": "vi", "confidence": 0.95 })),
            }
        );

        assert!(
            parse_voice2text_response(
                &json!({
                    "cliFileId": null,
                    "text": "  noi dung\n",
                    "asr": null
                }),
                77_i64,
            )
            .is_err()
        );

        assert!(parse_voice2text_response(&json!({ "text": "ok" }), 88_i64).is_err());
        assert!(parse_voice2text_response(&json!({}), 88_i64).is_err());

        assert!(
            parse_voice2text_response(&json!({ "cliFileId": 99, "text": "ok" }), 42_i64).is_err()
        );
        assert!(
            parse_voice2text_response(&json!({ "cliFileId": -1, "text": "ok" }), -1_i64).is_err()
        );
        assert!(
            parse_voice2text_response(&json!({ "cliFileId": "abc", "text": "ok" }), 42_i64)
                .is_err()
        );
        assert!(parse_voice2text_response(&json!("not-an-object"), 42_i64).is_err());
    }
}
