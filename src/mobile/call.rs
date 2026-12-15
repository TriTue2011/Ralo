//! Native iOS 261002 / Android 26.11.02 VoIP socket signaling (cmds 401..=471),
//! binary packet builders, push parser, `MobileCallSignaling`, and VoIP push listener.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, Weak};

use serde_json::{Map, Value, json};

use crate::mobile::{
    crypto::ChatElementFrame,
    login::MobileError,
    transport::MobileSocket,
};

// ---------------------------------------------------------------------------
// 1-1 VoIP commands & subCmds (`ZolaCrypto+Voip.swift`, `ays.java`)
// ---------------------------------------------------------------------------

pub const CMD_CALL_REQUEST: i16 = 401;
pub const SUBCMD_CALL_REQUEST: i8 = 4;

pub const CMD_INCOMING_OR_ANSWER: i16 = 402;
pub const SUBCMD_ANSWER: i8 = 3;

pub const CMD_PEER_ANSWER: i16 = 403;
pub const CMD_CANCEL: i16 = 405;
pub const SUBCMD_CANCEL: i8 = 0;

pub const CMD_FINISH_LOG: i16 = 406;
pub const SUBCMD_FINISH_LOG_V1: i8 = 1;
pub const SUBCMD_FINISH_LOG_V2: i8 = 2;
pub const SUBCMD_FINISH_LOG_V3: i8 = 3;

pub const CMD_RINGING: i16 = 407;
pub const SUBCMD_RINGING: i8 = 0;

pub const CMD_ANSWER_ACK: i16 = 408;
pub const SUBCMD_ANSWER_ACK: i8 = 0;

pub const CMD_END: i16 = 409;
pub const SUBCMD_END: i8 = 0;

pub const CMD_HOLD: i16 = 411;
pub const SUBCMD_HOLD: i8 = 0;

pub const CMD_SWITCH_VIDEO: i16 = 412;
pub const SUBCMD_SWITCH_VIDEO: i8 = 0;

pub const CMD_UNHOLD: i16 = 413;
pub const SUBCMD_UNHOLD: i8 = 0;

pub const CMD_INCOMING_ACK: i16 = 415;
pub const SUBCMD_INCOMING_ACK: i8 = 0;

pub const CMD_ZRTP_REQUEST: i16 = 416;
pub const SUBCMD_ZRTP_VOICE: i8 = 2;
pub const SUBCMD_ZRTP_VIDEO: i8 = 3;

pub const CMD_CAMERA_STATE: i16 = 421;
pub const SUBCMD_CAMERA_STATE: i8 = 0;

pub const CMD_COMMAND_ACK: i16 = 423;
pub const SUBCMD_COMMAND_ACK: i8 = 0;

pub const CMD_PEER_ANSWER_COMPACT: i16 = 424;

pub const CMD_PRESELECT: i16 = 425;
pub const SUBCMD_PRESELECT: i8 = 0;

pub const CMD_MUTE: i16 = 443;
pub const SUBCMD_MUTE: i8 = 0;

// ---------------------------------------------------------------------------
// Group VoIP commands & server pushes (`ays.java:60-560`, `tvs.java:204-439`)
// ---------------------------------------------------------------------------

pub const CMD_GROUP_REQUEST: i16 = 450;
pub const SUBCMD_GROUP_REQUEST: i8 = 0;

pub const CMD_GROUP_INIT: i16 = 451;
pub const SUBCMD_GROUP_INIT: i8 = 0;

pub const CMD_GROUP_RING: i16 = 452;
pub const SUBCMD_GROUP_RING: i8 = 0;

pub const CMD_GROUP_CANCEL: i16 = 453;
pub const SUBCMD_GROUP_CANCEL: i8 = 0;

pub const CMD_GROUP_ANSWER: i16 = 454;
pub const SUBCMD_GROUP_ANSWER: i8 = 0;

pub const CMD_GROUP_END: i16 = 455;
pub const SUBCMD_GROUP_END: i8 = 0;

pub const CMD_GROUP_ADD_USER: i16 = 456;
pub const SUBCMD_GROUP_ADD_USER: i8 = 0;

pub const CMD_GROUP_JOIN: i16 = 457;
pub const SUBCMD_GROUP_JOIN: i8 = 0;

pub const CMD_GROUP_FINISH: i16 = 459;
pub const SUBCMD_GROUP_FINISH: i8 = 0;

pub const CMD_GROUP_PING: i16 = 460;
pub const SUBCMD_GROUP_PING: i8 = 0;

pub const CMD_GROUP_BROADCAST: i16 = 461;
pub const SUBCMD_GROUP_BROADCAST: i8 = 0;

pub const CMD_GROUP_PUSH_MEMBER_STATE: i16 = 462;
pub const CMD_GROUP_PUSH_INVITE: i16 = 465;
pub const CMD_GROUP_PUSH_ANSWER: i16 = 466;
pub const CMD_GROUP_PUSH_CANCEL: i16 = 467;
pub const CMD_GROUP_PUSH_END: i16 = 468;
pub const CMD_GROUP_PUSH_RING: i16 = 469;
pub const CMD_GROUP_PUSH_ADD_USER: i16 = 470;
pub const CMD_GROUP_PUSH_CONFIG: i16 = 471;

/// Returns `true` if `cmd` is an asynchronous VoIP push or status frame.
pub fn is_voip_push(cmd: i16) -> bool {
    matches!(
        cmd,
        CMD_INCOMING_OR_ANSWER
            | CMD_PEER_ANSWER
            | CMD_CANCEL
            | CMD_FINISH_LOG
            | CMD_RINGING
            | CMD_ANSWER_ACK
            | CMD_END
            | CMD_HOLD
            | CMD_SWITCH_VIDEO
            | CMD_UNHOLD
            | CMD_INCOMING_ACK
            | CMD_CAMERA_STATE
            | CMD_PEER_ANSWER_COMPACT
            | CMD_MUTE
            | CMD_GROUP_PUSH_MEMBER_STATE
            | CMD_GROUP_PUSH_INVITE..=CMD_GROUP_PUSH_CONFIG
    )
}

// ---------------------------------------------------------------------------
// Binary encoding & default JSON helpers
// ---------------------------------------------------------------------------

/// Appends `[u16 LE len][UTF-8 bytes]` (`ZolaCrypto+Voip.swift:193`, `p620.java:356`).
pub(crate) fn write_str16(buf: &mut Vec<u8>, s: &str) {
    let bytes = s.as_bytes();
    let mut clamped_len = bytes.len().min(u16::MAX as usize);
    while clamped_len > 0 && clamped_len < bytes.len() && (bytes[clamped_len] & 0xC0) == 0x80 {
        clamped_len -= 1;
    }
    let len = clamped_len as u16;
    buf.extend_from_slice(&len.to_le_bytes());
    if clamped_len > 0 {
        buf.extend_from_slice(&bytes[..clamped_len]);
    }
}

/// Appends `[u32 LE len][UTF-8 bytes]` (`ZolaCrypto+Voip.swift:669`, `p620.java:352`).
pub(crate) fn write_str32(buf: &mut Vec<u8>, s: &str) {
    let bytes = s.as_bytes();
    let len = bytes.len() as u32;
    buf.extend_from_slice(&len.to_le_bytes());
    if !bytes.is_empty() {
        buf.extend_from_slice(bytes);
    }
}

/// Default mobile Opus/48kHz stereo PT 113 codec array (`ZolaCrypto+Voip.swift:16`).
pub(crate) fn default_mobile_codec_json() -> &'static str {
    r##"[{"dynamicFptime":0,"frmPtime":20,"name":"opus/48000/2","payload":113}]"##
}

/// Builds ZolaKit's `makeVoipExtendDataJson` (`ZolaCrypto+Voip.swift:21-108`).
pub(crate) fn default_mobile_extend_data(is_video: bool, rtp: &str, rtcp: &str) -> String {
    default_mobile_extend_data_with_srtp(is_video, rtp, rtcp, 0)
}

/// Builds ZolaKit's `makeVoipExtendDataJson` (`ZolaCrypto+Voip.swift:21-108`) with explicit `srtpMode`.
pub(crate) fn default_mobile_extend_data_with_srtp(
    is_video: bool,
    rtp: &str,
    rtcp: &str,
    srtp_mode: i64,
) -> String {
    let mut map = Map::new();
    map.insert("callType".into(), json!(if is_video { 1 } else { 0 }));
    map.insert("fromNoti".into(), json!(0));
    map.insert("gccAudio".into(), json!(1));
    map.insert("gccMode".into(), json!(1));
    map.insert("gccSVLR".into(), json!(1));
    map.insert("maxFT".into(), json!(60));
    map.insert("negoVidQual".into(), json!(1));
    map.insert("newZrtc".into(), json!(1));
    map.insert("packetMode".into(), json!(2));
    map.insert("platform".into(), json!(1));
    map.insert("rtcpMux".into(), json!(1));
    map.insert("sP2P".into(), json!(0));
    map.insert("select2side".into(), json!(1));
    map.insert("spTcp".into(), json!(1));
    map.insert("srtcp".into(), json!(0));
    map.insert("srtpMode".into(), json!(srtp_mode));
    map.insert("supportCallBusy".into(), json!(1));
    map.insert("tpType".into(), json!(0));
    map.insert("useRelay".into(), json!(1));
    map.insert("ver".into(), json!(1));
    if is_video {
        map.insert("supportHevcDecode".into(), json!(0));
        map.insert(
            "video".into(),
            json!({
                "codec": [{
                    "name": "h264",
                    "payload": 97
                }]
            }),
        );
    }
    let trimmed_rtp = rtp.trim();
    if !trimmed_rtp.is_empty() {
        let trimmed_rtcp = rtcp.trim();
        let resolved_rtcp = if trimmed_rtcp.is_empty() {
            trimmed_rtp
        } else {
            trimmed_rtcp
        };
        map.insert("rtpServerAddr".into(), json!(trimmed_rtp));
        map.insert(
            "serverAddr".into(),
            json!([{
                "bonus": 0,
                "rtcp": resolved_rtcp,
                "rtp": trimmed_rtp,
                "tpType": 0
            }]),
        );
    }
    Value::Object(map).to_string()
}

/// Builds the default `cmd = 407` callee-ringing JSON (`ZolaCrypto+Voip.swift:608-617`).
pub(crate) fn default_ring_json() -> String {
    let ext: Value = serde_json::from_str(&default_mobile_extend_data(false, "", ""))
        .unwrap_or_else(|_| json!({}));
    json!({
        "audioCodec": [{
            "dynamicFptime": 0,
            "frmPtime": 20,
            "name": "opus/48000/2",
            "payload": 113
        }],
        "extendData": ext
    })
    .to_string()
}

fn ring_json_with_srtp(is_video: bool, rtp: &str, rtcp: &str, srtp_mode: i64) -> String {
    if !is_video && rtp.trim().is_empty() && srtp_mode == 0 {
        return default_ring_json();
    }
    let ext: Value = serde_json::from_str(&default_mobile_extend_data_with_srtp(
        is_video,
        rtp,
        rtcp,
        srtp_mode,
    ))
    .unwrap_or_else(|_| json!({}));
    json!({
        "audioCodec": [{
            "dynamicFptime": 0,
            "frmPtime": 20,
            "name": "opus/48000/2",
            "payload": 113
        }],
        "extendData": ext
    })
    .to_string()
}

// ---------------------------------------------------------------------------
// 16 1-1 VoIP binary payload builders
// ---------------------------------------------------------------------------

/// `cmd = 425, subCmd = 0` preselect server (`ZolaCrypto+Voip.swift:143-165`, `ays.java:682-710`).
pub(crate) fn pack_preselect(partner_id: i32, request_id: i32) -> Vec<u8> {
    let mut body = Vec::with_capacity(8);
    body.extend_from_slice(&partner_id.to_le_bytes());
    body.extend_from_slice(&request_id.to_le_bytes());
    body
}

/// `cmd = 401, subCmd = 4` call request (`ZolaCrypto+Voip.swift:168-215`, `ays.java:1462-1509`, `vpd.java:1220,1240`).
/// Writes `callType = if is_video { 3u8 } else { 1u8 }` and `version = 4u8`, and puts `default_mobile_extend_data(is_video, "", "")` in `paramsJson`.
pub(crate) fn pack_call_request(
    partner_id: i32,
    call_id: i32,
    is_video: bool,
    codec: &str,
    source: i32,
    caching_info: &str,
) -> Vec<u8> {
    let effective_codec = if codec.trim().is_empty() {
        default_mobile_codec_json()
    } else {
        codec
    };
    let params_json = default_mobile_extend_data(is_video, "", "");
    let mut body = Vec::with_capacity(
        18 + effective_codec.len() + params_json.len() + caching_info.len(),
    );
    body.push(if is_video { 3_u8 } else { 1_u8 }); // callType: video=3, voice=1 (`vpd.java:1220,1240`)
    body.push(4_u8); // version = 4
    body.extend_from_slice(&partner_id.to_le_bytes());
    body.extend_from_slice(&call_id.to_le_bytes());
    write_str16(&mut body, effective_codec);
    body.extend_from_slice(&source.to_le_bytes());
    write_str16(&mut body, &params_json);
    write_str16(&mut body, caching_info);
    body
}

/// `cmd = 416, subCmd = 2|3` ZRTP request (`ZolaCrypto+Voip.swift:220-271`, `ays.java:1512-1555`).
pub(crate) fn pack_request_zrtp(
    partner_id: i32,
    call_id: i32,
    codec: &str,
    rtp_address: &str,
    rtcp_address: &str,
    session_id: &str,
    extern_data: &str,
    source: i32,
) -> Vec<u8> {
    let effective_codec = if codec.trim().is_empty() {
        default_mobile_codec_json()
    } else {
        codec
    };
    let fallback_sid;
    let resolved_session = if session_id.is_empty() {
        fallback_sid = call_id.to_string();
        fallback_sid.as_str()
    } else {
        session_id
    };
    let mut body = Vec::with_capacity(
        26 + effective_codec.len()
            + rtp_address.len()
            + rtcp_address.len()
            + resolved_session.len()
            + extern_data.len(),
    );
    body.extend_from_slice(&partner_id.to_le_bytes());
    body.extend_from_slice(&call_id.to_le_bytes());
    write_str16(&mut body, effective_codec);
    write_str16(&mut body, rtp_address);
    write_str16(&mut body, rtcp_address);
    write_str16(&mut body, resolved_session);
    body.extend_from_slice(&0_u16.to_le_bytes()); // extraShort1 (`ZolaCrypto+Voip.swift:253`)
    body.extend_from_slice(&0_u16.to_le_bytes()); // extraShort2 (`ZolaCrypto+Voip.swift:254`)
    write_str16(&mut body, extern_data);
    body.extend_from_slice(&source.to_le_bytes());
    body
}

/// `cmd = 402, subCmd = 3` answer/reject call (`ZolaCrypto+Voip.swift:284-334`, `ays.java:1419-1459`).
pub(crate) fn pack_answer_call(
    partner_id: i32,
    status: i8,
    call_id: i32,
    session_id: &str,
    rtp_address: &str,
    rtp_server: &str,
    codec: &str,
    params_json: &str,
) -> Vec<u8> {
    let effective_codec = if status == 0 {
        if codec.trim().is_empty() {
            default_mobile_codec_json()
        } else {
            codec
        }
    } else {
        ""
    };
    let effective_params = if status == 0 { params_json } else { "" };
    let mut body = Vec::with_capacity(
        20 + session_id.len()
            + rtp_address.len()
            + rtp_server.len()
            + effective_codec.len()
            + effective_params.len(),
    );
    body.extend_from_slice(&partner_id.to_le_bytes());
    body.push(status as u8);
    body.extend_from_slice(&call_id.to_le_bytes());
    write_str16(&mut body, session_id);
    write_str16(&mut body, rtp_address);
    write_str16(&mut body, rtp_server);
    write_str16(&mut body, effective_codec);
    write_str16(&mut body, effective_params);
    body
}

/// `cmd = 415, subCmd = 0` confirm incoming invite ACK (`ZolaCrypto+Voip.swift:535-557`, `ays.java:1665-1694`).
pub(crate) fn pack_confirm_incoming_ack(partner_id: i32, call_id: i32) -> Vec<u8> {
    let mut body = Vec::with_capacity(12);
    body.extend_from_slice(&partner_id.to_le_bytes());
    body.extend_from_slice(&call_id.to_le_bytes());
    body.extend_from_slice(&1_i32.to_le_bytes());
    body
}

/// `cmd = 407, subCmd = 0` callee ringing / reject (`ZolaCrypto+Voip.swift:468-500,563-638`, `ays.java:1168-1204`).
pub(crate) fn pack_callee_ringing(
    partner_id: i32,
    call_id: i32,
    status: i32,
    extra: i32,
    json_payload: &str,
) -> Vec<u8> {
    let mut body = Vec::with_capacity(18 + json_payload.len());
    body.extend_from_slice(&partner_id.to_le_bytes());
    body.extend_from_slice(&call_id.to_le_bytes());
    body.extend_from_slice(&status.to_le_bytes());
    body.extend_from_slice(&extra.to_le_bytes());
    write_str16(&mut body, json_payload);
    body
}

/// `cmd = 408, subCmd = 0` answer ACK (`ZolaCrypto+Voip.swift:385-408`, `ays.java:1136-1165`).
pub(crate) fn pack_answer_ack(partner_id: i32, call_id: i32, status: i32) -> Vec<u8> {
    let mut body = Vec::with_capacity(12);
    body.extend_from_slice(&partner_id.to_le_bytes());
    body.extend_from_slice(&call_id.to_le_bytes());
    body.extend_from_slice(&status.to_le_bytes());
    body
}

/// `cmd = 423, subCmd = 0` command ACK (`ZolaCrypto+Voip.swift:412-435`, `ays.java:1207-1236`).
pub(crate) fn pack_command_ack(partner_id: i32, call_id: i32, acked_cmd: i32) -> Vec<u8> {
    let mut body = Vec::with_capacity(12);
    body.extend_from_slice(&partner_id.to_le_bytes());
    body.extend_from_slice(&call_id.to_le_bytes());
    body.extend_from_slice(&acked_cmd.to_le_bytes());
    body
}

/// `cmd = 405, subCmd = 0` cancel ringing call (`ZolaCrypto+Voip.swift:438-465`, `ays.java:162-192`).
pub(crate) fn pack_cancel_call(
    partner_id: i32,
    call_id: i32,
    status: i32,
    is_video: bool,
) -> Vec<u8> {
    let call_type: i32 = if is_video { 3 } else { 2 };
    let mut body = Vec::with_capacity(16);
    body.extend_from_slice(&partner_id.to_le_bytes());
    body.extend_from_slice(&call_id.to_le_bytes());
    body.extend_from_slice(&status.to_le_bytes());
    body.extend_from_slice(&call_type.to_le_bytes());
    body
}

