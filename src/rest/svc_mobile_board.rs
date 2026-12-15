//! Mobile-mode dispatch for `/api/svc/{action}` (Domain C: Board, Polls, Notes, Reminders, To-Do).

use std::{collections::BTreeMap, sync::Arc};

use axum::{
    extract::Request,
    http::StatusCode,
    response::Response,
};
use serde_json::{Value, json};

use super::super::{App, error, send::bad};
use super::mobile_common::*;
use crate::mobile::{
    board_ops::*,
    id_map::{IdKind, is_pc_id},
    login::MobileError,
    session::MobileSession,
    svc_common::resolve_calendar_hosts,
};

/// 27 hành động Bảng tin / Bình chọn / Ghi chú / Ghim / Nhắc hẹn chạy trên phiên Điện thoại (`mobile: true`).
pub(super) const ACTIONS: &[&str] = &[
    "get_poll_detail",
    "get_list_board",
    "get_list_pin_topics",
    "get_friend_board_list",
    "get_list_reminder",
    "get_reminder",
    "get_reminder_responses",
    "create_poll",
    "vote_poll",
    "lock_poll",
    "add_poll_options",
    "share_poll",
    "create_note_group",
    "edit_note_group",
    "create_note",
    "edit_note",
    "remove_group_topic",
    "pin_board_topic",
    "unpin_board_topic",
    "reorder_pin_topics",
    "multi_unpin_board_topics",
    "pin_friend_message",
    "reorder_friend_board",
    "unpin_friend_messages",
    "create_reminder",
    "edit_reminder",
    "remove_reminder",
];

pub(super) async fn dispatch(app: &Arc<App>, action: &str, request: Request) -> Response {
    let app_ref = app.as_ref();
    dispatch_with(app_ref, action, request, |session_gen, session, body| async move {
        execute(app_ref, action, session_gen, session, &body).await
    })
    .await
}

