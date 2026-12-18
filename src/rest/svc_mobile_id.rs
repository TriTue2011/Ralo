//! Centralized PC (19-digit) -> Mobile (9-digit) ID translation at the `/api/svc/{action}` entrance.

use axum::{
    body::Body,
    extract::Request,
    http::{StatusCode, header},
    response::Response,
};
use serde_json::{Value, json};

use super::super::{App, MAX_JSON, authenticated, error, read_body};
use crate::{
    accounts::SessionMode,
    mobile::id_map::{IdKind, IdMapStore, is_pc_id},
};

struct TranslateCtx<'a> {
    id_map: &'a IdMapStore,
    session_uid: i64,
    own_uid: Option<&'a str>,
    session_group_ids: &'a [i64],
}

#[derive(Clone, Copy)]
struct TokenOpts {
    is_actor: bool,
    strip_g: bool,
    strip_u: bool,
    strip_zero_suffix: bool,
    allow_zero: bool,
    allow_unmapped: bool,
}

impl Default for TokenOpts {
    fn default() -> Self {
        Self {
            is_actor: false,
            strip_g: false,
            strip_u: false,
            strip_zero_suffix: false,
            allow_zero: false,
            allow_unmapped: false,
        }
    }
}

pub(super) async fn translate_request(
    app: &App,
    action: &str,
    request: Request,
) -> Result<Request, Response> {
    if matches!(action, "upload_attachment" | "upload_product_photo") {
        return Ok(request);
    }
    if !authenticated(app, request.headers()) {
        return Ok(request);
    }
    if action.is_empty()
        || !action
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
        || !include_str!("svc_actions.txt")
            .split_whitespace()
            .any(|a| a == action)
    {
        return Ok(request);
    }
    if super::super::account_mode::require(SessionMode::Mobile, action).is_err() {
        return Ok(request);
    }
    let Some((_, session)) = app.zalo.mobile.session_with_gen() else {
        return Ok(request);
    };
    if session.is_expired() {
        return Ok(request);
    }

    let (mut parts, body_stream) = request.into_parts();
    let raw = read_body(body_stream, MAX_JSON)
        .await
        .map_err(|e| e.response("json_qua_lon"))?;
    let Ok(mut body) = serde_json::from_slice::<Value>(&raw) else {
        return Ok(Request::from_parts(parts, Body::from(raw)));
    };
    if !body.is_object() {
        return Ok(Request::from_parts(parts, Body::from(raw)));
    }

    let id_map = app.zalo.mobile.id_map();
    let own_uid = app
        .zalo
        .local_ingress()
        .map(|ing| ing.own_uid().to_owned())
        .or_else(|| app.zalo.active_uid());

    translate_body(
        action,
        &mut body,
        &id_map,
        session.uid,
        own_uid.as_deref(),
        &session.group_ids,
    )?;

    let new_bytes = serde_json::to_vec(&body)
        .map_err(|_| error(StatusCode::INTERNAL_SERVER_ERROR, "loi_json"))?;
    parts.headers.remove(header::CONTENT_LENGTH);
    Ok(Request::from_parts(parts, Body::from(new_bytes)))
}

