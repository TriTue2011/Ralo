//! Native iOS 261002 group operations: binary socket packet builders (`p620` LE) and response normalizers.
#![allow(dead_code)]

use std::collections::HashSet;

use serde_json::{Map, Value, json};

use crate::mobile::{
    constants::{CLIENT_TYPE_IOS, CLIENT_VERSION_IOS},
    login::MobileError,
    personal::normalize_profile_obj,
    svc_common::PacketBuf,
};

// ---------------------------------------------------------------------------
// 1. Socket command constants (exact Java/Swift source references)
// ---------------------------------------------------------------------------

pub const CMD_GROUP_INFO: i16 = 225;
pub const SUBCMD_GROUP_INFO: i8 = 3; // u6x.java:391-403

pub const CMD_GET_GROUP_LINK: i16 = 904;
pub const SUBCMD_GET_GROUP_LINK: i8 = 1; // jv7.java:500-525, eeb.java:141-166

pub const CMD_RESOLVE_GROUP_LINK: i16 = 901;
pub const SUBCMD_RESOLVE_GROUP_LINK: i8 = 3; // szv.java:80-103

pub const CMD_GROUP_INVITE_BOX_INFO: i16 = 906;
pub const SUBCMD_GROUP_INVITE_BOX_INFO: i8 = 0; // g1v.java:2605-2636

pub const CMD_GROUP_FILTER_MEMBERS: i16 = 1962;
pub const SUBCMD_GROUP_FILTER_MEMBERS: i8 = 0; // u6x.java:155-175
pub const FILTER_TYPE_BLOCKED_USERS: u8 = 2; // xhb.java:4-9

pub const CMD_PENDING_GROUP_MEMBERS: i16 = 231;
pub const SUBCMD_PENDING_GROUP_MEMBERS: i8 = 1; // GroupMemApprovalView.java:295-332

pub const CMD_GROUP_INVITE_BOX_LIST: i16 = 1963;
pub const SUBCMD_GROUP_INVITE_BOX_LIST: i8 = 0; // v3c.java:137-180

pub const CMD_RELATED_FRIEND_GROUP: i16 = 2000;
pub const SUBCMD_RELATED_FRIEND_GROUP: i8 = 0; // u6x.java:418-450, xff.java:439-498

pub const CMD_CREATE_GROUP: i16 = 1757;
pub const SUBCMD_CREATE_GROUP: i8 = 0; // g1v.java:1349-1396, i3c.java:5-151

pub const CMD_CHANGE_GROUP_NAME: i16 = 1758;
pub const SUBCMD_CHANGE_GROUP_NAME: i8 = 0; // g1v.java:6101-6140, i3c.java:5-25

pub const CMD_CHANGE_GROUP_OWNER: i16 = 1960;
pub const SUBCMD_CHANGE_GROUP_OWNER: i8 = 0; // g1v.java:6463-6495, ManageGroupView.java:708-716

pub const CMD_UPDATE_GROUP_SETTING: i16 = 1966;
pub const SUBCMD_UPDATE_GROUP_SETTING: i8 = 0; // g1v.java:6786-6821, ManageGroupView.java:37-66

pub const CMD_ADD_USER_TO_GROUP: i16 = 238;
pub const SUBCMD_ADD_USER_TO_GROUP: i8 = 5; // tfd.java:9-88, rfd.java:4-49

pub const CMD_REMOVE_USER_FROM_GROUP: i16 = 228;
pub const SUBCMD_REMOVE_USER_FROM_GROUP: i8 = 0; // u6x.java:614-649

pub const CMD_GROUP_DEPUTY: i16 = 235;
pub const SUBCMD_GROUP_DEPUTY: i8 = 0; // g1v.java:5745-5780

pub const CMD_GROUP_BLOCKED_MEMBER: i16 = 234;
pub const SUBCMD_GROUP_BLOCKED_MEMBER: i8 = 0; // g1v.java:6061-6099

pub const CMD_APPROVE_PENDING_MEMBER: i16 = 226;
pub const SUBCMD_APPROVE_PENDING_MEMBER: i8 = 1; // GroupMemApprovalView.java:387

pub const CMD_REJECT_PENDING_MEMBER: i16 = 232;
pub const SUBCMD_REJECT_PENDING_MEMBER: i8 = 0; // GroupMemApprovalView.java:448

pub const CMD_ENABLE_GROUP_LINK: i16 = 902;
pub const SUBCMD_ENABLE_GROUP_LINK: i8 = 1; // g1v.java:8786-8818

pub const CMD_DISABLE_GROUP_LINK: i16 = 903;
pub const SUBCMD_DISABLE_GROUP_LINK: i8 = 0; // jv7.java:444-465

pub const CMD_JOIN_GROUP: i16 = 244;
pub const SUBCMD_JOIN_GROUP: i8 = 4; // g1v.java:6924-6960, GroupLobbyView.java:300

pub const CMD_DELETE_GROUP_INVITE_BOX: i16 = 1964;
pub const SUBCMD_DELETE_GROUP_INVITE_BOX: i8 = 0; // g1v.java:1894-1927, v3c.java:87-96

pub const CMD_LEAVE_GROUP: i16 = 223;
pub const SUBCMD_LEAVE_GROUP: i8 = 0; // g1v.java:2690-2719

pub const CMD_LEAVE_GROUP_V2: i16 = 239;
pub const SUBCMD_LEAVE_GROUP_V2: i8 = 1; // LeaveGroupConfirmViewBottomSheet.java, yyd.java:256-345

pub const CMD_DISPERSE_GROUP: i16 = 242;
pub const SUBCMD_DISPERSE_GROUP: i8 = 0; // g1v.java:5852-5883

/// Ordered mapping of group setting keys to native `cmd = 1966` setting IDs (`ManageGroupView.java:37-66`, `cgf.java:128-216`).
pub const GROUP_SETTING_MAP: &[(&str, i16)] = &[
    ("blockName", 1),
    ("signAdminMsg", 2),
    ("setTopicOnly", 4),
    ("enableMsgHistory", 5),
    ("joinAppr", 6),
    ("lockCreatePost", 7),
    ("lockCreatePoll", 8),
    ("nickname", 9),
    ("lockSendMsg", 10),
    ("lockViewMember", 12),
];

/// Resolves a group setting field name to its native setting ID.
pub fn resolve_group_setting_id(key: &str) -> Option<i16> {
    if key == "lockSetNickname" {
        return Some(9); // APK JSON flag (pv20.java:277), alias of "nickname"
    }
    GROUP_SETTING_MAP
        .iter()
        .find(|&&(k, _)| k == key)
        .map(|&(_, id)| id)
}

// ---------------------------------------------------------------------------
// 2. Binary param builders (Little Endian via PacketBuf)
// ---------------------------------------------------------------------------

fn header_with_tracking(tracking: &str) -> Result<PacketBuf, MobileError> {
    let mut buf = PacketBuf::with_capacity(24 + tracking.len());
    buf.write_u8(CLIENT_TYPE_IOS)
        .write_i32(CLIENT_VERSION_IOS)
        .write_str_i32(tracking)?
        .write_i16(0);
    Ok(buf)
}

