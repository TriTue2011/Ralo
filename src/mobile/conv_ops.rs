//! Native iOS 261002 conversation, label, translate, status, and ZCloud onboarding builders/helpers.

use std::{
    fs,
    io::ErrorKind,
    path::{Path, PathBuf},
};

use serde_json::{Map, Value, json};

use crate::{
    mobile::{
        constants::*,
        id_map::{IdKind, IdMapStore},
        login::MobileError,
        svc_common::PacketBuf,
    },
    storage::write_private_atomic,
};

// ---------------------------------------------------------------------------
// 1. Socket command constants (exact Java/Swift source references)
// ---------------------------------------------------------------------------

pub const CMD_AUTO_DELETE_GET: i16 = 2061;
pub const SUBCMD_AUTO_DELETE_GET: i8 = 0; // pzk.java:96-117, wsb.java:276-296

pub const CMD_AUTO_DELETE_UPDATE: i16 = 2060;
pub const SUBCMD_AUTO_DELETE_UPDATE: i8 = 0; // l43.java:32-69

pub const CMD_MUTE_GET: i16 = 620;
pub const SUBCMD_MUTE_GET: i8 = 0; // kie.java:589-613, z7h.java:13-70

pub const CMD_MUTE_SET: i16 = 623;
pub const SUBCMD_MUTE_SET: i8 = 2; // java-bad-dex4/sources/defpackage/jm.java:361-409, st7.java:184-237, v0t.java:101-109

pub const CMD_MUTE_REMOVE: i16 = 624;
pub const SUBCMD_MUTE_REMOVE: i8 = 1; // java-bad-dex4/sources/defpackage/yv1.java:1053-1095

pub const CMD_PIN_CONVERSATIONS_GET: i16 = 1715;
pub const SUBCMD_PIN_CONVERSATIONS_GET: i8 = 0; // ymr.java:567-595, wmr.java:258-279

pub const CMD_PIN_CONVERSATION_SET: i16 = 1718;
pub const SUBCMD_PIN_CONVERSATION_SET: i8 = 1; // f6j.java:40-75

pub const CMD_UNREAD_MARK_GET: i16 = 133;
pub const SUBCMD_UNREAD_MARK_GET: i8 = 0; // xd4.java:26-29

pub const CMD_UNREAD_MARK_UPDATE: i16 = 131;
pub const SUBCMD_UNREAD_MARK_UPDATE: i8 = 0; // gjf.java:33-35, hjf.java:36-38, ex3.java:56-79

pub const CMD_SUB_TAB_SEEN: i16 = 135;
pub const SUBCMD_SUB_TAB_SEEN: i8 = 1; // ex3.java:81-113

pub const CMD_LABELS_GET: i16 = 2140;
pub const SUBCMD_LABELS_GET: i8 = 0; // om4.java:203-227, ZolaChatTags.swift:7,15-52

pub const CMD_LABEL_UPDATE: i16 = 2141;
pub const SUBCMD_LABEL_UPDATE: i8 = 0; // ii1.java:345-389, ZolaChatTags.swift:8,55-71

pub const CMD_LABEL_ADD: i16 = 2170;
pub const SUBCMD_LABEL_ADD: i8 = 0; // y8.java:262-276, ZolaChatTags.swift:9,74-86

pub const CMD_LABEL_ITEM_UPDATE: i16 = 2171;
pub const SUBCMD_LABEL_ITEM_UPDATE: i8 = 0; // im4.java:101-128, ZolaChatTags.swift:10,89-109

pub const CMD_LABEL_DELETE: i16 = 2172;
pub const SUBCMD_LABEL_DELETE: i8 = 0; // im4.java:71-79, ZolaChatTags.swift:11,112-117

pub const CMD_BLOCK_SHARING_GET: i16 = 2076;
pub const SUBCMD_BLOCK_SHARING_GET: i8 = 0; // gd4.java:93, bv3.java:100-126

pub const CMD_BLOCK_SHARING_UPDATE: i16 = 2071;
pub const SUBCMD_BLOCK_SHARING_UPDATE: i8 = 0; // gd4.java:164-183

pub const CMD_SUGGESTED_CONVS_GET: i16 = 1588;
pub const SUBCMD_SUGGESTED_CONVS_GET: i8 = 1; // a1b.java:1262-1302, u0b.java:86-135

pub const CMD_LAST_SEEN_GET: i16 = 2130;
pub const SUBCMD_LAST_SEEN_GET: i8 = 0; // kqv.java:51-94, a84.java:31-95

pub const CMD_TRANSLATE_SETTING_GET: i16 = 2007;
pub const SUBCMD_TRANSLATE_SETTING_GET: i8 = 0; // b0.java:50-55, td1.java:27-39

pub const CMD_TRANSLATE_SETTING_UPDATE: i16 = 2006;
pub const SUBCMD_TRANSLATE_SETTING_UPDATE: i8 = 0; // v1.java:486-504

pub const CMD_TRANSLATE_MESSAGE: i16 = 20005;
pub const SUBCMD_TRANSLATE_MESSAGE: i8 = 0; // ex3.java:21-54

pub const CMD_EMOJI_STATUS_CONFIG: i16 = 3875;
pub const SUBCMD_EMOJI_STATUS_CONFIG: i8 = 0; // eg8.java:149-167, b620.java:31-37

pub const CMD_FRIENDS_EMOJI_STATUS: i16 = 3878;
pub const SUBCMD_FRIENDS_EMOJI_STATUS: i8 = 1; // sf8.java:119-137, rdb.java:4-15, rf8.java:39-100

pub const CMD_DELETE_CHAT_1TO1: i16 = 118;
pub const CMD_DELETE_CHAT_GROUP: i16 = 205;
pub const SUBCMD_DELETE_CHAT: i8 = 3; // kqv.java:27-43, iqv.java:15-55

pub const CMD_HIDDEN_PIN_RESET: i16 = 625;
pub const SUBCMD_HIDDEN_PIN_RESET: i8 = 1; // kn2.java:208-231

pub const CMD_HIDDEN_CONVERS_ADD_OR_PIN: i16 = 626;
pub const SUBCMD_HIDDEN_CONVERS_ADD_OR_PIN: i8 = 2; // ckc.java:45-99, nkc.java:88-98

pub const CMD_HIDDEN_CONVERS_REMOVE: i16 = 627;
pub const SUBCMD_HIDDEN_CONVERS_REMOVE: i8 = 2; // vwb.java:119-158

pub const CMD_CLEAR_UNREAD_FRIEND_REQ: i16 = 363;
pub const SUBCMD_CLEAR_UNREAD_FRIEND_REQ: i8 = 0; // lza.java:753-771, g1v.java:4010-4048

pub const CMD_INBOX_LABELS_GET: i16 = 2072;
pub const SUBCMD_INBOX_LABELS_GET: i8 = 1; // h5.java:548-589, dc.java:164-228

pub const CMD_LABEL_CONVERSATIONS_GET: i16 = 2073;
pub const SUBCMD_LABEL_CONVERSATIONS_GET: i8 = 1; // eb6.java:198-243, um1.java:127-185, xa6.java:9-19

pub const CMD_ARCHIVE_CONVERSATIONS: i16 = 2074;
pub const SUBCMD_ARCHIVE_CONVERSATIONS: i8 = 0; // eb6.java:484-542, db6.java:74-139

pub const CMD_UNARCHIVE_CONVERSATIONS: i16 = 2075;
pub const SUBCMD_UNARCHIVE_CONVERSATIONS: i8 = 0; // eb6.java:245-304, db6.java:140-176

pub const CMD_TRANSLATE_MESSAGE_SUGGEST: i16 = 20003;
pub const SUBCMD_TRANSLATE_MESSAGE_SUGGEST: i8 = 0; // l54.java:264-295, 515-546

// ---------------------------------------------------------------------------
// 2. Binary parameter builders (Little Endian via PacketBuf)
// ---------------------------------------------------------------------------

/// `cmd = 2061, sub_cmd = 0` (`pzk.java:96-117`, `wsb.java:276-296`): 5 bytes LE.
pub fn build_get_auto_delete_chat_params() -> Vec<u8> {
    let mut p = PacketBuf::with_capacity(5);
    p.write_u8(CLIENT_TYPE_IOS).write_i32(CLIENT_VERSION_IOS);
    p.into_vec()
}

/// `cmd = 620, sub_cmd = 0` (`kie.java:589-613`, `z7h.java:13-70`): 7 bytes LE.
pub fn build_get_mute_params() -> Vec<u8> {
    let mut p = PacketBuf::with_capacity(7);
    p.write_u8(CLIENT_TYPE_IOS)
        .write_i32(CLIENT_VERSION_IOS)
        .write_i16(160);
    p.into_vec()
}

/// `cmd = 623, sub_cmd = 2` (`jm.java:361-409`, `st7.java:184-237`, `v0t.java:101-109`).
pub fn build_set_mute_params(
    is_group: bool,
    target_id: i32,
    start_time_secs: i32,
    duration_secs: i32,
    tracking_json: &str,
    lang_code: u8,
    mute_exceptions: u8,
) -> Result<Vec<u8>, MobileError> {
    let mut p = PacketBuf::with_capacity(26 + tracking_json.len());
    p.write_u8(if is_group { 2 } else { 1 })
        .write_i32(target_id)
        .write_i32(start_time_secs)
        .write_i32(if duration_secs < 0 { -1 } else { duration_secs })
        .write_u8(CLIENT_TYPE_IOS)
        .write_i32(CLIENT_VERSION_IOS)
        .write_str_u16(tracking_json)?
        .write_u8(lang_code);
    let reminder_val: u8 = if (mute_exceptions & 4) != 0 { 2 } else { 1 };
    if is_group {
        let mention_val: u8 = match mute_exceptions & 3 {
            1 => 2,
            2 => 4,
            3 => 3,
            _ => 1,
        };
        p.write_u8(2)
            .write_u8(1)
            .write_u8(mention_val)
            .write_u8(2)
            .write_u8(reminder_val);
    } else {
        p.write_u8(1).write_u8(2).write_u8(reminder_val);
    }
    Ok(p.into_vec())
}

