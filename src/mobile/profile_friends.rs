//! Native iOS 261002 profile, verification, bio, language, avatar, QR, friends, and device builders/normalizers.

use std::collections::BTreeMap;

use serde_json::{Map, Value, json};

use crate::mobile::{
    constants::{CLIENT_TYPE_IOS, CLIENT_VERSION_IOS},
    login::MobileError,
    personal::{normalize_alias_list, normalize_profile_obj},
    svc_common::PacketBuf,
};

// ---------------------------------------------------------------------------
// 1. Socket command & setting constants (exact Java / Swift source citations)
// ---------------------------------------------------------------------------

/// Mini-profile command (`tham-khao/apk-26-11-02/java-dex/sources/defpackage/g1v.java:4747-4785`).
pub const CMD_MINI_PROFILE: i16 = 1630;
/// Mini-profile subcommand (`tham-khao/apk-26-11-02/java-dex/sources/defpackage/g1v.java:4747-4785`).
pub const SUBCMD_MINI_PROFILE: i8 = 0;
/// Tracking source ID for account verification status query (`tham-khao/apk-26-11-02/java-dex5/sources/com/zing/zalo/ui/settings/SettingAccountAndSecurityV2View.java:1019`).
pub const TRACKING_SOURCE_VERIFICATION: i16 = 1163;

/// Extended profile command (`tham-khao/apk-26-11-02/java-dex5/sources/com/zing/zalo/ui/zviews/UpdatePersonalInfoView.java:740-777`).
pub const CMD_PROFILE_EXTEND: i16 = 1810;
/// Extended profile subcommand (`tham-khao/apk-26-11-02/java-dex5/sources/com/zing/zalo/ui/zviews/UpdatePersonalInfoView.java:740-777`).
pub const SUBCMD_PROFILE_EXTEND: i8 = 0;

/// Update profile bio/status command (`tham-khao/apk-26-11-02/java-dex/sources/defpackage/g1v.java:6020-6059`, `tham-khao/apk-26-11-02/java-dex3/sources/defpackage/o16.java:280-286`).
pub const CMD_UPDATE_PROFILE_BIO: i16 = 1811;
/// Update profile bio/status subcommand (`tham-khao/apk-26-11-02/java-dex/sources/defpackage/g1v.java:6020-6059`, `tham-khao/apk-26-11-02/java-dex3/sources/defpackage/o16.java:280-286`).
pub const SUBCMD_UPDATE_PROFILE_BIO: i8 = 0;

/// App language setting ID (`tham-khao/apk-26-11-02/java-dex5/sources/com/zing/zalo/ui/settings/SettingLanguageView.java:155-163`, `tham-khao/apk-26-11-02/java-dex5/sources/defpackage/at10.java:61-74`).
pub const SETTING_ID_LANGUAGE: u16 = 11;

/// Delete avatar history photo command (`tham-khao/apk-26-11-02/java-dex/sources/defpackage/g1v.java:2785-2815`, `tham-khao/apk-26-11-02/java-dex5/sources/defpackage/bi9.java:20-41`).
pub const CMD_DELETE_AVATAR: i16 = 612;
/// Delete avatar history photo subcommand (`tham-khao/apk-26-11-02/java-dex/sources/defpackage/g1v.java:2785-2815`, `tham-khao/apk-26-11-02/java-dex5/sources/defpackage/bi9.java:20-41`).
pub const SUBCMD_DELETE_AVATAR: i8 = 1;

/// Batch profiles command (`tham-khao/apk-26-11-02/java-dex/sources/defpackage/g1v.java:7579-7617`, `tham-khao/apk-26-11-02/java-dex5/sources/defpackage/yws.java:26`).
pub const CMD_BATCH_PROFILES: i16 = 394;
/// Batch profiles subcommand (`tham-khao/apk-26-11-02/java-dex/sources/defpackage/g1v.java:7579-7617`, `tham-khao/apk-26-11-02/java-dex5/sources/defpackage/yws.java:26`).
pub const SUBCMD_BATCH_PROFILES: i8 = 1;

/// QR code command (`tham-khao/apk-26-11-02/java-dex/sources/defpackage/g1v.java:4955-4989`, `tham-khao/apk-26-11-02/java-dex3/sources/defpackage/pfk.java:23-54`).
pub const CMD_QR_CODE: i16 = 900;
/// Own QR code subcommand (`tham-khao/apk-26-11-02/java-dex/sources/defpackage/g1v.java:4955-4989`).
pub const SUBCMD_QR_OWN: i8 = 0;
/// Official Account QR code subcommand (`tham-khao/apk-26-11-02/java-dex/sources/defpackage/g1v.java:4955-4989`).
pub const SUBCMD_QR_OA: i8 = 3;
/// Batch user QR codes subcommand (`tham-khao/apk-26-11-02/java-dex/sources/defpackage/g1v.java:4955-4989`, `tham-khao/apk-26-11-02/java-dex3/sources/defpackage/pfk.java:23-54`).
pub const SUBCMD_QR_BATCH: i8 = 4;

/// Close friends list command (`tham-khao/apk-26-11-02/java-dex/sources/defpackage/ojc.java:50-109`); empty 0B payload (`Vec::new()`).
pub const CMD_CLOSE_FRIENDS_GET: i16 = 390;
/// Close friends list subcommand (`tham-khao/apk-26-11-02/java-dex/sources/defpackage/ojc.java:50-109`).
pub const SUBCMD_CLOSE_FRIENDS_GET: i8 = 0;

/// Update close friend command (`tham-khao/apk-26-11-02/java-dex3/sources/defpackage/nn.java:46-161`, `tham-khao/apk-26-11-02/java-dex/sources/defpackage/ojc.java:19-47`).
pub const CMD_CLOSE_FRIEND_UPDATE: i16 = 389;
/// Update close friend subcommand (`tham-khao/apk-26-11-02/java-dex3/sources/defpackage/nn.java:46-161`, `tham-khao/apk-26-11-02/java-dex/sources/defpackage/ojc.java:19-47`).
pub const SUBCMD_CLOSE_FRIEND_UPDATE: i8 = 0;

/// Online friends command (`tham-khao/apk-26-11-02/java-dex/sources/defpackage/g1v.java:1802-1836`, `tham-khao/apk-26-11-02/java-dex4/sources/defpackage/yj20.java:4-14`).
pub const CMD_FRIEND_ONLINES: i16 = 142;
/// Online friends subcommand (`tham-khao/apk-26-11-02/java-dex/sources/defpackage/g1v.java:1802-1836`, `tham-khao/apk-26-11-02/java-dex4/sources/defpackage/yj20.java:4-14`).
pub const SUBCMD_FRIEND_ONLINES: i8 = 2;

/// Remove friend recommendation command (`tham-khao/apk-26-11-02/java-dex/sources/defpackage/g1v.java:4992-5057`, `tham-khao/apk-26-11-02/java-dex3/sources/defpackage/qkp.java:44-71`).
pub const CMD_REMOVE_FRIEND_RECOMMEND: i16 = 395;
/// Remove friend recommendation subcommand (`tham-khao/apk-26-11-02/java-dex/sources/defpackage/g1v.java:4992-5057`, `tham-khao/apk-26-11-02/java-dex3/sources/defpackage/qkp.java:44-71`).
pub const SUBCMD_REMOVE_FRIEND_RECOMMEND: i8 = 2;