/// `cmd = 409, subCmd = 0` end active call (`ZolaCrypto+Voip.swift:338-381`, `ays.java:1239-1283`).
pub(crate) fn pack_end_call(
    partner_id: i32,
    reason_byte: Option<i8>,
    call_id: i32,
    session_id: &str,
    rtp_address: &str,
    extend_data: &str,
    reason_code: i32,
) -> Vec<u8> {
    let status_byte: i8 = reason_byte.unwrap_or(if reason_code == 2 {
        2
    } else if reason_code == 12 {
        3
    } else {
        0
    });
    let mut body = Vec::with_capacity(
        20 + session_id.len() + rtp_address.len() + extend_data.len(),
    );
    body.extend_from_slice(&partner_id.to_le_bytes());
    body.push(status_byte as u8);
    body.extend_from_slice(&call_id.to_le_bytes());
    write_str16(&mut body, session_id);
    write_str16(&mut body, rtp_address);
    write_str16(&mut body, extend_data);
    body.extend_from_slice(&reason_code.to_le_bytes());
    body
}

/// `cmd = 406, subCmd = 1|2|3` finish call log (`ZolaCrypto+Voip.swift:641-686`, `sqs.java:127-167`, `ays.java:195-208`).
/// Uses `write_str32` for `stats_json` when `protocol_ver == 3`.
pub(crate) fn pack_finish_call_log(
    partner_id: i32,
    status: i32,
    duration_secs: i32,
    call_id: i32,
    protocol_ver: i32,
    send_type: i32,
    stats_json: &str,
    timestamp_ms: i64,
) -> Vec<u8> {
    let mut body = Vec::with_capacity(40 + stats_json.len());
    body.extend_from_slice(&partner_id.to_le_bytes());
    body.extend_from_slice(&status.to_le_bytes());
    body.extend_from_slice(&duration_secs.to_le_bytes());
    body.extend_from_slice(&call_id.to_le_bytes());
    body.extend_from_slice(&protocol_ver.to_le_bytes());
    if protocol_ver == 3 {
        body.extend_from_slice(&send_type.to_le_bytes());
        write_str32(&mut body, stats_json);
    }
    body.extend_from_slice(&timestamp_ms.to_le_bytes());
    body
}

/// Maps `protocol_ver` to `cmd = 406` `subCmd` (`ZolaCrypto+Voip.swift:653-658`).
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) fn finish_call_log_sub_cmd(protocol_ver: i32) -> i8 {
    match protocol_ver {
        3 => SUBCMD_FINISH_LOG_V3,
        2 => SUBCMD_FINISH_LOG_V2,
        _ => SUBCMD_FINISH_LOG_V1,
    }
}

/// `cmd = 411, subCmd = 0` hold call (`ays.java:1286-1315`).
pub(crate) fn pack_hold_call(partner_id: i32, call_id: i32, status: i32) -> Vec<u8> {
    let mut body = Vec::with_capacity(12);
    body.extend_from_slice(&partner_id.to_le_bytes());
    body.extend_from_slice(&call_id.to_le_bytes());
    body.extend_from_slice(&status.to_le_bytes());
    body
}

/// `cmd = 413, subCmd = 0` resume/unhold call (`ays.java:1633-1662`).
pub(crate) fn pack_resume_call(partner_id: i32, call_id: i32, status: i32) -> Vec<u8> {
    let mut body = Vec::with_capacity(12);
    body.extend_from_slice(&partner_id.to_le_bytes());
    body.extend_from_slice(&call_id.to_le_bytes());
    body.extend_from_slice(&status.to_le_bytes());
    body
}

/// `cmd = 412, subCmd = 0` switch audio to video (`ays.java:1009-1033`).
pub(crate) fn pack_switch_to_video(partner_id: i32, call_id: i32, status: i32) -> Vec<u8> {
    let mut body = Vec::with_capacity(12);
    body.extend_from_slice(&partner_id.to_le_bytes());
    body.extend_from_slice(&call_id.to_le_bytes());
    body.extend_from_slice(&status.to_le_bytes());
    body
}

/// `cmd = 421, subCmd = 0` camera state / interact call (`ZolaCrypto+Voip.swift:504-530`, `ays.java:1351-1384`).
pub(crate) fn pack_interact_camera_with_extra(
    partner_id: i32,
    call_id: i32,
    is_camera_on: bool,
    extra_json: &str,
    reason: i32,
) -> Vec<u8> {
    let status: i32 = if is_camera_on { 1 } else { 0 };
    let mut body = Vec::with_capacity(18 + extra_json.len());
    body.extend_from_slice(&partner_id.to_le_bytes());
    body.extend_from_slice(&call_id.to_le_bytes());
    body.extend_from_slice(&status.to_le_bytes());
    write_str16(&mut body, extra_json);
    body.extend_from_slice(&reason.to_le_bytes());
    body
}

/// `cmd = 421, subCmd = 0` camera state / interact call (`ZolaCrypto+Voip.swift:504-530`, `ays.java:1351-1384`).
pub(crate) fn pack_interact_camera(
    partner_id: i32,
    call_id: i32,
    is_camera_on: bool,
    reason: i32,
) -> Vec<u8> {
    pack_interact_camera_with_extra(partner_id, call_id, is_camera_on, "", reason)
}

/// `cmd = 443, subCmd = 0` mute call (`ays.java:1387-1416`).
pub(crate) fn pack_mute_call(partner_id: i32, call_id: i32, mute: i32) -> Vec<u8> {
    let mut body = Vec::with_capacity(12);
    body.extend_from_slice(&partner_id.to_le_bytes());
    body.extend_from_slice(&call_id.to_le_bytes());
    body.extend_from_slice(&mute.to_le_bytes());
    body
}

// ---------------------------------------------------------------------------
// 11 Group VoIP binary payload builders (`ays.java:60-560`, `fxs.java`, `ows.java`)
// ---------------------------------------------------------------------------

/// `cmd = 450, subCmd = 0` group call request (`ays.java:458-495`, `ows.java:544-558`).
pub(crate) fn pack_group_request_call(
    call_id: i32,
    call_type: u8,
    to_ids_json: &str,
    max_users: u16,
    source: i32,
    extra_json: &str,
) -> Vec<u8> {
    let mut body = Vec::with_capacity(16 + to_ids_json.len() + extra_json.len());
    body.extend_from_slice(&call_id.to_le_bytes());
    body.push(call_type);
    write_str16(&mut body, to_ids_json);
    body.extend_from_slice(&max_users.to_le_bytes());
    body.extend_from_slice(&source.to_le_bytes());
    body.push(1_u8);
    write_str16(&mut body, extra_json);
    body
}

/// `cmd = 451, subCmd = 0` group init ZRTP (`ays.java:360-390`, `ows.java:360-367`).
/// Wire: `[hostUid:u32LE][str16 session][callId:u32LE][callType:u8][str16 zrtpInfoJson][str16 toIdsJson]`.
pub(crate) fn pack_group_init_call(
    user_id: i32,
    session_id: &str,
    call_id: i32,
    call_type: u8,
    zrtp_info_json: &str,
    to_ids_json: &str,
) -> Vec<u8> {
    let mut body =
        Vec::with_capacity(15 + session_id.len() + zrtp_info_json.len() + to_ids_json.len());
    body.extend_from_slice(&user_id.to_le_bytes());
    write_str16(&mut body, session_id);
    body.extend_from_slice(&call_id.to_le_bytes());
    body.push(call_type);
    write_str16(&mut body, zrtp_info_json);
    write_str16(&mut body, to_ids_json);
    body
}

/// `cmd = 452, subCmd = 0` group ringing (`ays.java:533-560`, `fxs.java:170`).
pub(crate) fn pack_group_ring_ring(
    call_id: i32,
    own_uid: i32,
    host_call: i32,
    status: u8,
    data_json: &str,
) -> Vec<u8> {
    let mut body = Vec::with_capacity(15 + data_json.len());
    body.extend_from_slice(&call_id.to_le_bytes());
    body.extend_from_slice(&own_uid.to_le_bytes());
    body.extend_from_slice(&host_call.to_le_bytes());
    body.push(status);
    write_str16(&mut body, data_json);
    body
}

/// `cmd = 453, subCmd = 0` group cancel call (`ays.java:298-326`, `fxs.java:859`).
pub(crate) fn pack_group_cancel_call(
    host_call: i32,
    call_id: i32,
    own_uid: i32,
    to_ids_json: &str,
    extra_json: &str,
) -> Vec<u8> {
    let mut body = Vec::with_capacity(16 + to_ids_json.len() + extra_json.len());
    body.extend_from_slice(&host_call.to_le_bytes());
    body.extend_from_slice(&call_id.to_le_bytes());
    body.extend_from_slice(&own_uid.to_le_bytes());
    write_str16(&mut body, to_ids_json);
    write_str16(&mut body, extra_json);
    body
}

/// `cmd = 454, subCmd = 0` group answer call (`ays.java:267-295`, `ows.java:516`).
pub(crate) fn pack_group_answer_call(
    host_call: i32,
    call_id: i32,
    own_uid: i32,
    to_ids_json: &str,
    extra_json: &str,
) -> Vec<u8> {
    let mut body = Vec::with_capacity(16 + to_ids_json.len() + extra_json.len());
    body.extend_from_slice(&host_call.to_le_bytes());
    body.extend_from_slice(&call_id.to_le_bytes());
    body.extend_from_slice(&own_uid.to_le_bytes());
    write_str16(&mut body, to_ids_json);
    write_str16(&mut body, extra_json);
    body
}

/// `cmd = 455, subCmd = 0` group end call (`ays.java:329-357`, `fxs.java:1226`, `ows.java:353`).
pub(crate) fn pack_group_end_call(
    call_id: i32,
    host_call: i32,
    own_uid: i32,
    call_type: u8,
    max_users: u16,
    extra_json: &str,
) -> Vec<u8> {
    let mut body = Vec::with_capacity(17 + extra_json.len());
    body.extend_from_slice(&call_id.to_le_bytes());
    body.extend_from_slice(&host_call.to_le_bytes());
    body.extend_from_slice(&own_uid.to_le_bytes());
    body.push(call_type);
    body.extend_from_slice(&max_users.to_le_bytes());
    write_str16(&mut body, extra_json);
    body
}

/// `cmd = 456, subCmd = 0` group add user (`ays.java:233-264`, `fxs.java:1303`, `ows.java:312`).
pub(crate) fn pack_group_add_user(
    own_uid: i32,
    session_id: &str,
    call_id: i32,
    host_call: i32,
    call_type: u8,
    extend_json: &str,
    to_ids_json: &str,
) -> Vec<u8> {
    let mut body =
        Vec::with_capacity(19 + session_id.len() + extend_json.len() + to_ids_json.len());
    body.extend_from_slice(&own_uid.to_le_bytes());
    write_str16(&mut body, session_id);
    body.extend_from_slice(&call_id.to_le_bytes());
    body.extend_from_slice(&host_call.to_le_bytes());
    body.push(call_type);
    write_str16(&mut body, extend_json);
    write_str16(&mut body, to_ids_json);
    body
}

/// `cmd = 457, subCmd = 0` group join (`ays.java:393-423`, `ows.java:468-470`, `tvs.java:292`).
pub(crate) fn pack_group_join(
    call_id: i32,
    host_call: i32,
    own_uid: i32,
    source: i32,
    video_state: i32,
    extra_json: &str,
) -> Vec<u8> {
    let mut body = Vec::with_capacity(27 + extra_json.len());
    body.extend_from_slice(&call_id.to_le_bytes());
    body.extend_from_slice(&host_call.to_le_bytes());
    body.extend_from_slice(&own_uid.to_le_bytes());
    body.push(0_u8);
    body.extend_from_slice(&source.to_le_bytes());
    body.extend_from_slice(&0_i32.to_le_bytes());
    body.extend_from_slice(&video_state.to_le_bytes());
    write_str16(&mut body, extra_json);
    body
}

/// `cmd = 459, subCmd = 0` group finish log (`ays.java:498-530`, `ows.java:163-167`).
pub(crate) fn pack_group_finish_log(
    call_id: i32,
    own_uid: i32,
    codec: &str,
    status: i32,
    duration_secs: i32,
    host_call: i32,
    join_time_ms: i64,
    extra_json: &str,
    log_type: u8,
) -> Vec<u8> {
    let mut body = Vec::with_capacity(33 + codec.len() + extra_json.len());
    body.extend_from_slice(&call_id.to_le_bytes());
    body.extend_from_slice(&own_uid.to_le_bytes());
    write_str16(&mut body, codec);
    body.extend_from_slice(&status.to_le_bytes());
    body.extend_from_slice(&duration_secs.to_le_bytes());
    body.extend_from_slice(&host_call.to_le_bytes());
    body.extend_from_slice(&join_time_ms.to_le_bytes());
    write_str16(&mut body, extra_json);
    body.push(log_type);
    body
}

/// `cmd = 460, subCmd = 0` group ping (`ays.java:426-455`, `ows.java:493`).
/// Writes `call_state as u8` so `-1_i8` becomes `0xFF`.
pub(crate) fn pack_group_ping(
    host_call: i32,
    call_id: i32,
    own_uid: i32,
    call_state: i8,
    audio_state: u8,
    video_state: u8,
    extra_json: &str,
) -> Vec<u8> {
    let mut body = Vec::with_capacity(17 + extra_json.len());
    body.extend_from_slice(&host_call.to_le_bytes());
    body.extend_from_slice(&call_id.to_le_bytes());
    body.extend_from_slice(&own_uid.to_le_bytes());
    body.push(call_state as u8);
    body.push(audio_state);
    body.push(video_state);
    write_str16(&mut body, extra_json);
    body
}

/// `cmd = 461, subCmd = 0` group broadcast state (`ays.java:60-89`, `ows.java:502`).
pub(crate) fn pack_group_broadcast_state(
    host_call: i32,
    call_id: i32,
    own_uid: i32,
    call_state: i8,
    audio_state: u8,
    video_state: u8,
    extra_json: &str,
) -> Vec<u8> {
    let mut body = Vec::with_capacity(17 + extra_json.len());
    body.extend_from_slice(&host_call.to_le_bytes());
    body.extend_from_slice(&call_id.to_le_bytes());
    body.extend_from_slice(&own_uid.to_le_bytes());
    body.push(call_state as u8);
    body.push(audio_state);
    body.push(video_state);
    write_str16(&mut body, extra_json);
    body
}

// ---------------------------------------------------------------------------
// JSON & binary extraction helpers for VoIP pushes & responses
// ---------------------------------------------------------------------------

fn json_as_i64(val: &Value) -> Option<i64> {
    match val {
        Value::Number(n) => n
            .as_i64()
            .or_else(|| n.as_u64().and_then(|u| i64::try_from(u).ok()))
            .or_else(|| n.as_f64().map(|f| f as i64)),
        Value::String(s) => s.trim().parse::<i64>().ok(),
        _ => None,
    }
}

fn json_opt_i64(val: Option<&Value>) -> Option<i64> {
    val.and_then(json_as_i64)
}

