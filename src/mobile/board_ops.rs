//! Native iOS 261002 Group Board, Polls, Notes, Pin Board, and Reminders binary codecs.

use serde_json::json;

use crate::mobile::{
    constants::*,
    login::MobileError,
    svc_common::PacketBuf,
};

// ---------------------------------------------------------------------------
// 1. Socket command constants (Android 26.11.02 & iOS 261002 source references)
// ---------------------------------------------------------------------------

pub const CMD_POLL_DETAIL: i16 = 1641;
pub const SUBCMD_POLL_DETAIL: i8 = 1; // g1v.java:2970-3003, ybj.java:105-113

pub const CMD_BOARD_LIST: i16 = 1700;
pub const SUBCMD_BOARD_LIST: i8 = 1; // GroupBoardChildTabView.java:102-157, kyb.java:64-78

pub const CMD_PIN_TOPICS_LIST: i16 = 1703;
pub const SUBCMD_PIN_TOPICS_LIST: i8 = 0; // g1v.java:7047-7081, z4j.java:28-59

pub const CMD_FRIEND_BOARD_LIST: i16 = 1708;
pub const SUBCMD_FRIEND_BOARD_LIST: i8 = 0; // g1v.java:7239-7273, z4j.java:32-59

pub const CMD_GROUP_REMINDER_LIST: i16 = 1769;
pub const SUBCMD_GROUP_REMINDER_LIST: i8 = 0; // g1v.java:7712-7749, ig.java:452-490

pub const CMD_REMINDER_DETAIL: i16 = 1760;
pub const SUBCMD_REMINDER_DETAIL: i8 = 1; // g1v.java:1405-1438, k8b.java:1392-1402

pub const CMD_BOARD_TOPIC_DETAIL: i16 = 249;
pub const SUBCMD_BOARD_TOPIC_DETAIL: i8 = 2; // g1v.java:492-525

pub const CMD_REMINDER_RESPONSES: i16 = 1756;
pub const SUBCMD_REMINDER_RESPONSES: i8 = 0; // nh.java:147-200, st7.java:79-101

pub const CMD_POLL_CREATE: i16 = 1640;
pub const SUBCMD_POLL_CREATE: i8 = 3; // g1v.java:35-84, wi6.java:4-57

pub const CMD_POLL_VOTE_OR_ADD: i16 = 1645;
pub const SUBCMD_POLL_VOTE_OR_ADD: i8 = 1; // GroupPollVotingView.java:1627-1671

pub const CMD_POLL_LOCK: i16 = 1647;
pub const SUBCMD_POLL_LOCK: i8 = 0; // g1v.java:7677-7710

pub const CMD_POLL_SHARE: i16 = 1648;
pub const SUBCMD_POLL_SHARE: i8 = 1; // cfg.java:742-759, k9.java:126-133

pub const CMD_GROUP_TOPIC_CREATE: i16 = 1752;
pub const SUBCMD_GROUP_TOPIC_CREATE: i8 = 2; // g1v.java:395-459, kdc.java:13-64

pub const CMD_GROUP_TOPIC_EDIT: i16 = 1753;
pub const SUBCMD_GROUP_TOPIC_EDIT: i8 = 1; // g1v.java:6967-7002, aac.java:89-94

pub const CMD_GROUP_TOPIC_REMOVE: i16 = 1701;
pub const SUBCMD_GROUP_TOPIC_REMOVE: i8 = 1; // g1v.java:5658-5693

pub const CMD_BOARD_TOPIC_PIN: i16 = 246;
pub const SUBCMD_BOARD_TOPIC_PIN: i8 = 3; // g1v.java:8969-9004

pub const CMD_BOARD_TOPIC_UNPIN: i16 = 241;
pub const SUBCMD_BOARD_TOPIC_UNPIN: i8 = 3; // b5j.java:356-373, s6j.java:21-36

pub const CMD_PIN_TOPICS_REORDER: i16 = 1704;
pub const SUBCMD_PIN_TOPICS_REORDER: i8 = 0; // EditPinBoardView.java:589-618

pub const CMD_FRIEND_BOARD_PIN: i16 = 1705;
pub const SUBCMD_FRIEND_BOARD_PIN: i8 = 0; // g1v.java:582-621, ZolaNativePinBoard.swift:84-122

pub const CMD_FRIEND_BOARD_REORDER: i16 = 1707;
pub const SUBCMD_FRIEND_BOARD_REORDER: i8 = 0; // EditPinBoardView.java:544-574

pub const CMD_FRIEND_BOARD_UNPIN: i16 = 1706;
pub const SUBCMD_FRIEND_BOARD_UNPIN: i8 = 0; // b5j.java:356-373, s6j.java:21-36

pub const CMD_REMINDER_CREATE_1TO1: i16 = 1764;
pub const SUBCMD_REMINDER_CREATE_1TO1: i8 = 0; // g1v.java:8443-8476, vt2.java:13-77

pub const CMD_REMINDER_EDIT_1TO1: i16 = 1765;
pub const SUBCMD_REMINDER_EDIT_1TO1: i8 = 0; // g1v.java:5885-5919, vt2.java:13-77

pub const CMD_REMINDER_REMOVE: i16 = 1761;
pub const SUBCMD_REMINDER_REMOVE: i8 = 0; // mg0.java:741-785, GroupEventDetailView.java:509

pub const TOPIC_TYPE_NOTE: i32 = 0;
pub const TOPIC_TYPE_MESSAGE: i32 = 2;
pub const TOPIC_TYPE_POLL: i32 = 3;
pub const TOPIC_TYPE_REMINDER: i32 = 4;