pub(crate) fn translate_body(
    action: &str,
    body: &mut Value,
    id_map: &IdMapStore,
    session_uid: i64,
    own_uid: Option<&str>,
    session_group_ids: &[i64],
) -> Result<(), Response> {
    if !body.is_object() {
        return Ok(());
    }
    let ctx = TranslateCtx {
        id_map,
        session_uid,
        own_uid,
        session_group_ids,
    };

    match action {
        // -------------------------------------------------------------------
        // Nhắn tin cơ bản (svc.rs::mobile_dispatch)
        // -------------------------------------------------------------------
        "mark_seen" | "send_seen_event" => {
            if let Some(kind) = infer_thread_kind(body, None, false, false) {
                translate_single_keys(
                    &ctx,
                    body,
                    &["thread_id"],
                    kind,
                    TokenOpts {
                        allow_unmapped: true,
                        ..Default::default()
                    },
                )?;
            }
        }
        "send_typing_event" | "undo_message" | "undo" | "send_sticker" | "send_location" => {
            if let Some(kind) = infer_thread_kind(body, None, false, false) {
                translate_single_keys(&ctx, body, &["thread_id"], kind, TokenOpts::default())?;
            }
        }
        "delete_message" => {
            if let Some(kind) = infer_thread_kind(body, None, false, false) {
                translate_single_keys(&ctx, body, &["thread_id"], kind, TokenOpts::default())?;
            }
            translate_single_keys(
                &ctx,
                body,
                &["owner_id"],
                IdKind::User,
                TokenOpts {
                    is_actor: true,
                    ..Default::default()
                },
            )?;
        }
        "add_reaction" => {
            if let Some(kind) = infer_thread_kind(body, None, false, false) {
                translate_single_keys(&ctx, body, &["thread_id"], kind, TokenOpts::default())?;
            }
            translate_single_keys(
                &ctx,
                body,
                &["msg_sender", "owner_id"],
                IdKind::User,
                TokenOpts {
                    is_actor: true,
                    ..Default::default()
                },
            )?;
        }
        "get_group_info" => {
            translate_single_keys(
                &ctx,
                body,
                &["group_id", "groupId", "grid", "thread_id"],
                IdKind::Group,
                TokenOpts {
                    strip_g: true,
                    strip_zero_suffix: true,
                    ..Default::default()
                },
            )?;
        }

        // -------------------------------------------------------------------
        // Cá nhân (svc_mobile.rs)
        // -------------------------------------------------------------------
        "block_user"
        | "unblock_user"
        | "block_view_feed"
        | "last_online"
        | "send_friend_request"
        | "accept_friend_request"
        | "reject_friend_request" => {
            translate_single_keys(&ctx, body, &["user_id"], IdKind::User, TokenOpts::default())?;
        }
        "change_friend_alias"
        | "remove_friend_alias"
        | "undo_friend_request"
        | "remove_friend" => {
            translate_single_keys(
                &ctx,
                body,
                &["friend_id", "user_id"],
                IdKind::User,
                TokenOpts::default(),
            )?;
        }
        "get_user_info" => {
            translate_list_keys(
                &ctx,
                body,
                &["user_id", "ids", "uid"],
                IdKind::User,
                TokenOpts {
                    strip_zero_suffix: true,
                    ..Default::default()
                },
            )?;
        }

        // -------------------------------------------------------------------
        // Gọi (svc_mobile_call.rs)
        // -------------------------------------------------------------------
        "send_voice_call" => {
            if let Some(kind) = infer_call_thread_kind(body) {
                translate_single_keys(
                    &ctx,
                    body,
                    &["callee_id", "calleeId"],
                    kind,
                    TokenOpts::default(),
                )?;
            }
        }
        "request_voice_call" | "send_request_voice_call" => {
            translate_single_keys(
                &ctx,
                body,
                &["callee_id", "calleeId"],
                IdKind::User,
                TokenOpts::default(),
            )?;
        }
        "ring_ring_voice_call" => {
            translate_single_keys(
                &ctx,
                body,
                &["caller_id", "callerId"],
                IdKind::User,
                TokenOpts::default(),
            )?;
        }
        "answer_ack_voice_call" => {
            translate_single_keys(
                &ctx,
                body,
                &["callee_id", "calleeId", "caller_id", "callerId"],
                IdKind::User,
                TokenOpts::default(),
            )?;
        }
        "log_end_voice_call" => {
            translate_single_keys(
                &ctx,
                body,
                &["partner_id", "partnerId", "thread_id", "uidTo"],
                IdKind::User,
                TokenOpts::default(),
            )?;
        }
        "hold_voice_call" | "unhold_voice_call" => {
            translate_single_keys(
                &ctx,
                body,
                &[
                    "uid_to",
                    "uidTo",
                    "callee_id",
                    "calleeId",
                    "caller_id",
                    "callerId",
                ],
                IdKind::User,
                TokenOpts::default(),
            )?;
        }
        "get_group_call_state" | "join_group_call" | "broadcast_group_call_state" => {
            translate_single_keys(
                &ctx,
                body,
                &["group_id", "groupId", "grid", "thread_id", "threadId"],
                IdKind::Group,
                TokenOpts::default(),
            )?;
            translate_single_keys(
                &ctx,
                body,
                &["host_call", "hostCall"],
                IdKind::User,
                TokenOpts {
                    allow_zero: true,
                    ..Default::default()
                },
            )?;
        }
        "request_group_call" | "send_request_group_call" => {
            translate_single_keys(
                &ctx,
                body,
                &["group_id", "groupId", "grid", "thread_id", "threadId"],
                IdKind::Group,
                TokenOpts::default(),
            )?;
            translate_list_keys(
                &ctx,
                body,
                &["member_ids", "memberIds", "members", "uids"],
                IdKind::User,
                TokenOpts::default(),
            )?;
        }
        "add_user_group_call"
        | "finish_group_call"
        | "answer_group_call"
        | "cancel_group_call"
        | "end_group_call"
        | "ring_ring_group_call"
        | "ping_group_call" => {
            translate_single_keys(
                &ctx,
                body,
                &["group_id", "groupId", "grid", "thread_id", "threadId"],
                IdKind::Group,
                TokenOpts::default(),
            )?;
            translate_list_keys(
                &ctx,
                body,
                &["member_ids", "memberIds", "members", "uids"],
                IdKind::User,
                TokenOpts::default(),
            )?;
            translate_single_keys(
                &ctx,
                body,
                &["host_call", "hostCall"],
                IdKind::User,
                TokenOpts {
                    allow_zero: true,
                    ..Default::default()
                },
            )?;
        }

        // -------------------------------------------------------------------
        // Mở rộng (svc_mobile_extra.rs)
        // -------------------------------------------------------------------
        "get_o_a_profile" => {
            translate_single_keys(
                &ctx,
                body,
                &["oa_id", "oaId", "thread_id"],
                IdKind::User,
                TokenOpts::default(),
            )?;
        }
        "block_o_a" | "unblock_o_a" => {
            translate_single_keys(
                &ctx,
                body,
                &["oaId", "oa_id"],
                IdKind::User,
                TokenOpts::default(),
            )?;
        }
        "get_biz_account" | "get_full_avatar" => {
            translate_single_keys(
                &ctx,
                body,
                &["friendId", "friend_id", "user_id", "uid"],
                IdKind::User,
                TokenOpts::default(),
            )?;
        }
        "create_auto_reply" | "update_auto_reply" => {
            let opts = TokenOpts {
                strip_zero_suffix: true,
                ..Default::default()
            };
            translate_list_keys(&ctx, body, &["uids", "uidList"], IdKind::User, opts)?;
            if let Some(params) = body.get_mut("params").filter(|v| v.is_object()) {
                translate_list_keys(&ctx, params, &["uids", "uidList"], IdKind::User, opts)?;
            }
        }
        "get_mini_profile" | "get_avatar_url_profile" => {
            translate_list_keys(
                &ctx,
                body,
                &["friendIds", "friend_ids", "user_ids", "uids"],
                IdKind::User,
                TokenOpts {
                    strip_zero_suffix: true,
                    ..Default::default()
                },
            )?;
        }
        "get_profile_extra" => {
            translate_single_keys(
                &ctx,
                body,
                &["profileId", "profile_id", "user_id", "uid"],
                IdKind::User,
                TokenOpts::default(),
            )?;
        }
        "sync_profiles" => {
            translate_list_keys(
                &ctx,
                body,
                &["user_ids", "userIds"],
                IdKind::User,
                TokenOpts::default(),
            )?;
        }
        "get_q_r" | "get_multi_user_q_r_codes" => {
            let keys = &["fids", "userId", "user_id", "userIds", "user_ids"];
            let opts = TokenOpts {
                strip_zero_suffix: true,
                ..Default::default()
            };
            translate_list_keys(&ctx, body, keys, IdKind::User, opts)?;
            if let Some(params) = body.get_mut("params").filter(|v| v.is_object()) {
                translate_list_keys(&ctx, params, keys, IdKind::User, opts)?;
            }
        }
        "update_close_friend" => {
            let keys = &["fids", "friendIds", "friend_ids", "user_id"];
            let opts = TokenOpts {
                strip_zero_suffix: true,
                ..Default::default()
            };
            translate_list_keys(&ctx, body, keys, IdKind::User, opts)?;
            if let Some(params) = body.get_mut("params").filter(|v| v.is_object()) {
                translate_list_keys(&ctx, params, keys, IdKind::User, opts)?;
            }
        }
        "remove_friend_recommendation" | "remove_friend_recommendation_v2" => {
            translate_single_keys(
                &ctx,
                body,
                &["uid", "user_id"],
                IdKind::User,
                TokenOpts::default(),
            )?;
        }
        "get_friend_request_status" => {
            translate_single_keys(
                &ctx,
                body,
                &["friendId", "fid", "friend_id", "user_id"],
                IdKind::User,
                TokenOpts::default(),
            )?;
        }
        "get_phonebook_v2" => {
            translate_single_keys(
                &ctx,
                body,
                &["uid_from", "uidFrom"],
                IdKind::User,
                TokenOpts {
                    allow_zero: true,
                    ..Default::default()
                },
            )?;
        }
        "verify_friend" => {
            translate_verify_friend_container(&ctx, body)?;
            if let Some(params) = body.get_mut("params").filter(|v| v.is_object()) {
                translate_verify_friend_container(&ctx, params)?;
            }
        }
        "encrypt_gids" => {
            translate_list_keys(
                &ctx,
                body,
                &["uids", "noiseUids", "noise_uids", "user_ids", "userIds", "ids"],
                IdKind::User,
                TokenOpts {
                    strip_zero_suffix: true,
                    ..Default::default()
                },
            )?;
        }
        "send_report" => {
            if let Some(kind) = infer_thread_kind(body, None, false, false) {
                translate_single_keys(
                    &ctx,
                    body,
                    &["thread_id", "threadId"],
                    kind,
                    TokenOpts::default(),
                )?;
            }
        }
        "send_bank_card" => {
            translate_send_bank_card_container(&ctx, body, None)?;
            let body_snap = body.clone();
            translate_json_object_field(body, &["params"], |params| {
                translate_send_bank_card_container(&ctx, params, Some(&body_snap))
            })?;
        }

        // -------------------------------------------------------------------
        // Miền A — Nhóm (svc_mobile_groups.rs)
        // -------------------------------------------------------------------
        "get_group_info_v2"
        | "get_extra_group_info"
        | "join_group_invite_box"
        | "delete_group_invite_box" => {
            translate_list_keys(
                &ctx,
                body,
                &[
                    "group_ids",
                    "groupIds",
                    "grids",
                    "group_id",
                    "groupId",
                    "grid",
                    "thread_id",
                ],
                IdKind::Group,
                TokenOpts {
                    strip_g: true,
                    strip_zero_suffix: true,
                    ..Default::default()
                },
            )?;
        }
        "get_group_members_info" => {
            translate_list_keys(
                &ctx,
                body,
                &[
                    "member_ids",
                    "memberId",
                    "member_id",
                    "user_ids",
                    "user_id",
                    "ids",
                ],
                IdKind::User,
                TokenOpts {
                    strip_zero_suffix: true,
                    ..Default::default()
                },
            )?;
        }
        "get_group_link"
        | "get_group_link_info"
        | "get_group_invite_box_info"
        | "change_group_name"
        | "update_group_settings"
        | "enable_group_link"
        | "disable_group_link"
        | "join_group"
        | "disperse_group" => {
            translate_single_keys(
                &ctx,
                body,
                &["group_id", "groupId", "grid", "thread_id"],
                IdKind::Group,
                TokenOpts {
                    strip_g: true,
                    strip_zero_suffix: true,
                    ..Default::default()
                },
            )?;
        }
        "get_pending_group_members" => {
            translate_single_keys(
                &ctx,
                body,
                &["group_id", "groupId", "grid", "thread_id"],
                IdKind::Group,
                TokenOpts {
                    strip_g: true,
                    strip_zero_suffix: true,
                    ..Default::default()
                },
            )?;
            translate_single_keys(
                &ctx,
                body,
                &["last_uid", "lastUid", "last_id", "lastId"],
                IdKind::User,
                TokenOpts {
                    allow_zero: true,
                    strip_zero_suffix: true,
                    ..Default::default()
                },
            )?;
        }
        "leave_group" => {
            translate_single_keys(
                &ctx,
                body,
                &["group_id", "groupId", "grid", "thread_id"],
                IdKind::Group,
                TokenOpts {
                    strip_g: true,
                    strip_zero_suffix: true,
                    ..Default::default()
                },
            )?;
            translate_single_keys(
                &ctx,
                body,
                &["new_owner_id", "newOwnerId", "newAdminId"],
                IdKind::User,
                TokenOpts {
                    allow_zero: true,
                    strip_zero_suffix: true,
                    ..Default::default()
                },
            )?;
        }
        "get_group_blocked_members" | "get_group_blocked_member" => {
            translate_single_keys(
                &ctx,
                body,
                &["group_id", "groupId", "grid", "thread_id"],
                IdKind::Group,
                TokenOpts {
                    strip_g: true,
                    strip_zero_suffix: true,
                    ..Default::default()
                },
            )?;
            translate_single_keys(
                &ctx,
                body,
                &["last_id", "lastId"],
                IdKind::User,
                TokenOpts {
                    allow_zero: true,
                    ..Default::default()
                },
            )?;
        }
        "get_group_invite_box_list" => {
            translate_single_keys(
                &ctx,
                body,
                &["last_gid", "lastGroupId", "last_group_id"],
                IdKind::Group,
                TokenOpts {
                    strip_g: true,
                    allow_zero: true,
                    ..Default::default()
                },
            )?;
        }
        "get_related_friend_group" => {
            translate_list_keys(
                &ctx,
                body,
                &[
                    "friend_ids",
                    "friendId",
                    "friend_id",
                    "user_ids",
                    "userId",
                    "user_id",
                    "ids",
                ],
                IdKind::User,
                TokenOpts {
                    strip_zero_suffix: true,
                    ..Default::default()
                },
            )?;
        }
        "create_group" => {
            translate_list_keys(
                &ctx,
                body,
                &["member_ids", "members", "memberIds", "user_ids", "user_id"],
                IdKind::User,
                TokenOpts {
                    strip_zero_suffix: true,
                    ..Default::default()
                },
            )?;
        }
        "change_group_owner" => {
            translate_single_keys(
                &ctx,
                body,
                &["group_id", "groupId", "grid", "thread_id"],
                IdKind::Group,
                TokenOpts {
                    strip_g: true,
                    strip_zero_suffix: true,
                    ..Default::default()
                },
            )?;
            translate_list_keys(
                &ctx,
                body,
                &["member_id", "newAdminId", "new_owner_id", "user_id", "uid"],
                IdKind::User,
                TokenOpts {
                    strip_zero_suffix: true,
                    ..Default::default()
                },
            )?;
        }
        "add_user_to_group"
        | "invite_members_v2"
        | "remove_user_from_group"
        | "add_group_deputy"
        | "remove_group_deputy"
        | "add_group_blocked_member"
        | "remove_group_blocked_member" => {
            translate_single_keys(
                &ctx,
                body,
                &["group_id", "groupId", "grid", "thread_id"],
                IdKind::Group,
                TokenOpts {
                    strip_g: true,
                    strip_zero_suffix: true,
                    ..Default::default()
                },
            )?;
            translate_list_keys(
                &ctx,
                body,
                &[
                    "member_id",
                    "member_ids",
                    "members",
                    "user_id",
                    "user_ids",
                    "ids",
                ],
                IdKind::User,
                TokenOpts {
                    strip_zero_suffix: true,
                    ..Default::default()
                },
            )?;
        }
        "invite_user_to_groups" => {
            translate_invite_user_to_groups_container(&ctx, body)?;
            translate_json_object_field(body, &["params"], |params| {
                translate_invite_user_to_groups_container(&ctx, params)
            })?;
        }
        "remove_user_from_groups" => {
            translate_list_keys(
                &ctx,
                body,
                &[
                    "group_ids",
                    "groupIds",
                    "grids",
                    "group_id",
                    "groupId",
                    "grid",
                    "thread_id",
                ],
                IdKind::Group,
                TokenOpts {
                    strip_g: true,
                    strip_zero_suffix: true,
                    ..Default::default()
                },
            )?;
            translate_list_keys(
                &ctx,
                body,
                &[
                    "member_id",
                    "memberId",
                    "member_ids",
                    "members",
                    "user_id",
                    "user_ids",
                    "ids",
                ],
                IdKind::User,
                TokenOpts {
                    strip_zero_suffix: true,
                    ..Default::default()
                },
            )?;
        }
        "review_pending_member_request" => {
            translate_single_keys(
                &ctx,
                body,
                &["group_id", "groupId", "grid", "thread_id"],
                IdKind::Group,
                TokenOpts {
                    strip_g: true,
                    strip_zero_suffix: true,
                    ..Default::default()
                },
            )?;
            let member_keys = &[
                "members",
                "member_ids",
                "member_id",
                "user_ids",
                "user_id",
                "ids",
            ];
            let member_opts = TokenOpts {
                strip_zero_suffix: true,
                ..Default::default()
            };
            translate_review_members(&ctx, body, member_keys, member_opts)?;
            translate_json_object_field(body, &["payload"], |payload| {
                translate_review_members(&ctx, payload, member_keys, member_opts)
            })?;
        }

        // -------------------------------------------------------------------
        // Miền B — Hội thoại (svc_mobile_conv.rs)
        // -------------------------------------------------------------------
        "get_last_seen" => {
            let list_opts = TokenOpts {
                strip_zero_suffix: true,
                ..Default::default()
            };
            translate_list_keys(&ctx, body, &["user_ids", "userIds"], IdKind::User, list_opts)?;
            translate_list_keys(
                &ctx,
                body,
                &["group_ids", "groupIds"],
                IdKind::Group,
                list_opts,
            )?;
            let has_user = has_non_empty_any(body, &["user_ids", "userIds"]);
            let has_group = has_non_empty_any(body, &["group_ids", "groupIds"]);
            if !has_user
                && !has_group
                && let Some(kind) = infer_thread_kind(body, None, true, false)
            {
                translate_list_keys(
                    &ctx,
                    body,
                    &["thread_id", "threadId", "thread_ids", "threadIds"],
                    kind,
                    list_opts,
                )?;
            }
        }
        "get_last_seen_reaction" => {
            const USER_KEYS: &[&str] = &["user_ids", "userIds", "oneone"];
            const GROUP_KEYS: &[&str] = &["group_ids", "groupIds", "group"];
            let user_opts = TokenOpts {
                strip_zero_suffix: true,
                allow_unmapped: true,
                ..Default::default()
            };
            let group_opts = TokenOpts {
                strip_g: true,
                strip_zero_suffix: true,
                allow_unmapped: true,
                ..Default::default()
            };
            translate_list_keys(&ctx, body, USER_KEYS, IdKind::User, user_opts)?;
            translate_list_keys(&ctx, body, GROUP_KEYS, IdKind::Group, group_opts)?;

            let mut has_nested_filter = false;
            translate_json_object_field(body, &["param"], |param| {
                if has_non_empty_any(param, USER_KEYS) || has_non_empty_any(param, GROUP_KEYS) {
                    has_nested_filter = true;
                }
                translate_list_keys(&ctx, param, USER_KEYS, IdKind::User, user_opts)?;
                translate_list_keys(&ctx, param, GROUP_KEYS, IdKind::Group, group_opts)?;
                Ok(())
            })?;
            translate_json_object_field(body, &["params"], |params| {
                if has_non_empty_any(params, USER_KEYS) || has_non_empty_any(params, GROUP_KEYS) {
                    has_nested_filter = true;
                }
                translate_list_keys(&ctx, params, USER_KEYS, IdKind::User, user_opts)?;
                translate_list_keys(&ctx, params, GROUP_KEYS, IdKind::Group, group_opts)?;
                translate_json_object_field(params, &["param"], |param| {
                    if has_non_empty_any(param, USER_KEYS) || has_non_empty_any(param, GROUP_KEYS) {
                        has_nested_filter = true;
                    }
                    translate_list_keys(&ctx, param, USER_KEYS, IdKind::User, user_opts)?;
                    translate_list_keys(&ctx, param, GROUP_KEYS, IdKind::Group, group_opts)?;
                    Ok(())
                })?;
                Ok(())
            })?;

            let has_user = has_non_empty_any(body, USER_KEYS);
            let has_group = has_non_empty_any(body, GROUP_KEYS);
            if !has_user
                && !has_group
                && !has_nested_filter
                && let Some(kind) = infer_thread_kind(body, None, true, false)
            {
                let thread_opts = if kind == IdKind::Group {
                    group_opts
                } else {
                    user_opts
                };
                translate_list_keys(
                    &ctx,
                    body,
                    &["thread_id", "threadId", "thread_ids", "threadIds"],
                    kind,
                    thread_opts,
                )?;
            }
        }
        "preload_conversations" => {
            let opts = TokenOpts {
                strip_zero_suffix: true,
                ..Default::default()
            };
            translate_preload_list(
                &ctx,
                body,
                &["group", "groups", "groupIds", "group_ids"],
                IdKind::Group,
                &["id", "group_id", "groupId", "grid", "gid"],
                opts,
            )?;
            translate_preload_list(
                &ctx,
                body,
                &["single", "singles", "userIds", "user_ids"],
                IdKind::User,
                &["id", "user_id", "userId", "uid"],
                opts,
            )?;
        }
        "get_friends_emoji_status" => {
            translate_single_keys(
                &ctx,
                body,
                &["from_uid", "fromUid"],
                IdKind::User,
                TokenOpts {
                    allow_zero: true,
                    ..Default::default()
                },
            )?;
        }
        "add_unread_mark" | "remove_unread_mark" => {
            if body.get("convsGroup").is_some() || body.get("convsUser").is_some() {
                translate_convs_entries(&ctx, body, "convsGroup", IdKind::Group)?;
                translate_convs_entries(&ctx, body, "convsUser", IdKind::User)?;
            } else if let Some(kind) = infer_thread_kind(body, None, true, false) {
                translate_list_keys(
                    &ctx,
                    body,
                    &["thread_id", "threadId", "thread_ids", "threadIds"],
                    kind,
                    TokenOpts {
                        strip_zero_suffix: true,
                        ..Default::default()
                    },
                )?;
            }
        }
        "delete_chat" => {
            if let Some(kind) = infer_thread_kind(body, None, true, false) {
                translate_single_keys(
                    &ctx,
                    body,
                    &["thread_id", "threadId"],
                    kind,
                    TokenOpts::default(),
                )?;
            }
            let actor_opts = TokenOpts {
                is_actor: true,
                ..Default::default()
            };
            translate_single_keys(
                &ctx,
                body,
                &["sender_id", "senderId", "uidFrom"],
                IdKind::User,
                actor_opts,
            )?;
            translate_json_object_field(body, &["last_msg", "lastMsg"], |last_msg| {
                translate_single_keys(
                    &ctx,
                    last_msg,
                    &["sender_id", "senderId", "uidFrom"],
                    IdKind::User,
                    actor_opts,
                )
            })?;
        }
        "set_hidden_conversations" | "set_pinned_conversations" => {
            if let Some(kind) = infer_thread_kind(body, None, true, false) {
                translate_list_keys(
                    &ctx,
                    body,
                    &["thread_id", "threadId", "thread_ids", "threadIds"],
                    kind,
                    TokenOpts {
                        strip_zero_suffix: true,
                        ..Default::default()
                    },
                )?;
            }
        }
        "set_mute" => {
            if let Some(kind) = infer_thread_kind(body, None, true, false) {
                translate_single_keys(
                    &ctx,
                    body,
                    &["thread_id", "threadId", "toid"],
                    kind,
                    TokenOpts::default(),
                )?;
            }
        }
        "set_pinned_conversation"
        | "update_auto_delete_chat"
        | "update_block_sharing_conversation"
        | "update_translate_setting"
        | "translate_message_auto" => {
            if let Some(kind) = infer_thread_kind(body, None, true, false) {
                translate_single_keys(
                    &ctx,
                    body,
                    &["thread_id", "threadId"],
                    kind,
                    TokenOpts::default(),
                )?;
            }
        }
        "translate_message_suggest" => {
            let kind = infer_suggest_thread_kind(body);
            translate_single_keys(
                &ctx,
                body,
                &["thread_id", "threadId"],
                kind,
                TokenOpts::default(),
            )?;
        }
        "update_pin_conversations" | "update_archived_chat_list" => {
            translate_conv_ref_list(
                &ctx,
                body,
                &["conversations", "ids", "thread_id", "threadId", "thread_ids", "threadIds"],
            )?;
        }
        "translate_message" => {
            let has_api_key = body
                .get("api_key")
                .or_else(|| body.get("apiKey"))
                .and_then(Value::as_str)
                .is_some_and(|s| !s.trim().is_empty());
            if !has_api_key
                && let Some(kind) = infer_thread_kind(body, None, true, false)
            {
                translate_single_keys(
                    &ctx,
                    body,
                    &["thread_id", "threadId"],
                    kind,
                    TokenOpts::default(),
                )?;
            }
        }
        "update_label" => {
            if let Some(kind) = infer_thread_kind(body, None, true, false) {
                translate_single_keys(
                    &ctx,
                    body,
                    &["thread_id", "threadId"],
                    kind,
                    TokenOpts::default(),
                )?;
            }
            translate_json_object_field(body, &["labelData", "label_data"], |label_obj| {
                if let Some(kind) = infer_thread_kind(label_obj, None, true, false) {
                    translate_single_keys(
                        &ctx,
                        label_obj,
                        &["thread_id", "threadId"],
                        kind,
                        TokenOpts::default(),
                    )?;
                }
                Ok(())
            })?;
        }
        "clear_unread_friend_requests" => {
            translate_list_keys(
                &ctx,
                body,
                &["uids", "uids_seen", "uidsSeen", "user_ids", "userIds"],
                IdKind::User,
                TokenOpts {
                    strip_zero_suffix: true,
                    ..Default::default()
                },
            )?;
        }

        // -------------------------------------------------------------------
        // Miền C — Bảng tin (svc_mobile_board.rs)
        // -------------------------------------------------------------------
        "get_list_board"
        | "get_list_pin_topics"
        | "create_poll"
        | "remove_group_topic"
        | "pin_board_topic"
        | "unpin_board_topic"
        | "reorder_pin_topics"
        | "multi_unpin_board_topics" => {
            let keys = &["group_id", "groupId", "grid", "thread_id", "threadId"];
            let opts = TokenOpts {
                strip_g: true,
                ..Default::default()
            };
            translate_single_keys(&ctx, body, keys, IdKind::Group, opts)?;
            translate_json_object_field(body, &["params"], |params| {
                translate_single_keys(&ctx, params, keys, IdKind::Group, opts)
            })?;
        }
        "create_note_group" | "create_note" | "edit_note_group" | "edit_note" => {
            let keys = &["group_id", "groupId", "grid", "thread_id", "threadId"];
            let opts = TokenOpts {
                strip_g: true,
                ..Default::default()
            };
            translate_single_keys(&ctx, body, keys, IdKind::Group, opts)?;
            translate_json_object_field(body, &["options"], |options| {
                translate_single_keys(&ctx, options, keys, IdKind::Group, opts)
            })?;
            translate_json_object_field(body, &["params"], |params| {
                translate_single_keys(&ctx, params, keys, IdKind::Group, opts)?;
                translate_json_object_field(params, &["options"], |options| {
                    translate_single_keys(&ctx, options, keys, IdKind::Group, opts)
                })
            })?;
        }
        "get_friend_board_list" | "reorder_friend_board" | "unpin_friend_messages" => {
            let keys = &[
                "friend_id",
                "friendId",
                "conversationId",
                "conversation_id",
                "user_id",
                "userId",
                "thread_id",
                "threadId",
            ];
            let opts = TokenOpts {
                strip_zero_suffix: true,
                ..Default::default()
            };
            translate_single_keys(&ctx, body, keys, IdKind::User, opts)?;
            translate_json_object_field(body, &["params"], |params| {
                translate_single_keys(&ctx, params, keys, IdKind::User, opts)
            })?;
        }
        "pin_friend_message" => {
            translate_pin_friend_container(&ctx, body)?;
            translate_json_object_field(body, &["params"], |params| {
                translate_pin_friend_container(&ctx, params)
            })?;
        }
        "create_reminder" => {
            let effective_kind = infer_board_effective_kind(body);
            if let Some(kind) = effective_kind {
                translate_board_reminder_container(&ctx, body, kind, false)?;
                translate_json_object_field(body, &["params"], |params| {
                    translate_board_reminder_container(&ctx, params, kind, false)
                })?;
            }
        }
        "get_list_reminder" | "edit_reminder" | "remove_reminder" => {
            let effective_kind = infer_board_effective_kind(body);
            if effective_kind == Some(IdKind::Group) {
                translate_board_reminder_container(&ctx, body, IdKind::Group, true)?;
                translate_json_object_field(body, &["params"], |params| {
                    translate_board_reminder_container(&ctx, params, IdKind::Group, true)
                })?;
            }
        }

        // -------------------------------------------------------------------
        // Miền D — Tin nhắn (svc_mobile_msg.rs)
        // -------------------------------------------------------------------
        "get_direct_message_status" => {
            translate_direct_msg_status_container(&ctx, body)?;
            translate_json_object_field(body, &["params"], |params| {
                translate_direct_msg_status_container(&ctx, params)
            })?;
        }
        "get_group_message_status" => {
            translate_group_msg_status_container(&ctx, body)?;
            translate_json_object_field(body, &["params"], |params| {
                translate_group_msg_status_container(&ctx, params)
            })?;
        }
        "get_group_chat_history"
        | "get_group_cloud_message_jump"
        | "get_group_cloud_message_path" => {
            translate_single_keys(
                &ctx,
                body,
                &["thread_id", "group_id", "groupId", "grid", "gid", "gId"],
                IdKind::Group,
                TokenOpts::default(),
            )?;
        }
        "get_conv_offline_messages" => {
            translate_conv_offline_messages(&ctx, body)?;
        }
        "get_multi_group_cloud_messages" => {
            let list_opts = TokenOpts {
                strip_zero_suffix: true,
                ..Default::default()
            };
            let has_obj_items = body
                .get("gIds")
                .or_else(|| body.get("groups"))
                .and_then(Value::as_array)
                .is_some_and(|a| a.iter().any(Value::is_object));
            if has_obj_items {
                for key in ["gIds", "groups"] {
                    if let Some(arr) = body.get_mut(key).and_then(Value::as_array_mut) {
                        for entry in arr.iter_mut() {
                            if entry.is_object() {
                                translate_single_keys(
                                    &ctx,
                                    entry,
                                    &["gId", "groupId", "group_id", "grid", "gid", "id"],
                                    IdKind::Group,
                                    TokenOpts::default(),
                                )?;
                            }
                        }
                    }
                }
            } else {
                translate_list_keys(
                    &ctx,
                    body,
                    &["group_ids", "groupIds", "gIds", "groups"],
                    IdKind::Group,
                    list_opts,
                )?;
            }
        }
        "get_conversation_media" => {
            let allow_unmapped_opts = TokenOpts {
                allow_unmapped: true,
                ..Default::default()
            };
            translate_single_keys(
                &ctx,
                body,
                &["group_id", "groupId", "grid"],
                IdKind::Group,
                allow_unmapped_opts,
            )?;
            if let Some(kind) = infer_media_thread_kind(&ctx, body) {
                translate_single_keys(
                    &ctx,
                    body,
                    &["thread_id", "threadId"],
                    kind,
                    allow_unmapped_opts,
                )?;
            }
        }
        "get_media_store_preview" => {
            let allow_unmapped_opts = TokenOpts {
                allow_unmapped: true,
                strip_g: true,
                ..Default::default()
            };
            translate_single_keys(
                &ctx,
                body,
                &["group_id", "groupId", "grid", "thread_id", "threadId"],
                IdKind::Group,
                allow_unmapped_opts,
            )?;
        }
        "quote_message" => {
            if let Some(kind) = infer_thread_kind(body, None, false, false) {
                translate_single_keys(
                    &ctx,
                    body,
                    &["thread_id", "threadId"],
                    kind,
                    TokenOpts::default(),
                )?;
            }
            translate_single_keys(
                &ctx,
                body,
                &["qmsg_owner", "qmsgOwner", "owner_id", "ownerId"],
                IdKind::User,
                TokenOpts {
                    is_actor: true,
                    ..Default::default()
                },
            )?;
            if let Some(mentions) = body.get_mut("mentions").and_then(Value::as_array_mut) {
                for item in mentions.iter_mut() {
                    let Some(obj) = item.as_object_mut() else {
                        continue;
                    };
                    let Some(uid_val) = obj.get("uid") else {
                        continue;
                    };
                    let raw = value_to_id_string(uid_val);
                    let trimmed = raw.trim();
                    if trimmed.is_empty() || trimmed == "-1" {
                        continue;
                    }
                    if let Some(canonical) = translate_token(
                        &ctx,
                        IdKind::User,
                        trimmed,
                        TokenOpts {
                            is_actor: true,
                            ..Default::default()
                        },
                    )? {
                        obj.insert("uid".to_owned(), Value::String(canonical));
                    }
                }
            }
        }
        "forward_message" => {
            if let Some(kind) = infer_thread_kind(body, None, false, false) {
                translate_list_keys(
                    &ctx,
                    body,
                    &["dest_thread_ids", "destThreadIds", "thread_ids", "threadIds"],
                    kind,
                    TokenOpts {
                        strip_zero_suffix: true,
                        ..Default::default()
                    },
                )?;
            }
        }
        "send_delivered_event" => {
            if let Some(kind) = infer_thread_kind(body, None, false, false) {
                translate_single_keys(
                    &ctx,
                    body,
                    &["thread_id", "threadId"],
                    kind,
                    TokenOpts::default(),
                )?;
            }
        }
        "undo_multi_message" => {
            if let Some(kind) = infer_thread_kind(body, None, false, false) {
                translate_single_keys(
                    &ctx,
                    body,
                    &["thread_id", "threadId"],
                    kind,
                    TokenOpts::default(),
                )?;
            }
            let actor_opts = TokenOpts {
                is_actor: true,
                allow_zero: true,
                ..Default::default()
            };
            translate_json_array_objects(body, &["msgs", "messages"], |item| {
                translate_single_keys(
                    &ctx,
                    item,
                    &["sender_id", "senderId", "uidFrom", "owner_id"],
                    IdKind::User,
                    actor_opts,
                )
            })?;
        }
        "remove_conversation_media" => {
            translate_single_keys(
                &ctx,
                body,
                &["group_id", "groupId", "grid"],
                IdKind::Group,
                TokenOpts::default(),
            )?;
            if let Some(kind) = infer_media_thread_kind(&ctx, body) {
                translate_single_keys(
                    &ctx,
                    body,
                    &["thread_id", "threadId"],
                    kind,
                    TokenOpts::default(),
                )?;
            }
            translate_media_actor_fields(&ctx, body)?;
        }
        "remove_personal_media" => {
            translate_media_actor_fields(&ctx, body)?;
        }

        // Miền E — Sticker/GIF/Effect và các action không nhận UID/GID
        _ => {}
    }

    Ok(())
}