fn json_text(val: Option<&Value>) -> Option<String> {
    match val? {
        Value::String(s) => {
            let trimmed = s.trim();
            (!trimmed.is_empty()).then(|| trimmed.to_owned())
        }
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

fn parse_dict_val(raw: Option<&Value>) -> Option<Map<String, Value>> {
    match raw? {
        Value::Object(map) => Some(map.clone()),
        Value::String(s) => {
            let trimmed = s.trim();
            if trimmed.is_empty() {
                return None;
            }
            serde_json::from_str::<Value>(trimmed)
                .ok()
                .and_then(|v| v.as_object().cloned())
        }
        _ => None,
    }
}

fn json_string_or_obj(val: Option<&Value>) -> String {
    match val {
        Some(Value::String(s)) => s.trim().to_owned(),
        Some(v @ Value::Object(_)) => v.to_string(),
        _ => String::new(),
    }
}

fn json_array_or_str(val: Option<&Value>) -> String {
    match val {
        Some(v @ Value::Array(_)) => v.to_string(),
        Some(Value::String(s)) => {
            let trimmed = s.trim();
            if trimmed.is_empty() {
                "[]".to_owned()
            } else {
                trimmed.to_owned()
            }
        }
        _ => "[]".to_owned(),
    }
}

fn extract_first_server_addr(raw: Option<&Value>, key: &str) -> String {
    extract_first_server_addr_depth(raw, key, 4)
}

fn extract_first_server_addr_depth(raw: Option<&Value>, key: &str, depth: usize) -> String {
    if depth == 0 {
        return String::new();
    }
    let Some(val) = raw else {
        return String::new();
    };
    match val {
        Value::Array(items) => {
            for item in items {
                if let Some(s) = item.as_str() {
                    let t = s.trim();
                    if !t.is_empty() {
                        return t.to_owned();
                    }
                } else if let Some(obj) = item.as_object() {
                    if let Some(direct) = json_text(obj.get(key)) {
                        return direct;
                    }
                    let alt_key = if key == "rtcp" { "rtcpaddr" } else { "rtpaddr" };
                    if let Some(alt) = json_text(obj.get(alt_key)) {
                        return alt;
                    }
                    let ip_key = if key == "rtcp" { "rtcpIP" } else { "rtpIP" };
                    let ip = json_text(
                        obj.get("ip")
                            .or_else(|| obj.get("host"))
                            .or_else(|| obj.get(ip_key))
                            .or_else(|| obj.get("rtp")),
                    )
                    .unwrap_or_default();
                    let port_key = if key == "rtcp" { "rtcpPort" } else { "rtpPort" };
                    let port = json_opt_i64(obj.get("port").or_else(|| obj.get(port_key))).unwrap_or(0);
                    if !ip.is_empty() {
                        return if port > 0 && !ip.contains(':') {
                            format!("{ip}:{port}")
                        } else {
                            ip
                        };
                    }
                }
            }
            String::new()
        }
        Value::String(s) => {
            let trimmed = s.trim();
            if trimmed.is_empty() {
                return String::new();
            }
            if let Ok(parsed) = serde_json::from_str::<Value>(trimmed) {
                return extract_first_server_addr_depth(Some(&parsed), key, depth - 1);
            }
            String::new()
        }
        Value::Object(obj) => {
            let direct_key = if key == "rtcp" {
                "rtcpServerAddr"
            } else {
                "rtpServerAddr"
            };
            if let Some(direct) = json_text(obj.get(direct_key)) {
                return direct;
            }
            let addr = extract_first_server_addr_depth(
                obj.get("serverAddr").or_else(|| obj.get("servers")),
                key,
                depth - 1,
            );
            if !addr.is_empty() {
                return addr;
            }
            String::new()
        }
        _ => String::new(),
    }
}

fn extract_rtp_address(data: &Map<String, Value>) -> String {
    for k in ["rtpIP", "rtpAddress", "rtpAddr", "rtpServer"] {
        if let Some(s) = json_text(data.get(k)) {
            return s;
        }
    }
    for k in [
        "zrtcConfig",
        "extendData",
        "servers",
        "zrtpServers",
        "serverAddr",
    ] {
        let found = extract_first_server_addr(data.get(k), "rtp");
        if !found.is_empty() {
            return found;
        }
    }
    String::new()
}

fn extract_rtcp_address(data: &Map<String, Value>, rtp_fallback: &str) -> String {
    for k in ["rtcpIP", "rtcpAddress", "rtcpAddr", "rtcpServer"] {
        if let Some(s) = json_text(data.get(k)) {
            return s;
        }
    }
    for k in [
        "zrtcConfig",
        "extendData",
        "servers",
        "zrtpServers",
        "serverAddr",
    ] {
        let found = extract_first_server_addr(data.get(k), "rtcp");
        if !found.is_empty() {
            return found;
        }
    }
    rtp_fallback.to_owned()
}

fn extract_extend_data_str(data: &Map<String, Value>) -> String {
    let direct = json_string_or_obj(data.get("extendData"));
    if !direct.is_empty() {
        return direct;
    }
    if let Some(extra) = parse_dict_val(data.get("extraData")) {
        let nested = json_string_or_obj(extra.get("extendData"));
        if !nested.is_empty() {
            return nested;
        }
        if extra.contains_key("p2p") {
            return Value::Object(extra).to_string();
        }
    }
    String::new()
}

fn is_incoming_invite_video(sub_cmd: i8, data: &Map<String, Value>) -> bool {
    let ext = parse_dict_val(data.get("extendData")).or_else(|| {
        parse_dict_val(data.get("extraData"))
            .and_then(|extra| parse_dict_val(extra.get("extendData")))
    });
    if let Some(ref ext_map) = ext {
        if let Some(mode) = json_opt_i64(ext_map.get("callType")) {
            if mode == 0 || mode == 1 {
                return mode == 1;
            }
        }
    }
    if json_opt_i64(data.get("isVideo")) == Some(1) || sub_cmd == 4 {
        return true;
    }
    let outer_call_type = json_opt_i64(data.get("callType").or_else(|| data.get("type"))).unwrap_or(0);
    if outer_call_type == 4 {
        return true;
    }
    if data.get("video").is_some_and(|v| !v.is_null())
        || data.get("videoCodec").is_some_and(|v| !v.is_null())
    {
        return true;
    }
    if let Some(ref ext_map) = ext {
        if ext_map.get("video").is_some_and(|v| !v.is_null())
            || ext_map.get("videoCodec").is_some_and(|v| !v.is_null())
        {
            return true;
        }
    }
    false
}

/// Ensures `opus/16000/1` PT 112 is present for `CallService::answer_with` (`relay::negotiate_codec_with`)
/// while preserving any offered `opus/48000/2` PT 113 entry.
fn normalize_incoming_codec(raw: Option<&Value>) -> String {
    let fallback_pt112 = || {
        json!({
            "dynamicFptime": 0,
            "frmPtime": 20,
            "name": "opus/16000/1",
            "payload": 112
        })
    };
    let mut arr = match raw {
        Some(Value::Array(items)) => items.clone(),
        Some(Value::String(s)) => {
            let trimmed = s.trim();
            if trimmed.is_empty() {
                Vec::new()
            } else if let Ok(Value::Array(items)) = serde_json::from_str::<Value>(trimmed) {
                items
            } else {
                serde_json::from_str::<Vec<Value>>(default_mobile_codec_json()).unwrap_or_default()
            }
        }
        _ => Vec::new(),
    };
    let has_pt112 = arr
        .iter()
        .any(|entry| crate::calls::relay::parse_codec_tuple(entry).is_some());
    if !has_pt112 {
        arr.push(fallback_pt112());
    }
    Value::Array(arr).to_string()
}

fn flag_is_one(val: Option<&Value>) -> bool {
    match val {
        Some(Value::Number(n)) => n.as_i64() == Some(1) || n.as_u64() == Some(1),
        Some(Value::String(s)) => s.trim() == "1" || s.trim().eq_ignore_ascii_case("true"),
        Some(Value::Bool(b)) => *b,
        _ => false,
    }
}

fn read_i32_le(bytes: &[u8], off: usize) -> Option<i32> {
    let end = off.checked_add(4)?;
    let slice = bytes.get(off..end)?;
    Some(i32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]]))
}

fn read_u32_le(bytes: &[u8], off: usize) -> Option<u32> {
    let end = off.checked_add(4)?;
    let slice = bytes.get(off..end)?;
    Some(u32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]]))
}

fn read_u16_le(bytes: &[u8], off: usize) -> Option<u16> {
    let end = off.checked_add(2)?;
    let slice = bytes.get(off..end)?;
    Some(u16::from_le_bytes([slice[0], slice[1]]))
}

// ---------------------------------------------------------------------------
// Incoming VoIP push parser (`ZolaVoipSocket.swift:283-606, 1650-1940`)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Default)]
pub(crate) struct VoipContextUpdate {
    pub call_id: u32,
    pub partner_uid: i64,
    pub session_id: String,
    pub rtp_address: String,
    pub rtcp_address: String,
    pub extend_data: String,
    pub is_video: Option<bool>,
    pub is_incoming: bool,
    pub overwrite_relay: bool,
}

#[derive(Debug, Clone)]
pub(crate) struct ParsedVoipPush {
    #[cfg_attr(not(test), allow(dead_code))]
    pub cmd: i16,
    #[cfg_attr(not(test), allow(dead_code))]
    pub sub_cmd: i8,
    #[cfg_attr(not(test), allow(dead_code))]
    pub call_id: u32,
    #[cfg_attr(not(test), allow(dead_code))]
    pub partner_uid: i64,
    pub auto_ack_415: Option<(i32, i32)>,
    pub auto_ack_423: Option<(i32, i32, i32)>,
    pub mark_received_408: Option<u32>,
    pub mark_peer_video: Option<u32>,
    pub context_update: Option<VoipContextUpdate>,
    pub controls_batch: Option<Value>,
    pub sse_event: Option<Value>,
}

/// Parses an inbound `ChatElementFrame` carrying a VoIP signaling push or server ACK.
pub(crate) fn parse_voip_push(
    frame: &ChatElementFrame,
    self_uid: i64,
) -> Option<ParsedVoipPush> {
    if !is_voip_push(frame.cmd) {
        return None;
    }
    let body = if frame.decoded_body_data.is_empty() {
        &frame.body_data
    } else {
        &frame.decoded_body_data
    };

    // Ignore transport receipt ACKs (`ZolaVoipSocket.swift:1650, 1699-1708`):
    // drop ALL `msg_type == 3` frames unless `CMD_ANSWER_ACK`, `CMD_PEER_ANSWER`,
    // `CMD_PEER_ANSWER_COMPACT`, or non-empty `CMD_RINGING` (this also supersedes the
    // `CMD_INCOMING_OR_ANSWER (402)` `msg_type == 3, sub_cmd == 3` self-ACK check).
    if frame.msg_type == 4 && frame.ret_code == 0 && body.is_empty() {
        return None;
    }
    if frame.msg_type == 3
        && !matches!(
            frame.cmd,
            CMD_ANSWER_ACK | CMD_PEER_ANSWER | CMD_PEER_ANSWER_COMPACT
        )
        && !(frame.cmd == CMD_RINGING && !body.is_empty())
    {
        return None;
    }

    let direct_json: Option<Value> = serde_json::from_slice::<Value>(body).ok();
    let tail_json: Option<Value> = if direct_json.is_none()
        && matches!(frame.cmd, CMD_RINGING | CMD_PEER_ANSWER)
        && body.len() > 18
    {
        let tail_len = read_u16_le(body, 16).unwrap_or(0) as usize;
        let slice = if tail_len > 0 && body.len() >= 18 + tail_len {
            &body[18..18 + tail_len]
        } else {
            &body[18..]
        };
        serde_json::from_slice::<Value>(slice).ok()
    } else {
        None
    };

    let json_val = direct_json.as_ref().or(tail_json.as_ref());
    let json_obj = json_val.and_then(Value::as_object);
    let data_map: Map<String, Value> = json_obj
        .and_then(|o| o.get("data").and_then(Value::as_object))
        .or(json_obj)
        .cloned()
        .unwrap_or_default();

    let error_code = json_obj
        .and_then(|o| json_opt_i64(o.get("error_code").or_else(|| o.get("err")).or_else(|| o.get("e"))))
        .unwrap_or(frame.ret_code as i64);

    let (bin_partner_uid, bin_call_id) =
        if frame.cmd == CMD_FINISH_LOG && direct_json.is_none() && body.len() >= 16 {
            let p = read_u32_le(body, 0).map(i64::from).unwrap_or(0);
            let c = read_u32_le(body, 12).unwrap_or(0);
            (p, c)
        } else if direct_json.is_none() && body.len() >= 8 {
            let p = read_u32_le(body, 0).map(i64::from).unwrap_or(0);
            let c = read_u32_le(body, 4).unwrap_or(0);
            (p, c)
        } else {
            (0, 0)
        };

    let call_id = json_opt_i64(
        data_map
            .get("id")
            .or_else(|| data_map.get("callId"))
            .or_else(|| data_map.get("call_id")),
    )
    .and_then(|n| u32::try_from(n).ok())
    .filter(|&id| id > 0)
    .unwrap_or(bin_call_id);

    let valid_partner = |c: i64| -> Option<i64> { (c > 0 && c != self_uid).then_some(c) };
    let unsigned_src_id = i64::from(u32::from_le_bytes(frame.src_id.to_le_bytes()));
    let partner_uid = [
        json_opt_i64(data_map.get("partnerId")).and_then(valid_partner),
        json_opt_i64(data_map.get("callerId")).and_then(valid_partner),
        json_opt_i64(data_map.get("fromId")).and_then(valid_partner),
        json_opt_i64(data_map.get("uidFrom")).and_then(valid_partner),
        json_opt_i64(data_map.get("calleeId")).and_then(valid_partner),
        json_opt_i64(data_map.get("toId")).and_then(valid_partner),
        valid_partner(bin_partner_uid),
        json_opt_i64(data_map.get("hostCall")).and_then(valid_partner),
        valid_partner(unsigned_src_id),
    ]
    .into_iter()
    .flatten()
    .next()
    .unwrap_or(0);

    let needs_ack = [
        data_map.get("needACK"),
        data_map.get("neekACK"),
        data_map.get("needAck"),
        json_obj.and_then(|o| o.get("needACK")),
        json_obj.and_then(|o| o.get("neekACK")),
        json_obj.and_then(|o| o.get("needAck")),
    ]
    .into_iter()
    .any(flag_is_one);

    let auto_ack_423 = if needs_ack && call_id != 0 && partner_uid > 0 {
        Some((partner_uid as i32, call_id as i32, frame.cmd as i32))
    } else {
        None
    };

    let wrap_batch = |ctrl_data: Value| -> Value {
        json!({
            "controls": [{
                "content": {
                    "act_type": "voip",
                    "data": ctrl_data
                }
            }]
        })
    };

    match frame.cmd {
        CMD_INCOMING_OR_ANSWER => {
            if error_code != 0 || call_id == 0 || partner_uid <= 0 {
                return None;
            }
            let is_video = is_incoming_invite_video(frame.sub_cmd, &data_map);
            let caller_name = [
                json_text(data_map.get("Dname")),
                json_text(data_map.get("dName")),
                json_text(data_map.get("callerName")),
                json_text(data_map.get("displayName")),
                json_text(data_map.get("name")),
            ]
            .into_iter()
            .flatten()
            .next()
            .unwrap_or_default();

            let rtp = extract_rtp_address(&data_map);
            let rtcp = extract_rtcp_address(&data_map, &rtp);
            let sess_id = json_text(
                data_map
                    .get("sessId")
                    .or_else(|| data_map.get("sessionId"))
                    .or_else(|| data_map.get("session")),
            )
            .unwrap_or_default();
            let extend_data = extract_extend_data_str(&data_map);
            let normalized_codec = normalize_incoming_codec(data_map.get("codec"));

            let mut ctrl = data_map.clone();
            ctrl.insert("act".into(), json!("request"));
            ctrl.insert("callId".into(), json!(call_id));
            ctrl.insert("callerId".into(), json!(partner_uid.to_string()));
            ctrl.insert("uidFrom".into(), json!(partner_uid.to_string()));
            if self_uid > 0 {
                ctrl.insert("uidTo".into(), json!(self_uid.to_string()));
            }
            if !caller_name.is_empty() {
                ctrl.insert("callerName".into(), json!(caller_name));
            }
            ctrl.insert("callType".into(), json!(if is_video { 1 } else { 0 }));
            ctrl.insert("codec".into(), json!(normalized_codec));
            if !rtp.is_empty() {
                ctrl.insert("rtpAddress".into(), json!(rtp));
            }
            if !rtcp.is_empty() {
                ctrl.insert("rtcpAddress".into(), json!(rtcp));
            }
            if !sess_id.is_empty() {
                ctrl.insert("session".into(), json!(sess_id));
                ctrl.insert("sessId".into(), json!(sess_id));
            }

            Some(ParsedVoipPush {
                cmd: frame.cmd,
                sub_cmd: frame.sub_cmd,
                call_id,
                partner_uid,
                auto_ack_415: Some((partner_uid as i32, call_id as i32)),
                auto_ack_423,
                mark_received_408: None,
                mark_peer_video: None,
                context_update: Some(VoipContextUpdate {
                    call_id,
                    partner_uid,
                    session_id: sess_id,
                    rtp_address: rtp,
                    rtcp_address: rtcp,
                    extend_data,
                    is_video: Some(is_video),
                    is_incoming: true,
                    overwrite_relay: true,
                }),
                controls_batch: Some(wrap_batch(Value::Object(ctrl))),
                sse_event: None,
            })
        }

        CMD_PEER_ANSWER | CMD_PEER_ANSWER_COMPACT => {
            if call_id == 0 {
                return None;
            }
            let status = json_opt_i64(data_map.get("status")).unwrap_or_else(|| {
                if direct_json.is_none() && body.len() >= 12 {
                    i64::from(read_i32_le(body, 8).unwrap_or(0))
                } else if error_code == 0 {
                    0
                } else {
                    error_code
                }
            });
            let act = if error_code == 0 && status == 0 {
                "answer"
            } else if status == 6 {
                "busy"
            } else {
                "reject"
            };
            let mut ctrl = data_map.clone();
            ctrl.insert("act".into(), json!(act));
            ctrl.insert("callId".into(), json!(call_id));
            ctrl.insert("status".into(), json!(status));

            let rtp = extract_rtp_address(&data_map);
            let rtcp = extract_rtcp_address(&data_map, &rtp);
            let sess_id = json_text(
                data_map
                    .get("sessId")
                    .or_else(|| data_map.get("sessionId"))
                    .or_else(|| data_map.get("session")),
            )
            .unwrap_or_default();
            let extend_data = extract_extend_data_str(&data_map);
            let ctx = (!extend_data.is_empty() || !rtp.is_empty() || !sess_id.is_empty()).then(
                || VoipContextUpdate {
                    call_id,
                    partner_uid,
                    session_id: sess_id,
                    rtp_address: rtp,
                    rtcp_address: rtcp,
                    extend_data,
                    is_video: None,
                    is_incoming: false,
                    overwrite_relay: false,
                },
            );

            Some(ParsedVoipPush {
                cmd: frame.cmd,
                sub_cmd: frame.sub_cmd,
                call_id,
                partner_uid,
                auto_ack_415: None,
                auto_ack_423,
                mark_received_408: None,
                mark_peer_video: None,
                context_update: ctx,
                controls_batch: Some(wrap_batch(Value::Object(ctrl))),
                sse_event: None,
            })
        }

        CMD_CANCEL => {
            if call_id == 0 {
                return None;
            }
            let mut ctrl = data_map.clone();
            ctrl.insert("act".into(), json!("cancel"));
            ctrl.insert("callId".into(), json!(call_id));
            if partner_uid > 0 {
                ctrl.entry("callerId").or_insert_with(|| json!(partner_uid.to_string()));
            }
            Some(ParsedVoipPush {
                cmd: frame.cmd,
                sub_cmd: frame.sub_cmd,
                call_id,
                partner_uid,
                auto_ack_415: None,
                auto_ack_423,
                mark_received_408: None,
                mark_peer_video: None,
                context_update: None,
                controls_batch: Some(wrap_batch(Value::Object(ctrl))),
                sse_event: None,
            })
        }

        CMD_RINGING => {
            if call_id == 0 {
                return None;
            }
            let ring_status = json_opt_i64(data_map.get("status")).unwrap_or_else(|| {
                if direct_json.is_none() && body.len() >= 12 {
                    i64::from(read_i32_le(body, 8).unwrap_or(0))
                } else {
                    0
                }
            });
            let act = if error_code != 0 {
                "reject"
            } else if ring_status == 6 {
                "busy"
            } else if ring_status != 0 {
                "reject"
            } else {
                "ringring"
            };
            let mut ctrl = data_map.clone();
            ctrl.insert("act".into(), json!(act));
            ctrl.insert("callId".into(), json!(call_id));
            ctrl.insert("status".into(), json!(ring_status));

            let rtp = extract_rtp_address(&data_map);
            let rtcp = extract_rtcp_address(&data_map, &rtp);
            let sess_id = json_text(
                data_map
                    .get("sessId")
                    .or_else(|| data_map.get("sessionId"))
                    .or_else(|| data_map.get("session")),
            )
            .unwrap_or_default();
            let extend_data = extract_extend_data_str(&data_map);
            let ctx = (!extend_data.is_empty() || !rtp.is_empty() || !sess_id.is_empty()).then(
                || VoipContextUpdate {
                    call_id,
                    partner_uid,
                    session_id: sess_id,
                    rtp_address: rtp,
                    rtcp_address: rtcp,
                    extend_data,
                    is_video: None,
                    is_incoming: false,
                    overwrite_relay: false,
                },
            );

            Some(ParsedVoipPush {
                cmd: frame.cmd,
                sub_cmd: frame.sub_cmd,
                call_id,
                partner_uid,
                auto_ack_415: None,
                auto_ack_423,
                mark_received_408: None,
                mark_peer_video: None,
                context_update: ctx,
                controls_batch: Some(wrap_batch(Value::Object(ctrl))),
                sse_event: None,
            })
        }

        CMD_ANSWER_ACK => {
            if call_id == 0 {
                return None;
            }
            let mut ctrl = data_map.clone();
            ctrl.insert("act".into(), json!("answerack"));
            ctrl.insert("callId".into(), json!(call_id));

            let rtp = extract_rtp_address(&data_map);
            let rtcp = extract_rtcp_address(&data_map, &rtp);
            let sess_id = json_text(
                data_map
                    .get("sessId")
                    .or_else(|| data_map.get("sessionId"))
                    .or_else(|| data_map.get("session")),
            )
            .unwrap_or_default();
            let extend_data = extract_extend_data_str(&data_map);
            let ctx = (!extend_data.is_empty() || !rtp.is_empty() || !sess_id.is_empty()).then(
                || VoipContextUpdate {
                    call_id,
                    partner_uid,
                    session_id: sess_id,
                    rtp_address: rtp,
                    rtcp_address: rtcp,
                    extend_data,
                    is_video: None,
                    is_incoming: false,
                    overwrite_relay: true,
                },
            );

            let (controls_batch, mark_received_408, sse_event) = if error_code == 0 {
                (Some(wrap_batch(Value::Object(ctrl))), Some(call_id), None)
            } else {
                (
                    None,
                    None,
                    Some(json!({
                        "type": "call_signal",
                        "cmd": frame.cmd,
                        "call_id": call_id,
                        "partner_uid": partner_uid,
                        "error_code": error_code,
                        "data": Value::Object(data_map)
                    })),
                )
            };

            Some(ParsedVoipPush {
                cmd: frame.cmd,
                sub_cmd: frame.sub_cmd,
                call_id,
                partner_uid,
                auto_ack_415: None,
                auto_ack_423,
                mark_received_408,
                mark_peer_video: None,
                context_update: ctx,
                controls_batch,
                sse_event,
            })
        }

        CMD_END => {
            if call_id == 0 {
                return None;
            }
            let mut ctrl = data_map.clone();
            ctrl.insert("act".into(), json!("end"));
            ctrl.insert("callId".into(), json!(call_id));
            if partner_uid > 0 {
                ctrl.entry("callerId").or_insert_with(|| json!(partner_uid.to_string()));
            }
            Some(ParsedVoipPush {
                cmd: frame.cmd,
                sub_cmd: frame.sub_cmd,
                call_id,
                partner_uid,
                auto_ack_415: None,
                auto_ack_423,
                mark_received_408: None,
                mark_peer_video: None,
                context_update: None,
                controls_batch: Some(wrap_batch(Value::Object(ctrl))),
                sse_event: None,
            })
        }

        CMD_SWITCH_VIDEO => {
            if call_id == 0 {
                return None;
            }
            let status = json_opt_i64(data_map.get("status")).or_else(|| {
                (direct_json.is_none() && body.len() >= 12)
                    .then(|| i64::from(read_i32_le(body, 8).unwrap_or(1)))
            });
            let mut ctrl = data_map.clone();
            ctrl.insert("act".into(), json!("audiotovideo"));
            ctrl.insert("callId".into(), json!(call_id));
            if let Some(st) = status {
                ctrl.insert("status".into(), json!(st));
            }
            Some(ParsedVoipPush {
                cmd: frame.cmd,
                sub_cmd: frame.sub_cmd,
                call_id,
                partner_uid,
                auto_ack_415: None,
                auto_ack_423,
                mark_received_408: None,
                mark_peer_video: (status != Some(3)).then_some(call_id),
                context_update: None,
                controls_batch: Some(wrap_batch(Value::Object(ctrl))),
                sse_event: None,
            })
        }

        CMD_CAMERA_STATE => {
            if call_id == 0 {
                return None;
            }
            let (cam_type, raw_reason, payload_data) = if direct_json.is_none() && body.len() >= 12 {
                let status = read_i32_le(body, 8).unwrap_or(0);
                let mut reason = 0_i32;
                let mut data_val = Value::Null;
                if body.len() >= 14 {
                    let str_len = read_u16_le(body, 12).unwrap_or(0) as usize;
                    if str_len > 0 && body.len() >= 14 + str_len {
                        let text = String::from_utf8_lossy(&body[14..14 + str_len]).into_owned();
                        if !text.trim().is_empty() {
                            data_val = Value::String(text);
                        }
                    }
                    let reason_off = 14 + str_len;
                    if body.len() >= reason_off + 4 {
                        reason = read_i32_le(body, reason_off).unwrap_or(0);
                    }
                }
                (status, reason, data_val)
            } else {
                let t = json_opt_i64(
                    data_map
                        .get("type")
                        .or_else(|| data_map.get("status"))
                        .or_else(|| data_map.get("cameraState")),
                )
                .unwrap_or(0) as i32;
                let r = json_opt_i64(data_map.get("reason")).unwrap_or(0) as i32;
                let d = data_map
                    .get("data")
                    .or_else(|| data_map.get("extraData"))
                    .cloned()
                    .unwrap_or(Value::Null);
                (t, r, d)
            };

            let mapped_reason: i32 = if matches!(raw_reason, 10 | 11) {
                raw_reason
            } else if cam_type == 1 {
                7
            } else if cam_type == 0 {
                8
            } else {
                7
            };
            let norm_type: i32 = if cam_type != 0 { 1 } else { 0 };
            let mut ctrl = Map::new();
            ctrl.insert("callId".into(), json!(call_id));
            ctrl.insert("reason".into(), json!(mapped_reason));
            ctrl.insert("type".into(), json!(norm_type));
            if !payload_data.is_null() {
                ctrl.insert("data".into(), payload_data);
            }

            Some(ParsedVoipPush {
                cmd: frame.cmd,
                sub_cmd: frame.sub_cmd,
                call_id,
                partner_uid,
                auto_ack_415: None,
                auto_ack_423,
                mark_received_408: None,
                mark_peer_video: None,
                context_update: None,
                controls_batch: Some(wrap_batch(Value::Object(ctrl))),
                sse_event: None,
            })
        }

        CMD_GROUP_PUSH_INVITE => {
            if call_id == 0 {
                return None;
            }
            let group_id = json_text(
                data_map
                    .get("groupId")
                    .or_else(|| data_map.get("group_id"))
                    .or_else(|| data_map.get("grid")),
            )
            .unwrap_or_default();
            let host_call = json_text(data_map.get("hostCall")).unwrap_or_default();
            let caller_id = json_text(data_map.get("fromId").or_else(|| data_map.get("callerId")))
                .filter(|s| s != "0")
                .unwrap_or_else(|| {
                    if !host_call.is_empty() {
                        host_call.clone()
                    } else if partner_uid > 0 {
                        partner_uid.to_string()
                    } else {
                        String::new()
                    }
                });
            let group_name = json_text(
                data_map
                    .get("groupName")
                    .or_else(|| data_map.get("fromName"))
                    .or_else(|| data_map.get("name")),
            )
            .unwrap_or_default();

            let mut ctrl = data_map.clone();
            ctrl.insert("act".into(), json!("grouprequest"));
            ctrl.insert("callId".into(), json!(call_id));
            if !group_id.is_empty() {
                ctrl.insert("groupId".into(), json!(group_id));
            }
            if !host_call.is_empty() {
                ctrl.insert("hostCall".into(), json!(host_call));
            }
            if !caller_id.is_empty() {
                ctrl.insert("callerId".into(), json!(caller_id));
            }
            if !group_name.is_empty() {
                ctrl.insert("callerName".into(), json!(group_name));
            }

            Some(ParsedVoipPush {
                cmd: frame.cmd,
                sub_cmd: frame.sub_cmd,
                call_id,
                partner_uid,
                auto_ack_415: None,
                auto_ack_423,
                mark_received_408: None,
                mark_peer_video: None,
                context_update: None,
                controls_batch: Some(wrap_batch(Value::Object(ctrl))),
                sse_event: None,
            })
        }

        CMD_GROUP_PUSH_CANCEL | CMD_GROUP_PUSH_END => {
            if call_id == 0 {
                return None;
            }
            let act = if frame.cmd == CMD_GROUP_PUSH_CANCEL {
                "groupcancel"
            } else {
                "groupend"
            };
            let mut ctrl = data_map.clone();
            ctrl.insert("act".into(), json!(act));
            ctrl.insert("callId".into(), json!(call_id));
            Some(ParsedVoipPush {
                cmd: frame.cmd,
                sub_cmd: frame.sub_cmd,
                call_id,
                partner_uid,
                auto_ack_415: None,
                auto_ack_423,
                mark_received_408: None,
                mark_peer_video: None,
                context_update: None,
                controls_batch: Some(wrap_batch(Value::Object(ctrl))),
                sse_event: None,
            })
        }

        CMD_HOLD | CMD_UNHOLD | CMD_MUTE | CMD_INCOMING_ACK | CMD_FINISH_LOG => {
            let payload_val = if !data_map.is_empty() {
                Value::Object(data_map)
            } else if frame.cmd == CMD_FINISH_LOG && direct_json.is_none() && body.len() >= 16 {
                let status = read_i32_le(body, 4).unwrap_or(0);
                let duration = read_i32_le(body, 8).unwrap_or(0);
                json!({
                    "partnerId": partner_uid,
                    "callId": call_id,
                    "status": status,
                    "duration": duration
                })
            } else if direct_json.is_none() && body.len() >= 12 {
                let status = read_i32_le(body, 8).unwrap_or(0);
                json!({
                    "partnerId": partner_uid,
                    "callId": call_id,
                    "status": status
                })
            } else {
                json!({
                    "partnerId": partner_uid,
                    "callId": call_id
                })
            };
            Some(ParsedVoipPush {
                cmd: frame.cmd,
                sub_cmd: frame.sub_cmd,
                call_id,
                partner_uid,
                auto_ack_415: None,
                auto_ack_423,
                mark_received_408: None,
                mark_peer_video: None,
                context_update: None,
                controls_batch: None,
                sse_event: Some(json!({
                    "type": "call_signal",
                    "cmd": frame.cmd,
                    "call_id": call_id,
                    "partner_uid": partner_uid,
                    "data": payload_val
                })),
            })
        }

        CMD_GROUP_PUSH_MEMBER_STATE
        | CMD_GROUP_PUSH_ANSWER
        | CMD_GROUP_PUSH_RING
        | CMD_GROUP_PUSH_ADD_USER
        | CMD_GROUP_PUSH_CONFIG => {
            let payload_val = if !data_map.is_empty() {
                Value::Object(data_map)
            } else {
                json!({ "callId": call_id })
            };
            Some(ParsedVoipPush {
                cmd: frame.cmd,
                sub_cmd: frame.sub_cmd,
                call_id,
                partner_uid,
                auto_ack_415: None,
                auto_ack_423,
                mark_received_408: None,
                mark_peer_video: None,
                context_update: None,
                controls_batch: None,
                sse_event: Some(json!({
                    "type": "group_call_event",
                    "cmd": frame.cmd,
                    "call_id": call_id,
                    "partner_uid": partner_uid,
                    "data": payload_val
                })),
            })
        }

        _ => None,
    }
}