/// `cmd = 624, sub_cmd = 1` (`yv1.java:1053-1095`).
pub fn build_remove_mute_params(
    is_group: bool,
    target_id: i32,
    tracking_json: &str,
) -> Result<Vec<u8>, MobileError> {
    let mut p = PacketBuf::with_capacity(12 + tracking_json.len());
    p.write_u8(if is_group { 2 } else { 1 })
        .write_i32(target_id)
        .write_u8(CLIENT_TYPE_IOS)
        .write_i32(CLIENT_VERSION_IOS)
        .write_str_u16(tracking_json)?;
    Ok(p.into_vec())
}

/// `cmd = 1715, sub_cmd = 0` (`ymr.java:567-595`, `wmr.java:258-279`): empty params.
pub fn build_get_pin_conversations_params() -> Vec<u8> {
    Vec::new()
}

/// `cmd = 133, sub_cmd = 0` (`xd4.java:26-29`): empty params.
pub fn build_get_unread_mark_params() -> Vec<u8> {
    Vec::new()
}

/// `cmd = 2140, sub_cmd = 0` (`om4.java:203-227`, `ZolaChatTags.swift:7,15-52,159-178`).
pub fn build_get_labels_params(version: i32, loaded_ids: &[i32]) -> Result<Vec<u8>, MobileError> {
    let count = i32::try_from(loaded_ids.len())
        .map_err(|_| MobileError::InvalidArgument("Danh sách loaded_ids quá lớn".into()))?;
    let mut p = PacketBuf::with_capacity(19 + loaded_ids.len() * 4);
    p.write_u8(CLIENT_TYPE_IOS)
        .write_i32(CLIENT_VERSION_IOS)
        .write_bytes(&[0, 0, 0, 0, 1, 0])
        .write_i32(version)
        .write_i32(count);
    for &id in loaded_ids {
        p.write_i32(id);
    }
    Ok(p.into_vec())
}

/// `cmd = 2076, sub_cmd = 0` (`gd4.java:93`, `bv3.java:100-126`): 5 bytes LE.
pub fn build_get_block_sharing_conversations_params() -> Vec<u8> {
    let mut p = PacketBuf::with_capacity(5);
    p.write_u8(CLIENT_TYPE_IOS).write_i32(CLIENT_VERSION_IOS);
    p.into_vec()
}

/// `cmd = 1588, sub_cmd = 1` (`a1b.java:1262-1302`, `u0b.java:86-135`): 10 bytes LE.
pub fn build_get_suggested_conversations_params(flag: u8) -> Vec<u8> {
    let mut p = PacketBuf::with_capacity(10);
    p.write_u8(CLIENT_TYPE_IOS)
        .write_i32(CLIENT_VERSION_IOS)
        .write_i32(160)
        .write_u8(flag);
    p.into_vec()
}

/// `cmd = 2130, sub_cmd = 0` (`kqv.java:51-94`, `a84.java:31-95`).
/// Each bucket is `(t_type /* 1=user, 2=group */, ids)`.
pub fn build_get_last_seen_params(buckets: &[(u8, Vec<i32>)]) -> Result<Vec<u8>, MobileError> {
    let bucket_count = i32::try_from(buckets.len())
        .map_err(|_| MobileError::InvalidArgument("Số lượng nhóm truy vấn quá lớn".into()))?;
    let mut p = PacketBuf::with_capacity(32);
    p.write_u8(CLIENT_TYPE_IOS)
        .write_i32(CLIENT_VERSION_IOS)
        .write_str_i32("")?
        .write_u8(0)
        .write_u8(0)
        .write_i32(bucket_count);
    for (t_type, ids) in buckets {
        let id_count = i32::try_from(ids.len())
            .map_err(|_| MobileError::InvalidArgument("Danh sách ID quá lớn".into()))?;
        p.write_u8(*t_type).write_i32(id_count);
        for &id in ids {
            p.write_i32(id);
        }
    }
    Ok(p.into_vec())
}

/// `cmd = 2007, sub_cmd = 0` (`b0.java:50-55`, `td1.java:27-39`): 19 bytes LE.
pub fn build_get_translate_setting_params(version: i64) -> Result<Vec<u8>, MobileError> {
    let mut p = PacketBuf::with_capacity(19);
    p.write_u8(CLIENT_TYPE_IOS)
        .write_i32(CLIENT_VERSION_IOS)
        .write_str_i32("")?
        .write_u8(0)
        .write_u8(0)
        .write_i64(version);
    Ok(p.into_vec())
}

/// `cmd = 3875, sub_cmd = 0` (`eg8.java:149-167`, `b620.java:31-37`): 8 bytes LE.
pub fn build_get_emoji_status_config_params(vi: u8) -> Vec<u8> {
    let mut p = PacketBuf::with_capacity(8);
    p.write_u8(CLIENT_TYPE_IOS)
        .write_i32(CLIENT_VERSION_IOS)
        .write_u8(vi)
        .write_i16(0);
    p.into_vec()
}

/// `cmd = 3878, sub_cmd = 1` (`sf8.java:119-137`, `rdb.java:4-15`, `rf8.java:39-100`): 29 bytes LE.
pub fn build_get_friends_emoji_status_params(
    version: i64,
    max_id: i64,
    page: u8,
    from_uid: i32,
) -> Vec<u8> {
    let mut p = PacketBuf::with_capacity(29);
    p.write_u8(CLIENT_TYPE_IOS)
        .write_i32(CLIENT_VERSION_IOS)
        .write_u8(0)
        .write_i16(0)
        .write_i64(version)
        .write_i64(max_id)
        .write_u8(page)
        .write_i32(from_uid);
    p.into_vec()
}

/// `cmd = 131, sub_cmd = 0` (`gjf.java:33-35`, `hjf.java:36-38`, `ex3.java:56-79`).
pub fn build_unread_mark_params(
    is_add: bool,
    convs_group: &[(i64, i64)],
    convs_user: &[(i64, i64)],
) -> Result<Vec<u8>, MobileError> {
    let group_entries: Vec<Value> = convs_group
        .iter()
        .map(|&(id, ts)| json!({ "id": id, "ts": ts }))
        .collect();
    let user_entries: Vec<Value> = convs_user
        .iter()
        .map(|&(id, ts)| json!({ "id": id, "ts": ts }))
        .collect();
    let json_str = json!({
        "convsGroup": group_entries,
        "convsUser": user_entries,
    })
    .to_string();

    let mut p = PacketBuf::with_capacity(11 + json_str.len());
    p.write_i16(1)
        .write_i32(CLIENT_VERSION_IOS)
        .write_u8(u8::from(is_add))
        .write_str_i32(&json_str)?;
    Ok(p.into_vec())
}

/// `cmd = 118, sub_cmd = 3` (1-1) or `cmd = 205, sub_cmd = 3` (group) (`kqv.java:27-43`, `iqv.java:15-55`).
pub fn build_delete_chat_body(
    is_group: bool,
    tid: i64,
    sender_id: i64,
    cmi: &Value,
    gmi: &Value,
    wire_mt: i32,
) -> Vec<u8> {
    json!({
        "cmi": cmi,
        "il": 1,
        "data": [{
            "t": if is_group { 2 } else { 1 },
            "ti": tid,
            "si": sender_id,
            "di": tid,
            "cmi": cmi,
            "gmi": gmi,
            "mt": wire_mt,
        }]
    })
    .to_string()
    .into_bytes()
}

/// `cmd = 625, sub_cmd = 1` (`kn2.java:208-231`): 5 bytes LE.
/// Note: `kn2.java:216-217` literally writes `CLIENT_VERSION_IOS` (i32) followed by `1_u8`.
pub fn build_reset_hidden_convers_pin_params() -> Vec<u8> {
    let mut p = PacketBuf::with_capacity(5);
    p.write_i32(CLIENT_VERSION_IOS).write_u8(1);
    p.into_vec()
}

fn encode_hidden_pin_hash(pin: &str) -> Result<String, MobileError> {
    if pin.len() == 4 && pin.bytes().all(|b| b.is_ascii_digit()) {
        Ok(crate::zalo::crypto::md5_hex(pin))
    } else if pin.len() == 32 && pin.bytes().all(|b| b.is_ascii_hexdigit()) {
        Ok(pin.to_ascii_lowercase())
    } else {
        Err(MobileError::InvalidArgument(
            "pin phai gom dung 4 chu so".into(),
        ))
    }
}

/// `cmd = 626, sub_cmd = 2` (`ckc.java:45-99`) when hiding a conversation (`hidden == true`).
pub fn build_hide_conversation_params(
    tid: i32,
    is_group: bool,
    pin: &str,
) -> Result<Vec<u8>, MobileError> {
    let pin_wire = if pin.is_empty() {
        String::new()
    } else {
        encode_hidden_pin_hash(pin)?
    };
    let mut p = PacketBuf::with_capacity(23 + pin_wire.len());
    p.write_i32(CLIENT_VERSION_IOS)
        .write_u8(1)
        .write_u8(0)
        .write_i32(tid)
        .write_u8(if is_group { 2 } else { 1 })
        .write_str_u16(&pin_wire)?
        .write_u8(2)
        .write_u8(0)
        .write_i32(0)
        .write_i32(0);
    Ok(p.into_vec())
}

/// `cmd = 627, sub_cmd = 2` (`vwb.java:119-158`) when unhiding a conversation (`hidden == false`).
pub fn build_unhide_conversation_params(tid: i32, is_group: bool) -> Vec<u8> {
    let mut p = PacketBuf::with_capacity(11);
    p.write_i32(CLIENT_VERSION_IOS)
        .write_u8(1)
        .write_i32(tid)
        .write_u8(if is_group { 2 } else { 1 })
        .write_u8(0);
    p.into_vec()
}