async fn execute(
    app: &App,
    action: &str,
    session_gen: u64,
    session: MobileSession,
    raw_body: &Value,
) -> Result<Value, Response> {
    let body_merged = merge_params(raw_body)?;
    let body = &body_merged;

    match action {
        "get_poll_detail" => {
            let poll_id = parse_positive_i64(body, &["poll_id", "pollId"])?;
            let params = build_mobile_params(app, session_gen, build_get_poll_detail_params(poll_id)).await?;
            socket_checked(app, session_gen, CMD_POLL_DETAIL, SUBCMD_POLL_DETAIL, params).await
        }
        "get_list_board" => {
            require_group_if_type_present(body)?;
            let gid = parse_gid_i32(body)?;
            let board_type = parse_i32_default(body, &["board_type", "boardType"], 0)?;
            let page = parse_page_param(body, "page", 1, i16::MAX as usize)? as i16;
            let last_id = parse_i64_default(body, &["last_id", "lastId"], 0)?;
            let last_type = parse_i32_default(body, &["last_type", "lastType"], 0)?;
            let params = build_get_list_board_params(gid, board_type, page, last_id, last_type);
            socket_checked(app, session_gen, CMD_BOARD_LIST, SUBCMD_BOARD_LIST, params).await
        }
        "get_list_pin_topics" => {
            let gid = parse_gid_i32(body)?;
            let board_version = parse_i64_default(body, &["board_version", "boardVersion", "version"], 0)?;
            let params = build_mobile_params(
                app,
                session_gen,
                build_get_list_pin_topics_params(gid, board_version),
            )
            .await?;
            socket_checked(app, session_gen, CMD_PIN_TOPICS_LIST, SUBCMD_PIN_TOPICS_LIST, params).await
        }
        "get_friend_board_list" => {
            let friend_id = parse_friend_id_i32(body)?;
            let board_version = parse_i64_default(body, &["board_version", "boardVersion", "version"], 0)?;
            let params = build_mobile_params(
                app,
                session_gen,
                build_get_friend_board_list_params(friend_id, board_version),
            )
            .await?;
            socket_checked(app, session_gen, CMD_FRIEND_BOARD_LIST, SUBCMD_FRIEND_BOARD_LIST, params).await
        }
        "get_list_reminder" => execute_get_list_reminder(app, session_gen, &session, body).await,
        "get_reminder" => {
            let event_id = parse_positive_i64(
                body,
                &["reminder_id", "reminderId", "event_id", "eventId", "topic_id", "topicId"],
            )?;
            let is_board_topic = parse_bool_default_multi(body, &["is_board_topic", "isBoardTopic"], false)?;
            let (cmd, sub_cmd) = if is_board_topic {
                (CMD_BOARD_TOPIC_DETAIL, SUBCMD_BOARD_TOPIC_DETAIL)
            } else {
                (CMD_REMINDER_DETAIL, SUBCMD_REMINDER_DETAIL)
            };
            let params = build_mobile_params(app, session_gen, build_get_reminder_params(event_id)).await?;
            socket_checked(app, session_gen, cmd, sub_cmd, params).await
        }
        "get_reminder_responses" => {
            let event_id = parse_positive_i64(
                body,
                &["reminder_id", "reminderId", "event_id", "eventId"],
            )?;
            let params = build_mobile_params(
                app,
                session_gen,
                build_get_reminder_responses_params(event_id),
            )
            .await?;
            socket_checked(app, session_gen, CMD_REMINDER_RESPONSES, SUBCMD_REMINDER_RESPONSES, params).await
        }
        "create_poll" => {
            require_group_if_type_present(body)?;
            let gid = parse_gid_i32(body)?;
            let question = parse_required_str(body, &["question"])?;
            let options = parse_str_list(body, &["options"])?;
            let is_multi = parse_bool_default_multi(
                body,
                &["allow_multi_choices", "allowMultiChoices", "is_multi", "isMulti"],
                false,
            )?;
            let allow_add = parse_bool_default_multi(
                body,
                &["allow_add_new_option", "allowAddNewOption", "allow_add", "allowAdd"],
                true,
            )?;
            let is_anon = parse_bool_default_multi(
                body,
                &["is_anonymous", "isAnonymous", "is_anon", "isAnon"],
                false,
            )?;
            let hide_vote_preview = parse_bool_default_multi(
                body,
                &["hide_vote_preview", "is_hide_vote_preview", "hideVotePreview", "isHideVotePreview"],
                false,
            )?;
            let is_pin = parse_bool_default_multi(body, &["pin_act", "is_pin", "pinAct", "isPin"], false)?;
            let end_time_ms = parse_i64_default(body, &["expired_time", "end_time_ms", "expiredTime"], 0)?;
            let params = build_mobile_params(
                app,
                session_gen,
                build_create_poll_params(&CreatePollInput {
                    gid,
                    question: &question,
                    options: &options,
                    is_multi,
                    allow_add,
                    is_anon,
                    hide_vote_preview,
                    is_pin,
                    end_time_ms,
                }),
            )
            .await?;
            socket_checked(app, session_gen, CMD_POLL_CREATE, SUBCMD_POLL_CREATE, params).await
        }
        "vote_poll" => {
            let poll_id = parse_positive_i64(body, &["poll_id", "pollId"])?;
            let option_ids = parse_ids_i64(body, &["option_ids", "option_id", "optionIds"])?;
            let params = build_mobile_params(
                app,
                session_gen,
                build_vote_poll_params(poll_id, &option_ids),
            )
            .await?;
            socket_checked(app, session_gen, CMD_POLL_VOTE_OR_ADD, SUBCMD_POLL_VOTE_OR_ADD, params).await
        }
        "lock_poll" => {
            let poll_id = parse_positive_i64(body, &["poll_id", "pollId"])?;
            let params = build_mobile_params(app, session_gen, build_lock_poll_params(poll_id)).await?;
            socket_checked(app, session_gen, CMD_POLL_LOCK, SUBCMD_POLL_LOCK, params).await
        }
        "add_poll_options" => {
            let poll_id = parse_positive_i64(body, &["poll_id", "pollId"])?;
            let new_options = parse_new_poll_options(body)?;
            let voted_ids = parse_optional_ids_i64(
                body,
                &["votedOptionIds", "voted_option_ids", "voted_ids", "option_ids"],
            )?;
            let params = build_mobile_params(
                app,
                session_gen,
                build_add_poll_options_params(poll_id, &new_options, &voted_ids),
            )
            .await?;
            socket_checked(app, session_gen, CMD_POLL_VOTE_OR_ADD, SUBCMD_POLL_VOTE_OR_ADD, params).await
        }
        "share_poll" => {
            let poll_id = parse_positive_i64(body, &["poll_id", "pollId"])?;
            let params = build_mobile_params(app, session_gen, build_share_poll_params(poll_id)).await?;
            socket_checked(app, session_gen, CMD_POLL_SHARE, SUBCMD_POLL_SHARE, params).await
        }
        "create_note_group" | "create_note" => {
            require_group_if_type_present(body)?;
            let flat = flatten_options(body)?;
            let b = &flat;
            let gid = parse_gid_i32(b)?;
            let title = parse_required_str(b, &["title"])?;
            let extra = parse_optional_str(b, &["extra", "content"])?.unwrap_or_default();
            let need_pin = parse_bool_default_multi(
                b,
                &["pin_act", "need_pin", "pinAct", "needPin"],
                false,
            )?;
            let emoji = parse_optional_str(b, &["emoji"])?.unwrap_or_else(|| "📢".to_owned());
            let repeat_rule = parse_optional_str(b, &["repeat_rule", "repeatRule"])?;
            let params = build_mobile_params(
                app,
                session_gen,
                build_create_group_note_params(&GroupNoteCreateInput {
                    gid,
                    title: &title,
                    extra: &extra,
                    own_uid: session.uid,
                    need_pin,
                    emoji: &emoji,
                    repeat_rule: repeat_rule.as_deref(),
                }),
            )
            .await?;
            socket_checked(
                app,
                session_gen,
                CMD_GROUP_TOPIC_CREATE,
                SUBCMD_GROUP_TOPIC_CREATE,
                params,
            )
            .await
        }
        "edit_note_group" | "edit_note" => {
            require_group_if_type_present(body)?;
            let flat = flatten_options(body)?;
            let b = &flat;
            let gid = parse_gid_i32(b)?;
            let topic_id = parse_positive_i64(b, &["topic_id", "topicId"])?;
            let title = parse_required_str(b, &["title"])?;
            let extra = parse_optional_str(b, &["extra", "content"])?.unwrap_or_default();
            let pin_flag = if action == "edit_note" {
                parse_edit_pin_action(b)?
            } else {
                None
            };
            let params = build_mobile_params(
                app,
                session_gen,
                build_edit_group_note_params(&GroupNoteEditInput {
                    gid,
                    topic_id,
                    title: &title,
                    extra: &extra,
                    own_uid: session.uid,
                }),
            )
            .await?;
            let res = socket_checked(
                app,
                session_gen,
                CMD_GROUP_TOPIC_EDIT,
                SUBCMD_GROUP_TOPIC_EDIT,
                params,
            )
            .await?;
            if let Some(pin_flag) = pin_flag {
                if pin_flag {
                    let pin_params = build_mobile_params(
                        app,
                        session_gen,
                        build_pin_board_topic_params(gid, TOPIC_TYPE_NOTE, topic_id),
                    )
                    .await?;
                    socket_checked(
                        app,
                        session_gen,
                        CMD_BOARD_TOPIC_PIN,
                        SUBCMD_BOARD_TOPIC_PIN,
                        pin_params,
                    )
                    .await?;
                } else {
                    let unpin_params = build_mobile_params(
                        app,
                        session_gen,
                        build_unpin_board_topic_params(gid, topic_id, TOPIC_TYPE_NOTE),
                    )
                    .await?;
                    socket_checked(
                        app,
                        session_gen,
                        CMD_BOARD_TOPIC_UNPIN,
                        SUBCMD_BOARD_TOPIC_UNPIN,
                        unpin_params,
                    )
                    .await?;
                }
            }
            Ok(res)
        }
        "remove_group_topic" => {
            let gid = parse_gid_i32(body)?;
            let topic_id = parse_positive_i64(body, &["topic_id", "topicId", "id"])?;
            let topic_type = parse_topic_type_opt(body)?.unwrap_or(TOPIC_TYPE_NOTE);
            let params = build_mobile_params(
                app,
                session_gen,
                build_remove_group_topic_params(gid, topic_type, topic_id),
            )
            .await?;
            socket_checked(
                app,
                session_gen,
                CMD_GROUP_TOPIC_REMOVE,
                SUBCMD_GROUP_TOPIC_REMOVE,
                params,
            )
            .await
        }
        "pin_board_topic" => {
            let gid = parse_gid_i32(body)?;
            let topic_id = parse_positive_i64(body, &["topic_id", "topicId", "id"])?;
            let topic_type = parse_topic_type_opt(body)?
                .ok_or_else(|| bad("thieu topic_type hoac type"))?;
            let params = build_mobile_params(
                app,
                session_gen,
                build_pin_board_topic_params(gid, topic_type, topic_id),
            )
            .await?;
            socket_checked(app, session_gen, CMD_BOARD_TOPIC_PIN, SUBCMD_BOARD_TOPIC_PIN, params).await
        }
        "unpin_board_topic" => {
            let gid = parse_gid_i32(body)?;
            let topic = parse_single_topic_ref(body, TOPIC_TYPE_MESSAGE)?;
            let params = build_mobile_params(
                app,
                session_gen,
                build_unpin_board_topic_params(gid, topic.topic_id, topic.topic_type),
            )
            .await?;
            socket_checked(
                app,
                session_gen,
                CMD_BOARD_TOPIC_UNPIN,
                SUBCMD_BOARD_TOPIC_UNPIN,
                params,
            )
            .await
        }
        "reorder_pin_topics" => {
            let gid = parse_gid_i32(body)?;
            let board_version = parse_i64_default(body, &["board_version", "boardVersion", "version"], 0)?;
            let topics = parse_board_topics(body)?;
            let params = build_mobile_params(
                app,
                session_gen,
                build_reorder_board_topics_params(gid, board_version, &topics),
            )
            .await?;
            socket_checked(
                app,
                session_gen,
                CMD_PIN_TOPICS_REORDER,
                SUBCMD_PIN_TOPICS_REORDER,
                params,
            )
            .await
        }
        "multi_unpin_board_topics" => {
            let gid = parse_gid_i32(body)?;
            let topics = parse_board_topics(body)?;
            let mut results = Vec::with_capacity(topics.len());
            for topic in topics {
                let params = build_mobile_params(
                    app,
                    session_gen,
                    build_unpin_board_topic_params(gid, topic.topic_id, topic.topic_type),
                )
                .await?;
                let res = socket_checked(
                    app,
                    session_gen,
                    CMD_BOARD_TOPIC_UNPIN,
                    SUBCMD_BOARD_TOPIC_UNPIN,
                    params,
                )
                .await?;
                results.push(res);
            }
            Ok(json!({ "ok": true, "unpinned": results.len(), "results": results }))
        }
        "pin_friend_message" => execute_pin_friend_message(app, session_gen, &session, body).await,
        "reorder_friend_board" => {
            let friend_id = parse_friend_id_i32(body)?;
            let board_version = parse_i64_default(body, &["board_version", "boardVersion", "version"], 0)?;
            let topics = parse_board_topics(body)?;
            let params = build_mobile_params(
                app,
                session_gen,
                build_reorder_board_topics_params(friend_id, board_version, &topics),
            )
            .await?;
            socket_checked(
                app,
                session_gen,
                CMD_FRIEND_BOARD_REORDER,
                SUBCMD_FRIEND_BOARD_REORDER,
                params,
            )
            .await
        }
        "unpin_friend_messages" => {
            let friend_id = parse_friend_id_i32(body)?;
            let board_version = parse_i64_default(body, &["board_version", "boardVersion", "version"], 0)?;
            let topics = if body.get("topics").is_some_and(|v| !v.is_null() && *v != "") {
                parse_board_topics(body)?
            } else {
                vec![parse_single_topic_ref(body, TOPIC_TYPE_MESSAGE)?]
            };
            let mut results = Vec::with_capacity(topics.len());
            for topic in topics {
                let params = build_mobile_params(
                    app,
                    session_gen,
                    build_unpin_friend_message_params(
                        friend_id,
                        topic.topic_id,
                        topic.topic_type,
                        board_version,
                    ),
                )
                .await?;
                let res = socket_checked(
                    app,
                    session_gen,
                    CMD_FRIEND_BOARD_UNPIN,
                    SUBCMD_FRIEND_BOARD_UNPIN,
                    params,
                )
                .await?;
                results.push(res);
            }
            Ok(json!({ "ok": true, "unpinned": results.len(), "results": results }))
        }
        "create_reminder" => execute_create_reminder(app, session_gen, &session, body).await,
        "edit_reminder" => execute_edit_reminder(app, session_gen, &session, body).await,
        "remove_reminder" => {
            let event_id = parse_positive_i64(
                body,
                &["reminder_id", "reminderId", "event_id", "eventId", "topic_id", "topicId"],
            )?;
            let is_board_topic = parse_bool_default_multi(body, &["is_board_topic", "isBoardTopic"], false)?;
            if is_board_topic && let Some(gid) = try_parse_group_id(body)? {
                let topic_type = parse_topic_type_opt(body)?.unwrap_or(TOPIC_TYPE_REMINDER);
                let params = build_mobile_params(
                    app,
                    session_gen,
                    build_remove_group_topic_params(gid, topic_type, event_id),
                )
                .await?;
                return socket_checked(
                    app,
                    session_gen,
                    CMD_GROUP_TOPIC_REMOVE,
                    SUBCMD_GROUP_TOPIC_REMOVE,
                    params,
                )
                .await;
            }
            let params = build_mobile_params(app, session_gen, build_remove_reminder_params(event_id)).await?;
            socket_checked(app, session_gen, CMD_REMINDER_REMOVE, SUBCMD_REMINDER_REMOVE, params).await
        }
        _ => Err(error(StatusCode::NOT_IMPLEMENTED, "chua_ho_tro_dien_thoai")),
    }
}