// ---------------------------------------------------------------------------
// Error & UID mapping helpers
// ---------------------------------------------------------------------------

/// Parses a Zalo user/partner UID string into a 32-bit signed wire integer.
/// Accepts positive `u32` values (`1..=u32::MAX`) cast to `i32` (`mobile/chat.rs:41`).
pub(crate) fn parse_uid_i32(s: &str) -> Result<i32, crate::zalo::chat::Error> {
    s.trim()
        .parse::<u32>()
        .ok()
        .filter(|&n| n > 0)
        .map(|n| n as i32)
        .ok_or(crate::zalo::chat::Error::Protocol("invalid_partner_id"))
}

/// Maps `MobileError` to `crate::zalo::chat::Error`.
pub(crate) fn map_mobile_err(err: MobileError) -> crate::zalo::chat::Error {
    if err.is_terminal_auth_error()
        || matches!(
            err,
            MobileError::Server { code, .. } if code == super::constants::ERR_INVALID_SESSION_KEY
        )
    {
        return crate::zalo::chat::Error::LoggedOut;
    }
    match err {
        MobileError::Timeout(_) => {
            crate::zalo::chat::Error::Http(crate::zalo::http::Error::Timeout)
        }
        _ => crate::zalo::chat::Error::Http(crate::zalo::http::Error::Network),
    }
}

// ---------------------------------------------------------------------------
// Call context & MobileCallSignaling
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Default)]
pub struct MobileCallCtx {
    pub partner_uid: i32,
    pub is_video: bool,
    pub is_incoming: bool,
    pub session_id: String,
    pub rtp_address: String,
    pub rtcp_address: String,
    pub extend_data: String,
    pub received_408: bool,
}

#[derive(Debug, Clone, Default)]
pub struct MobileGroupCtx {
    pub group_id: i64,
    pub host_call: i32,
    pub session_id: String,
    pub rtp_address: String,
    pub rtcp_address: String,
    pub extend_data: String,
    pub max_users: u16,
}

/// Mobile-mode VoIP signaling transport backed by `MobileRuntime` (`0x7d0` socket).
/// Stores a `Weak<MobileRuntimeInner>` so `MobileRuntimeInner::call_service` ->
/// `CallService` -> `MobileCallSignaling` never forms a strong `Arc` cycle.
pub struct MobileCallSignaling {
    runtime_inner: Weak<super::MobileRuntimeInner>,
    own_uid: String,
    contexts: Mutex<HashMap<u32, MobileCallCtx>>,
    group_contexts: Mutex<HashMap<u32, MobileGroupCtx>>,
}

impl MobileCallSignaling {
    pub fn new(runtime: Arc<super::MobileRuntime>, own_uid: String) -> Self {
        Self {
            runtime_inner: Arc::downgrade(&runtime.inner),
            own_uid,
            contexts: Mutex::new(HashMap::new()),
            group_contexts: Mutex::new(HashMap::new()),
        }
    }

    fn runtime(&self) -> Option<super::MobileRuntime> {
        self.runtime_inner
            .upgrade()
            .map(|inner| super::MobileRuntime { inner })
    }

    pub fn own_uid(&self) -> &str {
        &self.own_uid
    }

    pub fn effective_own(&self) -> String {
        self.effective_own_uid()
    }

    pub fn is_active(&self) -> bool {
        self.runtime().is_some_and(|rt| rt.is_session_active())
    }

    fn effective_own_uid(&self) -> String {
        let trimmed = self.own_uid.trim();
        if !trimmed.is_empty() {
            return trimmed.to_owned();
        }
        self.runtime()
            .and_then(|rt| rt.session_snapshot())
            .map(|s| s.uid.to_string())
            .unwrap_or_default()
    }

    fn wire_own_uid(&self) -> String {
        self.runtime()
            .and_then(|rt| rt.session_snapshot())
            .filter(|s| s.uid > 0)
            .map(|s| s.uid.to_string())
            .unwrap_or_else(|| self.effective_own_uid())
    }

    fn own_uid_i32(&self) -> Result<i32, crate::zalo::chat::Error> {
        parse_uid_i32(&self.wire_own_uid())
    }

    pub(crate) fn apply_context_update(&self, update: &VoipContextUpdate) {
        if update.call_id == 0 {
            return;
        }
        let mut guard = self.contexts.lock().unwrap();
        if guard.len() >= 64 && !guard.contains_key(&update.call_id) {
            if let Some(&oldest_key) = guard.keys().min() {
                guard.remove(&oldest_key);
            }
        }
        let ctx = guard.entry(update.call_id).or_default();
        if update.partner_uid > 0 {
            ctx.partner_uid = update.partner_uid as i32;
        }
        if let Some(v) = update.is_video {
            ctx.is_video = v;
        }
        if update.is_incoming {
            ctx.is_incoming = true;
        }
        if !update.session_id.is_empty() {
            ctx.session_id = update.session_id.clone();
        }
        if !update.rtp_address.is_empty()
            && (ctx.rtp_address.is_empty() || update.overwrite_relay)
        {
            ctx.rtp_address = update.rtp_address.clone();
            if !update.rtcp_address.is_empty() {
                ctx.rtcp_address = update.rtcp_address.clone();
            } else if ctx.rtcp_address.is_empty() {
                ctx.rtcp_address = update.rtp_address.clone();
            }
        }
        if !update.extend_data.is_empty() {
            ctx.extend_data = update.extend_data.clone();
        }
    }

    pub(crate) fn mark_received_408(&self, call_id: u32) {
        if let Some(ctx) = self.contexts.lock().unwrap().get_mut(&call_id) {
            ctx.received_408 = true;
        }
    }

    pub(crate) fn mark_video(&self, call_id: u32) {
        if let Some(ctx) = self.contexts.lock().unwrap().get_mut(&call_id) {
            ctx.is_video = true;
        }
    }

    pub fn context_for(&self, call_id: u32) -> Option<MobileCallCtx> {
        self.contexts.lock().unwrap().get(&call_id).cloned()
    }

    pub fn group_context_for(&self, call_id: u32) -> Option<MobileGroupCtx> {
        self.group_contexts.lock().unwrap().get(&call_id).cloned()
    }

    fn upsert_group_context(&self, call_id: u32, f: impl FnOnce(&mut MobileGroupCtx)) {
        if call_id == 0 {
            return;
        }
        let mut gc = self.group_contexts.lock().unwrap();
        if gc.len() >= 64 && !gc.contains_key(&call_id) {
            if let Some(&oldest_key) = gc.keys().min() {
                gc.remove(&oldest_key);
            }
        }
        f(gc.entry(call_id).or_default());
    }

    pub fn clear_context(&self, call_id: u32) {
        self.contexts.lock().unwrap().remove(&call_id);
        self.group_contexts.lock().unwrap().remove(&call_id);
    }

    async fn send_fire_and_forget(
        &self,
        cmd: i16,
        sub_cmd: i8,
        need_ack: u8,
        params: Vec<u8>,
    ) -> Result<(), crate::zalo::chat::Error> {
        let rt = self
            .runtime()
            .ok_or(crate::zalo::chat::Error::LoggedOut)?;
        rt.ensure_connected().await.map_err(map_mobile_err)?;
        let active = rt
            .inner
            .socket
            .lock()
            .await
            .clone()
            .ok_or(crate::zalo::chat::Error::Http(
                crate::zalo::http::Error::Network,
            ))?;
        active
            .sock
            .send_fire_and_forget(cmd, sub_cmd, need_ack, &params)
            .await
            .map_err(map_mobile_err)
    }