/// Friend request status command (`tham-khao/apk-26-11-02/java-dex/sources/defpackage/g1v.java:7976-8020`, `tham-khao/zolakit/Sources/ZolaKit/ZolaCrypto.swift:2010-2035`).
pub const CMD_FRIEND_REQUEST_STATUS: i16 = 378;
/// Friend request status subcommand (`tham-khao/apk-26-11-02/java-dex/sources/defpackage/g1v.java:7976-8020`, `tham-khao/zolakit/Sources/ZolaKit/ZolaCrypto.swift:2010-2035`).
pub const SUBCMD_FRIEND_REQUEST_STATUS: i8 = 1;

/// Get last-read timestamp for contact tab (`tham-khao/apk-26-11-02/java-dex3/sources/defpackage/lza.java:200-234`).
pub const CMD_LAST_READ_CONTACT_TAB: i16 = 2190;
/// Subcommand for getting last-read contact tab (`tham-khao/apk-26-11-02/java-dex3/sources/defpackage/lza.java:200-234`).
pub const SUBCMD_LAST_READ_CONTACT_TAB: i8 = 0;

/// Mark contact tab as read (`tham-khao/apk-26-11-02/java-dex3/sources/defpackage/lza.java:293-328`).
pub const CMD_READ_CONTACT_TAB: i16 = 2191;
/// Subcommand for marking contact tab as read (`tham-khao/apk-26-11-02/java-dex3/sources/defpackage/lza.java:293-328`).
pub const SUBCMD_READ_CONTACT_TAB: i8 = 0;

/// List logged-in devices command (`tham-khao/apk-26-11-02/java-dex/sources/defpackage/g1v.java:4245-4295`).
pub const CMD_LIST_DEVICE: i16 = 1980;
/// List logged-in devices subcommand (`tham-khao/apk-26-11-02/java-dex/sources/defpackage/g1v.java:4245-4295`).
pub const SUBCMD_LIST_DEVICE: i8 = 1;

/// Search user by username command (`tham-khao/apk-26-11-02/java-dex/sources/defpackage/g1v.java:8561-8579`).
pub const CMD_SEARCH_USER_NAME: i16 = 515;
/// Search user by username subcommand (`tham-khao/apk-26-11-02/java-dex/sources/defpackage/g1v.java:8561-8579`).
pub const SUBCMD_SEARCH_USER_NAME: i8 = 4;

const AVATAR_URL_KEYS: &[&str] = &["avt_full", "fullAvt", "avatar", "avt", "avatarUrl"];
const UID_KEYS: &[&str] = &[
    "userId", "uid", "user_id", "id", "friendId", "toUid", "toid", "fid",
];

// ---------------------------------------------------------------------------
// 2. Private JSON & binary helpers
// ---------------------------------------------------------------------------

fn val_i64_opt(v: Option<&Value>) -> Option<i64> {
    match v {
        Some(Value::Number(n)) => n
            .as_i64()
            .or_else(|| n.as_u64().and_then(|u| i64::try_from(u).ok()))
            .or_else(|| n.as_f64().map(|f| f as i64)),
        Some(Value::String(s)) => s.trim().parse::<i64>().ok(),
        Some(Value::Bool(b)) => Some(i64::from(*b)),
        _ => None,
    }
}

fn val_str(v: Option<&Value>) -> String {
    match v {
        Some(Value::String(s)) => s.trim().to_owned(),
        Some(Value::Number(n)) => n.to_string(),
        _ => String::new(),
    }
}

fn first_non_empty(obj: &Map<String, Value>, keys: &[&str]) -> String {
    for &k in keys {
        let s = val_str(obj.get(k));
        if !s.is_empty() {
            return s;
        }
    }
    String::new()
}

fn first_uid_string(obj: &Map<String, Value>, fallback_uid: i64) -> String {
    for &k in UID_KEYS {
        let raw = val_str(obj.get(k));
        if !raw.is_empty() && raw != "0" {
            return raw;
        }
    }
    if fallback_uid > 0 {
        fallback_uid.to_string()
    } else {
        String::new()
    }
}

fn push_client_header(buf: &mut Vec<u8>) {
    buf.push(CLIENT_TYPE_IOS);
    buf.extend_from_slice(&CLIENT_VERSION_IOS.to_le_bytes());
}

fn push_u16_str(buf: &mut Vec<u8>, s: &str) {
    let bytes = s.as_bytes();
    let len = bytes.len().min(u16::MAX as usize);
    buf.extend_from_slice(&(len as u16).to_le_bytes());
    buf.extend_from_slice(&bytes[..len]);
}

fn strip_sk_recursive(val: &mut Value) {
    match val {
        Value::Object(map) => {
            map.remove("sk");
            for v in map.values_mut() {
                strip_sk_recursive(v);
            }
        }
        Value::Array(arr) => {
            for item in arr.iter_mut() {
                strip_sk_recursive(item);
            }
        }
        _ => {}
    }
}

// ---------------------------------------------------------------------------
// 3. Profile / Verification / Bio / Language / Avatar / QR
// ---------------------------------------------------------------------------

/// Builds `cmd=1630, subCmd=0` mini-profile binary payload (`10 + 4 * uids.len()` bytes).
///
/// Wire layout (`tham-khao/apk-26-11-02/java-dex/sources/defpackage/g1v.java:4747-4785`):
/// `i32LE(uids.len() as i32) || [i32LE(uid)]* || i16LE(tracking_source_id) || i32LE(0)`
pub fn build_mini_profile_params(uids: &[i32], tracking_source_id: i16) -> Vec<u8> {
    let mut buf = Vec::with_capacity(10 + 4 * uids.len());
    buf.extend_from_slice(&(uids.len() as i32).to_le_bytes());
    for &uid in uids {
        buf.extend_from_slice(&uid.to_le_bytes());
    }
    buf.extend_from_slice(&tracking_source_id.to_le_bytes());
    buf.extend_from_slice(&0_i32.to_le_bytes());
    buf
}

/// Normalizes account eKYC / verification status payload
/// (`tham-khao/apk-26-11-02/java-dex5/sources/defpackage/njn.java:139-167`,
/// `tham-khao/apk-26-11-02/java-dex5/sources/com/zing/zalo/ui/settings/SettingAccountAndSecurityV2View.java:1642-1651`).
pub fn normalize_verification_status(raw: &Value, own_uid: i64) -> Value {
    fn pick_from_slice(arr: &[Value], own_uid: i64) -> Option<&Value> {
        if own_uid > 0 {
            if let Some(matched) = arr.iter().find(|item| {
                item.as_object().is_some_and(|obj| {
                    val_i64_opt(obj.get("uid").or_else(|| obj.get("userId")).or_else(|| obj.get("id")))
                        == Some(own_uid)
                })
            }) {
                return Some(matched);
            }
        }
        arr.first()
    }

    let entry_val = if let Some(arr) = raw.as_array() {
        pick_from_slice(arr, own_uid)
    } else if let Some(arr) = raw.get("data").and_then(Value::as_array) {
        pick_from_slice(arr, own_uid)
    } else if raw.get("data").is_some_and(Value::is_object) {
        raw.get("data")
    } else if raw.is_object() {
        Some(raw)
    } else {
        None
    };

    let entry_obj = entry_val.and_then(Value::as_object);
    let uid_str = entry_obj
        .map(|obj| first_uid_string(obj, own_uid))
        .unwrap_or_else(|| {
            if own_uid > 0 {
                own_uid.to_string()
            } else {
                String::new()
            }
        });
    let vs = entry_obj
        .and_then(|obj| val_i64_opt(obj.get("verify_status")))
        .unwrap_or(-1);
    let status_str = match vs {
        0 => "unverified",
        1 => "verified",
        2 => "review",
        _ => "unknown",
    };
    let email_info = entry_obj
        .and_then(|obj| obj.get("email_info"))
        .cloned()
        .unwrap_or(Value::Null);

    json!({
        "uid": uid_str,
        "verify_status": vs,
        "status": status_str,
        "verified": vs == 1,
        "email_info": email_info,
        "raw": entry_val.cloned().unwrap_or_else(|| raw.clone()),
    })
}