// ---------------------------------------------------------------------------
// 2. Typed builder inputs
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
pub struct CreatePollInput<'a> {
    pub gid: i32,
    pub question: &'a str,
    pub options: &'a [String],
    pub is_multi: bool,
    pub allow_add: bool,
    pub is_anon: bool,
    pub hide_vote_preview: bool,
    pub is_pin: bool,
    pub end_time_ms: i64,
}

#[derive(Debug, Clone)]
pub struct NewPollOption {
    pub text: String,
    pub checked: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BoardTopicRef {
    pub topic_id: i64,
    pub topic_type: i32,
}

#[derive(Debug, Clone)]
pub struct GroupNoteCreateInput<'a> {
    pub gid: i32,
    pub title: &'a str,
    pub extra: &'a str,
    pub own_uid: i64,
    pub need_pin: bool,
    pub emoji: &'a str,
    pub repeat_rule: Option<&'a str>,
}

#[derive(Debug, Clone)]
pub struct GroupNoteEditInput<'a> {
    pub gid: i32,
    pub topic_id: i64,
    pub title: &'a str,
    pub extra: &'a str,
    pub own_uid: i64,
}

#[derive(Debug, Clone)]
pub struct GroupMessagePinInput<'a> {
    pub gid: i32,
    pub title: &'a str,
    pub msg_type: i32,
    pub global_msg_id: &'a str,
    pub client_msg_id: &'a str,
    pub sender_uid: &'a str,
    pub sender_name: &'a str,
    pub thumb: &'a str,
    pub extra: &'a str,
    pub own_uid: i64,
    pub emoji: &'a str,
}

#[derive(Debug, Clone)]
pub struct FriendPinTopicInput<'a> {
    pub friend_id: i32,
    pub board_version: i64,
    pub title: &'a str,
    pub msg_type: i32,
    pub global_msg_id: &'a str,
    pub client_msg_id: &'a str,
    pub sender_uid: &'a str,
    pub sender_name: &'a str,
    pub thumb: &'a str,
    pub extra: &'a str,
    pub topic_type: i32,
}

#[derive(Debug, Clone)]
pub struct GroupReminderCreateInput<'a> {
    pub gid: i32,
    pub title: &'a str,
    pub extra: &'a str,
    pub own_uid: i64,
    pub need_pin: bool,
    pub emoji: &'a str,
    pub repeat_rule: Option<&'a str>,
    pub start_ms: i64,
    pub end_ms: i64,
}

#[derive(Debug, Clone)]
pub struct GroupReminderEditInput<'a> {
    pub gid: i32,
    pub topic_id: i64,
    pub title: &'a str,
    pub extra: &'a str,
    pub own_uid: i64,
    pub emoji: Option<&'a str>,
    pub repeat_rule: Option<&'a str>,
    pub time_range: Option<(i64, i64)>,
}

#[derive(Debug, Clone)]
pub struct OneToOneReminderCreateInput<'a> {
    pub friend_uid: i32,
    pub title: &'a str,
    pub desc: &'a str,
    pub emoji: &'a str,
    pub repeat_rule: Option<&'a str>,
    pub start_ms: i64,
    pub end_ms: i64,
}

#[derive(Debug, Clone)]
pub struct OneToOneReminderEditInput<'a> {
    pub reminder_id: i64,
    pub title: &'a str,
    pub desc: &'a str,
    pub emoji: Option<&'a str>,
    pub repeat_rule: Option<&'a str>,
    pub time_range: Option<(i64, i64)>,
}

// ---------------------------------------------------------------------------
// 3. Shared prefix & TLV writers
// ---------------------------------------------------------------------------

/// Standard 11-byte iOS board/group prefix:
/// `u8(CLIENT_TYPE_IOS) || i32LE(CLIENT_VERSION_IOS) || write_str_i32("") || i16LE(0)`.
fn write_standard_prefix(buf: &mut PacketBuf) -> Result<(), MobileError> {
    buf.write_u8(CLIENT_TYPE_IOS)
        .write_i32(CLIENT_VERSION_IOS)
        .write_str_i32("")?;
    buf.write_i16(0);
    Ok(())
}

/// Encodes Android `kdc.a` / iOS `TopicPropertyData` TLV list:
/// `u8(count) || repeat { u8(tag) || write_str_i32(json_str) }`.
fn write_kdc_tlv(buf: &mut PacketBuf, entries: &[(u8, String)]) -> Result<(), MobileError> {
    let count = u8::try_from(entries.len())
        .map_err(|_| MobileError::InvalidArgument("Quá nhiều thuộc tính chủ đề".into()))?;
    buf.write_u8(count);
    for (tag, payload) in entries {
        buf.write_u8(*tag).write_str_i32(payload)?;
    }
    Ok(())
}

enum Vt2Entry {
    I32(u8, i32),
    I16(u8, i16),
    Uids(u8, Vec<i32>),
    Str(u8, String),
}

/// Encodes Android `vt2.a` TLV list (`vt2.java:13-77`).
fn write_vt2_tlv(buf: &mut PacketBuf, entries: &[Vt2Entry]) -> Result<(), MobileError> {
    let count = u8::try_from(entries.len())
        .map_err(|_| MobileError::InvalidArgument("Quá nhiều thuộc tính nhắc hẹn".into()))?;
    buf.write_u8(count);
    for entry in entries {
        match entry {
            Vt2Entry::I32(tag, val) => {
                buf.write_u8(*tag).write_i32(*val);
            }
            Vt2Entry::I16(tag, val) => {
                buf.write_u8(*tag).write_i16(*val);
            }
            Vt2Entry::Uids(tag, uids) => {
                let n = i16::try_from(uids.len())
                    .map_err(|_| MobileError::InvalidArgument("Danh sách người nhận quá dài".into()))?;
                buf.write_u8(*tag).write_i16(n);
                for &uid in uids {
                    buf.write_i32(uid);
                }
            }
            Vt2Entry::Str(tag, payload) => {
                buf.write_u8(*tag).write_str_i32(payload)?;
            }
        }
    }
    Ok(())
}