// ---------------------------------------------------------------------------
// Core translation helpers
// ---------------------------------------------------------------------------

fn value_to_id_string(v: &Value) -> String {
    match v {
        Value::String(s) => s.trim().to_owned(),
        Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                i.to_string()
            } else if let Some(u) = n.as_u64() {
                u.to_string()
            } else {
                String::new()
            }
        }
        _ => String::new(),
    }
}

fn replace_preserving_type(slot: &mut Value, canonical: String) {
    match slot {
        Value::Number(_) => {
            if let Ok(n) = canonical.parse::<i64>() {
                *slot = json!(n);
            } else {
                *slot = Value::String(canonical);
            }
        }
        _ => {
            *slot = Value::String(canonical);
        }
    }
}

fn translate_token(
    ctx: &TranslateCtx<'_>,
    kind: IdKind,
    raw: &str,
    opts: TokenOpts,
) -> Result<Option<String>, Response> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || (opts.allow_zero && trimmed == "0") {
        return Ok(None);
    }
    let after_prefix = if opts.strip_g {
        trimmed
            .strip_prefix("group_")
            .or_else(|| trimmed.strip_prefix('g'))
            .unwrap_or(trimmed)
    } else if opts.strip_u {
        trimmed
            .strip_prefix('u')
            .filter(|rest| !rest.is_empty() && rest.bytes().all(|b| b.is_ascii_digit()))
            .unwrap_or(trimmed)
    } else {
        trimmed
    };
    let bare = if opts.strip_zero_suffix {
        after_prefix.strip_suffix("_0").unwrap_or(after_prefix).trim()
    } else {
        after_prefix.trim()
    };
    if !is_pc_id(bare) {
        return Ok(None);
    }
    let wire = ctx.id_map.wire_mobile_id(kind, bare);
    if !is_pc_id(&wire) {
        return Ok(Some(wire));
    }
    if opts.is_actor
        && kind == IdKind::User
        && ctx.own_uid.is_some_and(|o| o.trim() == bare)
        && ctx.session_uid > 0
    {
        return Ok(Some(ctx.session_uid.to_string()));
    }
    if opts.allow_unmapped {
        return Ok(None);
    }
    Err(error(StatusCode::CONFLICT, "chua_anh_xa_id_dien_thoai"))
}