/// Builds `cmd=1810, subCmd=0` extended profile payload (13 bytes).
///
/// Wire layout (`tham-khao/apk-26-11-02/java-dex5/sources/com/zing/zalo/ui/zviews/UpdatePersonalInfoView.java:740-777`):
/// `i16LE(0) || u8(CLIENT_TYPE_IOS) || i32LE(CLIENT_VERSION_IOS) || i16LE(0) || i32LE(profile_uid)`
pub fn build_profile_extend_params(profile_uid: i32) -> Vec<u8> {
    let mut buf = Vec::with_capacity(13);
    buf.extend_from_slice(&0_i16.to_le_bytes());
    push_client_header(&mut buf);
    buf.extend_from_slice(&0_i16.to_le_bytes());
    buf.extend_from_slice(&profile_uid.to_le_bytes());
    buf
}

/// Builds inner query parameters for `/api/profile/getextprofile` badge lookup
/// (`tham-khao/apk-26-11-02/java-dex2/sources/defpackage/z000.java:141-170`).
pub fn build_ext_profile_badge_inner(uids: &[i32]) -> Value {
    json!({
        "query": json!({
            "uids": uids,
            "fields": ["badge"],
        }).to_string()
    })
}

/// Builds `cmd=1811, subCmd=0` profile bio/status update payload (`17 + json.len()` bytes).
///
/// Wire layout (`tham-khao/apk-26-11-02/java-dex/sources/defpackage/g1v.java:6020-6059`,
/// `tham-khao/apk-26-11-02/java-dex3/sources/defpackage/o16.java:280-286`):
/// `i16LE(0) || u8(CLIENT_TYPE_IOS) || i32LE(CLIENT_VERSION_IOS) || i16LE(0) || i32LE(own_uid) || i32LE(json.len() as i32) || json`
pub fn build_update_profile_bio_params(own_uid: i32, status: &str, is_push_feed: bool) -> Vec<u8> {
    let json = json!([{
        "type": 7,
        "updateData": status,
        "isPushFeed": i32::from(is_push_feed),
    }])
    .to_string();
    let mut buf = Vec::with_capacity(17 + json.len());
    buf.extend_from_slice(&0_i16.to_le_bytes());
    push_client_header(&mut buf);
    buf.extend_from_slice(&0_i16.to_le_bytes());
    buf.extend_from_slice(&own_uid.to_le_bytes());
    buf.extend_from_slice(&(json.len() as i32).to_le_bytes());
    buf.extend_from_slice(json.as_bytes());
    buf
}

/// Parses app language setting value into `(setting_value, canonical_code)`
/// (`tham-khao/apk-26-11-02/java-dex5/sources/com/zing/zalo/ui/settings/SettingLanguageView.java:155-163`,
/// `tham-khao/apk-26-11-02/java-dex5/sources/defpackage/at10.java:61-74`).
pub fn parse_language_code(val: &Value) -> Option<(u16, &'static str)> {
    match val {
        Value::Number(n) => match n.as_u64() {
            Some(0) => Some((0, "VI")),
            Some(1) => Some((1, "EN")),
            Some(2) => Some((2, "MY")),
            _ => None,
        },
        Value::String(s) => match s.trim().to_ascii_lowercase().as_str() {
            "0" | "vi" => Some((0, "VI")),
            "1" | "en" => Some((1, "EN")),
            "2" | "my" => Some((2, "MY")),
            _ => None,
        },
        _ => None,
    }
}

/// Builds `cmd=612, subCmd=1` delete avatar photo payload (12 bytes).
///
/// Wire layout (`tham-khao/apk-26-11-02/java-dex/sources/defpackage/g1v.java:2785-2815`,
/// `tham-khao/apk-26-11-02/java-dex5/sources/defpackage/bi9.java:20-41`):
/// `i64LE(photo_id) || i32LE(1)`
pub fn build_delete_avatar_params(photo_id: i64) -> Vec<u8> {
    let mut buf = Vec::with_capacity(12);
    buf.extend_from_slice(&photo_id.to_le_bytes());
    buf.extend_from_slice(&1_i32.to_le_bytes());
    buf
}

/// Builds `cmd=394, subCmd=1` batch profile fetch payload (`13 + 8 * entries.len()` bytes).
///
/// Wire layout (`tham-khao/apk-26-11-02/java-dex/sources/defpackage/g1v.java:7579-7617`,
/// `tham-khao/apk-26-11-02/java-dex5/sources/defpackage/yws.java:26`):
/// `u8(CLIENT_TYPE_IOS) || i32LE(CLIENT_VERSION_IOS) || i32LE(avatar_size) || i32LE(entries.len() as i32) || [i32LE(uid) || i32LE(pver)]*`
pub fn build_batch_profiles_params(avatar_size: i32, entries: &[(i32, i32)]) -> Vec<u8> {
    let mut buf = Vec::with_capacity(13 + 8 * entries.len());
    push_client_header(&mut buf);
    buf.extend_from_slice(&avatar_size.to_le_bytes());
    buf.extend_from_slice(&(entries.len() as i32).to_le_bytes());
    for &(uid, pver) in entries {
        buf.extend_from_slice(&uid.to_le_bytes());
        buf.extend_from_slice(&pver.to_le_bytes());
    }
    buf
}

/// Extracts the highest-priority full avatar URL from a profile payload
/// (`tham-khao/apk-26-11-02/java-dex/sources/com/zing/zalo/control/ContactProfile.java:362`,
/// `tham-khao/apk-26-11-02/java-dex/sources/com/zing/zalo/control/ContactProfile.java:582`).
///
/// Checks `raw.get("profile")` first and falls back to `raw`, scanning
/// `["avt_full", "fullAvt", "avatar", "avt", "avatarUrl"]` in exact priority order.
pub fn extract_full_avatar_url(raw: &Value) -> String {
    if let Some(profile_obj) = raw.get("profile").and_then(Value::as_object) {
        let url = first_non_empty(profile_obj, AVATAR_URL_KEYS);
        if !url.is_empty() {
            return url;
        }
    }
    raw.as_object()
        .map(|obj| first_non_empty(obj, AVATAR_URL_KEYS))
        .unwrap_or_default()
}

fn collect_avatar_urls_from_slice(items: &[Value], out: &mut Map<String, Value>) {
    for item in items {
        let Some(obj) = item.as_object() else {
            continue;
        };
        let uid = first_uid_string(obj, 0);
        let url = extract_full_avatar_url(item);
        if !uid.is_empty() && !url.is_empty() {
            out.insert(uid, Value::String(url));
        }
    }
}