async fn execute_get_list_reminder(
    app: &App,
    session_gen: u64,
    session: &MobileSession,
    body: &Value,
) -> Result<Value, Response> {
    if let Some(gid) = try_parse_group_id(body)? {
        let time_min = parse_i64_default(body, &["time_min", "timeMin", "start_time", "startTime"], 0)?;
        let time_max = parse_i64_default(body, &["time_max", "timeMax", "end_time", "endTime"], 0)?;
        let last_event_id = parse_i64_default(
            body,
            &["last_event_id", "lastEventId", "last_id", "lastId"],
            0,
        )?;
        let last_ts = parse_i64_default(
            body,
            &["last_ts", "lastTs", "lastTimestamp", "last_timestamp"],
            0,
        )?;
        let params = build_mobile_params(
            app,
            session_gen,
            build_get_group_reminder_list_params(gid, time_min, time_max, last_event_id, last_ts),
        )
        .await?;
        return socket_checked(
            app,
            session_gen,
            CMD_GROUP_REMINDER_LIST,
            SUBCMD_GROUP_REMINDER_LIST,
            params,
        )
        .await;
    }

    let hosts = resolve_hosts(app, session_gen, resolve_calendar_hosts(session)).await?;
    let events_range = if let Some(raw_range) = ["eventsRange", "events_range"]
        .iter()
        .find_map(|&k| body.get(k).filter(|v| !v.is_null() && *v != ""))
    {
        match raw_range {
            Value::Array(_) => raw_range.to_string(),
            Value::String(s) => {
                let parsed: Value = serde_json::from_str(s.trim())
                    .map_err(|_| bad("eventsRange phai la mang JSON"))?;
                if !parsed.is_array() {
                    return Err(bad("eventsRange phai la mang JSON"));
                }
                parsed.to_string()
            }
            _ => return Err(bad("eventsRange phai la mang JSON")),
        }
    } else {
        let time_min = parse_i64_default(body, &["time_min", "timeMin", "start_time", "startTime"], 0)?;
        let time_max = parse_i64_default(body, &["time_max", "timeMax", "end_time", "endTime"], 0)?;
        let last_event_id = parse_optional_str(
            body,
            &["last_event_id", "lastEventId", "last_id", "lastId"],
        )?
        .unwrap_or_default();
        let last_ts = parse_i64_default(
            body,
            &["last_ts", "lastTs", "lastTimestamp", "last_timestamp"],
            0,
        )?;
        let event_hash = parse_optional_str(body, &["event_hash", "eventHash"])?.unwrap_or_default();
        let range_id = parse_i64_default(body, &["range_id", "rangeId"], 0)?;
        json!([{
            "rangeId": range_id,
            "timeMin": time_min,
            "timeMax": time_max,
            "lastEventId": last_event_id,
            "lastTimestamp": last_ts,
            "eventHash": event_hash,
        }])
        .to_string()
    };

    let src_req = parse_i64_default(body, &["srcReq", "src_req"], 1)?;
    let is_first = parse_bool_default_multi(body, &["isFirstReq", "is_first_req"], true)?;

    let mut query = BTreeMap::new();
    query.insert("eventsRange".to_owned(), events_range);
    query.insert("srcReq".to_owned(), src_req.to_string());
    query.insert("isFirstReq".to_owned(), if is_first { "1" } else { "0" }.to_owned());

    http_get(app, session_gen, session, &hosts, "/getcalendar", &query).await
}