    fn resolve_wire_partner_uid(
        &self,
        raw: &str,
        call_id: u32,
    ) -> Result<i32, crate::zalo::chat::Error> {
        let wire = self
            .runtime()
            .map(|rt| {
                rt.id_map()
                    .wire_mobile_id(crate::mobile::id_map::IdKind::User, raw)
            })
            .unwrap_or_else(|| raw.trim().to_owned());
        if let Ok(uid) = parse_uid_i32(&wire) {
            return Ok(uid);
        }
        if call_id != 0 {
            if let Some(ctx) = self.contexts.lock().unwrap().get(&call_id) {
                if ctx.partner_uid != 0 {
                    return Ok(ctx.partner_uid);
                }
            }
        }
        Err(crate::zalo::chat::Error::Protocol("invalid_partner_id"))
    }

    fn resolve_partner_uid_from_body(
        &self,
        body: &Value,
        call_id: u32,
    ) -> Result<i32, crate::zalo::chat::Error> {
        let own = self.effective_own_uid();
        for key in [
            "partner_id",
            "partnerId",
            "uid_to",
            "uidTo",
            "to_id",
            "toId",
            "callee_id",
            "calleeId",
            "caller_id",
            "callerId",
            "uid_from",
            "uidFrom",
            "from_id",
            "fromId",
        ] {
            if let Some(text) = json_text(body.get(key)) {
                if !own.is_empty()
                    && text == own
                    && matches!(
                        key,
                        "caller_id" | "callerId" | "uid_from" | "uidFrom" | "from_id" | "fromId"
                    )
                {
                    continue;
                }
                return self.resolve_wire_partner_uid(&text, call_id);
            }
        }
        if call_id != 0 {
            if let Some(ctx) = self.contexts.lock().unwrap().get(&call_id) {
                if ctx.partner_uid != 0 {
                    return Ok(ctx.partner_uid);
                }
            }
        }
        Err(crate::zalo::chat::Error::Protocol("invalid_partner_id"))
    }

    /// Normalizes a `cmd = 401` JSON response for `CallService::request` and `relay::allocation`.
    pub(crate) fn normalize_requestcall_response(
        resp: &Value,
        own_uid: &str,
        callee: &str,
        call_id: u32,
    ) -> Value {
        let error_code = json_opt_i64(
            resp.get("error_code")
                .or_else(|| resp.get("err"))
                .or_else(|| resp.get("e")),
        )
        .unwrap_or(0);

        let mut out = resp
            .get("data")
            .and_then(Value::as_object)
            .or_else(|| resp.as_object())
            .cloned()
            .unwrap_or_default();

        if !out.contains_key("error_code") {
            out.insert("error_code".into(), json!(error_code));
        }
        if let Some(msg) = resp.get("error_message").filter(|v| !v.is_null()) {
            out.entry("error_message").or_insert_with(|| msg.clone());
        }

        let raw_status = json_opt_i64(out.get("status")).unwrap_or(0);
        if error_code != 0 {
            out.insert("raw_status".into(), json!(raw_status));
            out.insert("status".into(), json!(error_code));
        } else if raw_status == 3 {
            out.insert("raw_status".into(), json!(3));
            out.insert("status".into(), json!(0));
        } else {
            out.insert("status".into(), json!(raw_status));
        }

        if !own_uid.is_empty()
            && json_text(out.get("fromId")).is_none()
        {
            out.insert("fromId".into(), json!(own_uid));
        }
        if !callee.is_empty()
            && json_text(out.get("toId")).is_none()
        {
            out.insert("toId".into(), json!(callee));
        }

        let rtp = extract_rtp_address(&out);
        if !rtp.is_empty() && json_text(out.get("rtpIP")).is_none() {
            out.insert("rtpIP".into(), json!(rtp));
        }
        let has_rtcp = json_text(out.get("rtcpIP")).is_some()
            || json_text(out.get("rtcpAddress")).is_some();
        if !has_rtcp && !rtp.is_empty() {
            out.insert("rtcpIP".into(), json!(rtp));
        }

        if json_text(out.get("sessId")).is_none() {
            if let Some(sid) = json_text(out.get("sessionId").or_else(|| out.get("session"))) {
                out.insert("sessId".into(), json!(sid));
            } else if call_id != 0 {
                out.insert("sessId".into(), json!(call_id.to_string()));
            }
        }

        Value::Object(out)
    }