/// Extracts a `{ "<uid>": "<avatar_url>" }` map from array or map-shaped profile responses
/// (`tham-khao/apk-26-11-02/java-dex/sources/com/zing/zalo/control/ContactProfile.java:362`).
pub fn extract_avatar_urls_map(raw: &Value) -> Map<String, Value> {
    let mut out = Map::new();
    if let Some(arr) = raw.as_array() {
        collect_avatar_urls_from_slice(arr, &mut out);
        return out;
    }
    let Some(obj) = raw.as_object() else {
        return out;
    };
    for key in ["profiles", "list", "items", "users", "data"] {
        if let Some(arr) = obj.get(key).and_then(Value::as_array) {
            collect_avatar_urls_from_slice(arr, &mut out);
            return out;
        }
    }
    if let Some(data_obj) = obj.get("data").filter(|v| v.is_object()) {
        let inner = extract_avatar_urls_map(data_obj);
        if !inner.is_empty() {
            return inner;
        }
    }
    for (k, v) in obj {
        let trimmed_key = k.trim();
        if trimmed_key.parse::<i64>().ok().is_some_and(|n| n > 0) {
            let url = match v {
                Value::String(s) => s.trim().to_owned(),
                Value::Object(_) => extract_full_avatar_url(v),
                _ => String::new(),
            };
            if !url.is_empty() {
                out.insert(trimmed_key.to_owned(), Value::String(url));
            }
        }
    }
    if out.is_empty() {
        let uid = first_uid_string(obj, 0);
        let url = extract_full_avatar_url(raw);
        if !uid.is_empty() && !url.is_empty() {
            out.insert(uid, Value::String(url));
        }
    }
    out
}

/// Builds `cmd=900, subCmd=4` batch QR code request payload (`4 + 4 * uids.len()` bytes).
///
/// Wire layout (`tham-khao/apk-26-11-02/java-dex/sources/defpackage/g1v.java:4955-4989`,
/// `tham-khao/apk-26-11-02/java-dex3/sources/defpackage/pfk.java:23-54`):
/// `i32LE(uids.len() as i32) || [i32LE(uid)]*`
pub fn build_qr_batch_params(uids: &[i32]) -> Vec<u8> {
    let mut buf = Vec::with_capacity(4 + 4 * uids.len());
    buf.extend_from_slice(&(uids.len() as i32).to_le_bytes());
    for &uid in uids {
        buf.extend_from_slice(&uid.to_le_bytes());
    }
    buf
}

/// Builds `cmd=900, subCmd=3` Official Account QR code request payload (4 bytes).
///
/// Wire layout (`tham-khao/apk-26-11-02/java-dex/sources/defpackage/g1v.java:4955-4989`):
/// `i32LE(uid)`
pub fn build_qr_oa_params(uid: i32) -> Vec<u8> {
    uid.to_le_bytes().to_vec()
}

/// Normalizes `cmd=900` QR code responses
/// (`tham-khao/apk-26-11-02/java-dex3/sources/defpackage/pfk.java:23-54`).
///
/// Maps `raw["list"]` (`[{"uid", "url"}]`) into `{"<uid>": "<url>", ...}`, or
/// `raw["qrImgLink"]` into `{"qrImgLink": ...}`.
pub fn normalize_qr_response(raw: &Value) -> Value {
    let source = if raw.get("list").is_some() || raw.get("qrImgLink").is_some() {
        raw
    } else {
        raw.get("data").filter(|v| v.is_object()).unwrap_or(raw)
    };

    if let Some(list) = source.get("list").and_then(Value::as_array) {
        let mut out = Map::new();
        for item in list {
            let Some(obj) = item.as_object() else {
                continue;
            };
            let uid = first_uid_string(obj, 0);
            let url = first_non_empty(obj, &["url", "qrImgLink"]);
            if !uid.is_empty() && !url.is_empty() {
                out.insert(uid, Value::String(url));
            }
        }
        return Value::Object(out);
    }

    if let Some(link) = source.get("qrImgLink") {
        let link_str = val_str(Some(link));
        if !link_str.is_empty() {
            return json!({ "qrImgLink": link_str });
        }
        return json!({ "qrImgLink": link.clone() });
    }

    raw.clone()
}

// ---------------------------------------------------------------------------
// 4. Friends / Contacts / Presence / Recommendations
// ---------------------------------------------------------------------------

/// Builds `cmd=389, subCmd=0` close-friend toggle payload (5 bytes).
///
/// CRITICAL (`tham-khao/apk-26-11-02/java-dex3/sources/defpackage/nn.java:46-161`,
/// `tham-khao/apk-26-11-02/java-dex/sources/defpackage/ojc.java:19-47`):
/// wire op byte is inverted vs web (`0` = add, `1` = remove):
/// `u8(if is_add { 0 } else { 1 }) || i32LE(uid)`
pub fn build_update_close_friend_params(uid: i32, is_add: bool) -> Vec<u8> {
    let mut buf = Vec::with_capacity(5);
    buf.push(if is_add { 0 } else { 1 });
    buf.extend_from_slice(&uid.to_le_bytes());
    buf
}

/// Builds `cmd=142, subCmd=2` friend onlines query payload (`11 + json.len()` bytes).
///
/// Wire layout (`tham-khao/apk-26-11-02/java-dex/sources/defpackage/g1v.java:1802-1836`,
/// `tham-khao/apk-26-11-02/java-dex4/sources/defpackage/yj20.java:4-14`):
/// `u8(CLIENT_TYPE_IOS) || i32LE(CLIENT_VERSION_IOS) || i16LE(lang) || i32LE(json.len() as i32) || json`
pub fn build_friend_onlines_params(lang: i16, src: i32) -> Vec<u8> {
    let json = format!("{{\"src\":{src}}}");
    let mut buf = Vec::with_capacity(11 + json.len());
    push_client_header(&mut buf);
    buf.extend_from_slice(&lang.to_le_bytes());
    buf.extend_from_slice(&(json.len() as i32).to_le_bytes());
    buf.extend_from_slice(json.as_bytes());
    buf
}

/// Builds `cmd=395, subCmd=2` remove friend recommendation payload (`15 + 12 * items.len()` bytes).
///
/// Wire layout (`tham-khao/apk-26-11-02/java-dex/sources/defpackage/g1v.java:4992-5057`,
/// `tham-khao/apk-26-11-02/java-dex3/sources/defpackage/qkp.java:44-71`):
/// `u8(CLIENT_TYPE_IOS) || i32LE(CLIENT_VERSION_IOS) || i16LE(lang) || i32LE(0) || i32LE(items.len() as i32) || [i32LE(src_type) || i32LE(req_src) || i32LE(uid)]*`
pub fn build_remove_friend_recommend_params(lang: i16, items: &[(i32, i32, i32)]) -> Vec<u8> {
    let mut buf = Vec::with_capacity(15 + 12 * items.len());
    push_client_header(&mut buf);
    buf.extend_from_slice(&lang.to_le_bytes());
    buf.extend_from_slice(&0_i32.to_le_bytes());
    buf.extend_from_slice(&(items.len() as i32).to_le_bytes());
    for &(src_type, req_src, uid) in items {
        buf.extend_from_slice(&src_type.to_le_bytes());
        buf.extend_from_slice(&req_src.to_le_bytes());
        buf.extend_from_slice(&uid.to_le_bytes());
    }
    buf
}