fn build_topic_tag0_json(title: &str, own_uid_str: &str, extra: &str) -> String {
    json!({
        "title": title,
        "client_msg_id": "0",
        "global_msg_id": "0",
        "senderName": "",
        "senderUid": own_uid_str,
        "extra": extra,
    })
    .to_string()
}

fn build_calendar_json(start_ms: i64, end_ms: i64) -> String {
    json!({
        "calendarType": 1,
        "startTime": start_ms,
        "endTime": end_ms,
        "allDay": 0,
    })
    .to_string()
}

// ---------------------------------------------------------------------------
// 4. Binary parameter builders (Little Endian)
// ---------------------------------------------------------------------------

/// `get_poll_detail` — `cmd = 1641, sub_cmd = 1` (`g1v.java:2970-3003`, `ybj.java:105-113`).
pub fn build_get_poll_detail_params(poll_id: i64) -> Result<Vec<u8>, MobileError> {
    let mut buf = PacketBuf::with_capacity(19);
    write_standard_prefix(&mut buf)?;
    buf.write_i64(poll_id);
    Ok(buf.into_vec())
}

/// `get_list_board` — `cmd = 1700, sub_cmd = 1` (`GroupBoardChildTabView.java:102-157`, `kyb.java:64-78`).
/// Omits tracking and `at10` header fields.
pub fn build_get_list_board_params(
    gid: i32,
    board_type: i32,
    page: i16,
    last_id: i64,
    last_type: i32,
) -> Vec<u8> {
    let mut buf = PacketBuf::with_capacity(27);
    buf.write_u8(CLIENT_TYPE_IOS)
        .write_i32(CLIENT_VERSION_IOS)
        .write_i32(gid)
        .write_i32(board_type)
        .write_i16(page)
        .write_i64(last_id)
        .write_i32(last_type);
    buf.into_vec()
}

/// `get_list_pin_topics` — `cmd = 1703, sub_cmd = 0` (`g1v.java:7047-7081`, `z4j.java:28-59`).
pub fn build_get_list_pin_topics_params(gid: i32, board_version: i64) -> Result<Vec<u8>, MobileError> {
    let mut buf = PacketBuf::with_capacity(23);
    write_standard_prefix(&mut buf)?;
    buf.write_i32(gid).write_i64(board_version);
    Ok(buf.into_vec())
}

/// `get_friend_board_list` — `cmd = 1708, sub_cmd = 0` (`g1v.java:7239-7273`, `z4j.java:32-59`).
pub fn build_get_friend_board_list_params(
    friend_id: i32,
    board_version: i64,
) -> Result<Vec<u8>, MobileError> {
    let mut buf = PacketBuf::with_capacity(23);
    write_standard_prefix(&mut buf)?;
    buf.write_i32(friend_id).write_i64(board_version);
    Ok(buf.into_vec())
}

/// `get_list_reminder` (group) — `cmd = 1769, sub_cmd = 0` (`g1v.java:7712-7749`, `ig.java:452-490`).
pub fn build_get_group_reminder_list_params(
    gid: i32,
    time_min: i64,
    time_max: i64,
    last_event_id: i64,
    last_ts: i64,
) -> Result<Vec<u8>, MobileError> {
    let mut buf = PacketBuf::with_capacity(47);
    write_standard_prefix(&mut buf)?;
    buf.write_i32(gid)
        .write_i64(time_min)
        .write_i64(time_max)
        .write_i64(last_event_id)
        .write_i64(last_ts);
    Ok(buf.into_vec())
}

/// `get_reminder` — `cmd = 1760, sub_cmd = 1` (`g1v.java:1405-1438`) or `cmd = 249, sub_cmd = 2` (`g1v.java:492-525`).
pub fn build_get_reminder_params(event_id: i64) -> Result<Vec<u8>, MobileError> {
    let mut buf = PacketBuf::with_capacity(19);
    write_standard_prefix(&mut buf)?;
    buf.write_i64(event_id);
    Ok(buf.into_vec())
}

/// `get_reminder_responses` — `cmd = 1756, sub_cmd = 0` (`nh.java:147-200`, `st7.java:79-101`).
/// Omits `at10` (`i16LE(0)`).
pub fn build_get_reminder_responses_params(event_id: i64) -> Result<Vec<u8>, MobileError> {
    let mut buf = PacketBuf::with_capacity(17);
    buf.write_u8(CLIENT_TYPE_IOS)
        .write_i32(CLIENT_VERSION_IOS)
        .write_str_i32("")?;
    buf.write_i64(event_id);
    Ok(buf.into_vec())
}

/// `create_poll` — `cmd = 1640, sub_cmd = 3` (`g1v.java:35-84`, `wi6.java:4-57`).
pub fn build_create_poll_params(input: &CreatePollInput<'_>) -> Result<Vec<u8>, MobileError> {
    let opt_count = i32::try_from(input.options.len())
        .map_err(|_| MobileError::InvalidArgument("Quá nhiều lựa chọn bình chọn".into()))?;
    let mut buf = PacketBuf::with_capacity(64 + input.question.len());
    write_standard_prefix(&mut buf)?;
    buf.write_i32(input.gid).write_str_i32(input.question)?;
    buf.write_i32(1)
        .write_bool_u8(input.is_multi)
        .write_bool_u8(input.allow_add)
        .write_bool_u8(input.is_anon)
        .write_bool_u8(input.hide_vote_preview)
        .write_bool_u8(input.is_pin)
        .write_i64(input.end_time_ms)
        .write_i32(opt_count);
    for opt in input.options {
        buf.write_str_i32(opt)?;
    }
    Ok(buf.into_vec())
}