pub(crate) async fn list_pins_direct(
    app: &App,
    kind: &str,
    thread_id: &str,
) -> Result<Value, Response> {
    let (session_gen, _) = resolve_direct_session(app)?;
    let (is_group, tid) = resolve_direct_thread_id(app, kind, thread_id)?;
    if is_group {
        let params = build_mobile_params(
            app,
            session_gen,
            build_get_list_pin_topics_params(tid, 0),
        )
        .await?;
        socket_checked(
            app,
            session_gen,
            CMD_PIN_TOPICS_LIST,
            SUBCMD_PIN_TOPICS_LIST,
            params,
        )
        .await
    } else {
        let params = build_mobile_params(
            app,
            session_gen,
            build_get_friend_board_list_params(tid, 0),
        )
        .await?;
        socket_checked(
            app,
            session_gen,
            CMD_FRIEND_BOARD_LIST,
            SUBCMD_FRIEND_BOARD_LIST,
            params,
        )
        .await
    }
}

pub(crate) async fn pin_message_direct(
    app: &App,
    kind: &str,
    thread_id: &str,
    body: &Value,
) -> Result<Value, Response> {
    let (session_gen, session) = resolve_direct_session(app)?;
    let (is_group, tid) = resolve_direct_thread_id(app, kind, thread_id)?;
    let merged = merge_params(body)?;
    let mut effective = merged.as_object().cloned().unwrap_or_default();
    if is_group {
        effective.insert("group_id".to_owned(), json!(tid));
        effective.insert("type".to_owned(), json!("group"));
        execute_pin_group_message(app, session_gen, &session, &Value::Object(effective)).await
    } else {
        effective.insert("friend_id".to_owned(), json!(tid));
        effective.insert("type".to_owned(), json!("user"));
        execute_pin_friend_message(app, session_gen, &session, &Value::Object(effective)).await
    }
}

pub(crate) async fn unpin_message_direct(
    app: &App,
    kind: &str,
    thread_id: &str,
    body: &Value,
) -> Result<Value, Response> {
    let (session_gen, _) = resolve_direct_session(app)?;
    let (is_group, tid) = resolve_direct_thread_id(app, kind, thread_id)?;
    let merged = merge_params(body)?;
    let b = &merged;
    let topic = parse_direct_unpin_topic_ref(b, TOPIC_TYPE_MESSAGE)?;
    if is_group {
        let params = build_mobile_params(
            app,
            session_gen,
            build_unpin_board_topic_params(tid, topic.topic_id, topic.topic_type),
        )
        .await?;
        socket_checked(
            app,
            session_gen,
            CMD_BOARD_TOPIC_UNPIN,
            SUBCMD_BOARD_TOPIC_UNPIN,
            params,
        )
        .await
    } else {
        let board_version =
            parse_i64_default(b, &["board_version", "boardVersion", "version"], 0)?;
        let params = build_mobile_params(
            app,
            session_gen,
            build_unpin_friend_message_params(
                tid,
                topic.topic_id,
                topic.topic_type,
                board_version,
            ),
        )
        .await?;
        socket_checked(
            app,
            session_gen,
            CMD_FRIEND_BOARD_UNPIN,
            SUBCMD_FRIEND_BOARD_UNPIN,
            params,
        )
        .await
    }
}

pub(super) async fn execute_pin_group_message(
    app: &App,
    session_gen: u64,
    session: &MobileSession,
    body: &Value,
) -> Result<Value, Response> {
    require_group_if_type_present(body)?;
    let gid = parse_gid_i32(body)?;
    let topic_owned = extract_sub_object(body, "topic")?;
    let t = topic_owned.as_ref().unwrap_or(body);

    let title = parse_pin_str(t, body, &["title", "content", "text", "msg"])?;
    let msg_type = parse_pin_msg_type(t, body, &title)?;
    let global_msg_id = parse_pin_msg_id_str(
        t,
        body,
        &["global_msg_id", "globalMsgId", "msgId", "msg_id", "message_id"],
    )?;
    let client_msg_id = parse_pin_msg_id_str(
        t,
        body,
        &["client_msg_id", "clientMsgId", "cliMsgId", "cli_msg_id"],
    )?;
    let sender_uid = resolve_pin_sender_uid(app, session, t, body)?;
    let sender_name = parse_pin_str(t, body, &["senderName", "sender_name"])?;
    let thumb = parse_pin_str(t, body, &["thumb"])?;
    let extra = parse_pin_str(t, body, &["extra"])?;
    let emoji = parse_pin_str(t, body, &["emoji"])?;

    let params = build_mobile_params(
        app,
        session_gen,
        build_pin_group_message_params(&GroupMessagePinInput {
            gid,
            title: &title,
            msg_type,
            global_msg_id: &global_msg_id,
            client_msg_id: &client_msg_id,
            sender_uid: &sender_uid,
            sender_name: &sender_name,
            thumb: &thumb,
            extra: &extra,
            own_uid: session.uid,
            emoji: &emoji,
        }),
    )
    .await?;
    socket_checked(
        app,
        session_gen,
        CMD_GROUP_TOPIC_CREATE,
        SUBCMD_GROUP_TOPIC_CREATE,
        params,
    )
    .await
}

async fn execute_pin_friend_message(
    app: &App,
    session_gen: u64,
    session: &MobileSession,
    body: &Value,
) -> Result<Value, Response> {
    if is_group_thread(body)? {
        return Err(bad("Thao tac nay chi ap dung cho hoi thoai ca nhan."));
    }
    let friend_id = parse_friend_id_i32(body)?;
    let board_version = parse_i64_default(body, &["board_version", "boardVersion", "version"], 0)?;
    let topic_owned = extract_sub_object(body, "topic")?;
    let t = topic_owned.as_ref().unwrap_or(body);

    let title = parse_pin_str(t, body, &["title", "content", "text", "msg"])?;
    let msg_type = parse_pin_msg_type(t, body, &title)?;
    let global_msg_id = parse_pin_msg_id_str(
        t,
        body,
        &["global_msg_id", "globalMsgId", "msgId", "msg_id", "message_id"],
    )?;
    let client_msg_id = parse_pin_msg_id_str(
        t,
        body,
        &["client_msg_id", "clientMsgId", "cliMsgId", "cli_msg_id"],
    )?;
    let sender_uid = resolve_pin_sender_uid(app, session, t, body)?;
    let sender_name = parse_pin_str(t, body, &["senderName", "sender_name"])?;
    let thumb = parse_pin_str(t, body, &["thumb"])?;
    let extra = parse_pin_str(t, body, &["extra"])?;
    let topic_type = match parse_topic_type_opt(t)? {
        Some(v) => v,
        None => parse_topic_type_opt(body)?.unwrap_or(TOPIC_TYPE_MESSAGE),
    };

    let params = build_mobile_params(
        app,
        session_gen,
        build_pin_friend_message_params(&FriendPinTopicInput {
            friend_id,
            board_version,
            title: &title,
            msg_type,
            global_msg_id: &global_msg_id,
            client_msg_id: &client_msg_id,
            sender_uid: &sender_uid,
            sender_name: &sender_name,
            thumb: &thumb,
            extra: &extra,
            topic_type,
        }),
    )
    .await?;
    socket_checked(app, session_gen, CMD_FRIEND_BOARD_PIN, SUBCMD_FRIEND_BOARD_PIN, params).await
}