/// Builds `cmd=378, subCmd=1` friend request status check payload (13 bytes).
///
/// Wire layout (`tham-khao/apk-26-11-02/java-dex/sources/defpackage/g1v.java:7976-8020`,
/// `tham-khao/zolakit/Sources/ZolaKit/ZolaCrypto.swift:2010-2035`):
/// `i32LE(target_uid) || u8(CLIENT_TYPE_IOS) || i32LE(CLIENT_VERSION_IOS) || i32LE(source)`
pub fn build_friend_request_status_params(target_uid: i32, source: i32) -> Vec<u8> {
    let mut buf = Vec::with_capacity(13);
    buf.extend_from_slice(&target_uid.to_le_bytes());
    push_client_header(&mut buf);
    buf.extend_from_slice(&source.to_le_bytes());
    buf
}

/// Builds `cmd=2190, subCmd=0` last-read contact tab payload (5 bytes).
///
/// Wire layout (`tham-khao/apk-26-11-02/java-dex3/sources/defpackage/lza.java:200-234`):
/// `u8(CLIENT_TYPE_IOS) || i32LE(CLIENT_VERSION_IOS)`
pub fn build_last_read_contact_tab_params() -> Vec<u8> {
    let mut buf = Vec::with_capacity(5);
    push_client_header(&mut buf);
    buf
}

/// Builds `cmd=2191, subCmd=0` mark contact tab read payload (13 bytes).
///
/// Wire layout (`tham-khao/apk-26-11-02/java-dex3/sources/defpackage/lza.java:293-328`):
/// `u8(CLIENT_TYPE_IOS) || i32LE(CLIENT_VERSION_IOS) || i64LE(ts_ms)`
pub fn build_read_contact_tab_params(ts_ms: i64) -> Vec<u8> {
    let mut buf = Vec::with_capacity(13);
    push_client_header(&mut buf);
    buf.extend_from_slice(&ts_ms.to_le_bytes());
    buf
}

/// Builds inner HTTP parameters for `/api/contact/getCurrentPhonebook`
/// (`tham-khao/apk-26-11-02/java-dex4/sources/defpackage/rzi.java:58-65`).
pub fn build_phonebook_v2_params(page: usize, uid_from: Option<i64>) -> BTreeMap<String, String> {
    let mut params = BTreeMap::new();
    params.insert("page".to_owned(), page.to_string());
    if page > 0 {
        if let Some(u) = uid_from.filter(|&x| x > 0) {
            params.insert("uid_from".to_owned(), u.to_string());
        }
    }
    params
}

/// Normalizes `/api/alias/list/v2` response via `normalize_alias_list` while preserving `loadMore`
/// (`tham-khao/apk-26-11-02/java-dex3/sources/defpackage/ji9.java:149`).
pub fn normalize_alias_list_v2(raw: &Value) -> Value {
    let source = raw.get("data").filter(|v| v.is_object()).unwrap_or(raw);
    let mut out = normalize_alias_list(source);
    if let Some(lm) = source
        .get("loadMore")
        .or_else(|| raw.get("loadMore"))
        .and_then(Value::as_bool)
    {
        out["hasMore"] = json!(lm);
        out["loadMore"] = json!(lm);
    }
    out
}

/// Normalizes friend verification responses (`tham-khao/apk-26-11-02/java-dex/sources/defpackage/qov.java:72-109`).
///
/// Extracts profile entries from `raw` / `raw["data"]` / `raw["profiles"]`, normalizes each
/// profile object, collects `valid_ids` where `isValid == 1 && isFr == 1`, and returns
/// `{"profiles": list, "valid_ids": valid_ids, "total": list.len()}`.
pub fn normalize_verify_friend(raw: &Value) -> Value {
    let arr_opt = if let Some(arr) = raw.as_array() {
        Some(arr.as_slice())
    } else {
        ["data", "profiles"]
            .iter()
            .find_map(|k| raw.get(*k).and_then(Value::as_array).map(Vec::as_slice))
    };

    let mut list = Vec::new();
    let mut valid_ids = Vec::new();
    if let Some(arr) = arr_opt {
        for item in arr {
            let Some(obj) = item.as_object() else {
                continue;
            };
            let normalized = normalize_profile_obj(item, 0);
            let is_valid = val_i64_opt(obj.get("isValid")).unwrap_or(0) == 1;
            let is_fr = val_i64_opt(obj.get("isFr")).unwrap_or(0) == 1;
            if is_valid && is_fr {
                let uid = first_uid_string(obj, 0);
                if !uid.is_empty() {
                    valid_ids.push(uid);
                }
            }
            list.push(normalized);
        }
    }

    let total = list.len();
    json!({
        "profiles": list,
        "valid_ids": valid_ids,
        "total": total,
    })
}

/// Normalizes a username search query (trims whitespace, rejects empty or >`u16::MAX` bytes, ensures leading `@`).
pub fn normalize_username_query(raw: &str) -> Result<String, MobileError> {
    let trimmed = raw.trim();
    let bare = trimmed.trim_start_matches('@').trim();
    if bare.is_empty() {
        return Err(MobileError::InvalidArgument(
            "Username tìm kiếm không được trống".into(),
        ));
    }
    let normalized = format!("@{bare}");
    if normalized.len() > u16::MAX as usize {
        return Err(MobileError::InvalidArgument(format!(
            "Username quá dài ({} byte, tối đa {})",
            normalized.len(),
            u16::MAX
        )));
    }
    Ok(normalized)
}

/// Builds `cmd=515, subCmd=4` username search binary payload (`tham-khao/apk-26-11-02/java-dex/sources/defpackage/g1v.java:8561-8579`).
///
/// Exact LE layout:
/// `u8(CLIENT_TYPE_IOS) || i32LE(CLIENT_VERSION_IOS) || u16LE(query.len()) || query || i32LE(avatar_size) || i32LE(page) || i32LE(count) || u8(search_type) || i16LE(source) || u8(flag) || i32LE(ranking_rules.len()) || ranking_rules`
pub fn build_search_username_params(
    query: &str,
    avatar_size: i32,
    page: i32,
    count: i32,
    search_type: u8,
    source: i16,
    flag: u8,
    ranking_rules: &str,
) -> Result<Vec<u8>, MobileError> {
    let mut buf = PacketBuf::with_capacity(28 + query.len() + ranking_rules.len());
    buf.write_u8(CLIENT_TYPE_IOS)
        .write_i32(CLIENT_VERSION_IOS)
        .write_str_u16(query)?
        .write_i32(avatar_size)
        .write_i32(page)
        .write_i32(count)
        .write_u8(search_type)
        .write_i16(source)
        .write_u8(flag)
        .write_str_i32(ranking_rules)?;
    Ok(buf.into_vec())
}