/// `vote_poll` — `cmd = 1645, sub_cmd = 1` (`GroupPollVotingView.java:1627-1671`).
pub fn build_vote_poll_params(poll_id: i64, option_ids: &[i64]) -> Result<Vec<u8>, MobileError> {
    let count = i32::try_from(option_ids.len())
        .map_err(|_| MobileError::InvalidArgument("Quá nhiều lựa chọn".into()))?;
    let mut buf = PacketBuf::with_capacity(27 + option_ids.len() * 8);
    write_standard_prefix(&mut buf)?;
    buf.write_i64(poll_id).write_i32(0).write_i32(count);
    for &opt_id in option_ids {
        buf.write_i64(opt_id);
    }
    Ok(buf.into_vec())
}

/// `lock_poll` — `cmd = 1647, sub_cmd = 0` (`g1v.java:7677-7710`).
pub fn build_lock_poll_params(poll_id: i64) -> Result<Vec<u8>, MobileError> {
    let mut buf = PacketBuf::with_capacity(19);
    write_standard_prefix(&mut buf)?;
    buf.write_i64(poll_id);
    Ok(buf.into_vec())
}

/// `add_poll_options` — `cmd = 1645, sub_cmd = 1` (`GroupPollVotingView.java:1627-1671`).
pub fn build_add_poll_options_params(
    poll_id: i64,
    new_options: &[NewPollOption],
    voted_ids: &[i64],
) -> Result<Vec<u8>, MobileError> {
    let new_count = i32::try_from(new_options.len())
        .map_err(|_| MobileError::InvalidArgument("Quá nhiều lựa chọn mới".into()))?;
    let voted_count = i32::try_from(voted_ids.len())
        .map_err(|_| MobileError::InvalidArgument("Quá nhiều lựa chọn đã chọn".into()))?;
    let mut buf = PacketBuf::with_capacity(32 + new_options.len() * 16 + voted_ids.len() * 8);
    write_standard_prefix(&mut buf)?;
    buf.write_i64(poll_id).write_i32(new_count);
    for opt in new_options {
        buf.write_str_i32(&opt.text)?;
        buf.write_bool_u8(opt.checked);
    }
    buf.write_i32(voted_count);
    for &opt_id in voted_ids {
        buf.write_i64(opt_id);
    }
    Ok(buf.into_vec())
}

/// `share_poll` — `cmd = 1648, sub_cmd = 1` (`cfg.java:742-759`, `k9.java:126-133`).
pub fn build_share_poll_params(poll_id: i64) -> Result<Vec<u8>, MobileError> {
    let mut buf = PacketBuf::with_capacity(19);
    write_standard_prefix(&mut buf)?;
    buf.write_i64(poll_id);
    Ok(buf.into_vec())
}

/// `create_note_group` / `create_note` — `cmd = 1752, sub_cmd = 2` (`g1v.java:395-459`, `kdc.java:13-64`).
pub fn build_create_group_note_params(
    input: &GroupNoteCreateInput<'_>,
) -> Result<Vec<u8>, MobileError> {
    let own_uid_str = input.own_uid.to_string();
    let mut entries = Vec::with_capacity(5);
    entries.push((5_u8, json!({ "needPin": u8::from(input.need_pin) }).to_string()));
    entries.push((4_u8, json!({ "emoji": input.emoji }).to_string()));
    if let Some(rule) = input.repeat_rule.map(str::trim).filter(|s| !s.is_empty()) {
        entries.push((1_u8, json!({ "repeatRule": rule }).to_string()));
    }
    entries.push((0_u8, build_topic_tag0_json(input.title, &own_uid_str, input.extra)));
    entries.push((6_u8, json!({ "topicType": TOPIC_TYPE_NOTE }).to_string()));

    let mut buf = PacketBuf::with_capacity(96 + input.title.len() + input.extra.len());
    write_standard_prefix(&mut buf)?;
    buf.write_i32(input.gid);
    write_kdc_tlv(&mut buf, &entries)?;
    Ok(buf.into_vec())
}

/// `edit_note_group` / `edit_note` — `cmd = 1753, sub_cmd = 1` (`g1v.java:6967-7002`, `aac.java:89-94`).
pub fn build_edit_group_note_params(input: &GroupNoteEditInput<'_>) -> Result<Vec<u8>, MobileError> {
    let own_uid_str = input.own_uid.to_string();
    let entries = vec![
        (0_u8, build_topic_tag0_json(input.title, &own_uid_str, input.extra)),
        (6_u8, json!({ "topicType": TOPIC_TYPE_NOTE }).to_string()),
    ];

    let mut buf = PacketBuf::with_capacity(96 + input.title.len() + input.extra.len());
    write_standard_prefix(&mut buf)?;
    buf.write_i32(input.gid).write_i64(input.topic_id);
    write_kdc_tlv(&mut buf, &entries)?;
    Ok(buf.into_vec())
}

/// `remove_group_topic` — `cmd = 1701, sub_cmd = 1` (`g1v.java:5658-5693`).
pub fn build_remove_group_topic_params(
    gid: i32,
    topic_type: i32,
    topic_id: i64,
) -> Result<Vec<u8>, MobileError> {
    let mut buf = PacketBuf::with_capacity(27);
    write_standard_prefix(&mut buf)?;
    buf.write_i32(gid).write_i32(topic_type).write_i64(topic_id);
    Ok(buf.into_vec())
}