fn translate_single_value(
    ctx: &TranslateCtx<'_>,
    val: &mut Value,
    kind: IdKind,
    opts: TokenOpts,
) -> Result<(), Response> {
    let raw = value_to_id_string(val);
    if raw.is_empty() {
        return Ok(());
    }
    if let Some(canonical) = translate_token(ctx, kind, &raw, opts)? {
        replace_preserving_type(val, canonical);
    }
    Ok(())
}

fn translate_list_value(
    ctx: &TranslateCtx<'_>,
    val: &mut Value,
    kind: IdKind,
    opts: TokenOpts,
) -> Result<(), Response> {
    match val {
        Value::Number(_) => translate_single_value(ctx, val, kind, opts),
        Value::String(s) => {
            let trimmed = s.trim();
            if trimmed.is_empty() {
                return Ok(());
            }
            if trimmed.starts_with('[')
                && let Ok(mut parsed) = serde_json::from_str::<Vec<Value>>(trimmed)
            {
                let mut any_changed = false;
                for elem in parsed.iter_mut() {
                    let before = elem.clone();
                    translate_single_value(ctx, elem, kind, opts)?;
                    if *elem != before {
                        any_changed = true;
                    }
                }
                if any_changed
                    && let Ok(serialized) = serde_json::to_string(&parsed)
                {
                    *s = serialized;
                }
                return Ok(());
            }
            if trimmed.contains(',') {
                let mut out_parts = Vec::new();
                let mut any_changed = false;
                for part in trimmed.split(',') {
                    let p = part.trim();
                    if p.is_empty() {
                        continue;
                    }
                    if let Some(canonical) = translate_token(ctx, kind, p, opts)? {
                        out_parts.push(canonical);
                        any_changed = true;
                    } else {
                        out_parts.push(p.to_owned());
                    }
                }
                if any_changed {
                    *s = out_parts.join(",");
                }
                return Ok(());
            }
            if let Some(canonical) = translate_token(ctx, kind, trimmed, opts)? {
                *s = canonical;
            }
            Ok(())
        }
        Value::Array(items) => {
            for item in items.iter_mut() {
                if matches!(item, Value::String(_) | Value::Number(_)) {
                    translate_single_value(ctx, item, kind, opts)?;
                }
            }
            Ok(())
        }
        _ => Ok(()),
    }
}