fn resolve_direct_session(app: &App) -> Result<(u64, MobileSession), Response> {
    let Some((session_gen, session)) = app.zalo.mobile.session_with_gen() else {
        return Err(error(StatusCode::UNAUTHORIZED, "chua_dang_nhap_mobile"));
    };
    if session.is_expired() {
        return Err(error(StatusCode::UNAUTHORIZED, "chua_dang_nhap_mobile"));
    }
    Ok((session_gen, session))
}

fn resolve_direct_thread_id(
    app: &App,
    kind: &str,
    thread_id: &str,
) -> Result<(bool, i32), Response> {
    let is_group = match kind.trim() {
        "group" => true,
        "user" => false,
        _ => return Err(bad("type phai la user|group")),
    };
    let trimmed = thread_id.trim();
    let cleaned = if is_group {
        trimmed
            .strip_prefix("group_")
            .or_else(|| trimmed.strip_prefix('g'))
            .filter(|rest| !rest.is_empty() && rest.bytes().all(|b| b.is_ascii_digit()))
            .unwrap_or(trimmed)
    } else {
        trimmed.strip_suffix("_0").unwrap_or(trimmed).trim()
    };
    if cleaned.is_empty() {
        return Err(bad("thieu thread_id"));
    }
    let id_kind = if is_group {
        IdKind::Group
    } else {
        IdKind::User
    };
    let wire = app.zalo.mobile.id_map().wire_mobile_id(id_kind, cleaned);
    if is_pc_id(&wire) {
        return Err(error(StatusCode::CONFLICT, "chua_anh_xa_id_dien_thoai"));
    }
    let tid = wire
        .trim()
        .parse::<i64>()
        .ok()
        .filter(|&n| n > 0 && n <= i64::from(u32::MAX))
        .and_then(|n| u32::try_from(n).ok())
        .map(|u| u as i32)
        .ok_or_else(|| bad("thread_id khong hop le"))?;
    Ok((is_group, tid))
}

fn parse_direct_unpin_topic_ref(
    body: &Value,
    default_type: i32,
) -> Result<BoardTopicRef, Response> {
    const ID_KEYS: &[&str] = &["topic_id", "topicId", "board_id", "boardId", "id"];
    if let Some(topic_val) = extract_sub_object(body, "topic")? {
        let topic_id = parse_positive_i64(&topic_val, ID_KEYS)?;
        let topic_type = parse_topic_type_opt(&topic_val)?.unwrap_or(default_type);
        return Ok(BoardTopicRef {
            topic_id,
            topic_type,
        });
    }
    let topic_id = parse_positive_i64(body, ID_KEYS)?;
    let topic_type = parse_topic_type_opt(body)?.unwrap_or(default_type);
    Ok(BoardTopicRef {
        topic_id,
        topic_type,
    })
}

fn parse_pin_str(t: &Value, body: &Value, keys: &[&str]) -> Result<String, Response> {
    if let Some(val) = parse_optional_str(t, keys)? {
        return Ok(val);
    }
    Ok(parse_optional_str(body, keys)?.unwrap_or_default())
}

fn parse_pin_msg_id_str(t: &Value, body: &Value, keys: &[&str]) -> Result<String, Response> {
    let val = parse_pin_str(t, body, keys)?;
    if val.is_empty() {
        Ok("0".to_owned())
    } else {
        Ok(val)
    }
}

fn parse_pin_msg_type(t: &Value, body: &Value, title: &str) -> Result<i32, Response> {
    let raw_opt = ["msg_type", "msgType"]
        .iter()
        .find_map(|&k| t.get(k).filter(|v| !v.is_null() && *v != ""))
        .or_else(|| {
            ["msg_type", "msgType"]
                .iter()
                .find_map(|&k| body.get(k).filter(|v| !v.is_null() && *v != ""))
        });
    let mut msg_type = match raw_opt {
        Some(Value::Number(n)) => n
            .as_i64()
            .and_then(|v| i32::try_from(v).ok())
            .ok_or_else(|| bad("msg_type khong hop le"))?,
        Some(Value::String(s)) => {
            let trimmed = s.trim();
            if let Ok(n) = trimmed.parse::<i32>() {
                n
            } else {
                crate::mobile::chat::wire_server_msg_type(trimmed)
            }
        }
        Some(_) => return Err(bad("msg_type khong hop le")),
        None => 0,
    };
    if msg_type <= 0 && !title.trim().is_empty() {
        msg_type = 1;
    }
    Ok(msg_type)
}

fn resolve_pin_sender_uid(
    app: &App,
    session: &MobileSession,
    t: &Value,
    body: &Value,
) -> Result<String, Response> {
    let own_uid_str = session.uid.to_string();
    let raw_opt = parse_optional_str(t, &["senderUid", "sender_uid", "uidFrom"])?
        .or_else(|| {
            parse_optional_str(body, &["senderUid", "sender_uid", "uidFrom"])
                .ok()
                .flatten()
        });
    let Some(raw) = raw_opt else {
        return Ok(own_uid_str);
    };
    let trimmed = raw.trim().strip_suffix("_0").unwrap_or(raw.trim());
    if trimmed.is_empty() || trimmed == "0" {
        return Ok(own_uid_str);
    }
    let mapped = app.zalo.mobile.id_map().wire_mobile_id(IdKind::User, trimmed);
    if is_pc_id(&mapped)
        && app
            .zalo
            .local_ingress()
            .is_some_and(|ing| ing.own_uid() == trimmed)
    {
        return Ok(own_uid_str);
    }
    Ok(mapped)
}