/// `cmd = 626, sub_cmd = 2` (`ckc.java:45-99`, `nkc.java:88-98`) for updating hidden PIN.
pub fn build_update_hidden_convers_pin_params(pin: &str) -> Result<Vec<u8>, MobileError> {
    if pin.len() != 4 || !pin.bytes().all(|b| b.is_ascii_digit()) {
        return Err(MobileError::InvalidArgument(
            "pin phai gom dung 4 chu so".into(),
        ));
    }
    let pin_hash = crate::zalo::crypto::md5_hex(pin);
    let mut p = PacketBuf::with_capacity(23 + pin_hash.len());
    p.write_i32(CLIENT_VERSION_IOS)
        .write_u8(1)
        .write_u8(0)
        .write_i32(0)
        .write_u8(0)
        .write_str_u16(&pin_hash)?
        .write_u8(3)
        .write_u8(0)
        .write_i32(0)
        .write_i32(-1);
    Ok(p.into_vec())
}

/// `cmd = 1718, sub_cmd = 1` (`f6j.java:40-75`): 14 bytes LE.
pub fn build_set_pinned_conversation_params(pinned: bool, is_group: bool, tid: i64) -> Vec<u8> {
    let mut p = PacketBuf::with_capacity(14);
    p.write_u8(if pinned { 1 } else { 2 })
        .write_u8(if is_group { 2 } else { 1 })
        .write_i64(tid)
        .write_i32(0);
    p.into_vec()
}

/// `cmd = 2060, sub_cmd = 0` (`l43.java:32-69`): 24 bytes LE (8 byte LE cuối là `ttl_ms` theo APK `g8n.java:124`, `y8m.java:225`, `l43.java:51`).
pub fn build_update_auto_delete_chat_params(is_group: bool, tid: i32, ttl_ms: i64) -> Vec<u8> {
    let mut p = PacketBuf::with_capacity(24);
    p.write_u8(CLIENT_TYPE_IOS)
        .write_i32(CLIENT_VERSION_IOS)
        .write_i16(0)
        .write_i32(1)
        .write_u8(if is_group { 2 } else { 1 })
        .write_i32(tid)
        .write_i64(ttl_ms);
    p.into_vec()
}

/// `cmd = 2071, sub_cmd = 0` (`gd4.java:164-183`): 13 bytes LE.
pub fn build_update_block_sharing_conversation_params(
    is_group: bool,
    tid: i32,
    enabled: bool,
) -> Vec<u8> {
    let mut p = PacketBuf::with_capacity(13);
    p.write_u8(CLIENT_TYPE_IOS)
        .write_i32(CLIENT_VERSION_IOS)
        .write_i16(0)
        .write_u8(if is_group { 2 } else { 1 })
        .write_i32(tid)
        .write_u8(u8::from(enabled));
    p.into_vec()
}

/// `cmd = 2141, sub_cmd = 0` (`ii1.java:345-389`, `ZolaChatTags.swift:8,55-71`).
pub fn build_update_label_params(
    tid: i32,
    is_group: bool,
    adds: &[i32],
    removes: &[i32],
) -> Result<Vec<u8>, MobileError> {
    let add_count = i32::try_from(adds.len())
        .map_err(|_| MobileError::InvalidArgument("Danh sách add_ids quá lớn".into()))?;
    let remove_count = i32::try_from(removes.len())
        .map_err(|_| MobileError::InvalidArgument("Danh sách remove_ids quá lớn".into()))?;
    let mut p = PacketBuf::with_capacity(24 + (adds.len() + removes.len()) * 4);
    p.write_u8(CLIENT_TYPE_IOS)
        .write_i32(CLIENT_VERSION_IOS)
        .write_bytes(&[0, 0, 0, 0, 1, 0])
        .write_i32(tid)
        .write_u8(if is_group { 1 } else { 0 })
        .write_i32(add_count);
    for &id in adds {
        p.write_i32(id);
    }
    p.write_i32(remove_count);
    for &id in removes {
        p.write_i32(id);
    }
    Ok(p.into_vec())
}

/// `cmd = 2170, sub_cmd = 0` (`y8.java:262-276`, `ZolaChatTags.swift:9,74-86`).
pub fn build_add_conversation_label_params(
    text: &str,
    color: i64,
    emoji: &str,
    offset: i64,
) -> Result<Vec<u8>, MobileError> {
    let label_json = json!({
        "text": text,
        "color": color,
        "emoji": emoji,
        "offset": offset,
    })
    .to_string();
    let mut p = PacketBuf::with_capacity(19 + label_json.len());
    p.write_u8(CLIENT_TYPE_IOS)
        .write_i32(CLIENT_VERSION_IOS)
        .write_str_i32("")?
        .write_u8(0)
        .write_u8(0)
        .write_i32(1)
        .write_str_i32(&label_json)?;
    Ok(p.into_vec())
}

/// `cmd = 2172, sub_cmd = 0` (`im4.java:71-79`, `ZolaChatTags.swift:11,112-117`).
pub fn build_delete_conversation_label_params(ids: &[i32]) -> Result<Vec<u8>, MobileError> {
    let count = i32::try_from(ids.len())
        .map_err(|_| MobileError::InvalidArgument("Danh sách label_ids quá lớn".into()))?;
    let mut p = PacketBuf::with_capacity(15 + ids.len() * 4);
    p.write_u8(CLIENT_TYPE_IOS)
        .write_i32(CLIENT_VERSION_IOS)
        .write_str_i32("")?
        .write_u8(0)
        .write_u8(0)
        .write_i32(count);
    for &id in ids {
        p.write_i32(id);
    }
    Ok(p.into_vec())
}

/// `cmd = 2171, sub_cmd = 0` (`im4.java:101-128`, `ZolaChatTags.swift:10,89-109`).
pub fn build_update_conversation_label_item_params(
    tag_id: i32,
    label_json: &str,
) -> Result<Vec<u8>, MobileError> {
    let mut p = PacketBuf::with_capacity(19 + label_json.len());
    p.write_u8(CLIENT_TYPE_IOS)
        .write_i32(CLIENT_VERSION_IOS)
        .write_str_i32("")?
        .write_u8(0)
        .write_u8(0)
        .write_i32(tag_id)
        .write_str_i32(label_json)?;
    Ok(p.into_vec())
}

/// `cmd = 135, sub_cmd = 1` (`ex3.java:81-113`).
pub fn build_mark_sub_tab_seen_params(items: &[Value]) -> Result<Vec<u8>, MobileError> {
    let json_str = json!({ "seens": items }).to_string();
    let mut p = PacketBuf::with_capacity(10 + json_str.len());
    p.write_i16(1)
        .write_i32(CLIENT_VERSION_IOS)
        .write_str_i32(&json_str)?;
    Ok(p.into_vec())
}

/// `cmd = 2006, sub_cmd = 0` (`v1.java:486-504`).
pub fn build_update_translate_setting_params(
    tid: i32,
    is_group: bool,
    incoming: bool,
    send: bool,
    src: &str,
    des: &str,
) -> Result<Vec<u8>, MobileError> {
    let json_str = json!({
        "incoming": incoming,
        "send": send,
        "src": src,
        "des": des,
    })
    .to_string();
    let mut p = PacketBuf::with_capacity(20 + json_str.len());
    p.write_u8(CLIENT_TYPE_IOS)
        .write_i32(CLIENT_VERSION_IOS)
        .write_str_i32("")?
        .write_u8(0)
        .write_u8(0)
        .write_i32(tid)
        .write_u8(if is_group { 1 } else { 0 })
        .write_str_i32(&json_str)?;
    Ok(p.into_vec())
}

/// Message item for `cmd = 20005, sub_cmd = 0` (`ex3.java:21-54`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TranslateMsgItem {
    pub gmi: i64,
    pub cmi: i64,
    pub meta: String,
    pub text: String,
}

/// `cmd = 20005, sub_cmd = 0` (`ex3.java:21-54`).
pub fn build_translate_message_params(
    req_id: i64,
    thread_type: u8,
    tid: i32,
    src: &str,
    des: &str,
    msgs: &[TranslateMsgItem],
) -> Result<Vec<u8>, MobileError> {
    let msg_count = i16::try_from(msgs.len())
        .map_err(|_| MobileError::InvalidArgument("Số lượng tin nhắn cần dịch quá lớn".into()))?;
    let mut p = PacketBuf::with_capacity(48);
    p.write_u8(CLIENT_TYPE_IOS)
        .write_i32(CLIENT_VERSION_IOS)
        .write_str_i32("")?
        .write_u8(0)
        .write_u8(0)
        .write_i64(req_id)
        .write_u8(thread_type)
        .write_i32(tid)
        .write_str_i32(src)?
        .write_str_i32(des)?
        .write_i16(msg_count);
    for item in msgs {
        p.write_i64(item.gmi)
            .write_i64(item.cmi)
            .write_str_i32(&item.meta)?
            .write_str_i32(&item.text)?;
    }
    Ok(p.into_vec())
}

/// `cmd = 363, sub_cmd = 0` (`lza.java:753-771`, `g1v.java:4010-4048`).
pub fn build_clear_unread_friend_requests_params(uids: &[i32]) -> Result<Vec<u8>, MobileError> {
    let count = i32::try_from(uids.len())
        .map_err(|_| MobileError::InvalidArgument("Danh sách UID quá lớn".into()))?;
    let mut p = PacketBuf::with_capacity(11 + uids.len() * 4);
    p.write_u8(CLIENT_TYPE_IOS)
        .write_i32(CLIENT_VERSION_IOS)
        .write_i32(count);
    for &uid in uids {
        p.write_i32(uid);
    }
    p.write_i16(0);
    Ok(p.into_vec())
}