/// `pin_board_topic` — `cmd = 246, sub_cmd = 3` (`g1v.java:8969-9004`).
pub fn build_pin_board_topic_params(
    gid: i32,
    topic_type: i32,
    topic_id: i64,
) -> Result<Vec<u8>, MobileError> {
    let mut buf = PacketBuf::with_capacity(27);
    write_standard_prefix(&mut buf)?;
    buf.write_i32(gid).write_i32(topic_type).write_i64(topic_id);
    Ok(buf.into_vec())
}

/// `unpin_board_topic` / `multi_unpin_board_topics` — `cmd = 241, sub_cmd = 3` (`s6j.java:21-36`).
/// Note field order differs from `pin_board_topic`: `topic_id` before `topic_type`.
pub fn build_unpin_board_topic_params(
    gid: i32,
    topic_id: i64,
    topic_type: i32,
) -> Result<Vec<u8>, MobileError> {
    let mut buf = PacketBuf::with_capacity(27);
    write_standard_prefix(&mut buf)?;
    buf.write_i32(gid).write_i64(topic_id).write_i32(topic_type);
    Ok(buf.into_vec())
}

/// `reorder_pin_topics` (`1704/0`) & `reorder_friend_board` (`1707/0`) (`EditPinBoardView.java:544-618`).
pub fn build_reorder_board_topics_params(
    target_id: i32,
    board_version: i64,
    topics: &[BoardTopicRef],
) -> Result<Vec<u8>, MobileError> {
    let count = u8::try_from(topics.len())
        .map_err(|_| MobileError::InvalidArgument("Danh sách ghim vượt quá 255 mục".into()))?;
    let mut buf = PacketBuf::with_capacity(24 + topics.len() * 12);
    write_standard_prefix(&mut buf)?;
    buf.write_i32(target_id)
        .write_i64(board_version)
        .write_u8(count);
    for topic in topics {
        buf.write_i64(topic.topic_id).write_i32(topic.topic_type);
    }
    Ok(buf.into_vec())
}

/// `pin_group_message` — `cmd = 1752, sub_cmd = 2` (`g1v.java:395-459`, `ZolaNativePinBoard.swift:104-121`).
pub fn build_pin_group_message_params(
    input: &GroupMessagePinInput<'_>,
) -> Result<Vec<u8>, MobileError> {
    let sender_uid_trimmed = input.sender_uid.trim();
    let sender_uid_or_own = if sender_uid_trimmed.is_empty() {
        input.own_uid.to_string()
    } else {
        sender_uid_trimmed.to_owned()
    };
    let tag0 = json!({
        "title": input.title,
        "msg_type": input.msg_type,
        "global_msg_id": input.global_msg_id,
        "client_msg_id": input.client_msg_id,
        "senderUid": sender_uid_or_own,
        "senderName": input.sender_name,
        "thumb": input.thumb,
        "extra": input.extra,
    })
    .to_string();
    let entries = vec![
        (5_u8, json!({ "needPin": 1 }).to_string()),
        (4_u8, json!({ "emoji": input.emoji }).to_string()),
        (0_u8, tag0),
        (6_u8, json!({ "topicType": TOPIC_TYPE_MESSAGE }).to_string()),
    ];

    let mut buf = PacketBuf::with_capacity(128 + input.title.len() + input.extra.len());
    write_standard_prefix(&mut buf)?;
    buf.write_i32(input.gid);
    write_kdc_tlv(&mut buf, &entries)?;
    Ok(buf.into_vec())
}

/// `pin_friend_message` — `cmd = 1705, sub_cmd = 0` (`g1v.java:582-621`, `ZolaNativePinBoard.swift:84-122`).
pub fn build_pin_friend_message_params(
    input: &FriendPinTopicInput<'_>,
) -> Result<Vec<u8>, MobileError> {
    let tag0 = json!({
        "title": input.title,
        "msg_type": input.msg_type,
        "global_msg_id": input.global_msg_id,
        "client_msg_id": input.client_msg_id,
        "senderUid": input.sender_uid,
        "senderName": input.sender_name,
        "thumb": input.thumb,
        "extra": input.extra,
    })
    .to_string();
    let entries = vec![
        (5_u8, json!({ "needPin": 1 }).to_string()),
        (0_u8, tag0),
        (6_u8, json!({ "topicType": input.topic_type }).to_string()),
    ];

    let mut buf = PacketBuf::with_capacity(128 + input.title.len());
    write_standard_prefix(&mut buf)?;
    buf.write_i32(input.friend_id)
        .write_i64(input.board_version);
    write_kdc_tlv(&mut buf, &entries)?;
    Ok(buf.into_vec())
}

/// `unpin_friend_messages` — `cmd = 1706, sub_cmd = 0` (`s6j.java:21-36`, `ZolaNativePinBoard.swift:50-57`).
pub fn build_unpin_friend_message_params(
    friend_id: i32,
    topic_id: i64,
    topic_type: i32,
    board_version: i64,
) -> Result<Vec<u8>, MobileError> {
    let mut buf = PacketBuf::with_capacity(35);
    write_standard_prefix(&mut buf)?;
    buf.write_i32(friend_id)
        .write_i64(topic_id)
        .write_i32(topic_type)
        .write_i64(board_version);
    Ok(buf.into_vec())
}