async fn execute_create_reminder(
    app: &App,
    session_gen: u64,
    session: &MobileSession,
    body: &Value,
) -> Result<Value, Response> {
    let title = parse_required_str(body, &["title"])?;
    let content = parse_optional_str(body, &["content", "desc", "extra"])?.unwrap_or_default();
    let start_val = ["remind_time", "remindTime", "startTime", "start_time"]
        .iter()
        .find_map(|&k| body.get(k).filter(|v| !v.is_null() && *v != ""))
        .ok_or_else(|| bad("thieu remind_time"))?;
    let start_ms = parse_remind_ms(start_val)?;
    let end_opt = ["endTime", "end_time"]
        .iter()
        .find_map(|&k| body.get(k).filter(|v| !v.is_null() && *v != ""))
        .map(parse_remind_ms)
        .transpose()?;
    let emoji = parse_optional_str(body, &["emoji"])?.unwrap_or_else(|| "⏰".to_owned());
    let repeat_rule = parse_optional_str(body, &["repeat_rule", "repeatRule"])?;

    if is_group_thread(body)? {
        let gid = parse_gid_i32(body)?;
        let need_pin = parse_bool_default_multi(
            body,
            &["need_pin", "needPin", "pin_act", "pinAct"],
            false,
        )?;
        let end_ms = end_opt.unwrap_or(0);
        let params = build_mobile_params(
            app,
            session_gen,
            build_create_group_reminder_params(&GroupReminderCreateInput {
                gid,
                title: &title,
                extra: &content,
                own_uid: session.uid,
                need_pin,
                emoji: &emoji,
                repeat_rule: repeat_rule.as_deref(),
                start_ms,
                end_ms,
            }),
        )
        .await?;
        socket_checked(
            app,
            session_gen,
            CMD_GROUP_TOPIC_CREATE,
            SUBCMD_GROUP_TOPIC_CREATE,
            params,
        )
        .await
    } else {
        let friend_uid = parse_friend_id_i32(body)?;
        let end_ms = end_opt.unwrap_or(start_ms);
        let params = build_mobile_params(
            app,
            session_gen,
            build_create_1to1_reminder_params(&OneToOneReminderCreateInput {
                friend_uid,
                title: &title,
                desc: &content,
                emoji: &emoji,
                repeat_rule: repeat_rule.as_deref(),
                start_ms,
                end_ms,
            }),
        )
        .await?;
        socket_checked(
            app,
            session_gen,
            CMD_REMINDER_CREATE_1TO1,
            SUBCMD_REMINDER_CREATE_1TO1,
            params,
        )
        .await
    }
}

async fn execute_edit_reminder(
    app: &App,
    session_gen: u64,
    session: &MobileSession,
    body: &Value,
) -> Result<Value, Response> {
    let topic_id = parse_positive_i64(
        body,
        &["topic_id", "topicId", "reminder_id", "reminderId", "event_id", "eventId"],
    )?;
    let title = parse_required_str(body, &["title"])?;
    let content = parse_optional_str(body, &["content", "desc", "extra"])?.unwrap_or_default();
    let start_opt = ["remind_time", "remindTime", "startTime", "start_time"]
        .iter()
        .find_map(|&k| body.get(k).filter(|v| !v.is_null() && *v != ""))
        .map(parse_remind_ms)
        .transpose()?;
    let end_opt = ["endTime", "end_time"]
        .iter()
        .find_map(|&k| body.get(k).filter(|v| !v.is_null() && *v != ""))
        .map(parse_remind_ms)
        .transpose()?;
    let emoji = parse_optional_str(body, &["emoji"])?;
    let repeat_rule = parse_optional_str(body, &["repeat_rule", "repeatRule"])?;

    if is_group_thread(body)? {
        let gid = parse_gid_i32(body)?;
        let time_range = start_opt.map(|s| (s, end_opt.unwrap_or(0)));
        let params = build_mobile_params(
            app,
            session_gen,
            build_edit_group_reminder_params(&GroupReminderEditInput {
                gid,
                topic_id,
                title: &title,
                extra: &content,
                own_uid: session.uid,
                emoji: emoji.as_deref(),
                repeat_rule: repeat_rule.as_deref(),
                time_range,
            }),
        )
        .await?;
        socket_checked(
            app,
            session_gen,
            CMD_GROUP_TOPIC_EDIT,
            SUBCMD_GROUP_TOPIC_EDIT,
            params,
        )
        .await
    } else {
        let time_range = start_opt.map(|s| (s, end_opt.unwrap_or(s)));
        let params = build_mobile_params(
            app,
            session_gen,
            build_edit_1to1_reminder_params(&OneToOneReminderEditInput {
                reminder_id: topic_id,
                title: &title,
                desc: &content,
                emoji: emoji.as_deref(),
                repeat_rule: repeat_rule.as_deref(),
                time_range,
            }),
        )
        .await?;
        socket_checked(
            app,
            session_gen,
            CMD_REMINDER_EDIT_1TO1,
            SUBCMD_REMINDER_EDIT_1TO1,
            params,
        )
        .await
    }
}

// ---------------------------------------------------------------------------
// Input & parameter helpers
// ---------------------------------------------------------------------------

async fn build_mobile_params(
    app: &App,
    session_gen: u64,
    res: Result<Vec<u8>, MobileError>,
) -> Result<Vec<u8>, Response> {
    match res {
        Ok(bytes) => Ok(bytes),
        Err(err) => Err(mobile_error_response(app, session_gen, err).await),
    }
}

fn merge_params(raw_body: &Value) -> Result<Value, Response> {
    let Some(raw_params) = raw_body.get("params").filter(|v| !v.is_null() && *v != "") else {
        return Ok(raw_body.clone());
    };
    let parsed = match raw_params {
        Value::Object(_) => raw_params.clone(),
        Value::String(s) => serde_json::from_str::<Value>(s.trim())
            .map_err(|_| bad("params phai la object JSON"))?,
        _ => return Err(bad("params phai la object JSON")),
    };
    let Some(params_obj) = parsed.as_object() else {
        return Err(bad("params phai la object JSON"));
    };
    let mut merged = raw_body.as_object().cloned().unwrap_or_default();
    for (k, v) in params_obj {
        merged.insert(k.clone(), v.clone());
    }
    Ok(Value::Object(merged))
}

fn extract_sub_object(body: &Value, key: &str) -> Result<Option<Value>, Response> {
    let Some(val) = body.get(key).filter(|v| !v.is_null() && *v != "") else {
        return Ok(None);
    };
    match val {
        Value::Object(_) => Ok(Some(val.clone())),
        Value::String(s) => {
            let trimmed = s.trim();
            if trimmed.starts_with('{') {
                let parsed: Value = serde_json::from_str(trimmed)
                    .map_err(|_| bad(&format!("{key} phai la object JSON")))?;
                if !parsed.is_object() {
                    return Err(bad(&format!("{key} phai la object JSON")));
                }
                Ok(Some(parsed))
            } else {
                Ok(None)
            }
        }
        _ => Ok(None),
    }
}

fn flatten_options(body: &Value) -> Result<Value, Response> {
    let Some(opts) = extract_sub_object(body, "options")? else {
        return Ok(body.clone());
    };
    let mut merged = body.as_object().cloned().unwrap_or_default();
    if let Some(map) = opts.as_object() {
        for (k, v) in map {
            merged.entry(k.clone()).or_insert_with(|| v.clone());
        }
    }
    Ok(Value::Object(merged))
}

fn require_group_if_type_present(body: &Value) -> Result<(), Response> {
    let has_type = ["type", "thread_type", "threadType"]
        .iter()
        .any(|&k| body.get(k).is_some_and(|v| !v.is_null() && *v != ""));
    if has_type && parse_thread_kind(body)? != "group" {
        return Err(bad("Thao tac nay chi ap dung cho nhom."));
    }
    Ok(())
}