/// `cmd = 2072, sub_cmd = 1` (`h5.java:548-589`, `dc.java:164-228`): list inbox labels (`READ_LATER_LABEL_ID`).
pub fn build_get_inbox_labels_params() -> Result<Vec<u8>, MobileError> {
    let mut p = PacketBuf::with_capacity(19);
    p.write_u8(CLIENT_TYPE_IOS)
        .write_i32(CLIENT_VERSION_IOS)
        .write_str_i32("")?
        .write_u8(0)
        .write_u8(0)
        .write_i64(0);
    Ok(p.into_vec())
}

/// `cmd = 2073, sub_cmd = 1` (`eb6.java:198-243`, `um1.java:127-185`, `xa6.java:9-19`): pull conversations in label.
pub fn build_get_archived_chat_list_params(
    label_id: i32,
    cursor: &str,
    version: i64,
) -> Result<Vec<u8>, MobileError> {
    let mut p = PacketBuf::with_capacity(27 + cursor.len());
    p.write_u8(CLIENT_TYPE_IOS)
        .write_i32(CLIENT_VERSION_IOS)
        .write_str_i32("")?
        .write_u8(0)
        .write_u8(0)
        .write_i32(label_id)
        .write_str_i32(cursor)?
        .write_i64(version);
    Ok(p.into_vec())
}

/// `cmd = 2074, sub_cmd = 0` (`eb6.java:484-542`, `db6.java:74-139`) or
/// `cmd = 2075, sub_cmd = 0` (`eb6.java:245-304`, `db6.java:140-176`): archive/unarchive conversations.
pub fn build_update_archived_chat_list_params(
    label_id: i32,
    convs: &[(bool, i32)],
) -> Result<Vec<u8>, MobileError> {
    if convs.is_empty() {
        return Err(MobileError::InvalidArgument(
            "Danh sách hội thoại rỗng".into(),
        ));
    }
    let count = i32::try_from(convs.len())
        .map_err(|_| MobileError::InvalidArgument("Danh sách hội thoại quá lớn".into()))?;
    let mut p = PacketBuf::with_capacity(19 + convs.len() * 5);
    p.write_u8(CLIENT_TYPE_IOS)
        .write_i32(CLIENT_VERSION_IOS)
        .write_str_i32("")?
        .write_u8(0)
        .write_u8(0)
        .write_i32(label_id)
        .write_i32(count);
    for &(is_group, conv_id) in convs {
        p.write_u8(u8::from(is_group)).write_i32(conv_id);
    }
    Ok(p.into_vec())
}

/// `cmd = 20003, sub_cmd = 0` (`l54.java:264-295, 515-546`): translate message suggest.
#[allow(clippy::too_many_arguments)]
pub fn build_translate_message_suggest_params(
    session_id: i64,
    ts: i64,
    mobile_thread_type: u8,
    tid: i32,
    src: &str,
    des: &str,
    meta_json: &str,
    text: &str,
) -> Result<Vec<u8>, MobileError> {
    if text.trim().is_empty() || text.chars().count() >= 3000 {
        return Err(MobileError::InvalidArgument(
            "Nội dung cần dịch phải có từ 1 đến 2999 ký tự".into(),
        ));
    }
    let mut p = PacketBuf::with_capacity(
        48 + src.len() + des.len() + meta_json.len() + text.len(),
    );
    p.write_u8(CLIENT_TYPE_IOS)
        .write_i32(CLIENT_VERSION_IOS)
        .write_str_i32("")?
        .write_u8(0)
        .write_u8(0)
        .write_i64(session_id)
        .write_i64(ts)
        .write_u8(mobile_thread_type)
        .write_i32(tid)
        .write_str_i32(src)?
        .write_str_i32(des)?
        .write_str_i32(meta_json)?
        .write_str_i32(text)?;
    Ok(p.into_vec())
}

// ---------------------------------------------------------------------------
// 3. Local mobile recent search persistence (`h07.java:5154,10495,16330,18487`)
// ---------------------------------------------------------------------------

fn sanitize_uid_filename(uid: &str) -> String {
    let clean: String = uid
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-')
        .collect();
    if clean.is_empty() {
        "default".to_owned()
    } else {
        clean
    }
}

pub fn recent_search_path(data_dir: &Path, uid: &str) -> PathBuf {
    let safe = sanitize_uid_filename(uid);
    data_dir.join(format!("mobile_recent_search_{safe}.json"))
}

pub fn read_recent_search_file(path: &Path) -> Result<Value, MobileError> {
    match fs::read(path) {
        Ok(bytes) => {
            let mut val: Value = serde_json::from_slice(&bytes)
                .map_err(|e| MobileError::Storage(format!("Lỗi đọc JSON lịch sử tìm kiếm: {e}")))?;
            if let Some(obj) = val.as_object_mut() {
                obj.entry("items".to_owned()).or_insert_with(|| json!([]));
                obj.entry("version".to_owned()).or_insert_with(|| json!(0));
            }
            Ok(val)
        }
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(json!({
            "items": [],
            "version": 0,
        })),
        Err(e) => Err(MobileError::Storage(format!(
            "Không đọc được tệp lịch sử tìm kiếm: {e}"
        ))),
    }
}

pub fn update_recent_search_file(
    path: &Path,
    items: Option<Vec<Value>>,
    keywords: Option<Vec<String>>,
    explicit_version: Option<i64>,
    clear: bool,
) -> Result<Value, MobileError> {
    let current = read_recent_search_file(path)?;
    let cur_obj = current.as_object().cloned().unwrap_or_default();
    let cur_version = cur_obj
        .get("version")
        .and_then(Value::as_i64)
        .unwrap_or(0);
    let next_version = explicit_version.unwrap_or_else(|| cur_version.saturating_add(1));

    let next_items = if clear {
        Vec::new()
    } else if let Some(list) = items {
        list
    } else {
        cur_obj
            .get("items")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default()
    };

    let next_keywords = if clear {
        Vec::new()
    } else if let Some(kws) = keywords {
        kws
    } else {
        cur_obj
            .get("list_keyword")
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .filter_map(|v| v.as_str().map(str::to_owned))
                    .collect()
            })
            .unwrap_or_default()
    };

    let mut out = Map::new();
    out.insert("items".to_owned(), Value::Array(next_items));
    out.insert("version".to_owned(), json!(next_version));
    if !next_keywords.is_empty() || clear {
        out.insert("list_keyword".to_owned(), json!(next_keywords));
    }
    let val = Value::Object(out);

    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| {
            MobileError::Storage(format!("Không tạo được thư mục dữ liệu: {e}"))
        })?;
    }
    let bytes = serde_json::to_vec_pretty(&val)
        .map_err(|e| MobileError::Storage(format!("Lỗi tuần tự hoá lịch sử tìm kiếm: {e}")))?;
    write_private_atomic(path, &bytes)
        .map_err(|e| MobileError::Storage(format!("Không ghi được tệp lịch sử tìm kiếm: {e}")))?;
    Ok(val)
}

// ---------------------------------------------------------------------------
// 4. HTTP helpers (Google Translate v2 with caller key & ZCloud viewer key)
// ---------------------------------------------------------------------------

/// Calls Google Translation v2 (`d17.GOOGLE_TRANSLATION`, `g1v.java:5447-5453`) across ordered host candidates
/// using an explicit caller-supplied `api_key`, retrying only on pre-send connection failures.
pub async fn http_post_google_translate_hosts(
    client: &reqwest::Client,
    base_urls: &[String],
    api_key: &str,
    text: &str,
    src: Option<&str>,
    des: &str,
) -> Result<Value, MobileError> {
    if base_urls.is_empty() {
        return Err(MobileError::InvalidArgument(
            "Không có google_translation host hợp lệ".into(),
        ));
    }
    let mut payload = json!({
        "q": text,
        "target": des,
        "format": "text",
    });
    if let Some(source) = src.map(str::trim).filter(|s| !s.is_empty()) {
        payload["source"] = json!(source);
    }

    let mut last_err: Option<MobileError> = None;
    for base_url in base_urls {
        let base = base_url.trim().trim_end_matches('/');
        if base.is_empty() || is_forbidden_web_host(base) {
            return Err(MobileError::InvalidArgument(format!(
                "Host không hợp lệ hoặc bị chặn: {base_url}"
            )));
        }
        let endpoint = format!("{base}/language/translate/v2");
        let parsed = reqwest::Url::parse_with_params(&endpoint, &[("key", api_key)])
            .map_err(|e| MobileError::InvalidArgument(format!("URL không hợp lệ: {e}")))?;

        let resp = match client
            .post(parsed)
            .header("Accept", "application/json")
            .header("User-Agent", UA_UX_HTTP)
            .json(&payload)
            .send()
            .await
        {
            Ok(resp) => resp,
            Err(e) => {
                let pre_send_connect = e.is_connect();
                let is_timeout = e.is_timeout();
                let clean = e.without_url();
                let err = if is_timeout {
                    MobileError::Timeout(format!(
                        "HTTP POST timeout on /language/translate/v2: {clean}"
                    ))
                } else {
                    MobileError::Transport(format!(
                        "HTTP POST failed on /language/translate/v2: {clean}"
                    ))
                };
                if pre_send_connect {
                    last_err = Some(err);
                    continue;
                }
                return Err(err);
            }
        };
        let status = resp.status();
        let bytes = resp.bytes().await.map_err(|e| {
            let is_timeout = e.is_timeout();
            let clean = e.without_url();
            if is_timeout {
                MobileError::Timeout(format!(
                    "HTTP POST body timeout on /language/translate/v2: {clean}"
                ))
            } else {
                MobileError::Transport(format!(
                    "HTTP POST body read failed on /language/translate/v2: {clean}"
                ))
            }
        })?;
        if status.as_u16() >= 400 {
            return Err(MobileError::Transport(format!(
                "HTTP POST {status} on /language/translate/v2"
            )));
        }
        return serde_json::from_slice(&bytes)
            .map_err(|e| MobileError::Transport(format!("Phản hồi JSON không hợp lệ: {e}")));
    }

    Err(last_err.unwrap_or_else(|| {
        MobileError::Transport("HTTP POST failed on /language/translate/v2".into())
    }))
}