fn translate_single_keys(
    ctx: &TranslateCtx<'_>,
    container: &mut Value,
    keys: &[&str],
    kind: IdKind,
    opts: TokenOpts,
) -> Result<(), Response> {
    let Some(map) = container.as_object_mut() else {
        return Ok(());
    };
    for &k in keys {
        if let Some(val) = map.get_mut(k)
            && !val.is_null()
        {
            translate_single_value(ctx, val, kind, opts)?;
        }
    }
    Ok(())
}

fn translate_list_keys(
    ctx: &TranslateCtx<'_>,
    container: &mut Value,
    keys: &[&str],
    kind: IdKind,
    opts: TokenOpts,
) -> Result<(), Response> {
    let Some(map) = container.as_object_mut() else {
        return Ok(());
    };
    for &k in keys {
        if let Some(val) = map.get_mut(k)
            && !val.is_null()
        {
            translate_list_value(ctx, val, kind, opts)?;
        }
    }
    Ok(())
}

fn has_non_empty_any(obj: &Value, keys: &[&str]) -> bool {
    keys.iter().any(|&k| {
        obj.get(k).is_some_and(|v| match v {
            Value::Null => false,
            Value::String(s) => !s.trim().is_empty(),
            Value::Array(a) => !a.is_empty(),
            Value::Object(m) => !m.is_empty(),
            _ => true,
        })
    })
}

fn parse_type_field(val: &Value, allow_call_types: bool) -> Option<IdKind> {
    match val {
        Value::Number(n) => match n.as_i64() {
            Some(0) => Some(IdKind::User),
            Some(1) => Some(IdKind::Group),
            _ => None,
        },
        Value::String(s) => match s.trim().to_ascii_lowercase().as_str() {
            "0" | "user" => Some(IdKind::User),
            "audio" | "video" if allow_call_types => Some(IdKind::User),
            "1" | "group" => Some(IdKind::Group),
            _ => None,
        },
        _ => None,
    }
}

fn infer_call_thread_kind(body: &Value) -> Option<IdKind> {
    if let Some(tv) = body.get("type").filter(|v| !v.is_null() && *v != "") {
        return parse_type_field(tv, true);
    }
    Some(IdKind::User)
}

fn parse_is_group_field(val: &Value) -> Option<IdKind> {
    match val {
        Value::Bool(true) => Some(IdKind::Group),
        Value::Bool(false) => Some(IdKind::User),
        Value::Number(n) => match n.as_i64() {
            Some(1) => Some(IdKind::Group),
            Some(0) => Some(IdKind::User),
            _ => None,
        },
        Value::String(s) => match s.trim().to_ascii_lowercase().as_str() {
            "true" | "1" | "yes" | "on" => Some(IdKind::Group),
            "false" | "0" | "no" | "off" => Some(IdKind::User),
            _ => None,
        },
        _ => None,
    }
}

fn infer_thread_kind(
    obj: &Value,
    parent: Option<&Value>,
    check_is_group: bool,
    check_group_keys: bool,
) -> Option<IdKind> {
    let type_val = ["type", "thread_type", "threadType"]
        .iter()
        .find_map(|&k| {
            obj.get(k)
                .filter(|v| !v.is_null() && *v != "")
                .or_else(|| parent.and_then(|p| p.get(k)).filter(|v| !v.is_null() && *v != ""))
        });
    if let Some(tv) = type_val {
        return parse_type_field(tv, false);
    }
    if check_group_keys
        && (has_non_empty_any(obj, &["group_id", "groupId", "grid"])
            || parent.is_some_and(|p| has_non_empty_any(p, &["group_id", "groupId", "grid"])))
    {
        return Some(IdKind::Group);
    }
    if check_is_group {
        let ig_val = ["isGroup", "is_group"].iter().find_map(|&k| {
            obj.get(k)
                .filter(|v| !v.is_null() && *v != "")
                .or_else(|| parent.and_then(|p| p.get(k)).filter(|v| !v.is_null() && *v != ""))
        });
        if let Some(v) = ig_val {
            return parse_is_group_field(v);
        }
    }
    Some(IdKind::User)
}