fn is_group_thread(body: &Value) -> Result<bool, Response> {
    let has_group_key = ["group_id", "groupId", "grid"]
        .iter()
        .any(|&k| body.get(k).is_some_and(|v| !v.is_null() && *v != ""));
    let has_type = ["type", "thread_type", "threadType"]
        .iter()
        .any(|&k| body.get(k).is_some_and(|v| !v.is_null() && *v != ""));
    if has_group_key {
        if has_type && parse_thread_kind(body)? != "group" {
            return Err(bad("Thao tac nay chi ap dung cho nhom."));
        }
        return Ok(true);
    }
    if has_type {
        return Ok(parse_thread_kind(body)? == "group");
    }
    Ok(false)
}

fn parse_positive_i32_stripped(
    body: &Value,
    keys: &[&str],
    strip_prefix_g: bool,
    strip_suffix_0: bool,
) -> Result<i32, Response> {
    let first_key = keys[0];
    let Some((key, val)) = keys.iter().find_map(|&k| {
        body.get(k)
            .filter(|v| !v.is_null() && *v != "")
            .map(|v| (k, v))
    }) else {
        return Err(bad(&format!("thieu {first_key}")));
    };
    let n = match val {
        Value::Number(num) => num
            .as_i64()
            .ok_or_else(|| bad(&format!("{key} khong hop le")))?,
        Value::String(s) => {
            let mut trimmed = s.trim();
            if strip_prefix_g {
                trimmed = trimmed.strip_prefix('g').unwrap_or(trimmed);
            }
            if strip_suffix_0 {
                trimmed = trimmed.strip_suffix("_0").unwrap_or(trimmed);
            }
            trimmed = trimmed.trim();
            if trimmed.is_empty() {
                return Err(bad(&format!("thieu {key}")));
            }
            trimmed
                .parse::<i64>()
                .map_err(|_| bad(&format!("{key} khong hop le")))?
        }
        _ => return Err(bad(&format!("{key} phai la chuoi hoac so"))),
    };
    if n <= 0 {
        return Err(bad(&format!("{key} phai la so nguyen duong")));
    }
    i32::try_from(n).map_err(|_| bad(&format!("{first_key} vuot qua gioi han")))
}

fn parse_gid_i32(body: &Value) -> Result<i32, Response> {
    parse_positive_i32_stripped(
        body,
        &["group_id", "groupId", "grid", "thread_id", "threadId"],
        true,
        false,
    )
}

fn try_parse_group_id(body: &Value) -> Result<Option<i32>, Response> {
    if !is_group_thread(body)? {
        return Ok(None);
    }
    parse_gid_i32(body).map(Some)
}

fn parse_friend_id_i32(body: &Value) -> Result<i32, Response> {
    parse_positive_i32_stripped(
        body,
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
        false,
        true,
    )
}

fn parse_i32_default(body: &Value, keys: &[&str], default: i32) -> Result<i32, Response> {
    let Some(n) = parse_optional_i64(body, keys)? else {
        return Ok(default);
    };
    i32::try_from(n).map_err(|_| bad(&format!("{} vuot qua gioi han", keys[0])))
}

fn parse_bool_val(val: &Value, key: &str) -> Result<bool, Response> {
    match val {
        Value::Bool(b) => Ok(*b),
        Value::Number(n) => match n.as_i64() {
            Some(0) => Ok(false),
            Some(1) => Ok(true),
            _ => Err(bad(&format!("{key} sai kieu"))),
        },
        Value::String(s) => match s.trim().to_ascii_lowercase().as_str() {
            "true" | "1" | "yes" | "on" => Ok(true),
            "false" | "0" | "no" | "off" => Ok(false),
            _ => Err(bad(&format!("{key} sai kieu"))),
        },
        _ => Err(bad(&format!("{key} sai kieu"))),
    }
}

fn parse_bool_default_multi(body: &Value, keys: &[&str], default: bool) -> Result<bool, Response> {
    let Some((key, val)) = keys.iter().find_map(|&k| {
        body.get(k)
            .filter(|v| !v.is_null() && *v != "")
            .map(|v| (k, v))
    }) else {
        return Ok(default);
    };
    parse_bool_val(val, key)
}

fn parse_edit_pin_action(body: &Value) -> Result<Option<bool>, Response> {
    let Some((key, val)) = ["pin_act", "pinAct", "need_pin", "needPin"]
        .iter()
        .find_map(|&k| {
            body.get(k)
                .filter(|v| !v.is_null() && *v != "")
                .map(|v| (k, v))
        })
    else {
        return Ok(None);
    };
    match val {
        Value::Bool(b) => Ok(Some(*b)),
        Value::Number(n) => match n.as_i64() {
            Some(0) => Ok(None),
            Some(1) => Ok(Some(true)),
            Some(2) => Ok(Some(false)),
            _ => Err(bad(&format!("{key} phai la 0|1|2 hoac bool"))),
        },
        Value::String(s) => match s.trim().to_ascii_lowercase().as_str() {
            "0" => Ok(None),
            "1" | "true" | "yes" | "on" => Ok(Some(true)),
            "2" | "false" | "no" | "off" => Ok(Some(false)),
            _ => Err(bad(&format!("{key} phai la 0|1|2 hoac bool"))),
        },
        _ => Err(bad(&format!("{key} phai la 0|1|2 hoac bool"))),
    }
}

fn parse_topic_type_opt(body: &Value) -> Result<Option<i32>, Response> {
    if let Some(n) = parse_optional_i64(body, &["topic_type", "topicType"])? {
        if n < 0 {
            return Err(bad("topic_type phai khong am"));
        }
        return i32::try_from(n)
            .map(Some)
            .map_err(|_| bad("topic_type vuot qua gioi han"));
    }
    if let Some(v) = body.get("type").filter(|v| !v.is_null() && *v != "") {
        let maybe_num = match v {
            Value::Number(n) => n.as_i64(),
            Value::String(s) => s.trim().parse::<i64>().ok(),
            _ => return Err(bad("topic_type phai la so nguyen")),
        };
        if let Some(n) = maybe_num {
            if n < 0 {
                return Err(bad("topic_type phai khong am"));
            }
            return i32::try_from(n)
                .map(Some)
                .map_err(|_| bad("topic_type vuot qua gioi han"));
        }
    }
    Ok(None)
}

fn parse_single_topic_ref(body: &Value, default_type: i32) -> Result<BoardTopicRef, Response> {
    if let Some(topic_val) = extract_sub_object(body, "topic")? {
        let topic_id = parse_positive_i64(&topic_val, &["topic_id", "topicId", "id"])?;
        let topic_type = parse_topic_type_opt(&topic_val)?.unwrap_or(default_type);
        return Ok(BoardTopicRef {
            topic_id,
            topic_type,
        });
    }
    let topic_id = parse_positive_i64(body, &["topic_id", "topicId", "id"])?;
    let topic_type = parse_topic_type_opt(body)?.unwrap_or(default_type);
    Ok(BoardTopicRef {
        topic_id,
        topic_type,
    })
}