/// Calls Google Translation v2 (`d17.GOOGLE_TRANSLATION`, `g1v.java:5447-5453`) using an explicit caller-supplied `api_key`.
pub async fn http_post_google_translate(
    client: &reqwest::Client,
    base_url: &str,
    api_key: &str,
    text: &str,
    src: Option<&str>,
    des: &str,
) -> Result<Value, MobileError> {
    http_post_google_translate_hosts(client, &[base_url.to_owned()], api_key, text, src, des).await
}

/// Extracts `viewer_key` from ZCloud `/cloudmedia/keys/v1/authenticate` JSON response (`k4v.java:59-65`).
pub fn extract_viewer_key(val: &Value) -> Option<String> {
    let pick = |obj: &Map<String, Value>| -> Option<String> {
        ["viewer_key", "viewerKey", "key", "cloud_viewer_key", "cloudViewerKey"]
            .iter()
            .find_map(|k| {
                obj.get(*k).and_then(|v| match v {
                    Value::String(s) => {
                        let t = s.trim();
                        (!t.is_empty()).then(|| t.to_owned())
                    }
                    Value::Number(n) => Some(n.to_string()),
                    _ => None,
                })
            })
    };
    let obj = val.as_object()?;
    pick(obj).or_else(|| {
        obj.get("data")
            .and_then(Value::as_object)
            .and_then(pick)
    })
}

fn parse_nonneg_ttl_scalar(val: &Value) -> Option<i64> {
    if let Some(n) = val.as_i64() {
        return if n >= 0 { Some(n) } else { None };
    }
    if let Some(u) = val.as_u64() {
        return i64::try_from(u).ok();
    }
    if let Some(s) = val.as_str()
        && let Ok(n) = s.trim().parse::<i64>()
    {
        return if n >= 0 { Some(n) } else { None };
    }
    None
}

fn extract_ttl_entry_ms(val: &Value) -> Option<i64> {
    if let Some(ttl) = parse_nonneg_ttl_scalar(val) {
        return Some(ttl);
    }
    val.get("ttl")
        .or_else(|| val.get("duration"))
        .and_then(parse_nonneg_ttl_scalar)
}

fn extract_ttl_entry_ts(val: &Value) -> Option<f64> {
    let raw = ["ts", "updatedAt", "updateTime"]
        .iter()
        .find_map(|&k| val.get(k))
        .and_then(|v| {
            v.as_f64()
                .or_else(|| v.as_i64().map(|n| n as f64))
                .or_else(|| v.as_str().and_then(|s| s.trim().parse::<f64>().ok()))
        })
        .filter(|n| n.is_finite() && *n > 0.0)?;
    Some(if raw > 1e12 { raw / 1000.0 } else { raw })
}

fn strip_conv_prefix(raw: &str, is_group: bool) -> &str {
    let trimmed = raw.trim();
    let bare = trimmed.strip_suffix("_0").unwrap_or(trimmed).trim();
    let bare = if is_group {
        bare.strip_prefix("group_").unwrap_or(bare).trim()
    } else {
        bare
    };
    let rest = if is_group {
        bare.strip_prefix('g').or_else(|| bare.strip_prefix('G'))
    } else {
        bare.strip_prefix('u').or_else(|| bare.strip_prefix('U'))
    };
    match rest {
        Some(digits) if !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()) => {
            digits
        }
        _ => bare,
    }
}