fn infer_media_thread_kind(ctx: &TranslateCtx<'_>, body: &Value) -> Option<IdKind> {
    let has_explicit_type = ["type", "thread_type", "threadType"]
        .iter()
        .any(|&k| body.get(k).is_some_and(|v| !v.is_null() && *v != ""));
    if has_explicit_type {
        return infer_thread_kind(body, None, false, false);
    }
    if has_non_empty_any(body, &["group_id", "groupId", "grid"]) {
        return Some(IdKind::Group);
    }
    if let Some(tid_val) = body
        .get("thread_id")
        .or_else(|| body.get("threadId"))
        .filter(|v| !v.is_null())
    {
        let raw = value_to_id_string(tid_val);
        let bare = raw.trim();
        if is_pc_id(bare)
            && let Some(mob_gid) = ctx.id_map.to_mobile(IdKind::Group, bare)
        {
            let has_user_map = ctx.id_map.to_mobile(IdKind::User, bare).is_some();
            if !has_user_map
                || mob_gid
                    .parse::<i64>()
                    .is_ok_and(|g| ctx.session_group_ids.contains(&g))
            {
                return Some(IdKind::Group);
            }
        }
    }
    Some(IdKind::User)
}

fn translate_json_object_field<F>(
    container: &mut Value,
    keys: &[&str],
    mut f: F,
) -> Result<(), Response>
where
    F: FnMut(&mut Value) -> Result<(), Response>,
{
    let Some(map) = container.as_object_mut() else {
        return Ok(());
    };
    for &k in keys {
        let Some(val) = map.get_mut(k) else {
            continue;
        };
        match val {
            Value::Object(_) => {
                f(val)?;
            }
            Value::String(s) => {
                let trimmed = s.trim();
                if trimmed.starts_with('{')
                    && let Ok(mut parsed) = serde_json::from_str::<Value>(trimmed)
                    && parsed.is_object()
                {
                    let before = parsed.clone();
                    f(&mut parsed)?;
                    if parsed != before
                        && let Ok(serialized) = serde_json::to_string(&parsed)
                    {
                        *s = serialized;
                    }
                }
            }
            _ => {}
        }
    }
    Ok(())
}