fn parse_board_topics(body: &Value) -> Result<Vec<BoardTopicRef>, Response> {
    let Some(raw) = body.get("topics").filter(|v| !v.is_null() && *v != "") else {
        return Err(bad("thieu topics"));
    };
    let arr_owned: Vec<Value>;
    let items: &[Value] = match raw {
        Value::Array(arr) => arr,
        Value::String(s) => {
            arr_owned = serde_json::from_str::<Vec<Value>>(s.trim())
                .map_err(|_| bad("topics phai la danh sach JSON"))?;
            &arr_owned
        }
        _ => return Err(bad("topics phai la danh sach")),
    };
    if items.is_empty() {
        return Err(bad("thieu topics"));
    }
    if items.len() > 255 {
        return Err(bad("danh sach topics vuot qua 255 muc"));
    }
    let mut out = Vec::with_capacity(items.len());
    for item in items {
        match item {
            Value::Object(_) => {
                let topic_id = parse_positive_i64(item, &["topic_id", "topicId", "id"])?;
                let topic_type = parse_topic_type_opt(item)?.unwrap_or(TOPIC_TYPE_MESSAGE);
                out.push(BoardTopicRef {
                    topic_id,
                    topic_type,
                });
            }
            Value::String(s) => {
                let topic_id = s
                    .trim()
                    .parse::<i64>()
                    .ok()
                    .filter(|&n| n > 0)
                    .ok_or_else(|| bad("topic_id khong hop le"))?;
                out.push(BoardTopicRef {
                    topic_id,
                    topic_type: TOPIC_TYPE_MESSAGE,
                });
            }
            Value::Number(n) => {
                let topic_id = n
                    .as_i64()
                    .filter(|&id| id > 0)
                    .ok_or_else(|| bad("topic_id khong hop le"))?;
                out.push(BoardTopicRef {
                    topic_id,
                    topic_type: TOPIC_TYPE_MESSAGE,
                });
            }
            _ => return Err(bad("topics khong hop le")),
        }
    }
    Ok(out)
}

fn parse_new_poll_options(body: &Value) -> Result<Vec<NewPollOption>, Response> {
    let Some((key, raw)) = ["options", "new_options", "newOptions"]
        .iter()
        .find_map(|&k| {
            body.get(k)
                .filter(|v| !v.is_null() && *v != "")
                .map(|v| (k, v))
        })
    else {
        return Err(bad("thieu options"));
    };

    let items: Vec<Value> = match raw {
        Value::Array(arr) => arr.clone(),
        Value::String(s) => {
            let trimmed = s.trim();
            if trimmed.starts_with('[') {
                serde_json::from_str::<Vec<Value>>(trimmed)
                    .map_err(|_| bad(&format!("{key} phai la danh sach")))?
            } else {
                trimmed
                    .split(',')
                    .map(str::trim)
                    .filter(|p| !p.is_empty())
                    .map(|p| Value::String(p.to_owned()))
                    .collect()
            }
        }
        _ => return Err(bad(&format!("{key} phai la danh sach"))),
    };

    if items.is_empty() {
        return Err(bad("thieu options"));
    }
    if items.len() > 200 {
        return Err(bad("qua_nhieu_lua_chon"));
    }

    let mut out = Vec::with_capacity(items.len());
    for item in items {
        match item {
            Value::String(s) => {
                let t = s.trim();
                if t.is_empty() {
                    return Err(bad("options khong hop le"));
                }
                out.push(NewPollOption {
                    text: t.to_owned(),
                    checked: false,
                });
            }
            Value::Object(_) => {
                let text = parse_required_str(&item, &["content", "text", "title", "name"])?;
                let checked = parse_bool_default_multi(&item, &["voted", "checked"], false)?;
                out.push(NewPollOption { text, checked });
            }
            _ => return Err(bad("options khong hop le")),
        }
    }
    Ok(out)
}

fn parse_optional_ids_i64(body: &Value, keys: &[&str]) -> Result<Vec<i64>, Response> {
    let Some(val) = keys
        .iter()
        .find_map(|&k| body.get(k).filter(|v| !v.is_null() && *v != ""))
    else {
        return Ok(Vec::new());
    };
    if let Value::Array(arr) = val
        && arr.is_empty()
    {
        return Ok(Vec::new());
    }
    parse_ids_i64(body, keys)
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use axum::http::StatusCode;

    use super::resolve_direct_thread_id;
    use crate::{
        mobile::id_map::{IdKind, IdMapStore},
        test_support::Fixture,
    };

    #[tokio::test]
    async fn resolve_direct_thread_id_handles_group_prefix_user_suffix_and_u32_range() {
        let root = Fixture::new();
        let id_map = IdMapStore::open(&root.0);
        id_map
            .upsert_manual(
                IdKind::Group,
                "8156436988918976359",
                "555",
                None,
                1_700_000_000.0,
            )
            .unwrap();
        id_map
            .upsert_manual(
                IdKind::User,
                "7156436988918976359",
                "3000000000",
                None,
                1_700_000_000.0,
            )
            .unwrap();

        let config = Arc::new(root.config(&[("ZALO_PC_WS", "0")]).unwrap());
        let endpoints = crate::zalo::http::ZaloEndpoints::default();
        let zalo = Arc::new(super::super::super::AccountRuntime::load_with_mobile_uid(
            &config,
            &config.data_dir,
            Some("100"),
            Some(100),
            endpoints.clone(),
            None,
            Arc::new(tokio::sync::Semaphore::new(1)),
            Arc::new(crate::events::EventHub::default()),
        ));
        let accounts = Arc::new(Mutex::new(
            super::super::super::account_registry::AccountRegistry {
                metadata: crate::accounts::Accounts::open(&config.data_dir, None),
                root: zalo.clone(),
                additional: Default::default(),
                pending_mobile: Default::default(),
            },
        ));
        let app = super::super::super::App {
            devices: zalo.devices.clone(),
            auth: Arc::new(Mutex::new(crate::auth::Auth::load(&config))),
            zalo,
            accounts,
            qr: Arc::new(super::super::super::account_qr::AccountQr::new(endpoints)),
            privacy: Arc::new(Mutex::new(super::super::super::privacy::Gate::default())),
            proxy: Arc::new(crate::proxy::ProxyStore::new(&config.data_dir)),
            config,
            ingress_prefix: None,
        };

        assert_eq!(
            resolve_direct_thread_id(&app, "group", "group_555").unwrap(),
            (true, 555)
        );
        assert_eq!(
            resolve_direct_thread_id(&app, "group", "g555").unwrap(),
            (true, 555)
        );
        assert_eq!(
            resolve_direct_thread_id(&app, "group", "8156436988918976359").unwrap(),
            (true, 555)
        );
        assert_eq!(
            resolve_direct_thread_id(&app, "group", "group_3000000000").unwrap(),
            (true, 3_000_000_000_u32 as i32)
        );
        assert_eq!(
            resolve_direct_thread_id(&app, "user", "7156436988918976359_0").unwrap(),
            (false, 3_000_000_000_u32 as i32)
        );

        assert_eq!(
            resolve_direct_thread_id(&app, "group", "g")
                .unwrap_err()
                .status(),
            StatusCode::BAD_REQUEST
        );
        assert_eq!(
            resolve_direct_thread_id(&app, "group", "group_")
                .unwrap_err()
                .status(),
            StatusCode::BAD_REQUEST
        );
        assert_eq!(
            resolve_direct_thread_id(&app, "group", "8999999999999999999")
                .unwrap_err()
                .status(),
            StatusCode::CONFLICT
        );
    }
}