    pub async fn voicecall(
        &self,
        path: &str,
        body: Value,
    ) -> Result<Value, crate::zalo::chat::Error> {
        let call_id = json_opt_i64(
            body.get("callId")
                .or_else(|| body.get("call_id"))
                .or_else(|| body.get("id")),
        )
        .and_then(|n| u32::try_from(n).ok())
        .unwrap_or(0);

        match path {
            "requestcall" => {
                let callee = json_text(body.get("calleeId").or_else(|| body.get("callee_id")))
                    .unwrap_or_default();
                let partner_id = self.resolve_wire_partner_uid(&callee, call_id)?;
                let wire_callee = (partner_id as u32).to_string();
                let own_uid = self.wire_own_uid();

                // When `CallService::answer_with` asks `requestcall` for a backup relay on an
                // already-received incoming `402` call, reuse the incoming offer's relay info
                // instead of dialing a spurious `cmd = 401` outgoing call.
                let existing_incoming = if call_id != 0 {
                    self.contexts.lock().unwrap().get(&call_id).and_then(|ctx| {
                        (ctx.is_incoming
                            && !ctx.rtp_address.is_empty()
                            && !ctx.session_id.is_empty())
                        .then(|| {
                            json!({
                                "error_code": 0,
                                "status": 0,
                                "id": call_id,
                                "sessId": ctx.session_id,
                                "rtpIP": ctx.rtp_address,
                                "rtcpIP": if ctx.rtcp_address.is_empty() { &ctx.rtp_address } else { &ctx.rtcp_address },
                                "fromId": own_uid,
                                "toId": wire_callee,
                                "extendData": ctx.extend_data,
                            })
                        })
                    })
                } else {
                    None
                };
                if let Some(incoming_alloc) = existing_incoming {
                    return Ok(incoming_alloc);
                }

                let type_request =
                    json_opt_i64(body.get("typeRequest").or_else(|| body.get("type_request")))
                        .unwrap_or(1);
                let is_video =
                    type_request == 3 || body.get("video").and_then(Value::as_bool) == Some(true);
                let codec = json_text(body.get("codec")).unwrap_or_default();

                // Best-effort preselect (425) before 401.
                let preselect_body = pack_preselect(partner_id, call_id as i32);
                let _ = self
                    .send_fire_and_forget(CMD_PRESELECT, SUBCMD_PRESELECT, 1, preselect_body)
                    .await;

                let req_body = pack_call_request(
                    partner_id,
                    call_id as i32,
                    is_video,
                    &codec,
                    1,
                    "",
                );
                let rt = self
                    .runtime()
                    .ok_or(crate::zalo::chat::Error::LoggedOut)?;
                let resp = rt
                    .send_socket_command(CMD_CALL_REQUEST, SUBCMD_CALL_REQUEST, req_body)
                    .await
                    .map_err(map_mobile_err)?;

                let normalized =
                    Self::normalize_requestcall_response(&resp, &own_uid, &wire_callee, call_id);
                let err_code = json_opt_i64(normalized.get("error_code")).unwrap_or(0);
                let status = json_opt_i64(normalized.get("status")).unwrap_or(0);
                if err_code == 0 && status == 0 && call_id != 0 {
                    let sess_id = json_text(normalized.get("sessId")).unwrap_or_default();
                    let rtp = json_text(normalized.get("rtpIP")).unwrap_or_default();
                    let rtcp = json_text(normalized.get("rtcpIP")).unwrap_or_else(|| rtp.clone());
                    let ext = json_string_or_obj(normalized.get("extendData"));
                    self.apply_context_update(&VoipContextUpdate {
                        call_id,
                        partner_uid: i64::from(partner_id as u32),
                        session_id: sess_id,
                        rtp_address: rtp,
                        rtcp_address: rtcp,
                        extend_data: ext,
                        is_video: Some(is_video),
                        is_incoming: false,
                        overwrite_relay: true,
                    });
                }
                Ok(normalized)
            }

            "request" => {
                let partner_id = self.resolve_partner_uid_from_body(&body, call_id)?;
                let rtp = json_text(body.get("rtpAddress").or_else(|| body.get("rtp_address")))
                    .unwrap_or_default();
                let rtcp = json_text(body.get("rtcpAddress").or_else(|| body.get("rtcp_address")))
                    .unwrap_or_else(|| rtp.clone());
                let session_id = json_text(
                    body.get("session")
                        .or_else(|| body.get("session_id"))
                        .or_else(|| body.get("sessionId")),
                )
                .unwrap_or_default();
                let codec = json_text(body.get("codec")).unwrap_or_default();
                let extend_data = json_string_or_obj(
                    body.get("extendData").or_else(|| body.get("extend_data")),
                );
                let is_video = {
                    let from_ctx = self
                        .contexts
                        .lock()
                        .unwrap()
                        .get(&call_id)
                        .map(|c| c.is_video);
                    from_ctx.unwrap_or_else(|| {
                        parse_dict_val(Some(&Value::String(extend_data.clone())))
                            .and_then(|m| json_opt_i64(m.get("callType")))
                            == Some(1)
                    })
                };
                if call_id != 0 {
                    self.apply_context_update(&VoipContextUpdate {
                        call_id,
                        partner_uid: i64::from(partner_id as u32),
                        session_id: session_id.clone(),
                        rtp_address: rtp.clone(),
                        rtcp_address: rtcp.clone(),
                        extend_data: extend_data.clone(),
                        is_video: Some(is_video),
                        is_incoming: false,
                        overwrite_relay: true,
                    });
                }
                let params = pack_request_zrtp(
                    partner_id,
                    call_id as i32,
                    &codec,
                    &rtp,
                    &rtcp,
                    &session_id,
                    &extend_data,
                    1,
                );
                let sub_cmd = if is_video {
                    SUBCMD_ZRTP_VIDEO
                } else {
                    SUBCMD_ZRTP_VOICE
                };
                self.send_fire_and_forget(CMD_ZRTP_REQUEST, sub_cmd, 0, params)
                    .await?;
                Ok(json!({ "error_code": 0, "status": 0 }))
            }

            "ringring" => {
                let partner_id = self.resolve_partner_uid_from_body(&body, call_id)?;
                let status = json_opt_i64(body.get("status")).unwrap_or(0) as i32;
                let srtp_mode = json_opt_i64(body.get("srtpMode")).unwrap_or(0);
                let (is_video, rtp, rtcp) = {
                    let guard = self.contexts.lock().unwrap();
                    guard
                        .get(&call_id)
                        .map(|c| (c.is_video, c.rtp_address.clone(), c.rtcp_address.clone()))
                        .unwrap_or((false, String::new(), String::new()))
                };
                let json_payload = if status == 0 {
                    ring_json_with_srtp(is_video, &rtp, &rtcp, srtp_mode)
                } else {
                    String::new()
                };
                let params =
                    pack_callee_ringing(partner_id, call_id as i32, status, 0, &json_payload);
                self.send_fire_and_forget(CMD_RINGING, SUBCMD_RINGING, 0, params)
                    .await?;
                Ok(json!({ "error_code": 0, "status": 0 }))
            }

            "answer" => {
                let partner_id = self.resolve_partner_uid_from_body(&body, call_id)?;
                let status = json_opt_i64(body.get("status")).unwrap_or(0) as i8;
                let ctx_snap = if call_id != 0 {
                    self.contexts.lock().unwrap().get(&call_id).cloned()
                } else {
                    None
                };
                let session_id = json_text(
                    body.get("session_id")
                        .or_else(|| body.get("sessionId"))
                        .or_else(|| body.get("session")),
                )
                .unwrap_or_else(|| ctx_snap.as_ref().map(|c| c.session_id.clone()).unwrap_or_default());
                let rtp_address = json_text(
                    body.get("rtpAddress").or_else(|| body.get("rtp_address")),
                )
                .unwrap_or_else(|| ctx_snap.as_ref().map(|c| c.rtp_address.clone()).unwrap_or_default());
                let codec = json_text(body.get("codec")).unwrap_or_default();
                let extend_data = json_string_or_obj(
                    body.get("extendData").or_else(|| body.get("extend_data")),
                );
                let params = pack_answer_call(
                    partner_id,
                    status,
                    call_id as i32,
                    &session_id,
                    &rtp_address,
                    "",
                    &codec,
                    &extend_data,
                );
                self.send_fire_and_forget(CMD_INCOMING_OR_ANSWER, SUBCMD_ANSWER, 1, params)
                    .await?;
                Ok(json!({ "error_code": 0, "status": 0 }))
            }

            "answerack" => {
                let partner_id = self.resolve_partner_uid_from_body(&body, call_id)?;
                let status = json_opt_i64(body.get("status")).unwrap_or(0) as i32;
                let params = pack_answer_ack(partner_id, call_id as i32, status);
                self.send_fire_and_forget(CMD_ANSWER_ACK, SUBCMD_ANSWER_ACK, 0, params)
                    .await?;
                Ok(json!({ "error_code": 0, "status": 0 }))
            }

            "cancel" => {
                let partner_id = self.resolve_partner_uid_from_body(&body, call_id)?;
                let status = json_opt_i64(body.get("status")).unwrap_or(1) as i32;
                let ctx_video = self
                    .contexts
                    .lock()
                    .unwrap()
                    .get(&call_id)
                    .map(|c| c.is_video);
                let is_video = ctx_video
                    .unwrap_or_else(|| json_opt_i64(body.get("callType")) == Some(3));
                let params = pack_cancel_call(partner_id, call_id as i32, status, is_video);
                self.send_fire_and_forget(CMD_CANCEL, SUBCMD_CANCEL, 0, params)
                    .await?;
                Ok(json!({ "error_code": 0, "status": 0 }))
            }

            "endcall" => {
                let partner_id = self.resolve_partner_uid_from_body(&body, call_id)?;
                let ctx_snap = if call_id != 0 {
                    self.contexts.lock().unwrap().get(&call_id).cloned()
                } else {
                    None
                };
                let session_id = json_text(
                    body.get("session_id")
                        .or_else(|| body.get("sessionId"))
                        .or_else(|| body.get("session")),
                )
                .unwrap_or_else(|| ctx_snap.as_ref().map(|c| c.session_id.clone()).unwrap_or_default());
                let rtp_address = json_text(
                    body.get("rtpAddress").or_else(|| body.get("rtp_address")),
                )
                .unwrap_or_else(|| ctx_snap.as_ref().map(|c| c.rtp_address.clone()).unwrap_or_default());
                let extend_data = json_string_or_obj(
                    body.get("extendData").or_else(|| body.get("extend_data")),
                );
                let extend_data = if extend_data.is_empty() {
                    ctx_snap.map(|c| c.extend_data).unwrap_or_default()
                } else {
                    extend_data
                };
                let reason_code = json_opt_i64(
                    body.get("reasonCode").or_else(|| body.get("reason")),
                )
                .unwrap_or(1) as i32;
                let params = pack_end_call(
                    partner_id,
                    None,
                    call_id as i32,
                    &session_id,
                    &rtp_address,
                    &extend_data,
                    reason_code,
                );
                self.send_fire_and_forget(CMD_END, SUBCMD_END, 1, params)
                    .await?;
                Ok(json!({ "error_code": 0, "status": 0 }))
            }

            "logendcall" => {
                let partner_id = self.resolve_partner_uid_from_body(&body, call_id)?;
                let status = json_opt_i64(body.get("status")).unwrap_or(162) as i32;
                let duration = json_opt_i64(body.get("duration")).unwrap_or(0) as i32;
                let logdata = json_string_or_obj(body.get("logdata"));
                let ctx_snap = if call_id != 0 {
                    self.contexts.lock().unwrap().get(&call_id).cloned()
                } else {
                    None
                };
                let send_type: i32 = match body.get("role").and_then(Value::as_bool) {
                    Some(is_caller) => if is_caller { 0 } else { 1 },
                    None => if ctx_snap.is_some_and(|c| c.is_incoming) { 1 } else { 0 },
                };
                let timestamp_ms = (crate::auth::now() * 1000.0) as i64;
                let params = pack_finish_call_log(
                    partner_id,
                    status,
                    duration,
                    call_id as i32,
                    3,
                    send_type,
                    &logdata,
                    timestamp_ms,
                );
                self.send_fire_and_forget(CMD_FINISH_LOG, SUBCMD_FINISH_LOG_V3, 0, params)
                    .await?;
                Ok(json!({ "error_code": 0, "status": 0 }))
            }

            "conf" => {
                let partner_id = self.resolve_partner_uid_from_body(&body, call_id)?;
                let cam = json_opt_i64(body.get("isOnCam").or_else(|| body.get("is_on_cam")))
                    .unwrap_or(-1);
                let mic = json_opt_i64(body.get("isOnMic").or_else(|| body.get("is_on_mic")))
                    .unwrap_or(-1);
                let reason = json_opt_i64(body.get("reasonCode").or_else(|| body.get("reason")))
                    .unwrap_or(0) as i32;
                let extra = json_string_or_obj(body.get("data"));
                if cam >= 0 {
                    let params = pack_interact_camera_with_extra(
                        partner_id,
                        call_id as i32,
                        cam != 0,
                        &extra,
                        reason,
                    );
                    self.send_fire_and_forget(CMD_CAMERA_STATE, SUBCMD_CAMERA_STATE, 0, params)
                        .await?;
                }
                if mic >= 0 {
                    let mute_val = if mic == 0 { 1 } else { 0 };
                    let params = pack_mute_call(partner_id, call_id as i32, mute_val);
                    self.send_fire_and_forget(CMD_MUTE, SUBCMD_MUTE, 0, params)
                        .await?;
                }
                Ok(json!({ "error_code": 0, "status": 0 }))
            }

            "requestaudio2video" => {
                let partner_id = self.resolve_partner_uid_from_body(&body, call_id)?;
                let status = json_opt_i64(body.get("status")).unwrap_or(1) as i32;
                let params = pack_switch_to_video(partner_id, call_id as i32, status);
                self.send_fire_and_forget(CMD_SWITCH_VIDEO, SUBCMD_SWITCH_VIDEO, 0, params)
                    .await?;
                Ok(json!({ "error_code": 0, "status": 0 }))
            }

            "holdreq" | "holdresp" => {
                let partner_id = self.resolve_partner_uid_from_body(&body, call_id)?;
                let status = json_opt_i64(body.get("status")).unwrap_or(0) as i32;
                let params = pack_hold_call(partner_id, call_id as i32, status);
                self.send_fire_and_forget(CMD_HOLD, SUBCMD_HOLD, 0, params)
                    .await?;
                Ok(json!({ "error_code": 0, "status": 0 }))
            }

            "unholdreq" | "unholdresp" => {
                let partner_id = self.resolve_partner_uid_from_body(&body, call_id)?;
                let status = json_opt_i64(body.get("status")).unwrap_or(0) as i32;
                let params = pack_resume_call(partner_id, call_id as i32, status);
                self.send_fire_and_forget(CMD_UNHOLD, SUBCMD_UNHOLD, 0, params)
                    .await?;
                Ok(json!({ "error_code": 0, "status": 0 }))
            }

            "group/requestcall" => {
                let gid = json_text(body.get("groupId").or_else(|| body.get("group_id")))
                    .unwrap_or_default();
                let group_id = gid
                    .trim()
                    .parse::<i64>()
                    .ok()
                    .filter(|&n| n > 0)
                    .ok_or(crate::zalo::chat::Error::Protocol("invalid_partner_id"))?;
                let members: Vec<u32> = body
                    .get("partners")
                    .or_else(|| body.get("memberIds"))
                    .and_then(Value::as_array)
                    .map(|arr| {
                        arr.iter()
                            .filter_map(|v| {
                                json_text(Some(v))
                                    .and_then(|s| s.trim().parse::<u32>().ok())
                                    .filter(|&n| n > 0)
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                let to_ids_json = Value::Array(members.iter().map(|id| json!(id)).collect()).to_string();
                let call_type: u8 = match json_opt_i64(body.get("callType").or_else(|| body.get("typeRequest"))) {
                    Some(6) => 1,
                    Some(5) => 1,
                    Some(n) if (0..=255).contains(&n) => n as u8,
                    _ => 1,
                };
                let max_users = json_opt_i64(body.get("maxUsers"))
                    .unwrap_or(10)
                    .clamp(1, u16::MAX as i64) as u16;
                let extra_json = {
                    let mut meta = serde_json::Map::new();
                    meta.insert("groupId".into(), json!(group_id));
                    if let Some(tr) = json_opt_i64(body.get("typeRequest")) {
                        meta.insert("typeRequest".into(), json!(tr));
                    }
                    if let Some(d) = body.get("data").filter(|v| !v.is_null()) {
                        meta.insert("data".into(), d.clone());
                    }
                    Value::Object(meta).to_string()
                };
                let params = pack_group_request_call(
                    call_id as i32,
                    call_type,
                    &to_ids_json,
                    max_users,
                    1,
                    &extra_json,
                );
                let rt = self
                    .runtime()
                    .ok_or(crate::zalo::chat::Error::LoggedOut)?;
                let resp = rt
                    .send_socket_command(CMD_GROUP_REQUEST, SUBCMD_GROUP_REQUEST, params)
                    .await
                    .map_err(map_mobile_err)?;
                let own_i32 = self.own_uid_i32().unwrap_or(0);
                let resp_data = resp.get("data").unwrap_or(&resp);
                let session_id = json_text(
                    resp_data
                        .get("sessId")
                        .or_else(|| resp_data.get("sessionId"))
                        .or_else(|| resp_data.get("session")),
                )
                .unwrap_or_default();
                let rtp_val = resp_data.get("rtpIP").or_else(|| resp_data.get("rtpAddress"));
                let rtp_address = {
                    let nested = extract_first_server_addr(rtp_val, "rtp");
                    if !nested.is_empty() {
                        nested
                    } else {
                        json_text(rtp_val)
                            .or_else(|| {
                                resp_data
                                    .as_object()
                                    .map(extract_rtp_address)
                                    .filter(|s| !s.is_empty())
                            })
                            .unwrap_or_default()
                    }
                };
                let rtcp_val = resp_data.get("rtcpIP").or_else(|| resp_data.get("rtcpAddress"));
                let rtcp_address = {
                    let nested = extract_first_server_addr(rtcp_val, "rtcp");
                    if !nested.is_empty() {
                        nested
                    } else {
                        json_text(rtcp_val).unwrap_or_else(|| {
                            resp_data
                                .as_object()
                                .map(|m| extract_rtcp_address(m, &rtp_address))
                                .unwrap_or_else(|| rtp_address.clone())
                        })
                    }
                };
                let extend_data = json_string_or_obj(
                    resp_data
                        .get("extendData")
                        .or_else(|| resp_data.get("data")),
                );
                self.upsert_group_context(call_id, |entry| {
                    entry.group_id = group_id;
                    entry.host_call = own_i32;
                    entry.max_users = max_users;
                    if !session_id.is_empty() {
                        entry.session_id = session_id;
                    }
                    if !rtp_address.is_empty() {
                        entry.rtp_address = rtp_address;
                    }
                    if !rtcp_address.is_empty() {
                        entry.rtcp_address = rtcp_address;
                    }
                    if !extend_data.is_empty() {
                        entry.extend_data = extend_data;
                    }
                });
                Ok(resp)
            }

            "group/request" => {
                let own_i32 = self.own_uid_i32()?;
                let session_id = json_text(
                    body.get("session")
                        .or_else(|| body.get("session_id"))
                        .or_else(|| body.get("sessionId")),
                )
                .unwrap_or_else(|| call_id.to_string());
                let to_ids_json = match body.get("memberIds").or_else(|| body.get("partners")) {
                    Some(Value::Array(arr)) => Value::Array(arr.clone()).to_string(),
                    Some(Value::String(s)) if !s.trim().is_empty() => s.trim().to_owned(),
                    _ => "[]".to_owned(),
                };
                let rtp_address =
                    json_text(body.get("rtpAddress").or_else(|| body.get("rtp_address")))
                        .unwrap_or_default();
                let rtcp_address =
                    json_text(body.get("rtcpAddress").or_else(|| body.get("rtcp_address")))
                        .unwrap_or_else(|| rtp_address.clone());
                let ext = json_string_or_obj(
                    body.get("extendData").or_else(|| body.get("extend_data")),
                );
                let zrtp_info_json = {
                    let mut info = serde_json::Map::new();
                    if !rtp_address.is_empty() {
                        info.insert("rtpAddress".into(), json!(rtp_address));
                    }
                    if !rtcp_address.is_empty() {
                        info.insert("rtcpAddress".into(), json!(rtcp_address));
                    }
                    if !ext.is_empty() {
                        info.insert("data".into(), json!(ext));
                    } else if let Some(gid) = json_text(body.get("groupId").or_else(|| body.get("group_id"))) {
                        info.insert("data".into(), json!(json!({ "groupId": gid }).to_string()));
                    }
                    Value::Object(info).to_string()
                };
                let params = pack_group_init_call(
                    own_i32,
                    &session_id,
                    call_id as i32,
                    1,
                    &zrtp_info_json,
                    &to_ids_json,
                );
                let rt = self
                    .runtime()
                    .ok_or(crate::zalo::chat::Error::LoggedOut)?;
                let resp = rt
                    .send_socket_command(CMD_GROUP_INIT, SUBCMD_GROUP_INIT, params)
                    .await
                    .map_err(map_mobile_err)?;
                let group_id_opt = json_text(body.get("groupId").or_else(|| body.get("group_id")))
                    .and_then(|s| s.trim().parse::<i64>().ok())
                    .filter(|&n| n > 0);
                let extend_data = if ext.is_empty() {
                    zrtp_info_json
                } else {
                    ext
                };
                self.upsert_group_context(call_id, |entry| {
                    if let Some(gid) = group_id_opt {
                        entry.group_id = gid;
                    }
                    entry.host_call = own_i32;
                    if entry.max_users == 0 {
                        entry.max_users = 10;
                    }
                    if !session_id.is_empty() {
                        entry.session_id = session_id;
                    }
                    if !rtp_address.is_empty() {
                        entry.rtp_address = rtp_address;
                    }
                    if !rtcp_address.is_empty() {
                        entry.rtcp_address = rtcp_address;
                    }
                    if !extend_data.is_empty() {
                        entry.extend_data = extend_data;
                    }
                });
                Ok(resp)
            }

            "group/ringring" => {
                let own_i32 = self.own_uid_i32()?;
                let host_call = json_opt_i64(body.get("hostCall").or_else(|| body.get("host_call")))
                    .map(|n| n as i32)
                    .or_else(|| self.group_context_for(call_id).map(|c| c.host_call))
                    .unwrap_or(own_i32);
                let status = json_opt_i64(body.get("status"))
                    .unwrap_or(0)
                    .clamp(0, 255) as u8;
                let data_json = json_string_or_obj(body.get("data"));
                let params = pack_group_ring_ring(
                    call_id as i32,
                    own_i32,
                    host_call,
                    status,
                    &data_json,
                );
                self.send_fire_and_forget(CMD_GROUP_RING, SUBCMD_GROUP_RING, 0, params)
                    .await?;
                Ok(json!({ "error_code": 0, "status": 0 }))
            }

            "group/cancel" => {
                let own_i32 = self.own_uid_i32()?;
                let host_call = json_opt_i64(body.get("hostCall").or_else(|| body.get("host_call")))
                    .map(|n| n as i32)
                    .or_else(|| self.group_context_for(call_id).map(|c| c.host_call))
                    .unwrap_or(own_i32);
                let to_ids_json =
                    json_array_or_str(body.get("memberIds").or_else(|| body.get("partners")));
                let extra_json = json_string_or_obj(body.get("data"));
                let params = pack_group_cancel_call(
                    host_call,
                    call_id as i32,
                    own_i32,
                    &to_ids_json,
                    &extra_json,
                );
                self.send_fire_and_forget(CMD_GROUP_CANCEL, SUBCMD_GROUP_CANCEL, 0, params)
                    .await?;
                Ok(json!({ "error_code": 0, "status": 0 }))
            }

            "group/answer" => {
                let own_i32 = self.own_uid_i32()?;
                let host_call = json_opt_i64(body.get("hostCall").or_else(|| body.get("host_call")))
                    .map(|n| n as i32)
                    .or_else(|| self.group_context_for(call_id).map(|c| c.host_call))
                    .unwrap_or(own_i32);
                let to_ids_json =
                    json_array_or_str(body.get("memberIds").or_else(|| body.get("partners")));
                let extra_json = json_string_or_obj(body.get("data"));
                let params = pack_group_answer_call(
                    host_call,
                    call_id as i32,
                    own_i32,
                    &to_ids_json,
                    &extra_json,
                );
                self.send_fire_and_forget(CMD_GROUP_ANSWER, SUBCMD_GROUP_ANSWER, 0, params)
                    .await?;
                Ok(json!({ "error_code": 0, "status": 0 }))
            }

            "group/end" | "group/endcall" => {
                let own_i32 = self.own_uid_i32()?;
                let (ctx_host_call, max_users) = self
                    .group_context_for(call_id)
                    .map(|c| (c.host_call, if c.max_users == 0 { 10 } else { c.max_users }))
                    .unwrap_or((own_i32, 10));
                let host_call = json_opt_i64(body.get("hostCall").or_else(|| body.get("host_call")))
                    .map(|n| n as i32)
                    .unwrap_or(ctx_host_call);
                let extra_json = json_string_or_obj(body.get("data"));
                let params = pack_group_end_call(
                    call_id as i32,
                    host_call,
                    own_i32,
                    1,
                    max_users,
                    &extra_json,
                );
                self.send_fire_and_forget(CMD_GROUP_END, SUBCMD_GROUP_END, 0, params)
                    .await?;
                Ok(json!({ "error_code": 0, "status": 0 }))
            }

            "group/adduser" => {
                let own_i32 = self.own_uid_i32()?;
                let ctx_snap = self.group_context_for(call_id);
                let host_call = json_opt_i64(body.get("hostCall").or_else(|| body.get("host_call")))
                    .map(|n| n as i32)
                    .or_else(|| ctx_snap.as_ref().map(|c| c.host_call))
                    .unwrap_or(own_i32);
                let session_id = json_text(
                    body.get("session")
                        .or_else(|| body.get("sessionId"))
                        .or_else(|| body.get("session_id")),
                )
                .or_else(|| ctx_snap.as_ref().map(|c| c.session_id.clone()))
                .unwrap_or_default();
                let extend_json = {
                    let from_body = json_string_or_obj(
                        body.get("extendData")
                            .or_else(|| body.get("extend_data"))
                            .or_else(|| body.get("data")),
                    );
                    if !from_body.is_empty() {
                        from_body
                    } else {
                        ctx_snap.map(|c| c.extend_data).unwrap_or_default()
                    }
                };
                let to_ids_json =
                    json_array_or_str(body.get("memberIds").or_else(|| body.get("partners")));
                let params = pack_group_add_user(
                    own_i32,
                    &session_id,
                    call_id as i32,
                    host_call,
                    1,
                    &extend_json,
                    &to_ids_json,
                );
                self.send_fire_and_forget(CMD_GROUP_ADD_USER, SUBCMD_GROUP_ADD_USER, 0, params)
                    .await?;
                Ok(json!({ "error_code": 0, "status": 0 }))
            }

            "group/join" => {
                let own_i32 = self.own_uid_i32()?;
                let host_call = json_opt_i64(body.get("hostCall").or_else(|| body.get("host_call")))
                    .map(|n| n as i32)
                    .or_else(|| self.group_context_for(call_id).map(|c| c.host_call))
                    .unwrap_or(own_i32);
                let video_state = json_opt_i64(body.get("callType").or_else(|| body.get("call_type")))
                    .unwrap_or(0)
                    .clamp(i32::MIN as i64, i32::MAX as i64) as i32;
                let extra_json = json_string_or_obj(body.get("data"));
                let params = pack_group_join(
                    call_id as i32,
                    host_call,
                    own_i32,
                    1,
                    video_state,
                    &extra_json,
                );
                let rt = self
                    .runtime()
                    .ok_or(crate::zalo::chat::Error::LoggedOut)?;
                let resp = rt
                    .send_socket_command(CMD_GROUP_JOIN, SUBCMD_GROUP_JOIN, params)
                    .await
                    .map_err(map_mobile_err)?;
                Ok(resp)
            }

            "group/finish" | "group/logend" => {
                let own_i32 = self.own_uid_i32()?;
                let ctx_host_call = self
                    .group_contexts
                    .lock()
                    .unwrap()
                    .remove(&call_id)
                    .map(|c| c.host_call);
                let host_call = json_opt_i64(body.get("hostCall").or_else(|| body.get("host_call")))
                    .map(|n| n as i32)
                    .or(ctx_host_call)
                    .unwrap_or(own_i32);
                let partner_ids_json = match body.get("memberIds").or_else(|| body.get("partners")) {
                    Some(Value::Array(arr)) => Value::Array(arr.clone()).to_string(),
                    Some(Value::String(s)) if !s.trim().is_empty() => s.trim().to_owned(),
                    _ => "[]".to_owned(),
                };
                let status = json_opt_i64(body.get("status"))
                    .unwrap_or(150)
                    .clamp(i32::MIN as i64, i32::MAX as i64) as i32;
                let duration = json_opt_i64(body.get("duration"))
                    .unwrap_or(0)
                    .clamp(i32::MIN as i64, i32::MAX as i64) as i32;
                let join_time_ms = json_opt_i64(body.get("joinTime").or_else(|| body.get("join_time")))
                    .unwrap_or_else(|| (crate::auth::now() * 1000.0) as i64);
                let stats_json = {
                    let s = json_string_or_obj(body.get("logdata").or_else(|| body.get("data")));
                    if s.is_empty() { "{}".to_owned() } else { s }
                };
                let params = pack_group_finish_log(
                    call_id as i32,
                    own_i32,
                    &partner_ids_json,
                    status,
                    duration,
                    host_call,
                    join_time_ms,
                    &stats_json,
                    1,
                );
                self.send_fire_and_forget(CMD_GROUP_FINISH, SUBCMD_GROUP_FINISH, 0, params)
                    .await?;
                Ok(json!({ "error_code": 0, "status": 0 }))
            }

            "group/ping" | "group/state" => {
                let own_i32 = self.own_uid_i32()?;
                let host_call = json_opt_i64(body.get("hostCall").or_else(|| body.get("host_call")))
                    .map(|n| n as i32)
                    .or_else(|| self.group_context_for(call_id).map(|c| c.host_call))
                    .unwrap_or(own_i32);
                let default_state: i64 = if path == "group/state" { -1 } else { 2 };
                let default_av: u8 = if path == "group/state" { 1 } else { 0 };
                let call_state = json_opt_i64(body.get("callState").or_else(|| body.get("call_state")))
                    .unwrap_or(default_state)
                    .clamp(i8::MIN as i64, i8::MAX as i64) as i8;
                let norm_av = |val: Option<&Value>| -> u8 {
                    match json_opt_i64(val) {
                        Some(n) if n >= 0 => n.clamp(0, 1) as u8,
                        _ => default_av,
                    }
                };
                let audio_state = norm_av(
                    body.get("audioState")
                        .or_else(|| body.get("audio_state"))
                        .or_else(|| body.get("isOnMic"))
                        .or_else(|| body.get("is_on_mic")),
                );
                let video_state = norm_av(
                    body.get("videoState")
                        .or_else(|| body.get("video_state"))
                        .or_else(|| body.get("isOnCam"))
                        .or_else(|| body.get("is_on_cam")),
                );
                let extra_json = json_string_or_obj(body.get("data"));
                let params = pack_group_ping(
                    host_call,
                    call_id as i32,
                    own_i32,
                    call_state,
                    audio_state,
                    video_state,
                    &extra_json,
                );
                let rt = self
                    .runtime()
                    .ok_or(crate::zalo::chat::Error::LoggedOut)?;
                let resp = rt
                    .send_socket_command(CMD_GROUP_PING, SUBCMD_GROUP_PING, params)
                    .await
                    .map_err(map_mobile_err)?;
                Ok(resp)
            }

            "group/broadcast" => {
                let own_i32 = self.own_uid_i32()?;
                let host_call = json_opt_i64(body.get("hostCall").or_else(|| body.get("host_call")))
                    .map(|n| n as i32)
                    .or_else(|| self.group_context_for(call_id).map(|c| c.host_call))
                    .unwrap_or(own_i32);
                let call_state = json_opt_i64(
                    body.get("callState")
                        .or_else(|| body.get("call_state"))
                        .or_else(|| body.get("status")),
                )
                .unwrap_or(2)
                .clamp(i8::MIN as i64, i8::MAX as i64) as i8;
                let norm_av = |val: Option<&Value>| -> u8 {
                    match json_opt_i64(val) {
                        Some(n) if n >= 0 => n.clamp(0, 1) as u8,
                        _ => 0,
                    }
                };
                let audio_state = norm_av(
                    body.get("isOnMic")
                        .or_else(|| body.get("is_on_mic"))
                        .or_else(|| body.get("audioState"))
                        .or_else(|| body.get("audio_state")),
                );
                let video_state = norm_av(
                    body.get("isOnCam")
                        .or_else(|| body.get("is_on_cam"))
                        .or_else(|| body.get("videoState"))
                        .or_else(|| body.get("video_state")),
                );
                let extra_json = json_string_or_obj(body.get("data"));
                let params = pack_group_broadcast_state(
                    host_call,
                    call_id as i32,
                    own_i32,
                    call_state,
                    audio_state,
                    video_state,
                    &extra_json,
                );
                self.send_fire_and_forget(CMD_GROUP_BROADCAST, SUBCMD_GROUP_BROADCAST, 0, params)
                    .await?;
                Ok(json!({ "error_code": 0, "status": 0 }))
            }

            _ => Err(crate::zalo::chat::Error::Protocol(
                "unsupported_mobile_voicecall",
            )),
        }
    }

    pub async fn preselect(
        &self,
        partner_uid: &str,
        request_id: u32,
    ) -> Result<(), crate::zalo::chat::Error> {
        let partner_id = self.resolve_wire_partner_uid(partner_uid, 0)?;
        let params = pack_preselect(partner_id, request_id as i32);
        self.send_fire_and_forget(CMD_PRESELECT, SUBCMD_PRESELECT, 1, params)
            .await
    }

    pub async fn send_incoming_ack(
        &self,
        partner_uid: &str,
        call_id: u32,
    ) -> Result<(), crate::zalo::chat::Error> {
        let partner_id = self.resolve_wire_partner_uid(partner_uid, call_id)?;
        let params = pack_confirm_incoming_ack(partner_id, call_id as i32);
        self.send_fire_and_forget(CMD_INCOMING_ACK, SUBCMD_INCOMING_ACK, 0, params)
            .await
    }

    pub async fn send_command_ack(
        &self,
        partner_uid: &str,
        call_id: u32,
        acked_cmd: i32,
    ) -> Result<(), crate::zalo::chat::Error> {
        let partner_id = self.resolve_wire_partner_uid(partner_uid, call_id)?;
        let params = pack_command_ack(partner_id, call_id as i32, acked_cmd);
        self.send_fire_and_forget(CMD_COMMAND_ACK, SUBCMD_COMMAND_ACK, 0, params)
            .await
    }

    pub async fn hold(
        &self,
        partner_uid: &str,
        call_id: u32,
        hold: bool,
        status: i32,
    ) -> Result<(), crate::zalo::chat::Error> {
        let partner_id = self.resolve_wire_partner_uid(partner_uid, call_id)?;
        if hold {
            let params = pack_hold_call(partner_id, call_id as i32, status);
            self.send_fire_and_forget(CMD_HOLD, SUBCMD_HOLD, 0, params)
                .await
        } else {
            let params = pack_resume_call(partner_id, call_id as i32, status);
            self.send_fire_and_forget(CMD_UNHOLD, SUBCMD_UNHOLD, 0, params)
                .await
        }
    }

    pub async fn mute(
        &self,
        partner_uid: &str,
        call_id: u32,
        muted: bool,
    ) -> Result<(), crate::zalo::chat::Error> {
        let partner_id = self.resolve_wire_partner_uid(partner_uid, call_id)?;
        let params = pack_mute_call(partner_id, call_id as i32, if muted { 1 } else { 0 });
        self.send_fire_and_forget(CMD_MUTE, SUBCMD_MUTE, 0, params)
            .await
    }

    pub async fn switch_to_video(
        &self,
        partner_uid: &str,
        call_id: u32,
        status: i32,
    ) -> Result<(), crate::zalo::chat::Error> {
        let partner_id = self.resolve_wire_partner_uid(partner_uid, call_id)?;
        let params = pack_switch_to_video(partner_id, call_id as i32, status);
        self.send_fire_and_forget(CMD_SWITCH_VIDEO, SUBCMD_SWITCH_VIDEO, 0, params)
            .await
    }

    pub async fn camera_state(
        &self,
        partner_uid: &str,
        call_id: u32,
        camera_on: bool,
        reason: i32,
    ) -> Result<(), crate::zalo::chat::Error> {
        let partner_id = self.resolve_wire_partner_uid(partner_uid, call_id)?;
        let params = pack_interact_camera(partner_id, call_id as i32, camera_on, reason);
        self.send_fire_and_forget(CMD_CAMERA_STATE, SUBCMD_CAMERA_STATE, 0, params)
            .await
    }
}

// ---------------------------------------------------------------------------
// Background VoIP push listener (`spawn_voip_listener`)
// ---------------------------------------------------------------------------

async fn send_voip_ack(
    inner: &super::MobileRuntimeInner,
    sock: &MobileSocket,
    uid_tag: &str,
    src_cmd: i16,
    src_sub_cmd: i8,
    ack_cmd: i16,
    ack_sub_cmd: i8,
    label: &str,
    body: &[u8],
    secret_refs: &[&str],
) {
    if let Err(e) = sock
        .send_fire_and_forget(ack_cmd, ack_sub_cmd, 0, body)
        .await
    {
        let reason =
            crate::mobile::redact::sanitize_log_note(&format!("{label}: {e}"), secret_refs);
        eprintln!(
            "[mobile_voip] uid={uid_tag} cmd={src_cmd} sub={src_sub_cmd} ack_err reason={reason}"
        );
        inner.record_voip_ack_error(&reason, secret_refs);
        inner.trace.record(crate::mobile::redact::TraceEntry {
            at_ms: crate::mobile::now_ms_u64(),
            cmd: ack_cmd,
            sub_cmd: ack_sub_cmd,
            req_bytes: body.len(),
            resp_bytes: 0,
            error_code: e.code().unwrap_or(-1),
            elapsed_ms: 0,
            ok: false,
            note: format!("voip_ack_err: {reason}"),
        });
    }
}

pub(super) fn spawn_voip_listener(
    inner: &Arc<super::MobileRuntimeInner>,
    sock: &Arc<MobileSocket>,
    session: &super::session::MobileSession,
    generation: u64,
) {
    let Some(mut rx) = sock.take_voip_pushes() else {
        return;
    };
    let weak = Arc::downgrade(inner);
    let sock = Arc::clone(sock);
    let self_uid = session.uid;
    let fallback_uid = session.uid.to_string();
    let secrets = crate::mobile::session_secrets(session);
    let uid_tag = crate::mobile::redact::mask_id(self_uid);
    let task = tokio::spawn(async move {
        let secret_refs: Vec<&str> = secrets.iter().map(String::as_str).collect();
        while let Some(frame) = rx.recv().await {
            let Some(inner) = weak.upgrade() else {
                break;
            };
            let (current, routing_uid, call_service) = {
                let core = inner.core.lock().unwrap();
                let cur = core.session_gen == generation && !core.reconnect_stopped;
                let uid = core.routing_uid().unwrap_or_else(|| fallback_uid.clone());
                let cs = inner.call_service.lock().unwrap().clone();
                (cur, uid, cs)
            };
            if !current {
                break;
            }
            let Some(parsed) = parse_voip_push(&frame, self_uid) else {
                inner.record_voip_signal(frame.cmd, false);
                let body = if frame.decoded_body_data.is_empty() {
                    &frame.body_data
                } else {
                    &frame.decoded_body_data
                };
                let skip_reason = if !is_voip_push(frame.cmd) {
                    "non_voip_cmd"
                } else if frame.msg_type == 4 && frame.ret_code == 0 && body.is_empty() {
                    "empty_ack_msg_type_4"
                } else if frame.msg_type == 3 {
                    "receipt_ack_msg_type_3"
                } else {
                    "unparsed_voip_frame"
                };
                eprintln!(
                    "[mobile_voip] uid={uid_tag} cmd={} sub={} res=skipped:{skip_reason}",
                    frame.cmd, frame.sub_cmd
                );
                inner.trace.record(crate::mobile::redact::TraceEntry {
                    at_ms: crate::mobile::now_ms_u64(),
                    cmd: frame.cmd,
                    sub_cmd: frame.sub_cmd,
                    req_bytes: 0,
                    resp_bytes: frame.decoded_body_data.len(),
                    error_code: frame.ret_code,
                    elapsed_ms: 0,
                    ok: true,
                    note: format!("voip_rx res=skipped:{skip_reason}"),
                });
                continue;
            };

            inner.record_voip_signal(frame.cmd, true);
            let sse_tag = parsed
                .sse_event
                .as_ref()
                .and_then(|v| v.get("type"))
                .and_then(Value::as_str)
                .unwrap_or("none");
            eprintln!(
                "[mobile_voip] uid={uid_tag} cmd={} sub={} res=handled call_id={} sse={sse_tag}",
                frame.cmd, frame.sub_cmd, parsed.call_id
            );
            inner.trace.record(crate::mobile::redact::TraceEntry {
                at_ms: crate::mobile::now_ms_u64(),
                cmd: frame.cmd,
                sub_cmd: frame.sub_cmd,
                req_bytes: 0,
                resp_bytes: frame.decoded_body_data.len(),
                error_code: frame.ret_code,
                elapsed_ms: 0,
                ok: true,
                note: format!("voip_rx res=handled call_id={} sse={sse_tag}", parsed.call_id),
            });

            if let Some((partner_id, call_id)) = parsed.auto_ack_415 {
                let body = pack_confirm_incoming_ack(partner_id, call_id);
                send_voip_ack(
                    &inner,
                    &sock,
                    &uid_tag,
                    frame.cmd,
                    frame.sub_cmd,
                    CMD_INCOMING_ACK,
                    SUBCMD_INCOMING_ACK,
                    "voip_ack_415",
                    &body,
                    &secret_refs,
                )
                .await;
            }
            if let Some((partner_id, call_id, acked_cmd)) = parsed.auto_ack_423 {
                let body = pack_command_ack(partner_id, call_id, acked_cmd);
                send_voip_ack(
                    &inner,
                    &sock,
                    &uid_tag,
                    frame.cmd,
                    frame.sub_cmd,
                    CMD_COMMAND_ACK,
                    SUBCMD_COMMAND_ACK,
                    "voip_ack_423",
                    &body,
                    &secret_refs,
                )
                .await;
            }

            if let Some(ref calls) = call_service {
                if let Some(signaling) = calls.mobile_signaling() {
                    if let Some(ref update) = parsed.context_update {
                        signaling.apply_context_update(update);
                    }
                    if let Some(cid) = parsed.mark_received_408 {
                        signaling.mark_received_408(cid);
                    }
                    if let Some(cid) = parsed.mark_peer_video {
                        signaling.mark_video(cid);
                    }
                }
                if let Some(ref batch) = parsed.controls_batch {
                    let mut batch = batch.clone();
                    crate::mobile::id_map::canonicalize_voip_controls_batch(&mut batch, &inner.id_map);
                    calls.handle_batch_from_at_report(&batch, "mobile_socket", crate::auth::now());
                }
            }

            if let Some(mut ev) = parsed.sse_event {
                crate::mobile::id_map::canonicalize_voip_sse_event(&mut ev, &inner.id_map);
                inner.events.publish_for(&routing_uid, ev);
            }
        }
    });
    if let Some(old) = inner.voip_task.lock().unwrap().replace(task) {
        old.abort();
    }
}

// ---------------------------------------------------------------------------
// Unit tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mobile::constants::{
        CHAT_ELEMENT_VERSION, ERR_INVALID_SESSION_KEY, ERR_SESSION_EXPIRED, SOCKET_KEY_DATA,
    };
    use crate::mobile::crypto::{pack_chat_element_frame, unpack_chat_element_frame};

    fn make_frame(
        cmd: i16,
        sub_cmd: i8,
        msg_type: i8,
        src_id: i32,
        ret_code: i32,
        body: &[u8],
    ) -> ChatElementFrame {
        let raw = pack_chat_element_frame(
            body,
            src_id,
            3,
            msg_type,
            cmd,
            sub_cmd,
            7,
            0,
            0,
            0,
            0,
            ret_code,
            CHAT_ELEMENT_VERSION,
            SOCKET_KEY_DATA,
        );
        unpack_chat_element_frame(&raw, SOCKET_KEY_DATA).unwrap()
    }

    #[test]
    fn binary_1to1_builders_match_wire_layout() {
        assert_eq!(
            pack_preselect(0x1122_3344, 0x5566_7788),
            [0x44, 0x33, 0x22, 0x11, 0x88, 0x77, 0x66, 0x55]
        );

        let req = pack_call_request(100, 200, true, "", 1, "cache");
        assert_eq!(req[0], 3); // callType 3 for video
        assert_eq!(req[1], 4); // version always 4
        assert_eq!(i32::from_le_bytes(req[2..6].try_into().unwrap()), 100);
        assert_eq!(i32::from_le_bytes(req[6..10].try_into().unwrap()), 200);
        let codec_len = u16::from_le_bytes(req[10..12].try_into().unwrap()) as usize;
        assert_eq!(
            std::str::from_utf8(&req[12..12 + codec_len]).unwrap(),
            default_mobile_codec_json()
        );
        let off = 12 + codec_len;
        assert_eq!(i32::from_le_bytes(req[off..off + 4].try_into().unwrap()), 1);
        let params_len = u16::from_le_bytes(req[off + 4..off + 6].try_into().unwrap()) as usize;
        let params: Value =
            serde_json::from_slice(&req[off + 6..off + 6 + params_len]).unwrap();
        assert_eq!(params["callType"], 1);
        assert_eq!(params["newZrtc"], 1);
        assert_eq!(params["video"]["codec"][0]["payload"], 97);
        let cache_off = off + 6 + params_len;
        let cache_len = u16::from_le_bytes(req[cache_off..cache_off + 2].try_into().unwrap()) as usize;
        assert_eq!(&req[cache_off + 2..cache_off + 2 + cache_len], b"cache");

        let voice_req = pack_call_request(100, 200, false, "", 1, "cache");
        assert_eq!(voice_req[0], 1);
        assert_eq!(voice_req[1], 4);
        let voice_off = 12 + u16::from_le_bytes(voice_req[10..12].try_into().unwrap()) as usize;
        let voice_params_len =
            u16::from_le_bytes(voice_req[voice_off + 4..voice_off + 6].try_into().unwrap()) as usize;
        let voice_params: Value = serde_json::from_slice(
            &voice_req[voice_off + 6..voice_off + 6 + voice_params_len],
        )
        .unwrap();
        assert_eq!(voice_params["callType"], 0);
        assert!(voice_params.get("video").is_none());

        let zrtp = pack_request_zrtp(11, 22, "opus", "1.2.3.4:4200", "1.2.3.4:4201", "", "{}", 1);
        assert_eq!(i32::from_le_bytes(zrtp[0..4].try_into().unwrap()), 11);
        assert_eq!(i32::from_le_bytes(zrtp[4..8].try_into().unwrap()), 22);
        // codec="opus" (2+4), rtp="1.2.3.4:4200" (2+12), rtcp="1.2.3.4:4201" (2+12), sess="22" (2+2)
        // + u16(0) + u16(0) + extern="{}" (2+2) + source=1 (4)
        assert_eq!(zrtp.len(), 8 + 6 + 14 + 14 + 4 + 4 + 4 + 4);

        let ans_ok = pack_answer_call(11, 0, 22, "sid", "1.2.3.4:4200", "", "", r#"{"ver":1}"#);
        assert_eq!(ans_ok[4], 0);
        assert_eq!(i32::from_le_bytes(ans_ok[5..9].try_into().unwrap()), 22);
        let ans_rej = pack_answer_call(11, 3, 22, "sid", "1.2.3.4:4200", "", "opus", r#"{"ver":1}"#);
        assert_eq!(ans_rej[4], 3);
        // On reject, codec and paramsJson must be empty (2 + 0 each)
        assert_eq!(ans_rej.len(), 9 + (2 + 3) + (2 + 12) + 2 + 2 + 2);

        assert_eq!(
            pack_confirm_incoming_ack(10, 20),
            [10, 0, 0, 0, 20, 0, 0, 0, 1, 0, 0, 0]
        );
        assert_eq!(
            pack_answer_ack(10, 20, 0),
            [10, 0, 0, 0, 20, 0, 0, 0, 0, 0, 0, 0]
        );
        assert_eq!(
            pack_command_ack(10, 20, 407),
            [10, 0, 0, 0, 20, 0, 0, 0, 0x97, 0x01, 0, 0]
        );

        let ring = pack_callee_ringing(10, 20, 0, 0, &default_ring_json());
        assert_eq!(i32::from_le_bytes(ring[0..4].try_into().unwrap()), 10);
        assert_eq!(i32::from_le_bytes(ring[4..8].try_into().unwrap()), 20);
        assert_eq!(i32::from_le_bytes(ring[8..12].try_into().unwrap()), 0);
        assert_eq!(i32::from_le_bytes(ring[12..16].try_into().unwrap()), 0);
        let rlen = u16::from_le_bytes(ring[16..18].try_into().unwrap()) as usize;
        let rjson: Value = serde_json::from_slice(&ring[18..18 + rlen]).unwrap();
        assert_eq!(rjson["audioCodec"][0]["payload"], 113);
        assert_eq!(rjson["extendData"]["callType"], 0);

        let cancel_v = pack_cancel_call(10, 20, 1, true);
        assert_eq!(cancel_v.len(), 16);
        assert_eq!(i32::from_le_bytes(cancel_v[12..16].try_into().unwrap()), 3);
        let cancel_a = pack_cancel_call(10, 20, 1, false);
        assert_eq!(i32::from_le_bytes(cancel_a[12..16].try_into().unwrap()), 2);

        let end1 = pack_end_call(10, None, 20, "s", "r", "e", 1);
        assert_eq!(end1[4], 0);
        assert_eq!(i32::from_le_bytes(end1[end1.len() - 4..].try_into().unwrap()), 1);
        let end2 = pack_end_call(10, None, 20, "", "", "", 2);
        assert_eq!(end2[4], 2);
        let end12 = pack_end_call(10, None, 20, "", "", "", 12);
        assert_eq!(end12[4], 3);

        let fin3 = pack_finish_call_log(10, 162, 30, 20, 3, 1, "{}", 1_700_000_000_000);
        assert_eq!(finish_call_log_sub_cmd(3), 3);
        // 5*i32 (20) + sendType i32 (4) + str32 "{}" (4+2) + i64 (8) = 38
        assert_eq!(fin3.len(), 38);
        assert_eq!(u32::from_le_bytes(fin3[24..28].try_into().unwrap()), 2);
        assert_eq!(&fin3[28..30], b"{}");

        let fin2 = pack_finish_call_log(10, 162, 30, 20, 2, 1, "{}", 1_700_000_000_000);
        assert_eq!(finish_call_log_sub_cmd(2), 2);
        assert_eq!(fin2.len(), 28); // 5*i32 + i64

        assert_eq!(pack_hold_call(1, 2, 0).len(), 12);
        assert_eq!(pack_resume_call(1, 2, 0).len(), 12);
        assert_eq!(pack_switch_to_video(1, 2, 1).len(), 12);
        assert_eq!(pack_mute_call(1, 2, 1).len(), 12);

        let cam = pack_interact_camera(1, 2, true, 7);
        assert_eq!(cam.len(), 18);
        assert_eq!(i32::from_le_bytes(cam[8..12].try_into().unwrap()), 1);
        assert_eq!(u16::from_le_bytes(cam[12..14].try_into().unwrap()), 0);
        assert_eq!(i32::from_le_bytes(cam[14..18].try_into().unwrap()), 7);
    }

    #[test]
    fn binary_group_builders_match_wire_layout() {
        let req = pack_group_request_call(99, 1, "[1,2]", 10, 1, "{}");
        // 4 + 1 + (2+5) + 2 + 4 + 1 + (2+2) = 23
        assert_eq!(req.len(), 23);
        assert_eq!(req[4], 1);
        assert_eq!(u16::from_le_bytes(req[12..14].try_into().unwrap()), 10);
        assert_eq!(req[18], 1);

        let init = pack_group_init_call(50, "sess", 99, 1, "{}", "[1]");
        // 4 + (2+4) + 4 + 1 + (2+2) + (2+3) = 24
        assert_eq!(init.len(), 24);

        let ring = pack_group_ring_ring(99, 50, 51, 0, "{}");
        assert_eq!(ring.len(), 17);

        let cancel = pack_group_cancel_call(51, 99, 50, "[1]", "{}");
        assert_eq!(cancel.len(), 21);

        let ans = pack_group_answer_call(51, 99, 50, "[1]", "{}");
        assert_eq!(ans.len(), 21);

        let end = pack_group_end_call(99, 51, 50, 1, 10, "{}");
        assert_eq!(end.len(), 19);

        let add = pack_group_add_user(50, "s", 99, 51, 1, "{}", "[2]");
        assert_eq!(add.len(), 25);

        let join = pack_group_join(99, 51, 50, 1, 0, "{}");
        assert_eq!(join.len(), 29);
        assert_eq!(join[12], 0);
        assert_eq!(i32::from_le_bytes(join[17..21].try_into().unwrap()), 0);

        let fin = pack_group_finish_log(99, 50, "opus", 150, 12, 51, 123456, "{}", 1);
        assert_eq!(fin.len(), 39);
        assert_eq!(fin[38], 1);

        let ping = pack_group_ping(51, 99, 50, -1, 0, 0, "");
        assert_eq!(ping.len(), 17);
        assert_eq!(ping[12], 0xFF); // -1i8 as u8

        let bc = pack_group_broadcast_state(51, 99, 50, 2, 1, 0, "{}");
        assert_eq!(bc.len(), 19);
        assert_eq!(bc[12], 2);
        assert_eq!(bc[13], 1);
        assert_eq!(bc[14], 0);
    }

    #[test]
    fn parse_402_incoming_invite_normalizes_codec_and_call_type() {
        let payload = json!({
            "error_code": 0,
            "data": {
                "id": 777123,
                "userId": 999,
                "partnerId": 555,
                "Dname": "Alice",
                "callType": 3,
                "sessId": "sess-abc",
                "rtpIP": "42.1.81.69:4200",
                "codec": default_mobile_codec_json(),
                "extendData": r##"{"callType":0,"newZrtc":1}"##
            }
        });
        let frame = make_frame(CMD_INCOMING_OR_ANSWER, 0, 2, 555, 0, payload.to_string().as_bytes());
        let parsed = parse_voip_push(&frame, 999).expect("402 must parse");
        assert_eq!(parsed.call_id, 777123);
        assert_eq!(parsed.partner_uid, 555);
        assert_eq!(parsed.auto_ack_415, Some((555, 777123)));
        let batch = parsed.controls_batch.unwrap();
        let data = &batch["controls"][0]["content"]["data"];
        assert_eq!(data["act"], "request");
        assert_eq!(data["callType"], 0);
        assert_eq!(data["rtcpAddress"], "42.1.81.69:4200");
        assert_eq!(data["callerName"], "Alice");
        let codec_str = data["codec"].as_str().unwrap();
        assert!(codec_str.contains("opus/48000/2"));
        assert!(codec_str.contains("opus/16000/1"));
        assert!(crate::calls::relay::negotiate_codec(codec_str).is_ok());

        // Video invite (`extendData.callType == 1`) with `userId == self_uid` and `partnerId` omitted
        let vid_payload = json!({
            "id": 888,
            "userId": 999,
            "callType": 3,
            "servers": ["42.1.81.70:4200"],
            "sessId": "s2",
            "extendData": {"callType": 1}
        });
        let vid_frame = make_frame(CMD_INCOMING_OR_ANSWER, 0, 2, 777, 0, vid_payload.to_string().as_bytes());
        let vid_parsed = parse_voip_push(&vid_frame, 999).unwrap();
        assert_eq!(vid_parsed.partner_uid, 777);
        assert_eq!(
            vid_parsed.controls_batch.unwrap()["controls"][0]["content"]["data"]["callType"],
            1
        );

        // Server ACK to our own answer (`msgType=3, subCmd=3`) must be ignored
        let self_ack = make_frame(CMD_INCOMING_OR_ANSWER, 3, 3, 999, 0, payload.to_string().as_bytes());
        assert!(parse_voip_push(&self_ack, 999).is_none());
    }

    #[test]
    fn parse_other_1to1_and_group_pushes() {
        // 407 with neekACK=1
        let f407 = make_frame(
            CMD_RINGING,
            0,
            2,
            555,
            0,
            br#"{"id":101,"partnerId":555,"status":0,"neekACK":1}"#,
        );
        let p407 = parse_voip_push(&f407, 999).unwrap();
        assert_eq!(p407.auto_ack_423, Some((555, 101, 407)));
        assert_eq!(
            p407.controls_batch.unwrap()["controls"][0]["content"]["data"]["act"],
            "ringring"
        );

        // 408
        let f408 = make_frame(CMD_ANSWER_ACK, 0, 3, 555, 0, br#"{"id":101,"partnerId":555}"#);
        let p408 = parse_voip_push(&f408, 999).unwrap();
        assert_eq!(p408.mark_received_408, Some(101));
        assert_eq!(
            p408.controls_batch.unwrap()["controls"][0]["content"]["data"]["act"],
            "answerack"
        );

        // 403 busy / 424 answer
        let f403 = make_frame(CMD_PEER_ANSWER, 0, 3, 555, 0, br#"{"id":101,"status":6}"#);
        assert_eq!(
            parse_voip_push(&f403, 999).unwrap().controls_batch.unwrap()["controls"][0]["content"]["data"]["act"],
            "busy"
        );
        let f424 = make_frame(CMD_PEER_ANSWER_COMPACT, 0, 3, 555, 0, br#"{"id":101,"status":0}"#);
        assert_eq!(
            parse_voip_push(&f424, 999).unwrap().controls_batch.unwrap()["controls"][0]["content"]["data"]["act"],
            "answer"
        );

        // Binary 405 & 409
        let mut bin = Vec::new();
        bin.extend_from_slice(&555_i32.to_le_bytes());
        bin.extend_from_slice(&101_i32.to_le_bytes());
        let f405 = make_frame(CMD_CANCEL, 0, 2, 555, 0, &bin);
        assert_eq!(
            parse_voip_push(&f405, 999).unwrap().controls_batch.unwrap()["controls"][0]["content"]["data"]["act"],
            "cancel"
        );
        let f409 = make_frame(CMD_END, 0, 2, 555, 0, &bin);
        assert_eq!(
            parse_voip_push(&f409, 999).unwrap().controls_batch.unwrap()["controls"][0]["content"]["data"]["act"],
            "end"
        );

        // 412 switch to video
        let f412 = make_frame(CMD_SWITCH_VIDEO, 0, 2, 555, 0, br#"{"id":101}"#);
        let p412 = parse_voip_push(&f412, 999).unwrap();
        assert_eq!(p412.mark_peer_video, Some(101));
        assert_eq!(
            p412.controls_batch.unwrap()["controls"][0]["content"]["data"]["act"],
            "audiotovideo"
        );

        // Binary 421 -> raw peer control without `act`
        let bin421 = pack_interact_camera(555, 101, true, 0);
        let f421 = make_frame(CMD_CAMERA_STATE, 0, 2, 555, 0, &bin421);
        let p421 = parse_voip_push(&f421, 999).unwrap();
        let d421 = &p421.controls_batch.unwrap()["controls"][0]["content"]["data"];
        assert!(d421.get("act").is_none());
        assert_eq!(d421["callId"], 101);
        assert_eq!(d421["reason"], 7);
        assert_eq!(d421["type"], 1);

        // 465 group invite
        let f465 = make_frame(
            CMD_GROUP_PUSH_INVITE,
            0,
            2,
            555,
            0,
            br#"{"id":303,"groupId":404,"hostCall":555,"groupName":"Team"}"#,
        );
        let p465 = parse_voip_push(&f465, 999).unwrap();
        let d465 = &p465.controls_batch.unwrap()["controls"][0]["content"]["data"];
        assert_eq!(d465["act"], "grouprequest");
        assert_eq!(d465["callId"], 303);
        assert_eq!(d465["groupId"], "404");
        assert_eq!(d465["callerName"], "Team");

        // 443 -> call_signal SSE; 466 -> group_call_event SSE
        let f443 = make_frame(CMD_MUTE, 0, 2, 555, 0, br#"{"id":101,"status":1}"#);
        assert_eq!(
            parse_voip_push(&f443, 999).unwrap().sse_event.unwrap()["type"],
            "call_signal"
        );
        let f466 = make_frame(CMD_GROUP_PUSH_ANSWER, 0, 2, 555, 0, br#"{"callId":303}"#);
        assert_eq!(
            parse_voip_push(&f466, 999).unwrap().sse_event.unwrap()["type"],
            "group_call_event"
        );
    }

    #[test]
    fn helpers_and_requestcall_normalization_work() {
        assert_eq!(parse_uid_i32("12345").unwrap(), 12345);
        assert_eq!(parse_uid_i32("3000000000").unwrap(), 3_000_000_000_u32 as i32);
        assert!(matches!(
            parse_uid_i32("0"),
            Err(crate::zalo::chat::Error::Protocol("invalid_partner_id"))
        ));
        assert!(matches!(
            parse_uid_i32("bad"),
            Err(crate::zalo::chat::Error::Protocol("invalid_partner_id"))
        ));

        assert!(matches!(
            map_mobile_err(MobileError::SessionExpired { code: 102, message: "x".into() }),
            crate::zalo::chat::Error::LoggedOut
        ));
        assert!(matches!(
            map_mobile_err(MobileError::Timeout("t".into())),
            crate::zalo::chat::Error::Http(crate::zalo::http::Error::Timeout)
        ));
        assert!(matches!(
            map_mobile_err(MobileError::Transport("n".into())),
            crate::zalo::chat::Error::Http(crate::zalo::http::Error::Network)
        ));

        let raw_ok = json!({
            "error_code": 0,
            "data": {
                "status": 3,
                "sessId": "sess-401-token",
                "rtpIP": "42.1.81.69:4200"
            }
        });
        let norm_ok =
            MobileCallSignaling::normalize_requestcall_response(&raw_ok, "111", "222", 333);
        assert_eq!(norm_ok["status"], 0);
        assert_eq!(norm_ok["raw_status"], 3);
        assert_eq!(norm_ok["fromId"], "111");
        assert_eq!(norm_ok["toId"], "222");
        assert_eq!(norm_ok["rtcpIP"], "42.1.81.69:4200");
        let alloc = crate::calls::relay::allocation(&norm_ok).expect("relay::allocation must succeed");
        assert_eq!(alloc.rtp_address, "42.1.81.69:4200");
        assert_eq!(alloc.rtcp_address, "42.1.81.69:4200");
        assert_eq!(alloc.session_id, "sess-401-token");
        assert_eq!(alloc.local_session, Some(111));
        assert_eq!(alloc.peer_session, Some(222));

        let raw_err = json!({ "error_code": 11100, "data": { "status": 0 } });
        let norm_err =
            MobileCallSignaling::normalize_requestcall_response(&raw_err, "111", "222", 333);
        assert_eq!(norm_err["status"], 11100);
    }

    #[test]
    fn msg_type_3_filter_matches_zola_voip_socket_rules() {
        let mut bin_end = Vec::new();
        bin_end.extend_from_slice(&555_i32.to_le_bytes());
        bin_end.extend_from_slice(&101_i32.to_le_bytes());
        // Non-empty msg_type == 3 ACK on CMD_END (409) and CMD_CANCEL (405) must be dropped.
        let ack_409 = make_frame(CMD_END, 0, 3, 555, 0, &bin_end);
        assert!(parse_voip_push(&ack_409, 999).is_none());
        let ack_405 = make_frame(CMD_CANCEL, 0, 3, 555, 0, br#"{"id":101}"#);
        assert!(parse_voip_push(&ack_405, 999).is_none());

        // Non-empty msg_type == 3 on CMD_RINGING (407), CMD_ANSWER_ACK (408), CMD_PEER_ANSWER (403) must parse.
        let r407 = make_frame(CMD_RINGING, 0, 3, 555, 0, br#"{"id":101,"status":0}"#);
        assert!(parse_voip_push(&r407, 999).is_some());
        let empty_r407 = make_frame(CMD_RINGING, 0, 3, 555, 0, b"");
        assert!(parse_voip_push(&empty_r407, 999).is_none());

        let r408 = make_frame(CMD_ANSWER_ACK, 0, 3, 555, 0, br#"{"id":101}"#);
        assert!(parse_voip_push(&r408, 999).is_some());
        let r403 = make_frame(CMD_PEER_ANSWER, 0, 3, 555, 0, br#"{"id":101,"status":0}"#);
        assert!(parse_voip_push(&r403, 999).is_some());
    }

    #[test]
    fn binary_switch_video_and_finish_log_parse_correctly() {
        // Binary 412 with status = 3 (decline): ctrl["status"] == 3 and mark_peer_video == None.
        let bin_412_decline = pack_switch_to_video(555, 101, 3);
        let f412_decline = make_frame(CMD_SWITCH_VIDEO, 0, 2, 555, 0, &bin_412_decline);
        let p412_decline = parse_voip_push(&f412_decline, 999).unwrap();
        assert_eq!(p412_decline.mark_peer_video, None);
        assert_eq!(
            p412_decline.controls_batch.unwrap()["controls"][0]["content"]["data"]["status"],
            3
        );

        // Binary 412 with status = 2 (accept/upgrade): mark_peer_video == Some(101).
        let bin_412_accept = pack_switch_to_video(555, 101, 2);
        let f412_accept = make_frame(CMD_SWITCH_VIDEO, 0, 2, 555, 0, &bin_412_accept);
        let p412_accept = parse_voip_push(&f412_accept, 999).unwrap();
        assert_eq!(p412_accept.mark_peer_video, Some(101));
        assert_eq!(
            p412_accept.controls_batch.unwrap()["controls"][0]["content"]["data"]["status"],
            2
        );

        // Binary 406 finish log: [partner:4][status:4][duration:4][call_id:4]...
        let bin_406 = pack_finish_call_log(555, 162, 42, 777, 2, 1, "", 1_700_000_000_000);
        let f406 = make_frame(CMD_FINISH_LOG, SUBCMD_FINISH_LOG_V2, 2, 555, 0, &bin_406);
        let p406 = parse_voip_push(&f406, 999).unwrap();
        assert_eq!(p406.call_id, 777);
        assert_eq!(p406.partner_uid, 555);
        let sse = p406.sse_event.unwrap();
        assert_eq!(sse["call_id"], 777);
        assert_eq!(sse["data"]["status"], 162);
        assert_eq!(sse["data"]["duration"], 42);
    }

    #[test]
    fn write_str16_never_splits_utf8_codepoint() {
        // 'é' is 2 bytes; repeating 40000 times = 80000 bytes (> 65535).
        // With an odd prefix byte 'a', 65535 lands on the second byte of a 2-byte char.
        let mut s = String::from("a");
        s.push_str(&"é".repeat(40_000));
        let mut buf = Vec::new();
        write_str16(&mut buf, &s);
        let len = u16::from_le_bytes([buf[0], buf[1]]) as usize;
        assert!(len <= u16::MAX as usize);
        assert_eq!(buf.len(), 2 + len);
        assert!(std::str::from_utf8(&buf[2..]).is_ok());

        // 4-byte emoji '🦀' near 65535 boundary.
        let mut s4 = String::from("ab");
        s4.push_str(&"🦀".repeat(20_000));
        let mut buf4 = Vec::new();
        write_str16(&mut buf4, &s4);
        let len4 = u16::from_le_bytes([buf4[0], buf4[1]]) as usize;
        assert!(len4 <= u16::MAX as usize);
        assert_eq!(buf4.len(), 2 + len4);
        assert!(std::str::from_utf8(&buf4[2..]).is_ok());
    }

    #[test]
    fn map_mobile_err_maps_terminal_server_auth_errors_to_logged_out() {
        assert!(matches!(
            map_mobile_err(MobileError::Server {
                code: ERR_SESSION_EXPIRED,
                message: "expired".into(),
            }),
            crate::zalo::chat::Error::LoggedOut
        ));
        assert!(matches!(
            map_mobile_err(MobileError::Server {
                code: ERR_INVALID_SESSION_KEY,
                message: "invalid key".into(),
            }),
            crate::zalo::chat::Error::LoggedOut
        ));
    }

    #[tokio::test]
    async fn mobile_call_signaling_breaks_arc_cycle_with_runtime() {
        let root = crate::test_support::Fixture::new();
        let events = Arc::new(crate::events::EventHub::default());
        let rt = Arc::new(crate::mobile::MobileRuntime::new(
            root.0.clone(),
            root.0.join("proxy.json"),
            Arc::clone(&events),
            Some("100".to_owned()),
        ));
        let sig = Arc::new(MobileCallSignaling::new(Arc::clone(&rt), "100".to_owned()));
        let calls = crate::calls::service::CallService::new_mobile(
            sig,
            crate::webhooks::Webhooks::open(&root.0, &json!({})),
            events,
            None,
            &root.0,
            Arc::new(crate::calls::trace::CallTrace::new(&root.0)),
        );
        rt.set_call_service(Arc::clone(&calls));
        let weak_calls = Arc::downgrade(&calls);
        drop(calls);
        assert!(weak_calls.upgrade().is_some());
        drop(rt);
        assert!(
            weak_calls.upgrade().is_none(),
            "dropping MobileRuntime must release CallService without Arc cycle"
        );
    }
}