/// Normalizes `cmd=515, subCmd=4` username search response (`uNameSearchRS` / `contactSearchRS`).
pub fn normalize_username_search_result(raw: &Value, query: &str) -> Value {
    let arr_opt = raw
        .pointer("/data/uNameSearchRS")
        .and_then(Value::as_array)
        .or_else(|| raw.get("uNameSearchRS").and_then(Value::as_array))
        .or_else(|| raw.pointer("/data/contactSearchRS").and_then(Value::as_array))
        .or_else(|| raw.get("contactSearchRS").and_then(Value::as_array))
        .or_else(|| raw.as_array());

    let mut results = Vec::new();
    if let Some(arr) = arr_opt {
        for item in arr {
            let Some(obj) = item.as_object() else {
                continue;
            };
            let uid = first_uid_string(obj, 0);
            let avatar = extract_full_avatar_url(item);
            let display_name = first_non_empty(
                obj,
                &[
                    "displayName",
                    "display_name",
                    "dName",
                    "dpn",
                    "zaloName",
                    "zalo_name",
                    "uname",
                    "username",
                    "name",
                ],
            );
            let zalo_name = first_non_empty(
                obj,
                &[
                    "zaloName",
                    "zalo_name",
                    "displayName",
                    "display_name",
                    "dpn",
                    "uname",
                    "username",
                ],
            );
            let username = first_non_empty(obj, &["uname", "username", "usr"]);
            let status = first_non_empty(obj, &["stt", "status", "bio"]);
            results.push(json!({
                "uid": uid,
                "avatar": avatar,
                "display_name": display_name,
                "zalo_name": zalo_name,
                "username": username,
                "status": status,
                "raw": item.clone(),
            }));
        }
    }

    let target = query.trim().trim_start_matches('@');
    let primary = results
        .iter()
        .find(|item| {
            !target.is_empty()
                && item["username"]
                    .as_str()
                    .map(|u| u.trim().trim_start_matches('@'))
                    .is_some_and(|u| u.eq_ignore_ascii_case(target))
        })
        .or_else(|| results.first());

    match primary {
        Some(p) => json!({
            "uid": p["uid"],
            "avatar": p["avatar"],
            "display_name": p["display_name"],
            "zalo_name": p["zalo_name"],
            "username": p["username"],
            "status": p["status"],
            "results": results,
            "raw": raw,
        }),
        None => json!({
            "uid": "",
            "avatar": "",
            "display_name": "",
            "zalo_name": "",
            "username": "",
            "status": "",
            "results": results,
            "raw": raw,
        }),
    }
}

// ---------------------------------------------------------------------------
// 5. Device
// ---------------------------------------------------------------------------

/// Builds `cmd=1980, subCmd=1` logged-in device list payload.
///
/// Wire layout (`tham-khao/apk-26-11-02/java-dex/sources/defpackage/g1v.java:4245-4295`):
/// `u16LE(0) || u8(CLIENT_TYPE_IOS) || i32LE(CLIENT_VERSION_IOS) || u16LE(0) || u16LE(lang.len()) || lang || u16LE(device_id.len()) || device_id || u16LE(device_model.len()) || device_model`
pub fn build_list_device_params(lang: &str, device_id: &str, device_model: &str) -> Vec<u8> {
    let mut buf = Vec::with_capacity(15 + lang.len() + device_id.len() + device_model.len());
    buf.extend_from_slice(&0_u16.to_le_bytes());
    push_client_header(&mut buf);
    buf.extend_from_slice(&0_u16.to_le_bytes());
    push_u16_str(&mut buf, lang);
    push_u16_str(&mut buf, device_id);
    push_u16_str(&mut buf, device_model);
    buf
}

/// Clones `raw` and recursively removes `"sk"` from all objects so other devices' session keys
/// are never leaked (`tham-khao/apk-26-11-02/java-dex/sources/defpackage/g1v.java:4245-4295`).
pub fn sanitize_device_list(raw: &Value) -> Value {
    let mut cloned = raw.clone();
    strip_sk_recursive(&mut cloned);
    cloned
}