fn empty_tracking_header() -> PacketBuf {
    let mut buf = PacketBuf::with_capacity(24);
    buf.write_u8(CLIENT_TYPE_IOS)
        .write_i32(CLIENT_VERSION_IOS)
        .write_i32(0)
        .write_i16(0);
    buf
}

fn build_group_uid_toggle_params(gid: i32, flag: bool, uids: &[i32]) -> Vec<u8> {
    let mut buf = PacketBuf::with_capacity(9 + uids.len() * 4);
    buf.write_i32(gid)
        .write_bool_u8(flag)
        .write_i32(uids.len() as i32);
    for &uid in uids {
        buf.write_i32(uid);
    }
    buf.into_vec()
}

/// `cmd = 225, sub_cmd = 3` (`u6x.java:391-403`).
pub fn build_group_info_socket_params(gid: i32) -> Vec<u8> {
    let mut buf = empty_tracking_header();
    buf.write_i32(gid).write_i16(160).write_i16(0);
    buf.into_vec()
}

/// `cmd = 904, sub_cmd = 1` (`jv7.java:500-525`, `eeb.java:141-166`).
pub fn build_get_group_link_params(gid: i32) -> Vec<u8> {
    let mut buf = PacketBuf::with_capacity(4);
    buf.write_i32(gid);
    buf.into_vec()
}

/// `cmd = 901, sub_cmd = 3` (`szv.java:80-103`).
pub fn build_resolve_group_link_params(url: &str) -> Result<Vec<u8>, MobileError> {
    let mut buf = PacketBuf::with_capacity(22 + url.len());
    buf.write_u8(CLIENT_TYPE_IOS)
        .write_i32(CLIENT_VERSION_IOS)
        .write_str_i32(url)?
        .write_i32(0)
        .write_i32(0)
        .write_u8(0)
        .write_i32(-1);
    Ok(buf.into_vec())
}

/// `cmd = 906, sub_cmd = 0` (`g1v.java:2605-2636`).
pub fn build_group_invite_box_info_params_with_page(gid: i32, offset: i32, count: i32) -> Vec<u8> {
    let mut buf = PacketBuf::with_capacity(12);
    buf.write_i32(offset).write_i32(count).write_i32(gid);
    buf.into_vec()
}

/// `cmd = 906, sub_cmd = 0` (`g1v.java:2605-2636`).
pub fn build_group_invite_box_info_params(gid: i32) -> Vec<u8> {
    build_group_invite_box_info_params_with_page(gid, 0, 50)
}

/// `cmd = 1962, sub_cmd = 0` (`u6x.java:155-175`, `xhb.java:4-9`).
pub fn build_group_blocked_members_params(gid: i32, page: u8, last_id: i32) -> Vec<u8> {
    let mut buf = empty_tracking_header();
    buf.write_i32(gid)
        .write_u8(FILTER_TYPE_BLOCKED_USERS)
        .write_u8(page)
        .write_i32(last_id);
    buf.into_vec()
}

/// `cmd = 231, sub_cmd = 1` (`GroupMemApprovalView.java:295-332`).
pub fn build_pending_group_members_params(gid: i32, offset: i32, count: i32) -> Vec<u8> {
    let mut buf = PacketBuf::with_capacity(17);
    buf.write_u8(CLIENT_TYPE_IOS)
        .write_i32(CLIENT_VERSION_IOS)
        .write_i32(gid)
        .write_i32(offset)
        .write_i32(count);
    buf.into_vec()
}

/// `cmd = 1963, sub_cmd = 0` (`v3c.java:137-180`).
pub fn build_group_invite_box_list_params(page: u8, last_gid: i32) -> Vec<u8> {
    let mut buf = empty_tracking_header();
    buf.write_u8(page).write_i32(last_gid);
    buf.into_vec()
}

/// `cmd = 2000, sub_cmd = 0` (`u6x.java:418-450`, `xff.java:439-498`).
pub fn build_related_friend_group_params(friend_uid: i32) -> Vec<u8> {
    let mut buf = empty_tracking_header();
    buf.write_i32(friend_uid).write_u8(0);
    buf.into_vec()
}

/// `cmd = 1757, sub_cmd = 0` (`g1v.java:1349-1396`, `i3c.java:5-151`).
pub fn build_create_group_params(
    name: &str,
    desc: Option<&str>,
    member_uids: &[i32],
    is_e2ee: Option<bool>,
) -> Result<Vec<u8>, MobileError> {
    let clean_desc = desc.map(str::trim).filter(|s| !s.is_empty());
    let tlv_count: u8 = 2 + u8::from(clean_desc.is_some()) + u8::from(is_e2ee.is_some());

    let members_arr: Vec<Value> = member_uids
        .iter()
        .map(|uid| json!({ "uid": uid.to_string(), "src": 0 }))
        .collect();
    let members_json = json!({ "members": members_arr }).to_string();

    let mut buf = empty_tracking_header();
    buf.write_u8(tlv_count);

    // Tag 0: group name
    buf.write_u8(0).write_str_i32(name)?;

    // Optional tag 1: description
    if let Some(d) = clean_desc {
        buf.write_u8(1).write_str_i32(d)?;
    }

    // Tag 2: members JSON {"members":[{"uid":"...","src":0}]}
    buf.write_u8(2).write_str_i32(&members_json)?;

    // Optional tag 3: is_e2ee flag
    if let Some(e2ee) = is_e2ee {
        buf.write_u8(3).write_bool_u8(e2ee);
    }

    Ok(buf.into_vec())
}

/// `cmd = 1758, sub_cmd = 0` (`g1v.java:6101-6140`, `i3c.java:5-25`).
pub fn build_change_group_name_params(gid: i32, name: &str) -> Result<Vec<u8>, MobileError> {
    let mut buf = empty_tracking_header();
    buf.write_i32(gid)
        .write_u8(1)
        .write_u8(0)
        .write_str_i32(name)?;
    Ok(buf.into_vec())
}