/// `create_reminder` (group) — `cmd = 1752, sub_cmd = 2` (`g1v.java:395-459`, `kdc.java:13-64`).
pub fn build_create_group_reminder_params(
    input: &GroupReminderCreateInput<'_>,
) -> Result<Vec<u8>, MobileError> {
    let own_uid_str = input.own_uid.to_string();
    let mut entries = Vec::with_capacity(6);
    entries.push((5_u8, json!({ "needPin": u8::from(input.need_pin) }).to_string()));
    entries.push((4_u8, json!({ "emoji": input.emoji }).to_string()));
    if let Some(rule) = input.repeat_rule.map(str::trim).filter(|s| !s.is_empty()) {
        entries.push((1_u8, json!({ "repeatRule": rule }).to_string()));
    }
    entries.push((3_u8, build_calendar_json(input.start_ms, input.end_ms)));
    entries.push((0_u8, build_topic_tag0_json(input.title, &own_uid_str, input.extra)));
    entries.push((6_u8, json!({ "topicType": TOPIC_TYPE_REMINDER }).to_string()));

    let mut buf = PacketBuf::with_capacity(144 + input.title.len() + input.extra.len());
    write_standard_prefix(&mut buf)?;
    buf.write_i32(input.gid);
    write_kdc_tlv(&mut buf, &entries)?;
    Ok(buf.into_vec())
}

/// `edit_reminder` (group) — `cmd = 1753, sub_cmd = 1` (`g1v.java:6967-7002`).
pub fn build_edit_group_reminder_params(
    input: &GroupReminderEditInput<'_>,
) -> Result<Vec<u8>, MobileError> {
    let own_uid_str = input.own_uid.to_string();
    let mut entries = Vec::with_capacity(5);
    if let Some((start_ms, end_ms)) = input.time_range {
        entries.push((3_u8, build_calendar_json(start_ms, end_ms)));
    }
    if let Some(emoji) = input.emoji {
        entries.push((4_u8, json!({ "emoji": emoji }).to_string()));
    }
    if let Some(rule) = input.repeat_rule.map(str::trim).filter(|s| !s.is_empty()) {
        entries.push((1_u8, json!({ "repeatRule": rule }).to_string()));
    }
    entries.push((0_u8, build_topic_tag0_json(input.title, &own_uid_str, input.extra)));
    entries.push((6_u8, json!({ "topicType": TOPIC_TYPE_REMINDER }).to_string()));

    let mut buf = PacketBuf::with_capacity(144 + input.title.len() + input.extra.len());
    write_standard_prefix(&mut buf)?;
    buf.write_i32(input.gid).write_i64(input.topic_id);
    write_kdc_tlv(&mut buf, &entries)?;
    Ok(buf.into_vec())
}

/// `create_reminder` (1-1) — `cmd = 1764, sub_cmd = 0` (`g1v.java:8443-8476`, `vt2.java:13-77`).
pub fn build_create_1to1_reminder_params(
    input: &OneToOneReminderCreateInput<'_>,
) -> Result<Vec<u8>, MobileError> {
    let mut entries = vec![
        Vt2Entry::I32(0, 3),
        Vt2Entry::Uids(1, vec![input.friend_uid]),
        Vt2Entry::Str(3, json!({ "title": input.title, "desc": input.desc }).to_string()),
        Vt2Entry::Str(9, json!({ "emoji": input.emoji, "color": 0 }).to_string()),
        Vt2Entry::Str(6, build_calendar_json(input.start_ms, input.end_ms)),
        Vt2Entry::I16(7, 1),
        Vt2Entry::I16(8, 1),
    ];
    if let Some(rule) = input.repeat_rule.map(str::trim).filter(|s| !s.is_empty()) {
        entries.push(Vt2Entry::Str(4, json!({ "repeatRule": rule }).to_string()));
    }

    let mut buf = PacketBuf::with_capacity(144 + input.title.len() + input.desc.len());
    write_standard_prefix(&mut buf)?;
    write_vt2_tlv(&mut buf, &entries)?;
    Ok(buf.into_vec())
}

/// `edit_reminder` (1-1) — `cmd = 1765, sub_cmd = 0` (`g1v.java:5885-5919`, `vt2.java:13-77`).
pub fn build_edit_1to1_reminder_params(
    input: &OneToOneReminderEditInput<'_>,
) -> Result<Vec<u8>, MobileError> {
    let mut entries = vec![Vt2Entry::Str(
        3,
        json!({ "title": input.title, "desc": input.desc }).to_string(),
    )];
    if let Some((start_ms, end_ms)) = input.time_range {
        entries.push(Vt2Entry::Str(6, build_calendar_json(start_ms, end_ms)));
    }
    if let Some(emoji) = input.emoji {
        entries.push(Vt2Entry::Str(
            9,
            json!({ "emoji": emoji, "color": 0 }).to_string(),
        ));
    }
    if let Some(rule) = input.repeat_rule.map(str::trim).filter(|s| !s.is_empty()) {
        entries.push(Vt2Entry::Str(4, json!({ "repeatRule": rule }).to_string()));
    }

    let mut buf = PacketBuf::with_capacity(128 + input.title.len() + input.desc.len());
    write_standard_prefix(&mut buf)?;
    buf.write_i64(input.reminder_id);
    write_vt2_tlv(&mut buf, &entries)?;
    Ok(buf.into_vec())
}

/// `remove_reminder` (default/event) — `cmd = 1761, sub_cmd = 0` (`mg0.java:741-785`).
pub fn build_remove_reminder_params(event_id: i64) -> Result<Vec<u8>, MobileError> {
    let mut buf = PacketBuf::with_capacity(19);
    write_standard_prefix(&mut buf)?;
    buf.write_i64(event_id);
    Ok(buf.into_vec())
}