fn remap_auto_delete_container(
    obj: &mut Map<String, Value>,
    id_map: &IdMapStore,
    sync_entries: &mut Vec<(&'static str, String, i64, Option<f64>)>,
) -> bool {
    let mut has_container = false;
    for (bucket_key, kind_str, id_kind) in [
        ("oneone", "user", IdKind::User),
        ("group", "group", IdKind::Group),
    ] {
        if let Some(Value::Object(bucket)) = obj.get_mut(bucket_key) {
            has_container = true;
            let is_group = matches!(id_kind, IdKind::Group);
            let taken = std::mem::take(bucket);
            let mut remapped = Map::with_capacity(taken.len());
            for (raw_key, val) in taken {
                let bare = strip_conv_prefix(&raw_key, is_group);
                let canon = id_map.canonical_id(id_kind, bare);
                if let Some(ttl_ms) = extract_ttl_entry_ms(&val) {
                    sync_entries.push((
                        kind_str,
                        canon.clone(),
                        ttl_ms,
                        extract_ttl_entry_ts(&val),
                    ));
                }
                remapped.insert(canon, val);
            }
            *bucket = remapped;
        }
    }

    if let Some(Value::Array(items)) = obj.get_mut("convers") {
        has_container = true;
        for item in items.iter_mut() {
            let remapped_entry = {
                let Some(item_obj) = item.as_object_mut() else {
                    continue;
                };
                let raw_id = ["destId", "thread_id", "id"].iter().find_map(|&k| {
                    item_obj.get(k).and_then(|v| {
                        v.as_str()
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                            .map(ToOwned::to_owned)
                            .or_else(|| v.as_i64().map(|n| n.to_string()))
                            .or_else(|| v.as_u64().map(|n| n.to_string()))
                    })
                });
                let Some(raw_id) = raw_id else {
                    continue;
                };
                let is_group = item_obj.get("isGroup").is_some_and(|v| {
                    v.as_bool() == Some(true)
                        || v.as_i64() == Some(1)
                        || v.as_str()
                            .is_some_and(|s| s.trim() == "1" || s.trim().eq_ignore_ascii_case("true"))
                }) || item_obj.get("destType").is_some_and(|v| {
                    v.as_i64() == Some(2) || v.as_str().is_some_and(|s| s.trim() == "2")
                }) || item_obj.get("type").is_some_and(|v| {
                    v.as_i64() == Some(1)
                        || v.as_str().is_some_and(|s| {
                            s.trim().eq_ignore_ascii_case("group") || s.trim() == "1"
                        })
                }) || raw_id.starts_with('g')
                    || raw_id.starts_with('G');
                let (kind_str, id_kind): (&'static str, IdKind) = if is_group {
                    ("group", IdKind::Group)
                } else {
                    ("user", IdKind::User)
                };
                let bare = strip_conv_prefix(&raw_id, is_group);
                let canon = id_map.canonical_id(id_kind, bare);
                for id_key in ["destId", "thread_id", "id"] {
                    if item_obj.contains_key(id_key) {
                        item_obj.insert(id_key.to_owned(), json!(canon));
                    }
                }
                (kind_str, canon)
            };
            if let Some(ttl_ms) = extract_ttl_entry_ms(item) {
                let ts = extract_ttl_entry_ts(item);
                sync_entries.push((remapped_entry.0, remapped_entry.1, ttl_ms, ts));
            }
        }
    } else if obj.contains_key("oneone") || obj.contains_key("group") {
        let mut convers = Vec::new();
        for (bucket_key, is_group_num) in [("oneone", 0_u64), ("group", 1_u64)] {
            if let Some(Value::Object(bucket)) = obj.get(bucket_key) {
                for (canon_id, val) in bucket {
                    let ttl_ms = extract_ttl_entry_ms(val).unwrap_or(0_i64).max(0_i64) as u64;
                    convers.push(json!({
                        "destId": canon_id,
                        "isGroup": is_group_num,
                        "ttl": ttl_ms,
                    }));
                }
            }
        }
        obj.insert("convers".to_owned(), Value::Array(convers));
    }
    has_container
}

pub fn normalize_auto_delete_chat_response(
    mut resp: Value,
    id_map: &IdMapStore,
) -> (Value, bool, Vec<(&'static str, String, i64, Option<f64>)>) {
    if let Some(ec) = resp
        .get("error_code")
        .and_then(|v| v.as_i64().or_else(|| v.as_str().and_then(|s| s.trim().parse::<i64>().ok())))
        && ec != 0_i64
    {
        return (resp, false, Vec::new());
    }
    let mut sync_entries: Vec<(&'static str, String, i64, Option<f64>)> = Vec::new();
    let mut has_container = false;
    if let Some(obj) = resp.as_object_mut() {
        let top_has = remap_auto_delete_container(obj, id_map, &mut sync_entries);
        let data_has = if let Some(Value::Object(data_obj)) = obj.get_mut("data") {
            remap_auto_delete_container(data_obj, id_map, &mut sync_entries)
        } else {
            false
        };
        has_container = top_has || data_has;
    }
    (resp, has_container, sync_entries)
}

// ---------------------------------------------------------------------------
// 5. Unit tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };

    use axum::{Json, Router, http::StatusCode, routing::post};
    use tokio::{
        io::{AsyncReadExt as _, AsyncWriteExt as _},
        net::TcpListener,
    };

    use super::*;
    use crate::test_support::Fixture;

    #[test]
    fn binary_builders_exact_byte_layouts() {
        // 1. 2061/0 get_auto_delete_chat (5B)
        let b1 = build_get_auto_delete_chat_params();
        assert_eq!(b1.len(), 5);
        assert_eq!(b1[0], CLIENT_TYPE_IOS);
        assert_eq!(&b1[1..5], &CLIENT_VERSION_IOS.to_le_bytes());

        // 3. 620/0 get_mute (7B)
        let b3 = build_get_mute_params();
        assert_eq!(b3.len(), 7);
        assert_eq!(b3[0], CLIENT_TYPE_IOS);
        assert_eq!(&b3[1..5], &CLIENT_VERSION_IOS.to_le_bytes());
        assert_eq!(&b3[5..7], &160_i16.to_le_bytes());

        // 4 & 5. 1715/0 and 133/0 empty
        assert!(build_get_pin_conversations_params().is_empty());
        assert!(build_get_unread_mark_params().is_empty());

        // 6. 2140/0 get_labels
        let b6 = build_get_labels_params(7, &[10, 20]).unwrap();
        assert_eq!(b6.len(), 19 + 8);
        assert_eq!(b6[0], CLIENT_TYPE_IOS);
        assert_eq!(&b6[1..5], &CLIENT_VERSION_IOS.to_le_bytes());
        assert_eq!(&b6[5..11], &[0, 0, 0, 0, 1, 0]);
        assert_eq!(&b6[11..15], &7_i32.to_le_bytes());
        assert_eq!(&b6[15..19], &2_i32.to_le_bytes());
        assert_eq!(&b6[19..23], &10_i32.to_le_bytes());
        assert_eq!(&b6[23..27], &20_i32.to_le_bytes());

        // 7. 2076/0 get_block_sharing_conversations (5B)
        let b7 = build_get_block_sharing_conversations_params();
        assert_eq!(b7, b1);

        // 9. 1588/1 get_suggested_conversations (10B)
        let b9 = build_get_suggested_conversations_params(1);
        assert_eq!(b9.len(), 10);
        assert_eq!(b9[0], CLIENT_TYPE_IOS);
        assert_eq!(&b9[1..5], &CLIENT_VERSION_IOS.to_le_bytes());
        assert_eq!(&b9[5..9], &160_i32.to_le_bytes());
        assert_eq!(b9[9], 1);

        // 10. 2130/0 get_last_seen
        let b10 = build_get_last_seen_params(&[(1, vec![101, 102]), (2, vec![900])]).unwrap();
        assert_eq!(b10[0], CLIENT_TYPE_IOS);
        assert_eq!(&b10[1..5], &CLIENT_VERSION_IOS.to_le_bytes());
        assert_eq!(&b10[5..9], &0_i32.to_le_bytes());
        assert_eq!(&b10[9..11], &[0, 0]);
        assert_eq!(&b10[11..15], &2_i32.to_le_bytes());
        assert_eq!(b10[15], 1);
        assert_eq!(&b10[16..20], &2_i32.to_le_bytes());
        assert_eq!(&b10[20..24], &101_i32.to_le_bytes());
        assert_eq!(&b10[24..28], &102_i32.to_le_bytes());
        assert_eq!(b10[28], 2);
        assert_eq!(&b10[29..33], &1_i32.to_le_bytes());
        assert_eq!(&b10[33..37], &900_i32.to_le_bytes());

        // 12. 2007/0 get_translate_setting (19B)
        let b12 = build_get_translate_setting_params(42).unwrap();
        assert_eq!(b12.len(), 19);
        assert_eq!(&b12[5..9], &0_i32.to_le_bytes());
        assert_eq!(&b12[9..11], &[0, 0]);
        assert_eq!(&b12[11..19], &42_i64.to_le_bytes());

        // 13. 3875/0 get_emoji_status_config (8B)
        let b13 = build_get_emoji_status_config_params(0);
        assert_eq!(b13.len(), 8);
        assert_eq!(&b13[5..8], &[0, 0, 0]);

        // 14. 3878/1 get_friends_emoji_status (29B)
        let b14 = build_get_friends_emoji_status_params(11, 22, 2, 303);
        assert_eq!(b14.len(), 29);
        assert_eq!(b14[5], 0);
        assert_eq!(&b14[6..8], &0_i16.to_le_bytes());
        assert_eq!(&b14[8..16], &11_i64.to_le_bytes());
        assert_eq!(&b14[16..24], &22_i64.to_le_bytes());
        assert_eq!(b14[24], 2);
        assert_eq!(&b14[25..29], &303_i32.to_le_bytes());

        // 15 & 16. 131/0 unread mark
        let b15 = build_unread_mark_params(true, &[], &[(201, 1700)]).unwrap();
        assert_eq!(&b15[0..2], &1_i16.to_le_bytes());
        assert_eq!(&b15[2..6], &CLIENT_VERSION_IOS.to_le_bytes());
        assert_eq!(b15[6], 1);
        let jlen = i32::from_le_bytes(b15[7..11].try_into().unwrap()) as usize;
        let parsed: Value = serde_json::from_slice(&b15[11..11 + jlen]).unwrap();
        assert_eq!(parsed["convsUser"][0]["id"], 201);
        assert_eq!(parsed["convsUser"][0]["ts"], 1700);
        let b16 = build_unread_mark_params(false, &[(901, 1800)], &[]).unwrap();
        assert_eq!(b16[6], 0);

        // 18. 625/1 reset_hidden_convers_pin (5B: CLIENT_VERSION_IOS then u8(1))
        let b18 = build_reset_hidden_convers_pin_params();
        assert_eq!(b18.len(), 5);
        assert_eq!(&b18[0..4], &CLIENT_VERSION_IOS.to_le_bytes());
        assert_eq!(b18[4], 1);

        // 19a. 626/2 hide conversation
        let b19a = build_hide_conversation_params(555, true, "1234").unwrap();
        assert_eq!(b19a.len(), 55);
        assert_eq!(&b19a[0..4], &CLIENT_VERSION_IOS.to_le_bytes());
        assert_eq!(b19a[4], 1);
        assert_eq!(b19a[5], 0);
        assert_eq!(&b19a[6..10], &555_i32.to_le_bytes());
        assert_eq!(b19a[10], 2); // group=2
        assert_eq!(&b19a[11..13], &32_u16.to_le_bytes());
        assert_eq!(&b19a[13..45], b"81dc9bdb52d04dc20036dbd8313ed055");
        assert_eq!(b19a[45], 2);
        assert_eq!(b19a[46], 0);
        assert_eq!(&b19a[47..51], &0_i32.to_le_bytes());
        assert_eq!(&b19a[51..55], &0_i32.to_le_bytes());
        let b19a_empty = build_hide_conversation_params(555, true, "").unwrap();
        assert_eq!(b19a_empty.len(), 23);
        assert_eq!(&b19a_empty[11..13], &0_u16.to_le_bytes());
        let b19a_hex =
            build_hide_conversation_params(555, true, "81DC9BDB52D04DC20036DBD8313ED055").unwrap();
        assert_eq!(b19a_hex, b19a);
        assert!(build_hide_conversation_params(555, true, "12").is_err());

        // 19b. 627/2 unhide conversation (11B)
        let b19b = build_unhide_conversation_params(555, false);
        assert_eq!(b19b.len(), 11);
        assert_eq!(&b19b[0..4], &CLIENT_VERSION_IOS.to_le_bytes());
        assert_eq!(b19b[4], 1);
        assert_eq!(&b19b[5..9], &555_i32.to_le_bytes());
        assert_eq!(b19b[9], 1); // user=1
        assert_eq!(b19b[10], 0);

        // 20. 626/2 update_hidden_convers_pin (55B: 23 + 32 MD5 hex)
        let b20 = build_update_hidden_convers_pin_params("4321").unwrap();
        assert_eq!(b20.len(), 55);
        assert_eq!(&b20[0..4], &CLIENT_VERSION_IOS.to_le_bytes());
        assert_eq!(b20[4], 1);
        assert_eq!(b20[5], 0);
        assert_eq!(&b20[6..10], &0_i32.to_le_bytes());
        assert_eq!(b20[10], 0);
        assert_eq!(&b20[11..13], &32_u16.to_le_bytes());
        assert_eq!(&b20[13..45], b"d93591bdf7860e1e4ee2fca799911215");
        assert_eq!(b20[45], 3);
        assert_eq!(b20[46], 0);
        assert_eq!(&b20[47..51], &0_i32.to_le_bytes());
        assert_eq!(&b20[51..55], &(-1_i32).to_le_bytes());
        assert!(build_update_hidden_convers_pin_params("123").is_err());
        assert!(build_update_hidden_convers_pin_params("12ab").is_err());
        assert!(
            build_update_hidden_convers_pin_params("d93591bdf7860e1e4ee2fca799911215").is_err()
        );

        // 21. 1718/1 set_pinned_conversation (14B)
        let b21 = build_set_pinned_conversation_params(true, true, 9001);
        assert_eq!(b21.len(), 14);
        assert_eq!(b21[0], 1);
        assert_eq!(b21[1], 2);
        assert_eq!(&b21[2..10], &9001_i64.to_le_bytes());
        assert_eq!(&b21[10..14], &0_i32.to_le_bytes());

        // 23. 2060/0 update_auto_delete_chat (24B, ttl_ms)
        let b23 = build_update_auto_delete_chat_params(false, 777, 86_400_000_i64);
        assert_eq!(b23.len(), 24);
        assert_eq!(b23[0], CLIENT_TYPE_IOS);
        assert_eq!(&b23[1..5], &CLIENT_VERSION_IOS.to_le_bytes());
        assert_eq!(&b23[5..7], &0_i16.to_le_bytes());
        assert_eq!(&b23[7..11], &1_i32.to_le_bytes());
        assert_eq!(b23[11], 1);
        assert_eq!(&b23[12..16], &777_i32.to_le_bytes());
        assert_eq!(&b23[16..24], &86_400_000_i64.to_le_bytes());

        // 24. 2071/0 update_block_sharing_conversation (13B)
        let b24 = build_update_block_sharing_conversation_params(true, 888, true);
        assert_eq!(b24.len(), 13);
        assert_eq!(b24[0], CLIENT_TYPE_IOS);
        assert_eq!(&b24[1..5], &CLIENT_VERSION_IOS.to_le_bytes());
        assert_eq!(&b24[5..7], &0_i16.to_le_bytes());
        assert_eq!(b24[7], 2);
        assert_eq!(&b24[8..12], &888_i32.to_le_bytes());
        assert_eq!(b24[12], 1);

        // 26. 2141/0 update_label
        let b26 = build_update_label_params(333, true, &[1, 2], &[3]).unwrap();
        assert_eq!(b26.len(), 24 + 12);
        assert_eq!(&b26[5..11], &[0, 0, 0, 0, 1, 0]);
        assert_eq!(&b26[11..15], &333_i32.to_le_bytes());
        assert_eq!(b26[15], 1); // group=1 for label
        assert_eq!(&b26[16..20], &2_i32.to_le_bytes());
        assert_eq!(&b26[20..24], &1_i32.to_le_bytes());
        assert_eq!(&b26[24..28], &2_i32.to_le_bytes());
        assert_eq!(&b26[28..32], &1_i32.to_le_bytes());
        assert_eq!(&b26[32..36], &3_i32.to_le_bytes());

        // 27. 2170/0 add_conversation_label
        let b27 = build_add_conversation_label_params("VIP", 3900150, "⭐", 2).unwrap();
        assert_eq!(&b27[11..15], &1_i32.to_le_bytes());
        let l27 = i32::from_le_bytes(b27[15..19].try_into().unwrap()) as usize;
        let j27: Value = serde_json::from_slice(&b27[19..19 + l27]).unwrap();
        assert_eq!(j27["text"], "VIP");
        assert_eq!(j27["color"], 3900150);
        assert_eq!(j27["emoji"], "⭐");
        assert_eq!(j27["offset"], 2);

        // 28. 2172/0 delete_conversation_label
        let b28 = build_delete_conversation_label_params(&[5, 6]).unwrap();
        assert_eq!(b28.len(), 15 + 8);
        assert_eq!(&b28[11..15], &2_i32.to_le_bytes());
        assert_eq!(&b28[15..19], &5_i32.to_le_bytes());
        assert_eq!(&b28[19..23], &6_i32.to_le_bytes());

        // 30. 2171/0 update_conversation_label_item
        let b30 = build_update_conversation_label_item_params(9, r#"{"id":9,"offset":1}"#).unwrap();
        assert_eq!(&b30[11..15], &9_i32.to_le_bytes());
        let l30 = i32::from_le_bytes(b30[15..19].try_into().unwrap()) as usize;
        assert_eq!(&b30[19..19 + l30], br#"{"id":9,"offset":1}"#);

        // 31. 135/1 mark_sub_tab_seen
        let b31 = build_mark_sub_tab_seen_params(&[json!({"id": "s1"})]).unwrap();
        assert_eq!(&b31[0..2], &1_i16.to_le_bytes());
        assert_eq!(&b31[2..6], &CLIENT_VERSION_IOS.to_le_bytes());
        let l31 = i32::from_le_bytes(b31[6..10].try_into().unwrap()) as usize;
        let j31: Value = serde_json::from_slice(&b31[10..10 + l31]).unwrap();
        assert_eq!(j31["seens"][0]["id"], "s1");

        // 32. 2006/0 update_translate_setting
        let b32 = build_update_translate_setting_params(444, true, true, false, "en", "vi").unwrap();
        assert_eq!(&b32[11..15], &444_i32.to_le_bytes());
        assert_eq!(b32[15], 1);
        let l32 = i32::from_le_bytes(b32[16..20].try_into().unwrap()) as usize;
        let j32: Value = serde_json::from_slice(&b32[20..20 + l32]).unwrap();
        assert_eq!(
            j32,
            json!({"incoming": true, "send": false, "src": "en", "des": "vi"})
        );

        // 33. 20005/0 translate_message_auto
        let b33 = build_translate_message_params(
            9999,
            1,
            444,
            "vi",
            "en",
            &[TranslateMsgItem {
                gmi: 1001,
                cmi: 2002,
                meta: "{}".into(),
                text: "Xin chao".into(),
            }],
        )
        .unwrap();
        assert_eq!(b33[0], CLIENT_TYPE_IOS);
        assert_eq!(&b33[11..19], &9999_i64.to_le_bytes());
        assert_eq!(b33[19], 1);
        assert_eq!(&b33[20..24], &444_i32.to_le_bytes());
        assert_eq!(&b33[24..28], &2_i32.to_le_bytes());
        assert_eq!(&b33[28..30], b"vi");
        assert_eq!(&b33[30..34], &2_i32.to_le_bytes());
        assert_eq!(&b33[34..36], b"en");
        assert_eq!(&b33[36..38], &1_i16.to_le_bytes());
        assert_eq!(&b33[38..46], &1001_i64.to_le_bytes());
        assert_eq!(&b33[46..54], &2002_i64.to_le_bytes());

        // 35. 363/0 clear_unread_friend_requests
        let b35 = build_clear_unread_friend_requests_params(&[11, 22]).unwrap();
        assert_eq!(b35.len(), 19);
        assert_eq!(&b35[5..9], &2_i32.to_le_bytes());
        assert_eq!(&b35[9..13], &11_i32.to_le_bytes());
        assert_eq!(&b35[13..17], &22_i32.to_le_bytes());
        assert_eq!(&b35[17..19], &0_i16.to_le_bytes());

        // 36a. 623/2 set_mute 1-1 user with finite duration and default exceptions
        let b36a =
            build_set_mute_params(false, 202, 1_700_000_000, 3600, r#"{"srcId":0}"#, 0, 0)
                .unwrap();
        assert_eq!(b36a.len(), 35);
        assert_eq!(b36a[0], 1);
        assert_eq!(&b36a[1..5], &202_i32.to_le_bytes());
        assert_eq!(&b36a[5..9], &1_700_000_000_i32.to_le_bytes());
        assert_eq!(&b36a[9..13], &3600_i32.to_le_bytes());
        assert_eq!(b36a[13], CLIENT_TYPE_IOS);
        assert_eq!(&b36a[14..18], &CLIENT_VERSION_IOS.to_le_bytes());
        assert_eq!(&b36a[18..20], &11_u16.to_le_bytes());
        assert_eq!(&b36a[20..31], br#"{"srcId":0}"#);
        assert_eq!(b36a[31], 0);
        assert_eq!(&b36a[32..35], &[1, 2, 1]);

        // 36b. 623/2 set_mute group permanent (-1 normalized) with mute_exceptions=5 (mention=2, reminder=2)
        let b36b =
            build_set_mute_params(true, 901, 1_700_000_100, -10, r#"{"srcId":0}"#, 1, 5)
                .unwrap();
        assert_eq!(b36b.len(), 37);
        assert_eq!(b36b[0], 2);
        assert_eq!(&b36b[1..5], &901_i32.to_le_bytes());
        assert_eq!(&b36b[5..9], &1_700_000_100_i32.to_le_bytes());
        assert_eq!(&b36b[9..13], &(-1_i32).to_le_bytes());
        assert_eq!(b36b[13], CLIENT_TYPE_IOS);
        assert_eq!(&b36b[14..18], &CLIENT_VERSION_IOS.to_le_bytes());
        assert_eq!(&b36b[18..20], &11_u16.to_le_bytes());
        assert_eq!(&b36b[20..31], br#"{"srcId":0}"#);
        assert_eq!(b36b[31], 1);
        assert_eq!(&b36b[32..37], &[2, 1, 2, 2, 2]);

        // 36c. 623/2 set_mute group mention_val mapping for bits 0..2 and reminder=1
        let b36c2 = build_set_mute_params(true, 901, 100, -1, "", 0, 2).unwrap();
        assert_eq!(&b36c2[21..26], &[2, 1, 4, 2, 1]);
        let b36c3 = build_set_mute_params(true, 901, 100, -1, "", 0, 3).unwrap();
        assert_eq!(&b36c3[21..26], &[2, 1, 3, 2, 1]);
        let b36c0 = build_set_mute_params(true, 901, 100, -1, "", 0, 0).unwrap();
        assert_eq!(&b36c0[21..26], &[2, 1, 1, 2, 1]);

        // 37. 624/1 remove_mute (1-1 user and group)
        let b37u = build_remove_mute_params(false, 202, r#"{"srcId":0}"#).unwrap();
        assert_eq!(b37u.len(), 23);
        assert_eq!(b37u[0], 1);
        assert_eq!(&b37u[1..5], &202_i32.to_le_bytes());
        assert_eq!(b37u[5], CLIENT_TYPE_IOS);
        assert_eq!(&b37u[6..10], &CLIENT_VERSION_IOS.to_le_bytes());
        assert_eq!(&b37u[10..12], &11_u16.to_le_bytes());
        assert_eq!(&b37u[12..23], br#"{"srcId":0}"#);

        let b37g = build_remove_mute_params(true, 901, r#"{"srcId":0}"#).unwrap();
        assert_eq!(b37g.len(), 23);
        assert_eq!(b37g[0], 2);
        assert_eq!(&b37g[1..5], &901_i32.to_le_bytes());

        // 38. 2072/1 inbox labels (19B)
        let b37 = build_get_inbox_labels_params().unwrap();
        assert_eq!(b37.len(), 19);
        assert_eq!(b37[0], CLIENT_TYPE_IOS);
        assert_eq!(&b37[1..5], &CLIENT_VERSION_IOS.to_le_bytes());
        assert_eq!(&b37[5..9], &0_i32.to_le_bytes());
        assert_eq!(&b37[9..11], &[0, 0]);
        assert_eq!(&b37[11..19], &0_i64.to_le_bytes());

        // 39. 2073/1 get_archived_chat_list
        let b38 = build_get_archived_chat_list_params(7, "cur", 42).unwrap();
        assert_eq!(b38.len(), 30);
        assert_eq!(&b38[11..15], &7_i32.to_le_bytes());
        assert_eq!(&b38[15..19], &3_i32.to_le_bytes());
        assert_eq!(&b38[19..22], b"cur");
        assert_eq!(&b38[22..30], &42_i64.to_le_bytes());

        // 40. 2074/0 & 2075/0 update_archived_chat_list
        let b39 = build_update_archived_chat_list_params(7, &[(false, 201), (true, 901)]).unwrap();
        assert_eq!(b39.len(), 29);
        assert_eq!(&b39[11..15], &7_i32.to_le_bytes());
        assert_eq!(&b39[15..19], &2_i32.to_le_bytes());
        assert_eq!(b39[19], 0);
        assert_eq!(&b39[20..24], &201_i32.to_le_bytes());
        assert_eq!(b39[24], 1);
        assert_eq!(&b39[25..29], &901_i32.to_le_bytes());
        assert!(build_update_archived_chat_list_params(7, &[]).is_err());

        // 41. 20003/0 translate_message_suggest
        let b40 = build_translate_message_suggest_params(
            111,
            222,
            1,
            309,
            "vi",
            "en",
            "[]",
            "Chao",
        )
        .unwrap();
        assert_eq!(b40[0], CLIENT_TYPE_IOS);
        assert_eq!(&b40[11..19], &111_i64.to_le_bytes());
        assert_eq!(&b40[19..27], &222_i64.to_le_bytes());
        assert_eq!(b40[27], 1);
        assert_eq!(&b40[28..32], &309_i32.to_le_bytes());
        assert_eq!(&b40[32..36], &2_i32.to_le_bytes());
        assert_eq!(&b40[36..38], b"vi");
        assert_eq!(&b40[38..42], &2_i32.to_le_bytes());
        assert_eq!(&b40[42..44], b"en");
        assert_eq!(&b40[44..48], &2_i32.to_le_bytes());
        assert_eq!(&b40[48..50], b"[]");
        assert_eq!(&b40[50..54], &4_i32.to_le_bytes());
        assert_eq!(&b40[54..58], b"Chao");
        assert_eq!(b40.len(), 58);
        assert!(build_translate_message_suggest_params(1, 2, 1, 309, "vi", "en", "", "").is_err());
        assert!(
            build_translate_message_suggest_params(
                1,
                2,
                1,
                309,
                "vi",
                "en",
                "",
                &"a".repeat(3000),
            )
            .is_err()
        );
    }

    #[test]
    fn recent_search_local_file_roundtrip_and_missing_default() {
        let root = Fixture::new();
        let path = recent_search_path(&root.0, "100");
        let empty = read_recent_search_file(&path).unwrap();
        assert_eq!(empty, json!({"items": [], "version": 0}));

        let updated = update_recent_search_file(
            &path,
            Some(vec![json!({"id": "202", "text": "Ban"})]),
            Some(vec!["Ban".into()]),
            None,
            false,
        )
        .unwrap();
        assert_eq!(updated["version"], 1);
        assert_eq!(updated["items"][0]["id"], "202");
        assert_eq!(updated["list_keyword"][0], "Ban");

        let reread = read_recent_search_file(&path).unwrap();
        assert_eq!(reread, updated);

        let cleared = update_recent_search_file(&path, None, None, None, true).unwrap();
        assert_eq!(cleared["version"], 2);
        assert_eq!(cleared["items"], json!([]));
    }

    #[tokio::test]
    async fn http_post_google_translate_hosts_retries_pre_send_connect_error_only() {
        let client = reqwest::Client::new();

        // Subcase 1: closed primary port -> pre-send connect error falls over to secondary server
        let closed_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let closed_addr = closed_listener.local_addr().unwrap();
        drop(closed_listener);

        let secondary_hits = Arc::new(AtomicUsize::new(0));
        let secondary_hits_srv = secondary_hits.clone();
        let app = Router::new().route(
            "/language/translate/v2",
            post(move || {
                let hits = secondary_hits_srv.clone();
                async move {
                    hits.fetch_add(1, Ordering::SeqCst);
                    Json(json!({
                        "data": { "translations": [{ "translatedText": "Hello world" }] }
                    }))
                }
            }),
        );
        let secondary_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let secondary_addr = secondary_listener.local_addr().unwrap();
        let secondary_handle = tokio::spawn(async move {
            axum::serve(secondary_listener, app).await.unwrap();
        });

        let ok_res = http_post_google_translate_hosts(
            &client,
            &[
                format!("http://{closed_addr}"),
                format!("http://{secondary_addr}"),
            ],
            "fake-key",
            "Xin chao",
            Some("vi"),
            "en",
        )
        .await
        .unwrap();
        assert_eq!(
            ok_res["data"]["translations"][0]["translatedText"],
            "Hello world"
        );
        assert_eq!(secondary_hits.load(Ordering::SeqCst), 1);

        // Subcase 2: primary returns HTTP 502 -> Err, no failover to secondary
        secondary_hits.store(0, Ordering::SeqCst);
        let primary_502_hits = Arc::new(AtomicUsize::new(0));
        let primary_502_hits_srv = primary_502_hits.clone();
        let primary_502_app = Router::new().route(
            "/language/translate/v2",
            post(move || {
                let hits = primary_502_hits_srv.clone();
                async move {
                    hits.fetch_add(1, Ordering::SeqCst);
                    StatusCode::BAD_GATEWAY
                }
            }),
        );
        let primary_502_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let primary_502_addr = primary_502_listener.local_addr().unwrap();
        let primary_502_handle = tokio::spawn(async move {
            axum::serve(primary_502_listener, primary_502_app)
                .await
                .unwrap();
        });

        let err_502 = http_post_google_translate_hosts(
            &client,
            &[
                format!("http://{primary_502_addr}"),
                format!("http://{secondary_addr}"),
            ],
            "fake-key",
            "Xin chao",
            Some("vi"),
            "en",
        )
        .await;
        assert!(matches!(err_502, Err(MobileError::Transport(_))));
        assert_eq!(primary_502_hits.load(Ordering::SeqCst), 1);
        assert_eq!(secondary_hits.load(Ordering::SeqCst), 0);

        // Subcase 3: primary returns incomplete HTTP 200 body -> Err, no failover to secondary
        let primary_hits = Arc::new(AtomicUsize::new(0));
        let primary_hits_srv = primary_hits.clone();
        let primary_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let primary_addr = primary_listener.local_addr().unwrap();
        let primary_handle = tokio::spawn(async move {
            if let Ok((mut sock, _)) = primary_listener.accept().await {
                let mut buf = Vec::new();
                let mut tmp = [0_u8; 4096];
                let mut header_end: Option<usize> = None;
                let mut expected_total: Option<usize> = None;
                loop {
                    let n = match sock.read(&mut tmp).await {
                        Ok(0) | Err(_) => break,
                        Ok(n) => n,
                    };
                    buf.extend_from_slice(&tmp[..n]);
                    if header_end.is_none()
                        && let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n")
                    {
                        let end = pos + 4;
                        header_end = Some(end);
                        let headers = String::from_utf8_lossy(&buf[..end]);
                        let content_len = headers
                            .lines()
                            .find_map(|line| {
                                let (k, v) = line.split_once(':')?;
                                if k.trim().eq_ignore_ascii_case("content-length") {
                                    v.trim().parse::<usize>().ok()
                                } else {
                                    None
                                }
                            })
                            .unwrap_or(0);
                        expected_total = Some(end + content_len);
                    }
                    if let Some(total) = expected_total
                        && buf.len() >= total
                    {
                        break;
                    }
                }
                primary_hits_srv.fetch_add(1, Ordering::SeqCst);
                let _ = sock
                    .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 100\r\n\r\n{\"partial\":")
                    .await;
                let _ = sock.flush().await;
            }
        });

        secondary_hits.store(0, Ordering::SeqCst);
        let err_res = http_post_google_translate_hosts(
            &client,
            &[
                format!("http://{primary_addr}"),
                format!("http://{secondary_addr}"),
            ],
            "fake-key",
            "Xin chao",
            Some("vi"),
            "en",
        )
        .await;
        assert!(err_res.is_err());
        assert_eq!(primary_hits.load(Ordering::SeqCst), 1);
        assert_eq!(secondary_hits.load(Ordering::SeqCst), 0);

        primary_502_handle.abort();
        primary_handle.abort();
        secondary_handle.abort();
    }

    #[test]
    fn normalize_auto_delete_chat_response_remaps_and_rejects_error() {
        let root = Fixture::new();
        let id_map = IdMapStore::open(&root.0);
        id_map
            .upsert_manual(
                IdKind::User,
                "7156436988918976359",
                "201",
                None,
                1_700_000_000.0,
            )
            .unwrap();
        id_map
            .upsert_manual(
                IdKind::Group,
                "8156436988918976359",
                "901",
                None,
                1_700_000_000.0,
            )
            .unwrap();

        let raw = json!({
            "error_code": 0,
            "data": {
                "oneone": {
                    "u201_0": { "ttl": 604_800_000, "ts": 1_730_538_900_000_i64 }
                },
                "group": {
                    "group_g901_0": 86_400_000
                }
            }
        });
        let (norm, has_container, entries) = normalize_auto_delete_chat_response(raw, &id_map);
        assert!(has_container);
        assert_eq!(
            norm["data"]["oneone"]["7156436988918976359"]["ttl"],
            604_800_000
        );
        assert!(norm["data"]["oneone"].get("u201_0").is_none());
        assert_eq!(
            norm["data"]["group"]["8156436988918976359"],
            86_400_000
        );
        assert!(norm["data"]["group"].get("group_g901_0").is_none());

        let convers = norm["data"]["convers"].as_array().unwrap();
        assert_eq!(convers.len(), 2);
        assert!(convers.iter().any(|c| {
            c["destId"] == "7156436988918976359"
                && c["isGroup"] == 0
                && c["ttl"] == 604_800_000
        }));
        assert!(convers.iter().any(|c| {
            c["destId"] == "8156436988918976359"
                && c["isGroup"] == 1
                && c["ttl"] == 86_400_000
        }));

        assert_eq!(entries.len(), 2);
        assert!(entries.contains(&(
            "user",
            "7156436988918976359".to_owned(),
            604_800_000_i64,
            Some(1_730_538_900.0)
        )));
        assert!(entries.contains(&(
            "group",
            "8156436988918976359".to_owned(),
            86_400_000_i64,
            None
        )));

        let err_raw = json!({
            "error_code": -1,
            "data": {
                "oneone": { "201": 604_800_000 }
            }
        });
        let (err_norm, err_has, err_entries) =
            normalize_auto_delete_chat_response(err_raw, &id_map);
        assert!(!err_has);
        assert!(err_entries.is_empty());
        assert_eq!(err_norm["error_code"], -1);
    }
}