fn translate_json_array_objects<F>(
    container: &mut Value,
    keys: &[&str],
    mut f: F,
) -> Result<(), Response>
where
    F: FnMut(&mut Value) -> Result<(), Response>,
{
    let Some(map) = container.as_object_mut() else {
        return Ok(());
    };
    for &k in keys {
        let Some(val) = map.get_mut(k) else {
            continue;
        };
        match val {
            Value::Array(items) => {
                for item in items.iter_mut() {
                    if item.is_object() {
                        f(item)?;
                    }
                }
            }
            Value::String(s) => {
                let trimmed = s.trim();
                if trimmed.starts_with('[')
                    && let Ok(mut parsed) = serde_json::from_str::<Vec<Value>>(trimmed)
                {
                    let mut any_changed = false;
                    for item in parsed.iter_mut() {
                        if item.is_object() {
                            let before = item.clone();
                            f(item)?;
                            if *item != before {
                                any_changed = true;
                            }
                        }
                    }
                    if any_changed
                        && let Ok(serialized) = serde_json::to_string(&parsed)
                    {
                        *s = serialized;
                    }
                }
            }
            _ => {}
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Domain-specific complex structures
// ---------------------------------------------------------------------------

fn translate_verify_friend_container(
    ctx: &TranslateCtx<'_>,
    container: &mut Value,
) -> Result<(), Response> {
    if let Some(pver_val) = container.get_mut("friend_pversion_map")
        && let Some(obj) = pver_val.as_object_mut()
    {
        let keys: Vec<String> = obj.keys().cloned().collect();
        let mut updates: Vec<(String, String, Value)> = Vec::new();
        for orig_k in keys {
            if let Some(canonical) =
                translate_token(ctx, IdKind::User, &orig_k, TokenOpts::default())?
                && canonical != orig_k
                && let Some(v) = obj.get(&orig_k).cloned()
            {
                updates.push((orig_k, canonical, v));
            }
        }
        for (orig_k, canonical, v) in updates {
            obj.remove(&orig_k);
            obj.entry(canonical).or_insert(v);
        }
    }
    translate_list_keys(
        ctx,
        container,
        &["friendIds", "friend_ids", "fids", "user_ids"],
        IdKind::User,
        TokenOpts {
            strip_zero_suffix: true,
            ..Default::default()
        },
    )
}

fn translate_review_members(
    ctx: &TranslateCtx<'_>,
    container: &mut Value,
    keys: &[&str],
    opts: TokenOpts,
) -> Result<(), Response> {
    let Some(map) = container.as_object_mut() else {
        return Ok(());
    };
    for &k in keys {
        let Some(val) = map.get_mut(k) else {
            continue;
        };
        match val {
            Value::Number(_) => translate_single_value(ctx, val, IdKind::User, opts)?,
            Value::Array(items) => {
                translate_review_member_array(ctx, items, opts)?;
            }
            Value::String(s) => {
                let trimmed = s.trim();
                if trimmed.starts_with('[')
                    && let Ok(mut parsed) = serde_json::from_str::<Vec<Value>>(trimmed)
                {
                    let before = parsed.clone();
                    translate_review_member_array(ctx, &mut parsed, opts)?;
                    if parsed != before
                        && let Ok(serialized) = serde_json::to_string(&parsed)
                    {
                        *s = serialized;
                    }
                } else {
                    translate_list_value(ctx, val, IdKind::User, opts)?;
                }
            }
            _ => {}
        }
    }
    Ok(())
}

fn translate_review_member_array(
    ctx: &TranslateCtx<'_>,
    items: &mut [Value],
    opts: TokenOpts,
) -> Result<(), Response> {
    for item in items.iter_mut() {
        match item {
            Value::String(_) | Value::Number(_) => {
                translate_single_value(ctx, item, IdKind::User, opts)?;
            }
            Value::Object(_) => {
                translate_single_keys(ctx, item, &["uid", "userId", "user_id", "id"], IdKind::User, opts)?;
            }
            _ => {}
        }
    }
    Ok(())
}

fn translate_preload_list(
    ctx: &TranslateCtx<'_>,
    body: &mut Value,
    keys: &[&str],
    kind: IdKind,
    obj_id_keys: &[&str],
    opts: TokenOpts,
) -> Result<(), Response> {
    let Some(map) = body.as_object_mut() else {
        return Ok(());
    };
    for &k in keys {
        let Some(val) = map.get_mut(k) else {
            continue;
        };
        match val {
            Value::Array(items) => {
                for item in items.iter_mut() {
                    if item.is_object() {
                        translate_single_keys(ctx, item, obj_id_keys, kind, opts)?;
                    } else if matches!(item, Value::String(_) | Value::Number(_)) {
                        translate_single_value(ctx, item, kind, opts)?;
                    }
                }
            }
            Value::String(s) => {
                let trimmed = s.trim();
                if trimmed.starts_with('[')
                    && let Ok(mut parsed) = serde_json::from_str::<Vec<Value>>(trimmed)
                {
                    let before = parsed.clone();
                    for item in parsed.iter_mut() {
                        if item.is_object() {
                            translate_single_keys(ctx, item, obj_id_keys, kind, opts)?;
                        } else if matches!(item, Value::String(_) | Value::Number(_)) {
                            translate_single_value(ctx, item, kind, opts)?;
                        }
                    }
                    if parsed != before
                        && let Ok(serialized) = serde_json::to_string(&parsed)
                    {
                        *s = serialized;
                    }
                } else {
                    translate_list_value(ctx, val, kind, opts)?;
                }
            }
            Value::Number(_) => {
                translate_single_value(ctx, val, kind, opts)?;
            }
            _ => {}
        }
    }
    Ok(())
}

fn translate_convs_entries(
    ctx: &TranslateCtx<'_>,
    body: &mut Value,
    field: &str,
    kind: IdKind,
) -> Result<(), Response> {
    let Some(arr) = body.get_mut(field).and_then(Value::as_array_mut) else {
        return Ok(());
    };
    for entry in arr.iter_mut() {
        if entry.is_object() {
            translate_single_keys(ctx, entry, &["id"], kind, TokenOpts::default())?;
        } else if matches!(entry, Value::String(_) | Value::Number(_)) {
            translate_single_value(ctx, entry, kind, TokenOpts::default())?;
        }
    }
    Ok(())
}

fn infer_suggest_thread_kind(body: &Value) -> IdKind {
    let type_val = ["type", "thread_type", "threadType"]
        .iter()
        .find_map(|&k| body.get(k).filter(|v| !v.is_null() && *v != ""));
    if let Some(Value::String(s)) = type_val {
        match s.trim().to_ascii_lowercase().as_str() {
            "community" => return IdKind::Group,
            "oa" | "send2me" | "send_to_me" => return IdKind::User,
            _ => {}
        }
    }
    infer_thread_kind(body, None, true, false).unwrap_or(IdKind::User)
}

fn translate_media_actor_fields(ctx: &TranslateCtx<'_>, body: &mut Value) -> Result<(), Response> {
    let actor_opts = TokenOpts {
        is_actor: true,
        allow_zero: true,
        ..Default::default()
    };
    translate_single_keys(
        ctx,
        body,
        &["owner_id", "ownerId", "sender_id"],
        IdKind::User,
        actor_opts,
    )?;
    translate_json_array_objects(body, &["items", "msgs"], |item| {
        translate_single_keys(
            ctx,
            item,
            &["owner_id", "ownerId", "sender_id", "senderId", "uidFrom"],
            IdKind::User,
            actor_opts,
        )
    })
}

fn translate_prefixed_conv_str(
    ctx: &TranslateCtx<'_>,
    s: &mut String,
    fallback_kind: IdKind,
) -> Result<(), Response> {
    let trimmed = s.trim();
    if let Some(rest) = trimmed.strip_prefix('u').or_else(|| trimmed.strip_prefix('U')) {
        let bare = rest.strip_suffix("_0").unwrap_or(rest).trim();
        if !bare.is_empty() && bare.bytes().all(|b| b.is_ascii_digit()) {
            if let Some(canonical) = translate_token(ctx, IdKind::User, bare, TokenOpts::default())? {
                *s = format!("u{canonical}");
            }
            return Ok(());
        }
    }
    if let Some(rest) = trimmed.strip_prefix('g').or_else(|| trimmed.strip_prefix('G')) {
        let bare = rest.strip_suffix("_0").unwrap_or(rest).trim();
        if !bare.is_empty() && bare.bytes().all(|b| b.is_ascii_digit()) {
            if let Some(canonical) = translate_token(ctx, IdKind::Group, bare, TokenOpts::default())? {
                *s = format!("g{canonical}");
            }
            return Ok(());
        }
    }
    if let Some(canonical) = translate_token(
        ctx,
        fallback_kind,
        trimmed,
        TokenOpts {
            strip_zero_suffix: true,
            ..Default::default()
        },
    )? {
        *s = canonical;
    }
    Ok(())
}

fn infer_conv_entry_kind(val: &Value, fallback_kind: IdKind) -> IdKind {
    if let Some(tv) = ["type", "thread_type", "threadType"]
        .iter()
        .find_map(|&k| val.get(k).filter(|v| !v.is_null() && *v != ""))
    {
        return parse_type_field(tv, false).unwrap_or(fallback_kind);
    }
    if has_non_empty_any(val, &["group_id", "groupId", "grid", "gid"]) {
        return IdKind::Group;
    }
    if let Some(ig) = ["isGroup", "is_group"]
        .iter()
        .find_map(|&k| val.get(k).filter(|v| !v.is_null() && *v != ""))
    {
        return parse_is_group_field(ig).unwrap_or(fallback_kind);
    }
    fallback_kind
}

fn translate_conv_ref_token(
    ctx: &TranslateCtx<'_>,
    val: &mut Value,
    fallback_kind: IdKind,
) -> Result<(), Response> {
    match val {
        Value::Object(_) => {
            let entry_kind = infer_conv_entry_kind(val, fallback_kind);
            let id_keys = [
                "id",
                "thread_id",
                "threadId",
                "group_id",
                "groupId",
                "grid",
                "gid",
                "user_id",
                "userId",
                "uid",
                "conversation_id",
                "conversationId",
            ];
            if let Some(map) = val.as_object_mut() {
                for &k in &id_keys {
                    let Some(slot) = map.get_mut(k) else {
                        continue;
                    };
                    let key_kind = match k {
                        "group_id" | "groupId" | "grid" | "gid" => IdKind::Group,
                        "user_id" | "userId" | "uid" => IdKind::User,
                        _ => entry_kind,
                    };
                    match slot {
                        Value::String(s) => translate_prefixed_conv_str(ctx, s, key_kind)?,
                        Value::Number(_) => {
                            translate_single_value(ctx, slot, key_kind, TokenOpts::default())?;
                        }
                        _ => {}
                    }
                }
            }
        }
        Value::String(s) => {
            translate_prefixed_conv_str(ctx, s, fallback_kind)?;
        }
        Value::Number(_) => {
            translate_single_value(ctx, val, fallback_kind, TokenOpts::default())?;
        }
        _ => {}
    }
    Ok(())
}

fn translate_conv_ref_list(
    ctx: &TranslateCtx<'_>,
    body: &mut Value,
    keys: &[&str],
) -> Result<(), Response> {
    let fallback_kind = infer_thread_kind(body, None, true, false).unwrap_or(IdKind::User);
    let Some(map) = body.as_object_mut() else {
        return Ok(());
    };
    for &k in keys {
        let Some(val) = map.get_mut(k) else {
            continue;
        };
        match val {
            Value::Array(items) => {
                for item in items.iter_mut() {
                    translate_conv_ref_token(ctx, item, fallback_kind)?;
                }
            }
            Value::String(s) => {
                let trimmed = s.trim();
                if trimmed.starts_with('[')
                    && let Ok(mut parsed) = serde_json::from_str::<Vec<Value>>(trimmed)
                {
                    let before = parsed.clone();
                    for item in parsed.iter_mut() {
                        translate_conv_ref_token(ctx, item, fallback_kind)?;
                    }
                    if parsed != before
                        && let Ok(serialized) = serde_json::to_string(&parsed)
                    {
                        *s = serialized;
                    }
                } else if trimmed.starts_with('{')
                    && let Ok(mut parsed) = serde_json::from_str::<Value>(trimmed)
                    && parsed.is_object()
                {
                    let before = parsed.clone();
                    translate_conv_ref_token(ctx, &mut parsed, fallback_kind)?;
                    if parsed != before
                        && let Ok(serialized) = serde_json::to_string(&parsed)
                    {
                        *s = serialized;
                    }
                } else if trimmed.contains(',') {
                    let mut out = Vec::new();
                    let mut changed = false;
                    for part in trimmed.split(',') {
                        let p = part.trim();
                        if p.is_empty() {
                            continue;
                        }
                        let mut elem = Value::String(p.to_owned());
                        let before = elem.clone();
                        translate_conv_ref_token(ctx, &mut elem, fallback_kind)?;
                        if elem != before {
                            changed = true;
                        }
                        out.push(value_to_id_string(&elem));
                    }
                    if changed {
                        *s = out.join(",");
                    }
                } else {
                    translate_conv_ref_token(ctx, val, fallback_kind)?;
                }
            }
            Value::Number(_) | Value::Object(_) => {
                translate_conv_ref_token(ctx, val, fallback_kind)?;
            }
            _ => {}
        }
    }
    Ok(())
}

fn translate_pin_friend_container(
    ctx: &TranslateCtx<'_>,
    container: &mut Value,
) -> Result<(), Response> {
    translate_single_keys(
        ctx,
        container,
        &[
            "friend_id",
            "friendId",
            "conversationId",
            "conversation_id",
            "user_id",
            "userId",
            "thread_id",
            "threadId",
        ],
        IdKind::User,
        TokenOpts {
            strip_zero_suffix: true,
            ..Default::default()
        },
    )?;
    let actor_opts = TokenOpts {
        is_actor: true,
        ..Default::default()
    };
    translate_single_keys(
        ctx,
        container,
        &["senderUid", "sender_uid", "uidFrom"],
        IdKind::User,
        actor_opts,
    )?;
    translate_json_object_field(container, &["topic"], |topic| {
        translate_single_keys(
            ctx,
            topic,
            &["senderUid", "sender_uid", "uidFrom"],
            IdKind::User,
            actor_opts,
        )
    })
}

fn infer_board_effective_kind(body: &Value) -> Option<IdKind> {
    let params_parsed = body.get("params").and_then(|v| match v {
        Value::Object(_) => Some(v.clone()),
        Value::String(s) => serde_json::from_str::<Value>(s.trim())
            .ok()
            .filter(Value::is_object),
        _ => None,
    });
    let mut merged = body.as_object().cloned().unwrap_or_default();
    if let Some(params_obj) = params_parsed.as_ref().and_then(Value::as_object) {
        for (k, v) in params_obj {
            merged.insert(k.clone(), v.clone());
        }
    }
    infer_thread_kind(&Value::Object(merged), None, false, true)
}

fn translate_board_reminder_container(
    ctx: &TranslateCtx<'_>,
    container: &mut Value,
    kind: IdKind,
    group_only: bool,
) -> Result<(), Response> {
    match kind {
        IdKind::Group => translate_single_keys(
            ctx,
            container,
            &["group_id", "groupId", "grid", "thread_id", "threadId"],
            IdKind::Group,
            TokenOpts {
                strip_g: true,
                ..Default::default()
            },
        ),
        IdKind::User if !group_only => translate_single_keys(
            ctx,
            container,
            &[
                "friend_id",
                "friendId",
                "conversationId",
                "conversation_id",
                "user_id",
                "userId",
                "thread_id",
                "threadId",
            ],
            IdKind::User,
            TokenOpts {
                strip_zero_suffix: true,
                ..Default::default()
            },
        ),
        IdKind::User => Ok(()),
    }
}

fn translate_conv_offline_messages(
    ctx: &TranslateCtx<'_>,
    body: &mut Value,
) -> Result<(), Response> {
    let list_opts = TokenOpts {
        strip_zero_suffix: true,
        ..Default::default()
    };
    let has_obj_gids = body
        .get("gIds")
        .or_else(|| body.get("groups"))
        .and_then(Value::as_array)
        .is_some_and(|a| a.iter().any(Value::is_object));

    if has_obj_gids {
        for key in ["gIds", "groups"] {
            if let Some(arr) = body.get_mut(key).and_then(Value::as_array_mut) {
                for entry in arr.iter_mut() {
                    if entry.is_object() {
                        translate_single_keys(
                            ctx,
                            entry,
                            &["gId", "groupId", "group_id", "grid", "gid", "id"],
                            IdKind::Group,
                            TokenOpts::default(),
                        )?;
                    }
                }
            }
        }
        return Ok(());
    }

    if let Some(qi_val) = body.get_mut("queueInfo").filter(|v| !v.is_null()) {
        translate_queue_info_value(ctx, qi_val, list_opts)?;
        return Ok(());
    }

    if let Some(data_val) = body.get_mut("data").filter(|v| !v.is_null()) {
        match data_val {
            Value::Object(_) => translate_mfetch_data_object(ctx, data_val, list_opts)?,
            Value::String(s) => {
                let trimmed = s.trim();
                if trimmed.starts_with('{')
                    && let Ok(mut parsed) = serde_json::from_str::<Value>(trimmed)
                    && parsed.is_object()
                {
                    let before = parsed.clone();
                    translate_mfetch_data_object(ctx, &mut parsed, list_opts)?;
                    if parsed != before
                        && let Ok(serialized) = serde_json::to_string(&parsed)
                    {
                        *s = serialized;
                    }
                }
            }
            _ => {}
        }
        return Ok(());
    }

    translate_list_keys(
        ctx,
        body,
        &[
            "group_ids",
            "groupIds",
            "thread_id",
            "group_id",
            "groupId",
            "grid",
            "gid",
        ],
        IdKind::Group,
        list_opts,
    )
}

fn translate_queue_info_value(
    ctx: &TranslateCtx<'_>,
    val: &mut Value,
    list_opts: TokenOpts,
) -> Result<(), Response> {
    match val {
        Value::Array(items) => {
            for entry in items.iter_mut() {
                if entry.is_object() {
                    translate_single_keys(
                        ctx,
                        entry,
                        &["gId", "groupId", "group_id", "grid", "gid", "id"],
                        IdKind::Group,
                        TokenOpts::default(),
                    )?;
                }
            }
            Ok(())
        }
        Value::Object(_) => {
            translate_mfetch_data_object(ctx, val, list_opts)?;
            translate_single_keys(
                ctx,
                val,
                &["gId", "groupId", "group_id", "grid", "gid", "id"],
                IdKind::Group,
                TokenOpts::default(),
            )
        }
        Value::String(s) => {
            let trimmed = s.trim();
            if (trimmed.starts_with('{') || trimmed.starts_with('['))
                && let Ok(mut parsed) = serde_json::from_str::<Value>(trimmed)
            {
                let before = parsed.clone();
                translate_queue_info_value(ctx, &mut parsed, list_opts)?;
                if parsed != before
                    && let Ok(serialized) = serde_json::to_string(&parsed)
                {
                    *s = serialized;
                }
            }
            Ok(())
        }
        _ => Ok(()),
    }
}

fn translate_mfetch_data_object(
    ctx: &TranslateCtx<'_>,
    obj: &mut Value,
    list_opts: TokenOpts,
) -> Result<(), Response> {
    if let Some(arr) = obj.get_mut("gIds").and_then(Value::as_array_mut) {
        for entry in arr.iter_mut() {
            if entry.is_object() {
                translate_single_keys(
                    ctx,
                    entry,
                    &["gId", "groupId", "group_id", "grid", "gid", "id"],
                    IdKind::Group,
                    TokenOpts::default(),
                )?;
            } else if matches!(entry, Value::String(_) | Value::Number(_)) {
                translate_single_value(ctx, entry, IdKind::Group, list_opts)?;
            }
        }
    }
    translate_preload_list(
        ctx,
        obj,
        &["group", "groups", "groupIds", "group_ids"],
        IdKind::Group,
        &["id", "group_id", "groupId", "grid", "gid"],
        list_opts,
    )?;
    translate_preload_list(
        ctx,
        obj,
        &["single", "singles", "userIds", "user_ids"],
        IdKind::User,
        &["id", "user_id", "userId", "uid"],
        list_opts,
    )?;
    Ok(())
}

fn infer_send_bank_card_kind(
    primary: &Value,
    secondary: Option<&Value>,
    tertiary: Option<&Value>,
) -> IdKind {
    for &k in &["type", "thread_type", "threadType"] {
        for src in [Some(primary), secondary, tertiary].into_iter().flatten() {
            if let Some(tv) = src.get(k).filter(|v| !v.is_null() && *v != "") {
                if let Some(kind) = parse_type_field(tv, false) {
                    return kind;
                }
            }
        }
    }
    for src in [Some(primary), secondary, tertiary].into_iter().flatten() {
        if let Some(dt) = src.get("destType").filter(|v| !v.is_null() && *v != "") {
            match dt {
                Value::Number(n) if n.as_i64() == Some(1) => return IdKind::Group,
                Value::Number(n) if n.as_i64() == Some(0) => return IdKind::User,
                Value::String(s) if s.trim() == "1" => return IdKind::Group,
                Value::String(s) if s.trim() == "0" => return IdKind::User,
                _ => {}
            }
        }
    }
    for &k in &["isGroup", "is_group"] {
        for src in [Some(primary), secondary, tertiary].into_iter().flatten() {
            if let Some(ig) = src.get(k).filter(|v| !v.is_null() && *v != "") {
                if let Some(kind) = parse_is_group_field(ig) {
                    return kind;
                }
            }
        }
    }
    IdKind::User
}

fn translate_send_bank_card_container(
    ctx: &TranslateCtx<'_>,
    container: &mut Value,
    parent: Option<&Value>,
) -> Result<(), Response> {
    let payload_snap = container.get("payload").filter(|v| v.is_object()).cloned();
    let kind = infer_send_bank_card_kind(container, payload_snap.as_ref(), parent);
    let opts = TokenOpts {
        strip_g: kind == IdKind::Group,
        strip_zero_suffix: true,
        ..Default::default()
    };
    let keys = &["threadId", "thread_id", "destUid"];
    translate_single_keys(ctx, container, keys, kind, opts)?;
    let container_snap = container.clone();
    translate_json_object_field(container, &["payload"], |payload| {
        let p_kind = infer_send_bank_card_kind(payload, Some(&container_snap), parent);
        let p_opts = TokenOpts {
            strip_g: p_kind == IdKind::Group,
            strip_zero_suffix: true,
            ..Default::default()
        };
        translate_single_keys(ctx, payload, keys, p_kind, p_opts)
    })
}

fn translate_invite_user_to_groups_container(
    ctx: &TranslateCtx<'_>,
    container: &mut Value,
) -> Result<(), Response> {
    translate_list_keys(
        ctx,
        container,
        &[
            "groupId",
            "groupIds",
            "group_id",
            "group_ids",
            "grids",
            "grid",
            "thread_id",
        ],
        IdKind::Group,
        TokenOpts {
            strip_g: true,
            strip_zero_suffix: true,
            ..Default::default()
        },
    )?;
    translate_list_keys(
        ctx,
        container,
        &["userId", "user_id", "member", "memberId", "member_id"],
        IdKind::User,
        TokenOpts {
            strip_zero_suffix: true,
            ..Default::default()
        },
    )
}

fn translate_direct_msg_status_container(
    ctx: &TranslateCtx<'_>,
    container: &mut Value,
) -> Result<(), Response> {
    let user_opts = TokenOpts {
        strip_u: true,
        strip_zero_suffix: true,
        ..Default::default()
    };
    translate_preload_list(
        ctx,
        container,
        &["data"],
        IdKind::User,
        &["tId", "uid", "id", "user_id"],
        user_opts,
    )?;
    translate_list_keys(
        ctx,
        container,
        &[
            "user_ids",
            "userIds",
            "thread_ids",
            "threadIds",
            "thread_id",
            "threadId",
            "uids",
            "uid",
        ],
        IdKind::User,
        user_opts,
    )
}

fn translate_group_msg_status_item(
    ctx: &TranslateCtx<'_>,
    item: &mut Value,
    grp_opts: TokenOpts,
    user_opts: TokenOpts,
) -> Result<(), Response> {
    if item.is_object() {
        translate_single_keys(
            ctx,
            item,
            &["tId", "groupId", "group_id", "grid", "id"],
            IdKind::Group,
            grp_opts,
        )?;
        translate_list_keys(
            ctx,
            item,
            &["ids", "memberIds", "member_ids", "members"],
            IdKind::User,
            user_opts,
        )?;
    } else if matches!(item, Value::String(_) | Value::Number(_)) {
        translate_single_value(ctx, item, IdKind::Group, grp_opts)?;
    }
    Ok(())
}

fn translate_group_msg_status_container(
    ctx: &TranslateCtx<'_>,
    container: &mut Value,
) -> Result<(), Response> {
    let grp_opts = TokenOpts {
        strip_g: true,
        strip_zero_suffix: true,
        ..Default::default()
    };
    let user_opts = TokenOpts {
        strip_zero_suffix: true,
        ..Default::default()
    };
    if let Some(map) = container.as_object_mut() {
        for k in ["groupIdOrItems", "data"] {
            let Some(val) = map.get_mut(k) else {
                continue;
            };
            match val {
                Value::Array(items) => {
                    for item in items.iter_mut() {
                        translate_group_msg_status_item(ctx, item, grp_opts, user_opts)?;
                    }
                }
                Value::String(s) => {
                    let trimmed = s.trim();
                    if trimmed.starts_with('[')
                        && let Ok(mut parsed) = serde_json::from_str::<Vec<Value>>(trimmed)
                    {
                        let before = parsed.clone();
                        for item in parsed.iter_mut() {
                            translate_group_msg_status_item(ctx, item, grp_opts, user_opts)?;
                        }
                        if parsed != before
                            && let Ok(serialized) = serde_json::to_string(&parsed)
                        {
                            *s = serialized;
                        }
                    } else {
                        translate_single_value(ctx, val, IdKind::Group, grp_opts)?;
                    }
                }
                Value::Number(_) => {
                    translate_single_value(ctx, val, IdKind::Group, grp_opts)?;
                }
                _ => {}
            }
        }
    }
    translate_single_keys(
        ctx,
        container,
        &["group_id", "groupId", "grid", "thread_id", "threadId"],
        IdKind::Group,
        grp_opts,
    )?;
    translate_list_keys(
        ctx,
        container,
        &["memberIds", "member_ids", "ids", "members"],
        IdKind::User,
        user_opts,
    )
}