// ---------------------------------------------------------------------------
// 5. Unit tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    fn assert_standard_prefix(bytes: &[u8]) {
        assert_eq!(bytes[0], CLIENT_TYPE_IOS);
        assert_eq!(&bytes[1..5], &CLIENT_VERSION_IOS.to_le_bytes());
        assert_eq!(&bytes[5..9], &0_i32.to_le_bytes());
        assert_eq!(&bytes[9..11], &0_i16.to_le_bytes());
    }

    #[test]
    fn simple_prefix_commands_match_exact_layouts() {
        let poll_detail = build_get_poll_detail_params(987_654_321).unwrap();
        assert_eq!(poll_detail.len(), 19);
        assert_standard_prefix(&poll_detail);
        assert_eq!(&poll_detail[11..19], &987_654_321_i64.to_le_bytes());

        let pin_list = build_get_list_pin_topics_params(555, 12).unwrap();
        assert_eq!(pin_list.len(), 23);
        assert_standard_prefix(&pin_list);
        assert_eq!(&pin_list[11..15], &555_i32.to_le_bytes());
        assert_eq!(&pin_list[15..23], &12_i64.to_le_bytes());

        let friend_list = build_get_friend_board_list_params(202, 7).unwrap();
        assert_eq!(friend_list.len(), 23);
        assert_standard_prefix(&friend_list);
        assert_eq!(&friend_list[11..15], &202_i32.to_le_bytes());
        assert_eq!(&friend_list[15..23], &7_i64.to_le_bytes());

        let lock = build_lock_poll_params(42).unwrap();
        assert_eq!(lock.len(), 19);
        assert_eq!(&lock[11..19], &42_i64.to_le_bytes());

        let share = build_share_poll_params(43).unwrap();
        assert_eq!(share.len(), 19);
        assert_eq!(&share[11..19], &43_i64.to_le_bytes());

        let rem_detail = build_get_reminder_params(77).unwrap();
        assert_eq!(rem_detail.len(), 19);
        assert_eq!(&rem_detail[11..19], &77_i64.to_le_bytes());

        let rem_del = build_remove_reminder_params(88).unwrap();
        assert_eq!(rem_del.len(), 19);
        assert_eq!(&rem_del[11..19], &88_i64.to_le_bytes());
    }

    #[test]
    fn header_exception_commands_omit_expected_fields() {
        // get_list_board (1700/1) omits tracking and at10
        let board = build_get_list_board_params(333, 3, 2, 999, 3);
        assert_eq!(board.len(), 27);
        assert_eq!(board[0], CLIENT_TYPE_IOS);
        assert_eq!(&board[1..5], &CLIENT_VERSION_IOS.to_le_bytes());
        assert_eq!(&board[5..9], &333_i32.to_le_bytes());
        assert_eq!(&board[9..13], &3_i32.to_le_bytes());
        assert_eq!(&board[13..15], &2_i16.to_le_bytes());
        assert_eq!(&board[15..23], &999_i64.to_le_bytes());
        assert_eq!(&board[23..27], &3_i32.to_le_bytes());

        // get_reminder_responses (1756/0) keeps empty tracking, omits at10
        let resp = build_get_reminder_responses_params(12345).unwrap();
        assert_eq!(resp.len(), 17);
        assert_eq!(resp[0], CLIENT_TYPE_IOS);
        assert_eq!(&resp[1..5], &CLIENT_VERSION_IOS.to_le_bytes());
        assert_eq!(&resp[5..9], &0_i32.to_le_bytes());
        assert_eq!(&resp[9..17], &12345_i64.to_le_bytes());
    }

    #[test]
    fn pin_and_unpin_board_topic_preserve_opposite_field_order() {
        let pin = build_pin_board_topic_params(100, 3, 9999).unwrap();
        assert_eq!(pin.len(), 27);
        assert_eq!(&pin[11..15], &100_i32.to_le_bytes());
        assert_eq!(&pin[15..19], &3_i32.to_le_bytes());
        assert_eq!(&pin[19..27], &9999_i64.to_le_bytes());

        let unpin = build_unpin_board_topic_params(100, 9999, 3).unwrap();
        assert_eq!(unpin.len(), 27);
        assert_eq!(&unpin[11..15], &100_i32.to_le_bytes());
        assert_eq!(&unpin[15..23], &9999_i64.to_le_bytes());
        assert_eq!(&unpin[23..27], &3_i32.to_le_bytes());
    }

    #[test]
    fn poll_create_vote_and_add_options_layouts() {
        let opts = vec!["Option A".to_owned(), "Option B".to_owned()];
        let create = build_create_poll_params(&CreatePollInput {
            gid: 77,
            question: "Pick one?",
            options: &opts,
            is_multi: true,
            allow_add: false,
            is_anon: true,
            hide_vote_preview: false,
            is_pin: true,
            end_time_ms: 1_800_000_000_000,
        })
        .unwrap();
        assert_standard_prefix(&create);
        assert_eq!(&create[11..15], &77_i32.to_le_bytes());
        let q_len = i32::from_le_bytes(create[15..19].try_into().unwrap()) as usize;
        assert_eq!(q_len, "Pick one?".len());
        let after_q = 19 + q_len;
        assert_eq!(&create[after_q..after_q + 4], &1_i32.to_le_bytes());
        assert_eq!(
            &create[after_q + 4..after_q + 9],
            &[1_u8, 0_u8, 1_u8, 0_u8, 1_u8]
        );
        assert_eq!(
            &create[after_q + 9..after_q + 17],
            &1_800_000_000_000_i64.to_le_bytes()
        );
        assert_eq!(
            &create[after_q + 17..after_q + 21],
            &2_i32.to_le_bytes()
        );

        let vote = build_vote_poll_params(555, &[10, 20]).unwrap();
        assert_standard_prefix(&vote);
        assert_eq!(&vote[11..19], &555_i64.to_le_bytes());
        assert_eq!(&vote[19..23], &0_i32.to_le_bytes());
        assert_eq!(&vote[23..27], &2_i32.to_le_bytes());
        assert_eq!(&vote[27..35], &10_i64.to_le_bytes());
        assert_eq!(&vote[35..43], &20_i64.to_le_bytes());

        let add = build_add_poll_options_params(
            555,
            &[NewPollOption {
                text: "Opt C".into(),
                checked: true,
            }],
            &[10],
        )
        .unwrap();
        assert_standard_prefix(&add);
        assert_eq!(&add[11..19], &555_i64.to_le_bytes());
        assert_eq!(&add[19..23], &1_i32.to_le_bytes());
        assert_eq!(&add[23..27], &5_i32.to_le_bytes());
        assert_eq!(&add[27..32], b"Opt C");
        assert_eq!(add[32], 1);
        assert_eq!(&add[33..37], &1_i32.to_le_bytes());
        assert_eq!(&add[37..45], &10_i64.to_le_bytes());
    }

    #[test]
    fn kdc_and_vt2_tlv_encoders_emit_expected_tags() {
        let note = build_create_group_note_params(&GroupNoteCreateInput {
            gid: 500,
            title: "Meeting",
            extra: "",
            own_uid: 100,
            need_pin: true,
            emoji: "📢",
            repeat_rule: None,
        })
        .unwrap();
        assert_standard_prefix(&note);
        assert_eq!(&note[11..15], &500_i32.to_le_bytes());
        assert_eq!(note[15], 4); // 4 kdc tags: 5, 4, 0, 6
        assert_eq!(note[16], 5); // first tag is 5

        let rem_1to1 = build_create_1to1_reminder_params(&OneToOneReminderCreateInput {
            friend_uid: 202,
            title: "Call",
            desc: "",
            emoji: "⏰",
            repeat_rule: None,
            start_ms: 1_800_025_200_000,
            end_ms: 1_800_025_200_000,
        })
        .unwrap();
        assert_standard_prefix(&rem_1to1);
        assert_eq!(rem_1to1[11], 7); // 7 vt2 tags: 0, 1, 3, 9, 6, 7, 8
        assert_eq!(rem_1to1[12], 0);
        assert_eq!(&rem_1to1[13..17], &3_i32.to_le_bytes());
        assert_eq!(rem_1to1[17], 1);
        assert_eq!(&rem_1to1[18..20], &1_i16.to_le_bytes());
        assert_eq!(&rem_1to1[20..24], &202_i32.to_le_bytes());
    }

    fn decode_kdc_tlv(mut slice: &[u8]) -> Vec<(u8, serde_json::Value)> {
        let count = slice[0] as usize;
        slice = &slice[1..];
        let mut out = Vec::with_capacity(count);
        for _ in 0..count {
            let tag = slice[0];
            let len = i32::from_le_bytes(slice[1..5].try_into().unwrap()) as usize;
            let val: serde_json::Value =
                serde_json::from_slice(&slice[5..5 + len]).unwrap();
            out.push((tag, val));
            slice = &slice[5 + len..];
        }
        assert!(slice.is_empty());
        out
    }

    #[test]
    fn pin_group_message_encodes_kdc_tlv_and_sender_fallback() {
        let with_sender = build_pin_group_message_params(&GroupMessagePinInput {
            gid: 555,
            title: "Pinned group msg",
            msg_type: 1,
            global_msg_id: "9001",
            client_msg_id: "8001",
            sender_uid: "202",
            sender_name: "Alice",
            thumb: "https://cdn.example/t.jpg",
            extra: r#"{"k":"v"}"#,
            own_uid: 100,
            emoji: "📌",
        })
        .unwrap();
        assert_standard_prefix(&with_sender);
        assert_eq!(&with_sender[11..15], &555_i32.to_le_bytes());
        let tlv = decode_kdc_tlv(&with_sender[15..]);
        assert_eq!(tlv.len(), 4);
        assert_eq!(tlv[0], (5, json!({ "needPin": 1 })));
        assert_eq!(tlv[1], (4, json!({ "emoji": "📌" })));
        assert_eq!(
            tlv[2],
            (
                0,
                json!({
                    "title": "Pinned group msg",
                    "msg_type": 1,
                    "global_msg_id": "9001",
                    "client_msg_id": "8001",
                    "senderUid": "202",
                    "senderName": "Alice",
                    "thumb": "https://cdn.example/t.jpg",
                    "extra": r#"{"k":"v"}"#,
                })
            )
        );
        assert_eq!(tlv[3], (6, json!({ "topicType": TOPIC_TYPE_MESSAGE })));

        let fallback = build_pin_group_message_params(&GroupMessagePinInput {
            gid: 555,
            title: "Own msg",
            msg_type: 1,
            global_msg_id: "9002",
            client_msg_id: "8002",
            sender_uid: "   ",
            sender_name: "",
            thumb: "",
            extra: "",
            own_uid: 100,
            emoji: "",
        })
        .unwrap();
        let fallback_tlv = decode_kdc_tlv(&fallback[15..]);
        assert_eq!(fallback_tlv[2].1["senderUid"], "100");
        assert_eq!(fallback_tlv[3].1["topicType"], TOPIC_TYPE_MESSAGE);
    }
}