/// `cmd = 1960, sub_cmd = 0` (`g1v.java:6463-6495`, `ManageGroupView.java:708-716`).
pub fn build_change_group_owner_params(gid: i32, new_owner_uid: i32) -> Vec<u8> {
    let mut buf = header_with_tracking(r#"{"srcType":0}"#)
        .expect("static tracking string fits i32");
    buf.write_i32(gid).write_i32(new_owner_uid);
    buf.into_vec()
}

/// `cmd = 1966, sub_cmd = 0` (`g1v.java:6786-6821`, `ManageGroupView.java:37-66`, `cgf.java:128-216`).
pub fn build_update_group_setting_params(gid: i32, setting_id: i16, enabled: bool) -> Vec<u8> {
    let mut buf = empty_tracking_header();
    buf.write_i32(gid)
        .write_i16(setting_id)
        .write_bool_u8(enabled);
    buf.into_vec()
}

/// `cmd = 238, sub_cmd = 5` (`tfd.java:9-88`, `rfd.java:4-49`).
pub fn build_add_user_to_group_params(
    gid: i32,
    uids: &[i32],
    phones: &[String],
) -> Result<Vec<u8>, MobileError> {
    build_add_user_to_group_params_with_types(gid, uids, &[], phones)
}

/// `cmd = 238, sub_cmd = 5` (`tfd.java:9-88`, `rfd.java:4-49`) với mảng `member_types` (`i16`, mặc định `0`).
pub fn build_add_user_to_group_params_with_types(
    gid: i32,
    uids: &[i32],
    member_types: &[i16],
    phones: &[String],
) -> Result<Vec<u8>, MobileError> {
    let phones_json = if phones.is_empty() {
        "[]".to_owned()
    } else {
        let items: Vec<Value> = phones.iter().map(|p| json!({ "phone": p })).collect();
        Value::Array(items).to_string()
    };

    let mut buf = header_with_tracking(r#"{"src":0}"#)?;
    buf.write_i32(gid)
        .write_i16(0)
        .write_i32(uids.len() as i32);
    for &uid in uids {
        buf.write_i32(uid);
    }
    for idx in 0..uids.len() {
        let member_type = member_types.get(idx).copied().unwrap_or(0_i16);
        buf.write_i16(member_type);
    }
    buf.write_str_i32(&phones_json)?
        .write_u8(0)
        .write_str_i32("")?
        .write_i16(0);
    Ok(buf.into_vec())
}

/// `cmd = 228, sub_cmd = 0` (`u6x.java:614-649`).
pub fn build_remove_user_from_group_params(gid: i32, uids: &[i32]) -> Vec<u8> {
    let mut buf = PacketBuf::with_capacity(4 + uids.len() * 4);
    buf.write_i32(gid);
    for &uid in uids {
        buf.write_i32(uid);
    }
    buf.into_vec()
}

/// `cmd = 235, sub_cmd = 0` (`g1v.java:5745-5780`).
pub fn build_group_deputy_params(gid: i32, is_add: bool, uids: &[i32]) -> Vec<u8> {
    build_group_uid_toggle_params(gid, is_add, uids)
}

/// `cmd = 234, sub_cmd = 0` (`g1v.java:6061-6099`).
pub fn build_group_blocked_member_params(gid: i32, is_block: bool, uids: &[i32]) -> Vec<u8> {
    build_group_uid_toggle_params(gid, is_block, uids)
}

/// `cmd = 226, sub_cmd = 1` (approve) / `cmd = 232, sub_cmd = 0` (reject) (`GroupMemApprovalView.java:387, 448`).
pub fn build_review_pending_member_params(gid: i32, uids: &[i32], is_approve: bool) -> Vec<u8> {
    let mut buf = if is_approve {
        empty_tracking_header()
    } else {
        let mut b = PacketBuf::with_capacity(13 + uids.len() * 4);
        b.write_u8(CLIENT_TYPE_IOS).write_i32(CLIENT_VERSION_IOS);
        b
    };
    buf.write_i32(gid).write_i32(uids.len() as i32);
    for &uid in uids {
        buf.write_i32(uid);
    }
    buf.into_vec()
}

/// `cmd = 902, sub_cmd = 1` (`g1v.java:8786-8818`).
pub fn build_enable_group_link_params(gid: i32) -> Vec<u8> {
    let mut buf = PacketBuf::with_capacity(5);
    buf.write_i32(gid).write_u8(1);
    buf.into_vec()
}

/// `cmd = 903, sub_cmd = 0` (`jv7.java:444-465`).
pub fn build_disable_group_link_params(gid: i32) -> Vec<u8> {
    let mut buf = PacketBuf::with_capacity(4);
    buf.write_i32(gid);
    buf.into_vec()
}

/// `cmd = 244, sub_cmd = 4` (`g1v.java:6924-6960`, `GroupLobbyView.java:300`).
pub fn build_join_group_params(
    gid: i32,
    answer: &str,
    join_src: i32,
    pool_type: u8,
    link: &str,
) -> Result<Vec<u8>, MobileError> {
    let mut buf = empty_tracking_header();
    buf.write_i32(gid)
        .write_str_i32(answer)?
        .write_i32(join_src)
        .write_u8(pool_type)
        .write_str_i32(link)?;
    Ok(buf.into_vec())
}

/// `cmd = 1964, sub_cmd = 0` (`g1v.java:1894-1927`, `v3c.java:87-96`).
pub fn build_delete_group_invite_box_params(gid: i32, block_future: bool) -> Vec<u8> {
    let mut buf = empty_tracking_header();
    buf.write_i32(gid).write_bool_u8(block_future);
    buf.into_vec()
}

/// `cmd = 223, sub_cmd = 0` (`g1v.java:2690-2719`).
pub fn build_leave_group_params(gid: i32) -> Vec<u8> {
    let mut buf = PacketBuf::with_capacity(4);
    buf.write_i32(gid);
    buf.into_vec()
}

/// `cmd = 239, sub_cmd = 1` (`LeaveGroupConfirmViewBottomSheet.java`, `yyd.java:256-345`).
pub fn build_leave_group_v2_params(
    gid: i32,
    new_owner_uid: i32,
    prevent_add: bool,
    silent: bool,
) -> Result<Vec<u8>, MobileError> {
    let tracking = if new_owner_uid > 0 {
        r#"{"srcType":2}"#
    } else {
        r#"{"srcType":3}"#
    };
    let mut buf = header_with_tracking(tracking)?;
    buf.write_i32(gid)
        .write_i32(new_owner_uid)
        .write_bool_u8(prevent_add)
        .write_bool_u8(silent);
    Ok(buf.into_vec())
}

/// `cmd = 242, sub_cmd = 0` (`g1v.java:5852-5883`).
pub fn build_disperse_group_params(gid: i32) -> Vec<u8> {
    let mut buf = PacketBuf::with_capacity(9);
    buf.write_u8(CLIENT_TYPE_IOS)
        .write_i32(CLIENT_VERSION_IOS)
        .write_i32(gid);
    buf.into_vec()
}

// ---------------------------------------------------------------------------
// 3. Response helpers & normalizers
// ---------------------------------------------------------------------------

fn val_i64(v: Option<&Value>) -> i64 {
    match v {
        Some(Value::Number(n)) => n
            .as_i64()
            .or_else(|| n.as_u64().and_then(|u| i64::try_from(u).ok()))
            .or_else(|| n.as_f64().map(|f| f as i64))
            .unwrap_or(0),
        Some(Value::String(s)) => s.trim().parse::<i64>().unwrap_or(0),
        Some(Value::Bool(b)) => i64::from(*b),
        _ => 0,
    }
}

fn val_bool(v: Option<&Value>) -> bool {
    match v {
        Some(Value::Bool(b)) => *b,
        Some(Value::Number(n)) => n.as_i64().is_some_and(|i| i != 0),
        Some(Value::String(s)) => {
            let t = s.trim();
            t == "1" || t.eq_ignore_ascii_case("true")
        }
        _ => false,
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

fn parse_json_subobject(val: Option<&Value>) -> Option<Value> {
    let v = val?;
    if v.is_object() {
        return Some(v.clone());
    }
    if let Some(s) = v.as_str() {
        let trimmed = s.trim();
        if trimmed.starts_with('{') {
            if let Ok(parsed) = serde_json::from_str::<Value>(trimmed) {
                if parsed.is_object() {
                    return Some(parsed);
                }
            }
        }
    }
    None
}

fn collect_raw_group_items(raw: &Value) -> Vec<Value> {
    let mut out = Vec::new();
    let pages: Vec<&Value> = if let Some(arr) = raw.get("pages").and_then(Value::as_array) {
        arr.iter().collect()
    } else {
        vec![raw]
    };
    for page in pages {
        let list = page.as_array().or_else(|| {
            ["data", "groups", "list", "groupList"]
                .iter()
                .find_map(|k| page.get(*k).and_then(Value::as_array))
        });
        if let Some(items) = list {
            out.extend(items.iter().cloned());
        }
    }
    out
}

/// Checks whether a raw group item is an E2EE group (`isE2ee == 1` or `isE2ee == true`).
pub fn is_e2ee_group(item: &Value) -> bool {
    let Some(obj) = item.as_object() else {
        return false;
    };
    let val = obj
        .get("isE2ee")
        .or_else(|| obj.get("is_e2ee"))
        .or_else(|| obj.get("e2ee"));
    match val {
        Some(Value::Bool(b)) => *b,
        Some(Value::Number(n)) => n.as_i64() == Some(1),
        Some(Value::String(s)) => {
            let t = s.trim();
            t == "1" || t.eq_ignore_ascii_case("true")
        }
        _ => false,
    }
}

/// Normalizes `get_group_list_v3` using `fetch_groups_http` results.
pub fn normalize_group_list_v3(rows: &[Value], group_ids: &[i64], raw: &Value) -> Value {
    let mut grid_ver_map = Map::new();
    for item in collect_raw_group_items(raw) {
        if let Some(obj) = item.as_object() {
            let gid = first_non_empty(obj, &["groupId", "id", "gid"]);
            if !gid.is_empty() {
                let ver = obj
                    .get("version")
                    .or_else(|| obj.get("ts"))
                    .map(|v| val_i64(Some(v)))
                    .unwrap_or(0);
                grid_ver_map.insert(gid, json!(ver));
            }
        }
    }
    for gid in group_ids {
        let key = gid.to_string();
        grid_ver_map.entry(key).or_insert_with(|| json!(0));
    }
    let gid_strings: Vec<String> = group_ids.iter().map(i64::to_string).collect();
    json!({
        "groups": rows,
        "rows": rows,
        "group_ids": gid_strings,
        "gridVerMap": grid_ver_map,
        "total": rows.len(),
        "raw": raw,
    })
}

/// Filters `fetch_groups_http` results locally for E2EE groups (`isE2ee == 1` or `true`).
pub fn normalize_e2ee_group_list(rows: &[Value], raw: &Value) -> Value {
    let raw_items = collect_raw_group_items(raw);
    let mut e2ee_ids = HashSet::new();
    let mut e2ee_raw = Vec::new();
    for item in raw_items {
        if is_e2ee_group(&item) {
            if let Some(obj) = item.as_object() {
                let gid = first_non_empty(obj, &["groupId", "id", "gid"]);
                if !gid.is_empty() && e2ee_ids.insert(gid) {
                    e2ee_raw.push(item);
                }
            }
        }
    }

    let mut groups = Vec::with_capacity(e2ee_ids.len());
    let mut seen = HashSet::new();
    for row in rows {
        let id = val_str(row.get("id"));
        if !id.is_empty() && e2ee_ids.contains(&id) && seen.insert(id.clone()) {
            let mut merged = row.clone();
            if let Some(m) = merged.as_object_mut() {
                m.insert("isE2ee".to_owned(), json!(true));
                m.entry("groupId".to_owned()).or_insert_with(|| json!(id));
            }
            groups.push(merged);
        }
    }
    for raw_item in &e2ee_raw {
        if let Some(obj) = raw_item.as_object() {
            let gid = first_non_empty(obj, &["groupId", "id", "gid"]);
            if !gid.is_empty() && seen.insert(gid.clone()) {
                groups.push(normalize_group_detail(gid.parse::<i64>().unwrap_or(0), raw_item));
            }
        }
    }

    let group_ids: Vec<String> = groups
        .iter()
        .filter_map(|g| g.get("id").and_then(Value::as_str).map(str::to_owned))
        .collect();
    json!({
        "groups": groups,
        "e2ee_groups": e2ee_raw,
        "group_ids": group_ids,
        "total": groups.len(),
    })
}

fn extract_uid_from_value(v: &Value) -> Option<String> {
    match v {
        Value::String(s) => {
            let t = s.trim();
            (!t.is_empty()).then(|| t.to_owned())
        }
        Value::Number(n) => Some(n.to_string()),
        Value::Object(obj) => {
            let s = first_non_empty(obj, &["id", "userId", "uid"]);
            (!s.is_empty()).then_some(s)
        }
        _ => None,
    }
}

fn extract_uid_strings(arr: &[Value]) -> Vec<String> {
    arr.iter().filter_map(extract_uid_from_value).collect()
}

fn canonicalize_id_slot(
    slot: &mut Value,
    kind: crate::mobile::id_map::IdKind,
    id_map: &crate::mobile::id_map::IdMapStore,
) {
    let raw = val_str(Some(&*slot));
    if !raw.is_empty() {
        let canon = id_map.canonical_id(kind, &raw);
        if canon != raw {
            *slot = Value::String(canon);
        }
    }
}

fn canonicalize_user_obj_fields(
    obj: &mut Map<String, Value>,
    id_map: &crate::mobile::id_map::IdMapStore,
) {
    for key in ["id", "userId", "uid"] {
        if let Some(slot) = obj.get_mut(key) {
            canonicalize_id_slot(slot, crate::mobile::id_map::IdKind::User, id_map);
        }
    }
}

fn canonicalize_user_array(arr: &mut [Value], id_map: &crate::mobile::id_map::IdMapStore) {
    for elem in arr.iter_mut() {
        match elem {
            Value::Object(obj) => canonicalize_user_obj_fields(obj, id_map),
            Value::String(_) | Value::Number(_) => {
                canonicalize_id_slot(elem, crate::mobile::id_map::IdKind::User, id_map);
            }
            _ => {}
        }
    }
}

/// Normalizes a detailed group info object (`group/info` / socket `225/3`), parsing JSON-encoded `setting` / `extraInfo`.
pub fn normalize_group_detail(gid: i64, raw: &Value) -> Value {
    let mut obj = raw.as_object().cloned().unwrap_or_default();
    let gid_str = if gid > 0 {
        gid.to_string()
    } else {
        first_non_empty(&obj, &["groupId", "id", "gid"])
    };
    if !gid_str.is_empty() {
        obj.insert("id".to_owned(), json!(gid_str));
        obj.insert("groupId".to_owned(), json!(gid_str));
    }
    let name = first_non_empty(&obj, &["name", "groupName", "title", "displayName"]);
    if !name.is_empty() {
        obj.insert("name".to_owned(), json!(name));
    }
    let avatar = first_non_empty(&obj, &["avt", "avatar", "fullAvt"]);
    if !avatar.is_empty() {
        obj.insert("avatar".to_owned(), json!(avatar));
    }
    let creator = first_non_empty(&obj, &["creatorId", "owner_id", "ownerId"]);
    if !creator.is_empty() {
        obj.insert("creatorId".to_owned(), json!(creator));
    }
    let norm_admins: Option<Vec<String>> = obj
        .get("adminIds")
        .and_then(Value::as_array)
        .filter(|a| !a.is_empty())
        .map(|a| extract_uid_strings(a))
        .filter(|v| !v.is_empty())
        .or_else(|| {
            obj.get("admins")
                .and_then(Value::as_array)
                .map(|a| extract_uid_strings(a))
                .filter(|v| !v.is_empty())
        });
    if let Some(admins) = norm_admins {
        obj.insert("adminIds".to_owned(), json!(admins));
    }
    let norm_members: Option<Vec<String>> = obj
        .get("memberIds")
        .and_then(Value::as_array)
        .filter(|a| !a.is_empty())
        .map(|a| extract_uid_strings(a))
        .filter(|v| !v.is_empty())
        .or_else(|| {
            ["currentMems", "members", "updateMems"]
                .iter()
                .find_map(|k| {
                    obj.get(*k)
                        .and_then(Value::as_array)
                        .map(|a| extract_uid_strings(a))
                        .filter(|v| !v.is_empty())
                })
        });
    if let Some(members) = norm_members {
        obj.insert("memberIds".to_owned(), json!(members));
    }
    if let Some(parsed_setting) = parse_json_subobject(obj.get("setting").or_else(|| obj.get("groupSetting"))) {
        obj.insert("setting".to_owned(), parsed_setting);
    }
    if let Some(parsed_extra) = parse_json_subobject(obj.get("extraInfo")) {
        obj.insert("extraInfo".to_owned(), parsed_extra);
    }
    if obj.contains_key("isE2ee") || obj.contains_key("is_e2ee") || obj.contains_key("e2ee") {
        let e2ee = is_e2ee_group(&Value::Object(obj.clone()));
        obj.insert("isE2ee".to_owned(), json!(e2ee));
    }
    let member_count = ["totalMembers", "totalMember", "numMember", "member_count"]
        .iter()
        .find_map(|k| obj.get(*k).map(|v| val_i64(Some(v))).filter(|&n| n > 0))
        .unwrap_or_else(|| {
            ["memberIds", "currentMems", "members"]
                .iter()
                .find_map(|k| obj.get(*k).and_then(Value::as_array).filter(|a| !a.is_empty()))
                .map_or(0, |a| a.len() as i64)
        });
    obj.entry("member_count".to_owned()).or_insert_with(|| json!(member_count));
    Value::Object(obj)
}

/// Canonicalizes group and user IDs inside a normalized group detail object using `id_map`.
pub fn canonicalize_group_detail_ids(
    detail: &mut Value,
    id_map: &crate::mobile::id_map::IdMapStore,
) {
    let Some(obj) = detail.as_object_mut() else {
        return;
    };
    for key in ["id", "groupId", "grid"] {
        if let Some(slot) = obj.get_mut(key) {
            canonicalize_id_slot(slot, crate::mobile::id_map::IdKind::Group, id_map);
        }
    }
    for key in ["creatorId", "owner_id", "ownerId"] {
        if let Some(slot) = obj.get_mut(key) {
            canonicalize_id_slot(slot, crate::mobile::id_map::IdKind::User, id_map);
        }
    }
    for key in [
        "adminIds",
        "admins",
        "memberIds",
        "currentMems",
        "members",
        "updateMems",
    ] {
        if let Some(arr) = obj.get_mut(key).and_then(Value::as_array_mut) {
            canonicalize_user_array(arr, id_map);
        }
    }
    if let Some(uids) = obj
        .get_mut("pendingApprove")
        .and_then(|v| v.get_mut("uids"))
        .and_then(Value::as_array_mut)
    {
        canonicalize_user_array(uids, id_map);
    }
}

/// Canonicalizes user IDs inside normalized blocked/pending member list responses.
pub fn canonicalize_member_list_ids(
    resp: &mut Value,
    list_key: &str,
    id_map: &crate::mobile::id_map::IdMapStore,
) {
    let Some(obj) = resp.as_object_mut() else {
        return;
    };
    if let Some(arr) = obj.get_mut(list_key).and_then(Value::as_array_mut) {
        canonicalize_user_array(arr, id_map);
    }
    for key in ["users", "members", "items"] {
        if key != list_key
            && let Some(arr) = obj.get_mut(key).and_then(Value::as_array_mut)
        {
            canonicalize_user_array(arr, id_map);
        }
    }
}

/// Canonicalizes user IDs inside normalized `get_group_members_info` responses (`members` and `profiles`).
pub fn canonicalize_group_members_info(
    resp: &mut Value,
    id_map: &crate::mobile::id_map::IdMapStore,
) {
    let Some(obj) = resp.as_object_mut() else {
        return;
    };
    if let Some(arr) = obj.get_mut("members").and_then(Value::as_array_mut) {
        canonicalize_user_array(arr, id_map);
    }
    if let Some(Value::Object(profiles_map)) = obj.get_mut("profiles") {
        let old_map = std::mem::take(profiles_map);
        let mut new_map = Map::new();
        for (k, mut v) in old_map {
            let canon_k = id_map.canonical_id(crate::mobile::id_map::IdKind::User, &k);
            if let Some(v_obj) = v.as_object_mut() {
                canonicalize_user_obj_fields(v_obj, id_map);
            }
            new_map.insert(canon_k, v);
        }
        *profiles_map = new_map;
    }
}

/// Normalizes socket `cmd = 394, sub_cmd = 1` profile batches into `{"profiles": {...}, "members": [...], "unchangeds_profile": []}`.
pub fn normalize_group_members_info(raw: &Value, requested_uids: &[i32]) -> Value {
    let mut members = Vec::new();
    let mut profiles = Map::new();
    let mut seen = HashSet::new();

    let arr = raw
        .as_array()
        .or_else(|| {
            ["data", "profiles", "members", "items", "list"]
                .iter()
                .find_map(|k| raw.get(*k).and_then(Value::as_array))
        });

    if let Some(items) = arr {
        for (idx, item) in items.iter().enumerate() {
            let fallback = requested_uids.get(idx).copied().map(i64::from).unwrap_or(0);
            let prof = normalize_profile_obj(item, fallback);
            let uid = val_str(prof.get("userId"));
            if !uid.is_empty() && seen.insert(uid.clone()) {
                profiles.insert(uid, prof.clone());
                members.push(prof);
            }
        }
    } else if let Some(map) = raw
        .get("profiles")
        .or_else(|| raw.get("changed_profiles"))
        .or_else(|| raw.get("data"))
        .and_then(Value::as_object)
        .or_else(|| raw.as_object())
    {
        for (k, v) in map {
            if !v.is_object() {
                continue;
            }
            let clean_k = k.trim().strip_suffix("_0").unwrap_or(k.trim());
            let fallback = clean_k.parse::<i64>().ok().filter(|&n| n > 0).unwrap_or(0);
            let prof = normalize_profile_obj(v, fallback);
            let uid = val_str(prof.get("userId"));
            if uid.is_empty() {
                continue;
            }
            if seen.insert(uid.clone()) {
                profiles.insert(uid, prof.clone());
                members.push(prof);
            }
        }
    }

    json!({
        "profiles": profiles,
        "members": members,
        "unchangeds_profile": [],
    })
}

/// Extracts `gid` (`> 0`) from `cmd = 901/3` link resolution responses (`rzv.java:65, 315, 349`).
pub fn extract_resolved_gid(val: &Value) -> Option<i32> {
    let item = val.get("item");
    let data_item = val.get("data").and_then(|d| d.get("item"));
    let candidates = [
        Some(val),
        val.get("group"),
        val.get("groupInfo"),
        val.get("info"),
        item,
        item.and_then(|i| i.get("ginfo")),
        val.get("data"),
        data_item,
        data_item.and_then(|i| i.get("ginfo")),
    ];
    for obj in candidates.into_iter().flatten() {
        for key in ["groupId", "gid", "grid", "group_id", "id"] {
            let n = val_i64(obj.get(key));
            if let Ok(gid) = i32::try_from(n) {
                if gid > 0 {
                    return Some(gid);
                }
            }
        }
    }
    None
}

/// Checks whether a `901/3` link resolution payload indicates the current account is already a member (`rzv.java:61-65, 314`).
pub fn is_already_joined_link(val: &Value) -> bool {
    if val_i64(val.get("type")) == 7
        || val_i64(val.get("data").and_then(|d| d.get("type"))) == 7
    {
        return true;
    }
    let candidates = [Some(val), val.get("group"), val.get("groupInfo"), val.get("info")];
    for obj in candidates.into_iter().flatten() {
        for key in ["isMember", "is_member", "alreadyJoined", "isJoined"] {
            if val_bool(obj.get(key)) {
                return true;
            }
        }
    }
    false
}

/// Normalizes blocked/pending member list responses from `1962/0` or `231/1`.
pub fn normalize_member_list_response(raw: &Value, list_key: &str) -> Value {
    let has_more = raw
        .get("hasMore")
        .or_else(|| raw.get("has_more"))
        .or_else(|| raw.get("isMore"))
        .or_else(|| raw.get("loadMore"))
        .is_some_and(|v| val_bool(Some(v)));

    let arr = raw.as_array().or_else(|| {
        [
            list_key,
            "blocked_members",
            "blockedMems",
            "blockMembers",
            "pending_members",
            "pendingMems",
            "lstRequestUser",
            "users",
            "members",
            "profiles",
            "items",
            "list",
            "data",
        ]
        .iter()
        .find_map(|k| raw.get(*k).and_then(Value::as_array))
    });

    let mut out_items = Vec::new();
    if let Some(items) = arr {
        for item in items {
            if item.is_object() {
                out_items.push(normalize_profile_obj(item, 0));
            } else {
                let uid = val_i64(Some(item));
                if uid > 0 {
                    out_items.push(normalize_profile_obj(&json!({}), uid));
                }
            }
        }
    }

    let mut out = raw.as_object().cloned().unwrap_or_default();
    let total = out
        .get("total")
        .map(|v| val_i64(Some(v)).max(0) as usize)
        .unwrap_or(out_items.len())
        .max(out_items.len());
    out.insert(list_key.to_owned(), Value::Array(out_items));
    out.insert("hasMore".to_owned(), json!(has_more));
    out.insert("total".to_owned(), json!(total));
    Value::Object(out)
}

/// Normalizes `1963/0` group invite box list responses.
pub fn normalize_invite_box_list(raw: &Value) -> Value {
    let has_more = raw
        .get("hasMore")
        .or_else(|| raw.get("has_more"))
        .or_else(|| raw.get("isMore"))
        .or_else(|| raw.get("isHasMore"))
        .is_some_and(|v| val_bool(Some(v)));

    let arr = raw.as_array().or_else(|| {
        ["invitations", "invites", "invInfo", "groups", "items", "list", "data"]
            .iter()
            .find_map(|k| raw.get(*k).and_then(Value::as_array))
    });

    let mut invitations = Vec::new();
    if let Some(items) = arr {
        for item in items {
            if let Some(obj) = item.as_object() {
                let gid = val_i64(obj.get("groupId").or_else(|| obj.get("grid")).or_else(|| obj.get("gid")).or_else(|| obj.get("id")));
                invitations.push(normalize_group_detail(gid, item));
            } else {
                invitations.push(item.clone());
            }
        }
    }

    let mut out = raw.as_object().cloned().unwrap_or_default();
    let total = invitations.len();
    out.insert("invitations".to_owned(), Value::Array(invitations));
    out.insert("hasMore".to_owned(), json!(has_more));
    out.insert("total".to_owned(), json!(total));
    Value::Object(out)
}

// ---------------------------------------------------------------------------
// 4. Unit tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    fn assert_empty_tracking_prefix(buf: &[u8]) {
        assert!(buf.len() >= 11);
        assert_eq!(buf[0], CLIENT_TYPE_IOS);
        assert_eq!(&buf[1..5], &CLIENT_VERSION_IOS.to_le_bytes());
        assert_eq!(&buf[5..9], &0_i32.to_le_bytes());
        assert_eq!(&buf[9..11], &0_i16.to_le_bytes());
    }

    #[test]
    fn group_info_and_link_packet_layouts() {
        let info = build_group_info_socket_params(12345);
        assert_empty_tracking_prefix(&info);
        assert_eq!(info.len(), 19);
        assert_eq!(&info[11..15], &12345_i32.to_le_bytes());
        assert_eq!(&info[15..17], &160_i16.to_le_bytes());
        assert_eq!(&info[17..19], &0_i16.to_le_bytes());

        assert_eq!(build_get_group_link_params(777), 777_i32.to_le_bytes().to_vec());

        let url = "https://zalo.me/g/abc123";
        let resolved = build_resolve_group_link_params(url).unwrap();
        assert_eq!(resolved[0], CLIENT_TYPE_IOS);
        assert_eq!(&resolved[1..5], &CLIENT_VERSION_IOS.to_le_bytes());
        assert_eq!(&resolved[5..9], &(url.len() as i32).to_le_bytes());
        assert_eq!(&resolved[9..9 + url.len()], url.as_bytes());
        let tail = &resolved[9 + url.len()..];
        assert_eq!(tail.len(), 13);
        assert_eq!(&tail[0..4], &0_i32.to_le_bytes());
        assert_eq!(&tail[4..8], &0_i32.to_le_bytes());
        assert_eq!(tail[8], 0);
        assert_eq!(&tail[9..13], &(-1_i32).to_le_bytes());

        let inv_info = build_group_invite_box_info_params(888);
        assert_eq!(inv_info.len(), 12);
        assert_eq!(&inv_info[0..4], &0_i32.to_le_bytes());
        assert_eq!(&inv_info[4..8], &50_i32.to_le_bytes());
        assert_eq!(&inv_info[8..12], &888_i32.to_le_bytes());

        let inv_info_paged = build_group_invite_box_info_params_with_page(888, 2, 25);
        assert_eq!(inv_info_paged.len(), 12);
        assert_eq!(&inv_info_paged[0..4], &2_i32.to_le_bytes());
        assert_eq!(&inv_info_paged[4..8], &25_i32.to_le_bytes());
        assert_eq!(&inv_info_paged[8..12], &888_i32.to_le_bytes());
    }

    #[test]
    fn resolve_group_link_extractors() {
        let joined_str = json!({
            "type": "7",
            "item": {
                "gid": "501",
                "ginfo": { "name": "Joined" }
            }
        });
        assert_eq!(extract_resolved_gid(&joined_str), Some(501));
        assert!(is_already_joined_link(&joined_str));

        let joined_num = json!({
            "type": 7,
            "item": {
                "ginfo": { "groupId": 502 }
            }
        });
        assert_eq!(extract_resolved_gid(&joined_num), Some(502));
        assert!(is_already_joined_link(&joined_num));

        let joined_nested = json!({
            "data": {
                "type": 7,
                "item": { "gid": 503 }
            }
        });
        assert_eq!(extract_resolved_gid(&joined_nested), Some(503));
        assert!(is_already_joined_link(&joined_nested));

        let not_joined = json!({
            "type": "8",
            "item": {
                "gid": "504",
                "ginfo": { "name": "Not Joined" }
            }
        });
        assert_eq!(extract_resolved_gid(&not_joined), Some(504));
        assert!(!is_already_joined_link(&not_joined));
    }

    #[test]
    fn member_list_and_invite_box_packet_layouts() {
        let blocked = build_group_blocked_members_params(500, 2, 99);
        assert_empty_tracking_prefix(&blocked);
        assert_eq!(blocked.len(), 21);
        assert_eq!(&blocked[11..15], &500_i32.to_le_bytes());
        assert_eq!(blocked[15], FILTER_TYPE_BLOCKED_USERS);
        assert_eq!(blocked[16], 2);
        assert_eq!(&blocked[17..21], &99_i32.to_le_bytes());

        let pending = build_pending_group_members_params(500, 10, 50);
        assert_eq!(pending.len(), 17);
        assert_eq!(pending[0], CLIENT_TYPE_IOS);
        assert_eq!(&pending[1..5], &CLIENT_VERSION_IOS.to_le_bytes());
        assert_eq!(&pending[5..9], &500_i32.to_le_bytes());
        assert_eq!(&pending[9..13], &10_i32.to_le_bytes());
        assert_eq!(&pending[13..17], &50_i32.to_le_bytes());

        let inv_list = build_group_invite_box_list_params(1, 321);
        assert_empty_tracking_prefix(&inv_list);
        assert_eq!(inv_list.len(), 16);
        assert_eq!(inv_list[11], 1);
        assert_eq!(&inv_list[12..16], &321_i32.to_le_bytes());

        let related = build_related_friend_group_params(444);
        assert_empty_tracking_prefix(&related);
        assert_eq!(related.len(), 16);
        assert_eq!(&related[11..15], &444_i32.to_le_bytes());
        assert_eq!(related[15], 0);
    }

    #[test]
    fn create_rename_owner_and_settings_packet_layouts() {
        let created = build_create_group_params("Nhóm A", Some("Mô tả"), &[11, 22], Some(true)).unwrap();
        assert_empty_tracking_prefix(&created);
        assert_eq!(created[11], 4); // tlv_count
        let mut cursor = 12;
        assert_eq!(created[cursor], 0); // tag 0
        cursor += 1;
        let name_len = i32::from_le_bytes(created[cursor..cursor + 4].try_into().unwrap()) as usize;
        cursor += 4;
        assert_eq!(&created[cursor..cursor + name_len], "Nhóm A".as_bytes());
        cursor += name_len;

        assert_eq!(created[cursor], 1); // tag 1
        cursor += 1;
        let desc_len = i32::from_le_bytes(created[cursor..cursor + 4].try_into().unwrap()) as usize;
        cursor += 4;
        assert_eq!(&created[cursor..cursor + desc_len], "Mô tả".as_bytes());
        cursor += desc_len;

        assert_eq!(created[cursor], 2); // tag 2
        cursor += 1;
        let mem_len = i32::from_le_bytes(created[cursor..cursor + 4].try_into().unwrap()) as usize;
        cursor += 4;
        let mem_json: Value = serde_json::from_slice(&created[cursor..cursor + mem_len]).unwrap();
        assert_eq!(
            mem_json,
            json!({"members": [{"uid": "11", "src": 0}, {"uid": "22", "src": 0}]})
        );
        cursor += mem_len;

        assert_eq!(created[cursor], 3); // tag 3
        assert_eq!(created[cursor + 1], 1);
        assert_eq!(cursor + 2, created.len());

        let renamed = build_change_group_name_params(555, "Tên Mới").unwrap();
        assert_empty_tracking_prefix(&renamed);
        assert_eq!(&renamed[11..15], &555_i32.to_le_bytes());
        assert_eq!(renamed[15], 1);
        assert_eq!(renamed[16], 0);
        let new_name_bytes = "Tên Mới".as_bytes();
        assert_eq!(&renamed[17..21], &(new_name_bytes.len() as i32).to_le_bytes());
        assert_eq!(&renamed[21..], new_name_bytes);

        let owner = build_change_group_owner_params(555, 999);
        assert_eq!(owner[0], CLIENT_TYPE_IOS);
        assert_eq!(&owner[1..5], &CLIENT_VERSION_IOS.to_le_bytes());
        let src_type = br#"{"srcType":0}"#;
        assert_eq!(&owner[5..9], &(src_type.len() as i32).to_le_bytes());
        assert_eq!(&owner[9..9 + src_type.len()], src_type);
        let tail = &owner[9 + src_type.len()..];
        assert_eq!(&tail[0..2], &0_i16.to_le_bytes());
        assert_eq!(&tail[2..6], &555_i32.to_le_bytes());
        assert_eq!(&tail[6..10], &999_i32.to_le_bytes());

        assert_eq!(resolve_group_setting_id("blockName"), Some(1));
        assert_eq!(resolve_group_setting_id("lockViewMember"), Some(12));
        assert_eq!(resolve_group_setting_id("unknown"), None);
        let setting = build_update_group_setting_params(555, 10, true);
        assert_empty_tracking_prefix(&setting);
        assert_eq!(&setting[11..15], &555_i32.to_le_bytes());
        assert_eq!(&setting[15..17], &10_i16.to_le_bytes());
        assert_eq!(setting[17], 1);
    }

    #[test]
    fn membership_approval_link_and_leave_packet_layouts() {
        let added = build_add_user_to_group_params(10, &[101, 102], &[]).unwrap();
        let src_json = br#"{"src":0}"#;
        assert_eq!(added[0], CLIENT_TYPE_IOS);
        assert_eq!(&added[1..5], &CLIENT_VERSION_IOS.to_le_bytes());
        assert_eq!(&added[5..9], &(src_json.len() as i32).to_le_bytes());
        assert_eq!(&added[9..9 + src_json.len()], src_json);
        let mut p = 9 + src_json.len();
        assert_eq!(&added[p..p + 2], &0_i16.to_le_bytes());
        p += 2;
        assert_eq!(&added[p..p + 4], &10_i32.to_le_bytes());
        p += 4;
        assert_eq!(&added[p..p + 2], &0_i16.to_le_bytes());
        p += 2;
        assert_eq!(&added[p..p + 4], &2_i32.to_le_bytes());
        p += 4;
        assert_eq!(&added[p..p + 4], &101_i32.to_le_bytes());
        p += 4;
        assert_eq!(&added[p..p + 4], &102_i32.to_le_bytes());
        p += 4;
        assert_eq!(&added[p..p + 4], &[0, 0, 0, 0]); // two i16(0)
        p += 4;
        assert_eq!(&added[p..p + 4], &2_i32.to_le_bytes()); // "[]"
        assert_eq!(&added[p + 4..p + 6], b"[]");
        p += 6;
        assert_eq!(&added[p..], &[0, 0, 0, 0, 0, 0, 0]); // u8(0) + i32(0) + i16(0)

        let removed = build_remove_user_from_group_params(10, &[101, 102]);
        assert_eq!(removed.len(), 12);
        assert_eq!(&removed[0..4], &10_i32.to_le_bytes());
        assert_eq!(&removed[4..8], &101_i32.to_le_bytes());
        assert_eq!(&removed[8..12], &102_i32.to_le_bytes());

        let dep = build_group_deputy_params(10, true, &[201]);
        assert_eq!(dep.len(), 13);
        assert_eq!(&dep[0..4], &10_i32.to_le_bytes());
        assert_eq!(dep[4], 1);
        assert_eq!(&dep[5..9], &1_i32.to_le_bytes());
        assert_eq!(&dep[9..13], &201_i32.to_le_bytes());

        let blk = build_group_blocked_member_params(10, false, &[202]);
        assert_eq!(blk[4], 0);

        let approve = build_review_pending_member_params(10, &[301], true);
        assert_empty_tracking_prefix(&approve);
        assert_eq!(approve.len(), 23);
        assert_eq!(&approve[11..15], &10_i32.to_le_bytes());
        assert_eq!(&approve[15..19], &1_i32.to_le_bytes());
        assert_eq!(&approve[19..23], &301_i32.to_le_bytes());

        let reject = build_review_pending_member_params(10, &[301], false);
        assert_eq!(reject.len(), 17);
        assert_eq!(reject[0], CLIENT_TYPE_IOS);
        assert_eq!(&reject[1..5], &CLIENT_VERSION_IOS.to_le_bytes());
        assert_eq!(&reject[5..9], &10_i32.to_le_bytes());
        assert_eq!(&reject[9..13], &1_i32.to_le_bytes());
        assert_eq!(&reject[13..17], &301_i32.to_le_bytes());

        assert_eq!(build_enable_group_link_params(10), [10, 0, 0, 0, 1]);
        assert_eq!(build_disable_group_link_params(10), [10, 0, 0, 0]);
        assert_eq!(build_leave_group_params(10), [10, 0, 0, 0]);

        let disperse = build_disperse_group_params(10);
        assert_eq!(disperse.len(), 9);
        assert_eq!(disperse[0], CLIENT_TYPE_IOS);
        assert_eq!(&disperse[1..5], &CLIENT_VERSION_IOS.to_le_bytes());
        assert_eq!(&disperse[5..9], &10_i32.to_le_bytes());

        let del_inv = build_delete_group_invite_box_params(10, true);
        assert_empty_tracking_prefix(&del_inv);
        assert_eq!(&del_inv[11..15], &10_i32.to_le_bytes());
        assert_eq!(del_inv[15], 1);

        let join = build_join_group_params(10, "ok", 2, 1, "https://zalo.me/g/abc").unwrap();
        assert_empty_tracking_prefix(&join);
        assert_eq!(&join[11..15], &10_i32.to_le_bytes());
        assert_eq!(&join[15..19], &2_i32.to_le_bytes());
        assert_eq!(&join[19..21], b"ok");
        assert_eq!(&join[21..25], &2_i32.to_le_bytes());
        assert_eq!(join[25], 1);
        let link = "https://zalo.me/g/abc";
        assert_eq!(&join[26..30], &(link.len() as i32).to_le_bytes());
        assert_eq!(&join[30..], link.as_bytes());
    }

    #[test]
    fn e2ee_filter_and_group_detail_normalizers() {
        let rows = vec![
            json!({"id": "101", "name": "Normal"}),
            json!({"id": "102", "name": "Secret 1"}),
            json!({"id": "103", "name": "Secret 2"}),
        ];
        let raw = json!({
            "pages": [
                {"data": [
                    {"groupId": "101", "name": "Normal", "isE2ee": 0},
                    {"groupId": "102", "name": "Secret 1", "isE2ee": 1}
                ]},
                {"groups": [
                    {"groupId": "103", "name": "Secret 2", "isE2ee": true}
                ]}
            ]
        });
        let filtered = normalize_e2ee_group_list(&rows, &raw);
        assert_eq!(filtered["total"], 2);
        assert_eq!(filtered["group_ids"], json!(["102", "103"]));
        assert_eq!(filtered["groups"][0]["isE2ee"], true);
        assert_eq!(filtered["groups"][1]["isE2ee"], true);

        let detail = normalize_group_detail(
            102,
            &json!({
                "name": "Secret 1",
                "isE2ee": 1,
                "setting": "{\"lockSendMsg\":1,\"joinAppr\":0}",
                "extraInfo": "{\"mentionAll\":2}",
                "totalMembers": 5
            }),
        );
        assert_eq!(detail["id"], "102");
        assert_eq!(detail["groupId"], "102");
        assert_eq!(detail["isE2ee"], true);
        assert_eq!(detail["setting"]["lockSendMsg"], 1);
        assert_eq!(detail["extraInfo"]["mentionAll"], 2);
        assert_eq!(detail["member_count"], 5);
    }

    #[test]
    fn add_user_to_group_encodes_member_types() {
        let default_pkt = build_add_user_to_group_params(10, &[101, 102], &[]).unwrap();
        let empty_types_pkt =
            build_add_user_to_group_params_with_types(10, &[101, 102], &[], &[]).unwrap();
        assert_eq!(empty_types_pkt, default_pkt);

        let p: usize = 9 + br#"{"src":0}"#.len() + 2 + 4 + 2 + 4 + 4 + 4;
        let explicit_pkt =
            build_add_user_to_group_params_with_types(10, &[101, 102], &[0, 3], &[]).unwrap();
        assert_eq!(&explicit_pkt[p..p + 4], &[0, 0, 3, 0]);

        let short_pkt =
            build_add_user_to_group_params_with_types(10, &[101, 102], &[2], &[]).unwrap();
        assert_eq!(&short_pkt[p..p + 4], &[2, 0, 0, 0]);
    }
}