// ---------------------------------------------------------------------------
// 6. Unit tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mini_profile_builder_exact_le_bytes() {
        let out = build_mini_profile_params(&[1000, 2000], TRACKING_SOURCE_VERIFICATION);
        assert_eq!(out.len(), 10 + 4 * 2);
        let mut expected = Vec::new();
        expected.extend_from_slice(&2_i32.to_le_bytes());
        expected.extend_from_slice(&1000_i32.to_le_bytes());
        expected.extend_from_slice(&2000_i32.to_le_bytes());
        expected.extend_from_slice(&1163_i16.to_le_bytes());
        expected.extend_from_slice(&0_i32.to_le_bytes());
        assert_eq!(out, expected);

        let empty = build_mini_profile_params(&[], 0);
        assert_eq!(empty.len(), 10);
        assert_eq!(empty, vec![0, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
    }

    #[test]
    fn normalize_verification_status_matches_uid_and_statuses() {
        let raw = json!({
            "data": [
                {"uid": "111", "verify_status": 0},
                {"uid": "222", "verify_status": 1, "email_info": {"email": "a@b.c"}},
                {"uid": "333", "verify_status": 2},
                {"uid": "444", "verify_status": 99}
            ]
        });

        let v1 = normalize_verification_status(&raw, 222);
        assert_eq!(v1["uid"], "222");
        assert_eq!(v1["verify_status"], 1);
        assert_eq!(v1["status"], "verified");
        assert_eq!(v1["verified"], true);
        assert_eq!(v1["email_info"]["email"], "a@b.c");

        let v0 = normalize_verification_status(&raw, 111);
        assert_eq!(v0["status"], "unverified");
        assert_eq!(v0["verified"], false);

        let v2 = normalize_verification_status(&raw, 333);
        assert_eq!(v2["status"], "review");
        assert_eq!(v2["verified"], false);

        let v_unk = normalize_verification_status(&raw, 444);
        assert_eq!(v_unk["status"], "unknown");
        assert_eq!(v_unk["verified"], false);

        // Falls back to first entry when own_uid not found
        let fallback = normalize_verification_status(&raw, 999);
        assert_eq!(fallback["uid"], "111");
        assert_eq!(fallback["status"], "unverified");
    }

    #[test]
    fn profile_extend_and_badge_and_bio_builders() {
        let ext = build_profile_extend_params(123_456);
        assert_eq!(ext.len(), 13);
        let mut expected_ext = Vec::new();
        expected_ext.extend_from_slice(&0_i16.to_le_bytes());
        expected_ext.push(CLIENT_TYPE_IOS);
        expected_ext.extend_from_slice(&CLIENT_VERSION_IOS.to_le_bytes());
        expected_ext.extend_from_slice(&0_i16.to_le_bytes());
        expected_ext.extend_from_slice(&123_456_i32.to_le_bytes());
        assert_eq!(ext, expected_ext);

        let badge = build_ext_profile_badge_inner(&[10, 20]);
        let parsed: Value = serde_json::from_str(badge["query"].as_str().unwrap()).unwrap();
        assert_eq!(parsed, json!({"uids": [10, 20], "fields": ["badge"]}));

        let bio = build_update_profile_bio_params(777, "hello", true);
        let expected_json = r#"[{"isPushFeed":1,"type":7,"updateData":"hello"}]"#;
        assert_eq!(bio.len(), 17 + expected_json.len());
        let mut expected_bio = Vec::new();
        expected_bio.extend_from_slice(&0_i16.to_le_bytes());
        expected_bio.push(CLIENT_TYPE_IOS);
        expected_bio.extend_from_slice(&CLIENT_VERSION_IOS.to_le_bytes());
        expected_bio.extend_from_slice(&0_i16.to_le_bytes());
        expected_bio.extend_from_slice(&777_i32.to_le_bytes());
        expected_bio.extend_from_slice(&(expected_json.len() as i32).to_le_bytes());
        expected_bio.extend_from_slice(expected_json.as_bytes());
        assert_eq!(bio, expected_bio);
    }

    #[test]
    fn parse_language_code_supports_ints_and_case_insensitive_strings() {
        assert_eq!(SETTING_ID_LANGUAGE, 11);
        assert_eq!(parse_language_code(&json!(0)), Some((0, "VI")));
        assert_eq!(parse_language_code(&json!(1)), Some((1, "EN")));
        assert_eq!(parse_language_code(&json!(2)), Some((2, "MY")));
        assert_eq!(parse_language_code(&json!("vi")), Some((0, "VI")));
        assert_eq!(parse_language_code(&json!("VI")), Some((0, "VI")));
        assert_eq!(parse_language_code(&json!(" En ")), Some((1, "EN")));
        assert_eq!(parse_language_code(&json!("mY")), Some((2, "MY")));
        assert_eq!(parse_language_code(&json!("fr")), None);
        assert_eq!(parse_language_code(&json!(9)), None);
    }

    #[test]
    fn delete_avatar_and_batch_profiles_exact_le_bytes() {
        let del = build_delete_avatar_params(987_654_321_012);
        assert_eq!(del.len(), 12);
        let mut expected_del = Vec::new();
        expected_del.extend_from_slice(&987_654_321_012_i64.to_le_bytes());
        expected_del.extend_from_slice(&1_i32.to_le_bytes());
        assert_eq!(del, expected_del);

        let batch = build_batch_profiles_params(240, &[(101, 5), (202, 9)]);
        assert_eq!(batch.len(), 13 + 8 * 2);
        let mut expected_batch = Vec::new();
        expected_batch.push(CLIENT_TYPE_IOS);
        expected_batch.extend_from_slice(&CLIENT_VERSION_IOS.to_le_bytes());
        expected_batch.extend_from_slice(&240_i32.to_le_bytes());
        expected_batch.extend_from_slice(&2_i32.to_le_bytes());
        expected_batch.extend_from_slice(&101_i32.to_le_bytes());
        expected_batch.extend_from_slice(&5_i32.to_le_bytes());
        expected_batch.extend_from_slice(&202_i32.to_le_bytes());
        expected_batch.extend_from_slice(&9_i32.to_le_bytes());
        assert_eq!(batch, expected_batch);
    }

    #[test]
    fn extract_avatar_urls_respects_avt_full_priority() {
        let p1 = json!({
            "profile": {
                "avatarUrl": "https://url",
                "avt": "https://avt",
                "avatar": "https://avatar",
                "fullAvt": "https://fullAvt",
                "avt_full": "  https://avt_full  "
            }
        });
        assert_eq!(extract_full_avatar_url(&p1), "https://avt_full");

        let p2 = json!({
            "avatarUrl": "https://url",
            "avt": "https://avt",
            "avatar": "https://avatar",
            "fullAvt": "https://fullAvt",
            "avt_full": "   "
        });
        assert_eq!(extract_full_avatar_url(&p2), "https://fullAvt");

        let p3 = json!({
            "profile": {},
            "avatar": "https://avatar",
            "avt": "https://avt"
        });
        assert_eq!(extract_full_avatar_url(&p3), "https://avatar");

        let arr = json!([
            {"uid": "10", "avt_full": "https://10_full", "avatar": "https://10_small"},
            {"userId": 20, "avt": "https://20_avt"}
        ]);
        let map_arr = extract_avatar_urls_map(&arr);
        assert_eq!(map_arr.get("10"), Some(&json!("https://10_full")));
        assert_eq!(map_arr.get("20"), Some(&json!("https://20_avt")));

        let obj_map = json!({
            "30": {"fullAvt": "https://30_full"},
            "40": "https://40_direct"
        });
        let map_obj = extract_avatar_urls_map(&obj_map);
        assert_eq!(map_obj.get("30"), Some(&json!("https://30_full")));
        assert_eq!(map_obj.get("40"), Some(&json!("https://40_direct")));
    }

    #[test]
    fn qr_builders_and_normalizer() {
        let batch = build_qr_batch_params(&[11, 22, 33]);
        assert_eq!(batch.len(), 4 + 4 * 3);
        let mut expected = Vec::new();
        expected.extend_from_slice(&3_i32.to_le_bytes());
        expected.extend_from_slice(&11_i32.to_le_bytes());
        expected.extend_from_slice(&22_i32.to_le_bytes());
        expected.extend_from_slice(&33_i32.to_le_bytes());
        assert_eq!(batch, expected);

        assert_eq!(build_qr_oa_params(444), 444_i32.to_le_bytes().to_vec());

        let batch_resp = json!({
            "list": [
                {"uid": "101", "url": "https://qr/101"},
                {"uid": 202, "url": "https://qr/202"}
            ]
        });
        assert_eq!(
            normalize_qr_response(&batch_resp),
            json!({"101": "https://qr/101", "202": "https://qr/202"})
        );

        let single_resp = json!({"qrImgLink": "https://qr/own"});
        assert_eq!(
            normalize_qr_response(&single_resp),
            json!({"qrImgLink": "https://qr/own"})
        );
    }

    #[test]
    fn close_friend_inverted_op_byte_and_friend_builders() {
        let add = build_update_close_friend_params(555, true);
        assert_eq!(add.len(), 5);
        assert_eq!(add[0], 0);
        assert_eq!(&add[1..5], &555_i32.to_le_bytes());

        let rem = build_update_close_friend_params(555, false);
        assert_eq!(rem.len(), 5);
        assert_eq!(rem[0], 1);
        assert_eq!(&rem[1..5], &555_i32.to_le_bytes());

        let onlines = build_friend_onlines_params(0, 1);
        let expected_json = br#"{"src":1}"#;
        assert_eq!(onlines.len(), 11 + expected_json.len());
        let mut exp_onlines = Vec::new();
        exp_onlines.push(CLIENT_TYPE_IOS);
        exp_onlines.extend_from_slice(&CLIENT_VERSION_IOS.to_le_bytes());
        exp_onlines.extend_from_slice(&0_i16.to_le_bytes());
        exp_onlines.extend_from_slice(&(expected_json.len() as i32).to_le_bytes());
        exp_onlines.extend_from_slice(expected_json);
        assert_eq!(onlines, exp_onlines);

        let rec = build_remove_friend_recommend_params(1, &[(2, 3, 404)]);
        assert_eq!(rec.len(), 15 + 12);
        let mut exp_rec = Vec::new();
        exp_rec.push(CLIENT_TYPE_IOS);
        exp_rec.extend_from_slice(&CLIENT_VERSION_IOS.to_le_bytes());
        exp_rec.extend_from_slice(&1_i16.to_le_bytes());
        exp_rec.extend_from_slice(&0_i32.to_le_bytes());
        exp_rec.extend_from_slice(&1_i32.to_le_bytes());
        exp_rec.extend_from_slice(&2_i32.to_le_bytes());
        exp_rec.extend_from_slice(&3_i32.to_le_bytes());
        exp_rec.extend_from_slice(&404_i32.to_le_bytes());
        assert_eq!(rec, exp_rec);

        let status = build_friend_request_status_params(888, 12);
        assert_eq!(status.len(), 13);
        let mut exp_status = Vec::new();
        exp_status.extend_from_slice(&888_i32.to_le_bytes());
        exp_status.push(CLIENT_TYPE_IOS);
        exp_status.extend_from_slice(&CLIENT_VERSION_IOS.to_le_bytes());
        exp_status.extend_from_slice(&12_i32.to_le_bytes());
        assert_eq!(status, exp_status);

        let last_read = build_last_read_contact_tab_params();
        assert_eq!(last_read.len(), 5);
        assert_eq!(last_read[0], CLIENT_TYPE_IOS);
        assert_eq!(&last_read[1..5], &CLIENT_VERSION_IOS.to_le_bytes());

        let read = build_read_contact_tab_params(1_700_000_000_123);
        assert_eq!(read.len(), 13);
        assert_eq!(read[0], CLIENT_TYPE_IOS);
        assert_eq!(&read[1..5], &CLIENT_VERSION_IOS.to_le_bytes());
        assert_eq!(&read[5..13], &1_700_000_000_123_i64.to_le_bytes());
    }

    #[test]
    fn phonebook_v2_and_alias_v2_and_verify_friend() {
        let p0 = build_phonebook_v2_params(0, Some(999));
        assert_eq!(p0.get("page").map(String::as_str), Some("0"));
        assert!(!p0.contains_key("uid_from"));

        let p1_none = build_phonebook_v2_params(1, Some(0));
        assert_eq!(p1_none.get("page").map(String::as_str), Some("1"));
        assert!(!p1_none.contains_key("uid_from"));

        let p1 = build_phonebook_v2_params(1, Some(555));
        assert_eq!(p1.get("page").map(String::as_str), Some("1"));
        assert_eq!(p1.get("uid_from").map(String::as_str), Some("555"));

        let alias_raw = json!({
            "items": [{"uid": "12", "alias": "Ban than"}],
            "loadMore": true
        });
        let alias_norm = normalize_alias_list_v2(&alias_raw);
        assert_eq!(alias_norm["hasMore"], true);
        assert_eq!(alias_norm["loadMore"], true);
        assert_eq!(alias_norm["total"], 1);
        assert_eq!(alias_norm["items"][0]["alias"], "Ban than");

        let vf_raw = json!({
            "data": [
                {"userId": "10", "isValid": 1, "isFr": 1, "displayName": "A"},
                {"userId": "20", "isValid": 1, "isFr": 0, "displayName": "B"},
                {"userId": "30", "isValid": 0, "isFr": 1, "displayName": "C"}
            ]
        });
        let vf = normalize_verify_friend(&vf_raw);
        assert_eq!(vf["total"], 3);
        assert_eq!(vf["valid_ids"], json!(["10"]));
        assert_eq!(vf["profiles"][0]["userId"], "10");
    }

    #[test]
    fn list_device_builder_and_sk_redaction() {
        let dev_bytes = build_list_device_params("vi", "DEV-1", "iPhone16,1");
        let mut expected = Vec::new();
        expected.extend_from_slice(&0_u16.to_le_bytes());
        expected.push(CLIENT_TYPE_IOS);
        expected.extend_from_slice(&CLIENT_VERSION_IOS.to_le_bytes());
        expected.extend_from_slice(&0_u16.to_le_bytes());
        expected.extend_from_slice(&2_u16.to_le_bytes());
        expected.extend_from_slice(b"vi");
        expected.extend_from_slice(&5_u16.to_le_bytes());
        expected.extend_from_slice(b"DEV-1");
        expected.extend_from_slice(&10_u16.to_le_bytes());
        expected.extend_from_slice(b"iPhone16,1");
        assert_eq!(dev_bytes, expected);

        let devices_payload = json!({
            "devices": [
                {"id": "d1", "name": "iPhone", "sk": "SECRET_KEY_1"},
                {"id": "d2", "name": "iPad", "sk": "SECRET_KEY_2"}
            ],
            "data": {
                "devices": [
                    {"id": "d3", "sk": "SECRET_KEY_3"}
                ]
            }
        });
        let sanitized = sanitize_device_list(&devices_payload);
        assert!(sanitized["devices"][0].get("sk").is_none());
        assert!(sanitized["devices"][1].get("sk").is_none());
        assert!(sanitized["data"]["devices"][0].get("sk").is_none());
        assert_eq!(sanitized["devices"][0]["name"], "iPhone");

        let top_arr = json!([
            {"id": "d4", "sk": "SECRET_KEY_4", "model": "Mac"}
        ]);
        let sanitized_arr = sanitize_device_list(&top_arr);
        assert!(sanitized_arr[0].get("sk").is_none());
        assert_eq!(sanitized_arr[0]["model"], "Mac");
    }

    #[test]
    fn search_username_builder_and_normalizer() {
        assert!(normalize_username_query("   ").is_err());
        assert!(normalize_username_query("@").is_err());
        assert!(normalize_username_query("  @  ").is_err());
        assert_eq!(normalize_username_query(" alice ").unwrap(), "@alice");
        assert_eq!(normalize_username_query("@Bob").unwrap(), "@Bob");
        let too_long = "a".repeat(u16::MAX as usize);
        assert!(normalize_username_query(&too_long).is_err());

        let out = build_search_username_params("@alice", 240, 1, 50, 2, 88, 1, "r1").unwrap();
        let mut expected = Vec::new();
        expected.push(CLIENT_TYPE_IOS);
        expected.extend_from_slice(&CLIENT_VERSION_IOS.to_le_bytes());
        expected.extend_from_slice(&(6_u16).to_le_bytes());
        expected.extend_from_slice(b"@alice");
        expected.extend_from_slice(&240_i32.to_le_bytes());
        expected.extend_from_slice(&1_i32.to_le_bytes());
        expected.extend_from_slice(&50_i32.to_le_bytes());
        expected.push(2_u8);
        expected.extend_from_slice(&88_i16.to_le_bytes());
        expected.push(1_u8);
        expected.extend_from_slice(&(2_i32).to_le_bytes());
        expected.extend_from_slice(b"r1");
        assert_eq!(out, expected);

        let raw_uname = json!({
            "data": {
                "uNameSearchRS": [
                    { "uid": 101, "uname": "other_user", "dpn": "Other", "avt": "https://ava/101" },
                    { "uid": 202, "uname": "Alice_VN", "dpn": "Alice", "zaloName": "Alice Z", "avt_full": "https://ava/202_full", "stt": "Hi" }
                ]
            }
        });
        let norm = normalize_username_search_result(&raw_uname, "@alice_vn");
        assert_eq!(norm["uid"], "202");
        assert_eq!(norm["username"], "Alice_VN");
        assert_eq!(norm["display_name"], "Alice");
        assert_eq!(norm["zalo_name"], "Alice Z");
        assert_eq!(norm["avatar"], "https://ava/202_full");
        assert_eq!(norm["status"], "Hi");
        assert_eq!(norm["results"].as_array().unwrap().len(), 2);

        let raw_contact = json!({
            "contactSearchRS": [
                { "userId": "303", "username": "bob", "dpn": "Bob", "status": "Busy" }
            ]
        });
        let norm_c = normalize_username_search_result(&raw_contact, "@nonexistent");
        assert_eq!(norm_c["uid"], "303");
        assert_eq!(norm_c["username"], "bob");
        assert_eq!(norm_c["status"], "Busy");

        let empty = normalize_username_search_result(&json!({ "uNameSearchRS": [] }), "@none");
        assert_eq!(empty["uid"], "");
        assert_eq!(empty["results"], json!([]));

        let null_uname = json!({
            "data": {
                "uNameSearchRS": null,
                "contactSearchRS": [
                    { "uid": "404", "uname": "carol", "dpn": "Carol" }
                ]
            }
        });
        let norm_null = normalize_username_search_result(&null_uname, "@carol");
        assert_eq!(norm_null["uid"], "404");
        assert_eq!(norm_null["username"], "carol");
    }
}
