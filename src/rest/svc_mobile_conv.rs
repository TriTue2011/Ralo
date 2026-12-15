//! Mobile-mode dispatch for `/api/svc/{action}` (Domain B: conversations, labels, translate, status, ZCloud onboarding).

use std::collections::{BTreeMap, HashSet};

use axum::{
    extract::Request,
    response::Response,
};
use serde_json::{Map, Value, json};

use super::super::{
    App,
    send::bad,
};
use super::mobile_common::{
    dispatch_with, http_get, http_get_with_headers, http_post, mobile_error_response,
    parse_bool_default, parse_i64_default, parse_ids_i32, parse_ids_i64, parse_optional_i64,
    parse_optional_str, parse_positive_i32, parse_positive_i64, parse_required_str,
    parse_thread_kind, resolve_hosts, socket_call_checked, socket_checked,
};
use crate::mobile::{
    chat::wire_server_msg_type,
    conv_ops::*,
    id_map::{IdKind, IdMapStore, is_pc_id},
    login::MobileError,
    personal::resolve_setting_hosts,
    session::MobileSession,
    svc_common::{
        resolve_google_translation_hosts, resolve_mfetch_hosts, resolve_zalo_cloud_hosts,
    },
};

/// 42 conversation, label, translate, status, and ZCloud actions running natively on Mobile mode.
pub(crate) const ACTIONS: &[&str] = &[
    "get_auto_delete_chat",
    "get_hidden_conversations",
    "get_mute",
    "get_pin_conversations",
    "get_unread_mark",
    "get_labels",
    "get_block_sharing_conversations",
    "get_recent_search_list",
    "get_suggested_conversations",
    "get_last_seen",
    "get_last_seen_reaction",
    "preload_conversations",
    "get_translate_setting",
    "get_emoji_status_config",
    "get_friends_emoji_status",
    "get_archived_chat_list",
    "add_unread_mark",
    "remove_unread_mark",
    "delete_chat",
    "reset_hidden_convers_pin",
    "set_mute",
    "set_hidden_conversations",
    "update_hidden_convers_pin",
    "set_pinned_conversation",
    "set_pinned_conversations",
    "update_pin_conversations",
    "update_archived_chat_list",
    "update_auto_delete_chat",
    "update_block_sharing_conversation",
    "update_recent_search",
    "update_label",
    "add_conversation_label",
    "delete_conversation_label",
    "reorder_conversation_labels",
    "update_conversation_label_item",
    "mark_sub_tab_seen",
    "update_translate_setting",
    "translate_message_auto",
    "translate_message",
    "translate_message_suggest",
    "clear_unread_friend_requests",
    "ack_cloud_onboarding",
];

pub(super) async fn dispatch(app: &App, action: &str, request: Request) -> Response {
    dispatch_with(app, action, request, |session_gen, session, body| {
        execute(app, action, session_gen, session, body)
    })
    .await
}

async fn execute(
    app: &App,
    action: &str,
    session_gen: u64,
    session: MobileSession,
    body: Value,
) -> Result<Value, Response> {
    match action {
        "get_auto_delete_chat" => {
            let resp = socket_checked(
                app,
                session_gen,
                CMD_AUTO_DELETE_GET,
                SUBCMD_AUTO_DELETE_GET,
                build_get_auto_delete_chat_params(),
            )
            .await?;
            Ok(normalize_and_sync_auto_delete_chat_response(app, resp))
        }
        "get_hidden_conversations" => {
            let hosts = resolve_hosts(app, session_gen, resolve_setting_hosts(&session)).await?;
            let val = http_get(
                app,
                session_gen,
                &session,
                &hosts,
                "/api/setting/hidden/getAll",
                &BTreeMap::new(),
            )
            .await?;
            let id_map = app.zalo.mobile.id_map();
            Ok(normalize_hidden_conversations_response(val, &id_map))
        }
        "get_mute" => {
            socket_checked(
                app,
                session_gen,
                CMD_MUTE_GET,
                SUBCMD_MUTE_GET,
                build_get_mute_params(),
            )
            .await
        }
        "get_pin_conversations" => {
            match socket_call_checked(
                app,
                session_gen,
                CMD_PIN_CONVERSATIONS_GET,
                SUBCMD_PIN_CONVERSATIONS_GET,
                build_get_pin_conversations_params(),
            )
            .await
            {
                Ok(val) => Ok(normalize_pin_conversations_response(val)),
                Err((_, MobileError::Server { code: 1001, .. })) => {
                    Ok(json!({ "conversations": [], "listMsg": [], "listMsgTabOther": [] }))
                }
                Err((err_gen, err)) => Err(mobile_error_response(app, err_gen, err).await),
            }
        }
        "get_unread_mark" => {
            socket_checked(
                app,
                session_gen,
                CMD_UNREAD_MARK_GET,
                SUBCMD_UNREAD_MARK_GET,
                build_get_unread_mark_params(),
            )
            .await
        }
        "get_labels" => {
            let version_i64 = parse_i64_default(&body, &["version"], 0)?;
            let version = i32::try_from(version_i64)
                .map_err(|_| bad("version vuot qua gioi han"))?;
            let loaded_ids = parse_optional_ids_i32(&body, &["loaded_ids", "loadedIds"])?;
            let params = build_get_labels_params(version, &loaded_ids)
                .map_err(|e| bad(&e.to_string()))?;
            match socket_call_checked(app, session_gen, CMD_LABELS_GET, SUBCMD_LABELS_GET, params)
                .await
            {
                Ok(val) => Ok(val),
                Err((_, MobileError::Server { code: 1001, .. })) => {
                    Ok(json!({ "items": [], "version": version, "hasMore": false }))
                }
                Err((_, MobileError::Server { code: -69, .. })) if version > 0 => Ok(json!({
                    "items": [],
                    "version": version,
                    "hasMore": false,
                    "unchanged": true
                })),
                Err((err_gen, err)) => Err(mobile_error_response(app, err_gen, err).await),
            }
        }
        "get_block_sharing_conversations" => {
            socket_checked(
                app,
                session_gen,
                CMD_BLOCK_SHARING_GET,
                SUBCMD_BLOCK_SHARING_GET,
                build_get_block_sharing_conversations_params(),
            )
            .await
        }
        "get_recent_search_list" => {
            let uid = app
                .zalo
                .active_uid()
                .unwrap_or_else(|| session.uid.to_string());
            let path = recent_search_path(&app.config.data_dir, &uid);
            match tokio::task::spawn_blocking(move || read_recent_search_file(&path)).await {
                Ok(Ok(val)) => Ok(val),
                Ok(Err(e)) => Err(mobile_error_response(app, session_gen, e).await),
                Err(e) => Err(mobile_error_response(
                    app,
                    session_gen,
                    MobileError::Storage(format!("Tac vu doc lich su tim kiem that bai: {e}")),
                )
                .await),
            }
        }
        "get_suggested_conversations" => {
            let flag = parse_u8_flag(&body, "flag", 1)?;
            socket_checked(
                app,
                session_gen,
                CMD_SUGGESTED_CONVS_GET,
                SUBCMD_SUGGESTED_CONVS_GET,
                build_get_suggested_conversations_params(flag),
            )
            .await
        }
        "get_last_seen" => {
            let user_ids = parse_optional_ids_i32(&body, &["user_ids", "userIds"])?;
            let group_ids = parse_optional_ids_i32(&body, &["group_ids", "groupIds"])?;
            let mut buckets = Vec::new();
            if !user_ids.is_empty() {
                buckets.push((1_u8, user_ids));
            }
            if !group_ids.is_empty() {
                buckets.push((2_u8, group_ids));
            }
            if buckets.is_empty() {
                let kind = parse_thread_kind_or_is_group(&body)?;
                let tids = parse_ids_i32(
                    &body,
                    &["thread_id", "threadId", "thread_ids", "threadIds"],
                )?;
                let t_type = if kind == "group" { 2_u8 } else { 1_u8 };
                buckets.push((t_type, tids));
            }
            let params = build_get_last_seen_params(&buckets)
                .map_err(|e| bad(&e.to_string()))?;
            socket_checked(
                app,
                session_gen,
                CMD_LAST_SEEN_GET,
                SUBCMD_LAST_SEEN_GET,
                params,
            )
            .await
        }
        "get_last_seen_reaction" => {
            let ingress = match app.zalo.mobile.chat_ingress() {
                Some(i) => i,
                None => match app
                    .zalo
                    .mobile
                    .configure_chat(&app.zalo.dir, app.zalo.hooks.clone())
                {
                    Ok(i) => i,
                    Err(e) => return Err(mobile_error_response(app, session_gen, e).await),
                },
            };
            let (has_filter, user_ids, group_ids) = parse_last_seen_reaction_filter(&body)?;

            let id_map = app.zalo.mobile.id_map();
            let mut user_map: BTreeMap<String, String> = BTreeMap::new();
            let mut group_map: BTreeMap<String, String> = BTreeMap::new();
            if !has_filter {
                for (raw_k, mid) in ingress.reactions.last_seen_snapshot("user") {
                    let canon = id_map.canonical_id(IdKind::User, &raw_k);
                    insert_max_last_seen(&mut user_map, canon, mid);
                }
                for (raw_k, mid) in ingress.reactions.last_seen_snapshot("group") {
                    let canon = id_map.canonical_id(IdKind::Group, &raw_k);
                    insert_max_last_seen(&mut group_map, canon, mid);
                }
            } else {
                for uid in user_ids {
                    let aliases = id_map.alias_ids(IdKind::User, &uid);
                    if let Some(mid) = ingress.reactions.last_seen_for_aliases("user", &aliases) {
                        let canon = id_map.canonical_id(IdKind::User, &uid);
                        insert_max_last_seen(&mut user_map, canon, mid);
                    }
                }
                for gid in group_ids {
                    let aliases = id_map.alias_ids(IdKind::Group, &gid);
                    if let Some(mid) = ingress.reactions.last_seen_for_aliases("group", &aliases) {
                        let canon = id_map.canonical_id(IdKind::Group, &gid);
                        insert_max_last_seen(&mut group_map, canon, mid);
                    }
                }
            }

            let mut oneone_obj = Map::new();
            let mut group_obj = Map::new();
            let mut items = Vec::with_capacity(user_map.len() + group_map.len());
            for (k, v) in user_map {
                items.push(json!({
                    "thread_type": "user",
                    "id": &k,
                    "msg_id": &v,
                }));
                oneone_obj.insert(k, Value::String(v));
            }
            for (k, v) in group_map {
                items.push(json!({
                    "thread_type": "group",
                    "id": &k,
                    "msg_id": &v,
                }));
                group_obj.insert(k, Value::String(v));
            }
            let oneone_val = Value::Object(oneone_obj);
            let group_val = Value::Object(group_obj);
            Ok(json!({
                "oneone": oneone_val.clone(),
                "group": group_val.clone(),
                "users": oneone_val,
                "groups": group_val,
                "items": items,
            }))
        }
        "preload_conversations" => {
            let hosts = resolve_hosts(app, session_gen, resolve_mfetch_hosts(&session)).await?;
            let device = app.zalo.mobile.login_snapshot().device;
            let load_type = parse_i64_default(&body, &["loadType", "load_type"], 0)?;
            let groups = parse_optional_json_array_or_list(
                &body,
                &["group", "groups", "groupIds", "group_ids"],
            )?;
            let singles = parse_optional_json_array_or_list(
                &body,
                &["single", "singles", "userIds", "user_ids"],
            )?;
            let preload_data = json!({
                "loadType": load_type,
                "group": groups,
                "single": singles,
            });
            let inner = json!({ "data": preload_data.to_string() });
            http_post(
                app,
                session_gen,
                &session,
                device.as_ref(),
                &hosts,
                "/api/preload",
                &inner,
            )
            .await
        }
        "get_translate_setting" => {
            let version = parse_i64_default(&body, &["version"], 0)?;
            let params = build_get_translate_setting_params(version)
                .map_err(|e| bad(&e.to_string()))?;
            socket_checked(
                app,
                session_gen,
                CMD_TRANSLATE_SETTING_GET,
                SUBCMD_TRANSLATE_SETTING_GET,
                params,
            )
            .await
        }
        "get_emoji_status_config" => {
            let vi_i64 = parse_i64_default(&body, &["vi"], 0)?;
            let vi = u8::try_from(vi_i64).map_err(|_| bad("vi khong hop le"))?;
            socket_checked(
                app,
                session_gen,
                CMD_EMOJI_STATUS_CONFIG,
                SUBCMD_EMOJI_STATUS_CONFIG,
                build_get_emoji_status_config_params(vi),
            )
            .await
        }
        "get_friends_emoji_status" => {
            let version = parse_i64_default(&body, &["version"], 0)?;
            let max_id = parse_i64_default(
                &body,
                &["max_id", "maxEmojiStatusId", "max_emoji_status_id"],
                0,
            )?;
            let page_i64 = parse_i64_default(&body, &["page"], 1)?;
            let page = u8::try_from(page_i64).map_err(|_| bad("page khong hop le"))?;
            let from_uid_i64 = parse_i64_default(&body, &["from_uid", "fromUid"], 0)?;
            let from_uid = i32::try_from(from_uid_i64)
                .map_err(|_| bad("from_uid vuot qua gioi han"))?;
            socket_checked(
                app,
                session_gen,
                CMD_FRIENDS_EMOJI_STATUS,
                SUBCMD_FRIENDS_EMOJI_STATUS,
                build_get_friends_emoji_status_params(version, max_id, page, from_uid),
            )
            .await
        }
        "add_unread_mark" | "remove_unread_mark" => {
            let is_add = action == "add_unread_mark";
            let ts = parse_optional_i64(&body, &["ts"])?
                .unwrap_or_else(|| (crate::auth::now() * 1000.0) as i64);
            let (convs_group, convs_user) = parse_unread_targets(&body, ts)?;
            let params = build_unread_mark_params(is_add, &convs_group, &convs_user)
                .map_err(|e| bad(&e.to_string()))?;
            socket_checked(
                app,
                session_gen,
                CMD_UNREAD_MARK_UPDATE,
                SUBCMD_UNREAD_MARK_UPDATE,
                params,
            )
            .await
        }
        "delete_chat" => execute_delete_chat(app, session_gen, &session, &body).await,
        "reset_hidden_convers_pin" => {
            require_confirm(&body)?;
            socket_checked(
                app,
                session_gen,
                CMD_HIDDEN_PIN_RESET,
                SUBCMD_HIDDEN_PIN_RESET,
                build_reset_hidden_convers_pin_params(),
            )
            .await
        }
        "set_hidden_conversations" => {
            let kind = parse_thread_kind_or_is_group(&body)?;
            let is_group = kind == "group";
            let tids = parse_ids_i32(
                &body,
                &["thread_id", "threadId", "thread_ids", "threadIds"],
            )?;
            let hidden = parse_bool_default(&body, "hidden", true)?;
            let pin = parse_optional_str(&body, &["pin"])?.unwrap_or_default();
            let mut results = Vec::with_capacity(tids.len());
            for &tid in &tids {
                let res = if hidden {
                    let params = build_hide_conversation_params(tid, is_group, &pin)
                        .map_err(|e| bad(&e.to_string()))?;
                    socket_checked(
                        app,
                        session_gen,
                        CMD_HIDDEN_CONVERS_ADD_OR_PIN,
                        SUBCMD_HIDDEN_CONVERS_ADD_OR_PIN,
                        params,
                    )
                    .await?
                } else {
                    socket_checked(
                        app,
                        session_gen,
                        CMD_HIDDEN_CONVERS_REMOVE,
                        SUBCMD_HIDDEN_CONVERS_REMOVE,
                        build_unhide_conversation_params(tid, is_group),
                    )
                    .await?
                };
                results.push(res);
            }
            let tid_strings: Vec<String> = tids.iter().map(i32::to_string).collect();
            Ok(json!({
                "hidden": hidden,
                "type": kind,
                "thread_ids": tid_strings,
                "results": results,
            }))
        }
        "update_hidden_convers_pin" => {
            require_confirm(&body)?;
            let pin = parse_required_str(&body, &["pin"])?;
            let params = build_update_hidden_convers_pin_params(&pin)
                .map_err(|e| bad(&e.to_string()))?;
            socket_checked(
                app,
                session_gen,
                CMD_HIDDEN_CONVERS_ADD_OR_PIN,
                SUBCMD_HIDDEN_CONVERS_ADD_OR_PIN,
                params,
            )
            .await
        }
        "set_pinned_conversation" => {
            let pinned = parse_required_bool(&body, &["pinned"])?;
            let kind = parse_thread_kind_or_is_group(&body)?;
            let is_group = kind == "group";
            let tid = parse_positive_i64(&body, &["thread_id", "threadId"])?;
            socket_checked(
                app,
                session_gen,
                CMD_PIN_CONVERSATION_SET,
                SUBCMD_PIN_CONVERSATION_SET,
                build_set_pinned_conversation_params(pinned, is_group, tid),
            )
            .await
        }
        "set_pinned_conversations" => {
            let pinned = parse_required_bool(&body, &["pinned"])?;
            let kind = parse_thread_kind_or_is_group(&body)?;
            let is_group = kind == "group";
            let tids = parse_ids_i64(
                &body,
                &["thread_id", "threadId", "thread_ids", "threadIds"],
            )?;
            let mut results = Vec::with_capacity(tids.len());
            for &tid in &tids {
                let res = socket_checked(
                    app,
                    session_gen,
                    CMD_PIN_CONVERSATION_SET,
                    SUBCMD_PIN_CONVERSATION_SET,
                    build_set_pinned_conversation_params(pinned, is_group, tid),
                )
                .await?;
                results.push(res);
            }
            let tid_strings: Vec<String> = tids.iter().map(i64::to_string).collect();
            Ok(json!({
                "pinned": pinned,
                "type": kind,
                "thread_ids": tid_strings,
                "results": results,
            }))
        }
        "update_auto_delete_chat" => {
            let kind = parse_thread_kind_or_is_group(&body)?;
            let is_group = kind == "group";
            let tid = parse_positive_i32(&body, &["thread_id", "threadId"])?;
            let ttl_ms = validate_auto_delete_ttl_ms(&body)?;
            let resp = socket_checked(
                app,
                session_gen,
                CMD_AUTO_DELETE_UPDATE,
                SUBCMD_AUTO_DELETE_UPDATE,
                build_update_auto_delete_chat_params(is_group, tid, ttl_ms as i64),
            )
            .await?;
            if let Ok(ingress) = app
                .zalo
                .mobile
                .configure_chat(&app.zalo.dir, app.zalo.hooks.clone())
            {
                let wire_tid_str = tid.to_string();
                let canonical_tid = app.zalo.mobile.id_map().canonical_id(
                    if is_group {
                        IdKind::Group
                    } else {
                        IdKind::User
                    },
                    &wire_tid_str,
                );
                let prev_ttl = ingress
                    .store
                    .get_conversation_ttl(kind, &canonical_tid)
                    .ok()
                    .flatten()
                    .unwrap_or(0);
                let ts_ms = resp
                    .get("ts")
                    .or_else(|| resp.get("data").and_then(|d| d.get("ts")))
                    .and_then(|v| {
                        v.as_i64()
                            .or_else(|| v.as_str().and_then(|s| s.trim().parse::<i64>().ok()))
                    })
                    .filter(|n| *n > 0)
                    .unwrap_or_else(|| (crate::auth::now() * 1000.0) as i64);
                let msg_info_owned = resp
                    .get("msgInfo")
                    .or_else(|| resp.get("data").and_then(|d| d.get("msgInfo")))
                    .and_then(|v| {
                        v.as_object().cloned().or_else(|| {
                            v.as_str().and_then(|s| {
                                serde_json::from_str::<Value>(s)
                                    .ok()
                                    .and_then(|parsed| parsed.as_object().cloned())
                            })
                        })
                    });
                let mut handled_via_ingress = false;
                if let Some(msg_info) = msg_info_owned {
                    let ttl_section = if prev_ttl == 0 && ttl_ms > 0 {
                        1_i64
                    } else if prev_ttl > 0 && ttl_ms == 0 {
                        2_i64
                    } else {
                        0_i64
                    };
                    let mut content = json!({
                        "action": "msginfo.actionlist",
                        "params": Value::Object(msg_info),
                        "ttl_section": ttl_section,
                        "ttl": ttl_ms,
                    });
                    let id_map = app.zalo.mobile.id_map();
                    crate::mobile::id_map::canonicalize_system_event_uids(
                        &mut content,
                        id_map.as_ref(),
                        session.uid,
                        ingress.own_uid(),
                    );
                    let msg = json!({
                        "msgId": format!("ttl_{ts_ms}"),
                        "uidFrom": ingress.own_uid(),
                        "idTo": &canonical_tid,
                        "ts": ts_ms + 2,
                        "msgType": "webchat",
                        "layoutType": 1,
                        "content": content,
                    });
                    let data = if is_group {
                        json!({ "groupMsgs": [msg] })
                    } else {
                        json!({ "msgs": [msg] })
                    };
                    if let Ok(stats) = ingress.handle_from_with_stats(data, "mobile").await
                        && stats.messages > 0
                    {
                        handled_via_ingress = true;
                    }
                }
                if !handled_via_ingress {
                    if ingress
                        .store
                        .set_conversation_ttl(
                            kind,
                            &canonical_tid,
                            ttl_ms as i64,
                            ts_ms as f64 / 1000.0,
                        )
                        .unwrap_or(false)
                    {
                        app.zalo.events.publish_for(
                            ingress.own_uid(),
                            json!({
                                "type": "auto_delete_ttl",
                                "thread_type": kind,
                                "thread_id": &canonical_tid,
                                "ttl": ttl_ms,
                                "at": crate::auth::now(),
                            }),
                        );
                    }
                    let own_uid = ingress.own_uid().to_owned();
                    let state = if ttl_ms == 0 { "off" } else { "on" };
                    crate::auto_delete::record_auto_delete_notice(
                        &ingress,
                        &own_uid,
                        kind,
                        &canonical_tid,
                        ttl_ms,
                        state,
                        "zalo",
                        None,
                    )
                    .await;
                }
            }
            Ok(resp)
        }
        "update_block_sharing_conversation" => {
            let kind = parse_thread_kind_or_is_group(&body)?;
            let is_group = kind == "group";
            let tid = parse_positive_i32(&body, &["thread_id", "threadId"])?;
            let enabled =
                parse_required_bool(&body, &["is_block", "enabled", "isEnabled", "is_enabled"])?;
            socket_checked(
                app,
                session_gen,
                CMD_BLOCK_SHARING_UPDATE,
                SUBCMD_BLOCK_SHARING_UPDATE,
                build_update_block_sharing_conversation_params(is_group, tid, enabled),
            )
            .await
        }
        "update_recent_search" => execute_update_recent_search(app, session_gen, &session, &body).await,
        "update_label" => {
            let (tid, is_group, adds, removes) = parse_update_label_args(&body)?;
            let params = build_update_label_params(tid, is_group, &adds, &removes)
                .map_err(|e| bad(&e.to_string()))?;
            socket_checked(
                app,
                session_gen,
                CMD_LABEL_UPDATE,
                SUBCMD_LABEL_UPDATE,
                params,
            )
            .await
        }
        "add_conversation_label" => {
            let text = parse_required_str(&body, &["text", "name"])?;
            let color = parse_i64_default(&body, &["color"], 0)?;
            let emoji = parse_optional_str(&body, &["emoji"])?.unwrap_or_default();
            let offset = parse_i64_default(&body, &["offset"], 0)?;
            let params = build_add_conversation_label_params(&text, color, &emoji, offset)
                .map_err(|e| bad(&e.to_string()))?;
            socket_checked(app, session_gen, CMD_LABEL_ADD, SUBCMD_LABEL_ADD, params).await
        }
        "delete_conversation_label" => {
            let ids = parse_ids_i32(&body, &["label_ids", "labelIds", "ids", "id"])?;
            let params = build_delete_conversation_label_params(&ids)
                .map_err(|e| bad(&e.to_string()))?;
            socket_checked(
                app,
                session_gen,
                CMD_LABEL_DELETE,
                SUBCMD_LABEL_DELETE,
                params,
            )
            .await
        }
        "reorder_conversation_labels" => {
            let items = parse_required_array(&body, &["labels", "items"])?;
            if items.is_empty() {
                return Err(bad("thieu labels"));
            }
            if items.len() > 200 {
                return Err(bad("qua_nhieu_id"));
            }
            let mut results = Vec::with_capacity(items.len());
            for (idx, item) in items.iter().enumerate() {
                let obj = item
                    .as_object()
                    .ok_or_else(|| bad("moi phan tu labels phai la object"))?;
                let tag_id = parse_positive_i32(item, &["id", "label_id", "labelId", "tag_id"])?;
                let offset = parse_i64_default(item, &["offset"], idx as i64)?;
                let mut payload = obj.clone();
                payload.insert("id".to_owned(), json!(tag_id));
                payload.insert("offset".to_owned(), json!(offset));
                let label_json = Value::Object(payload).to_string();
                let params = build_update_conversation_label_item_params(tag_id, &label_json)
                    .map_err(|e| bad(&e.to_string()))?;
                let res = socket_checked(
                    app,
                    session_gen,
                    CMD_LABEL_ITEM_UPDATE,
                    SUBCMD_LABEL_ITEM_UPDATE,
                    params,
                )
                .await?;
                results.push(res);
            }
            Ok(json!({ "updated": results.len(), "results": results }))
        }
        "update_conversation_label_item" => {
            let tag_id = parse_positive_i32(&body, &["id", "label_id", "labelId", "tag_id"])?;
            let mut label_obj = parse_optional_json_object(&body, &["labelInfo", "label_info"])?
                .unwrap_or_default();
            if let Some(t) = parse_optional_str(&body, &["text", "name"])? {
                label_obj.insert("text".to_owned(), json!(t));
            }
            if let Some(c) = parse_optional_i64(&body, &["color"])? {
                label_obj.insert("color".to_owned(), json!(c));
            }
            if let Some(em) = parse_optional_str(&body, &["emoji"])? {
                label_obj.insert("emoji".to_owned(), json!(em));
            }
            if let Some(off) = parse_optional_i64(&body, &["offset"])? {
                label_obj.insert("offset".to_owned(), json!(off));
            }
            if label_obj.is_empty() {
                return Err(bad("thieu thong tin cap nhat nhan"));
            }
            label_obj.entry("id".to_owned()).or_insert_with(|| json!(tag_id));
            let label_json = Value::Object(label_obj).to_string();
            let params = build_update_conversation_label_item_params(tag_id, &label_json)
                .map_err(|e| bad(&e.to_string()))?;
            socket_checked(
                app,
                session_gen,
                CMD_LABEL_ITEM_UPDATE,
                SUBCMD_LABEL_ITEM_UPDATE,
                params,
            )
            .await
        }
        "mark_sub_tab_seen" => {
            let items = parse_required_array(&body, &["seens", "items"])?;
            let params = build_mark_sub_tab_seen_params(&items)
                .map_err(|e| bad(&e.to_string()))?;
            socket_checked(
                app,
                session_gen,
                CMD_SUB_TAB_SEEN,
                SUBCMD_SUB_TAB_SEEN,
                params,
            )
            .await
        }
        "update_translate_setting" => {
            let tid = parse_positive_i32(&body, &["thread_id", "threadId"])?;
            let kind = parse_thread_kind_or_is_group(&body)?;
            let is_group = kind == "group";
            let (incoming, send, src, des) = parse_translate_setting_fields(&body)?;
            let params =
                build_update_translate_setting_params(tid, is_group, incoming, send, &src, &des)
                    .map_err(|e| bad(&e.to_string()))?;
            socket_checked(
                app,
                session_gen,
                CMD_TRANSLATE_SETTING_UPDATE,
                SUBCMD_TRANSLATE_SETTING_UPDATE,
                params,
            )
            .await
        }
        "translate_message_auto" => {
            let tid = parse_positive_i32(&body, &["thread_id", "threadId"])?;
            let kind = parse_thread_kind_or_is_group(&body)?;
            let thread_type = if kind == "group" { 1_u8 } else { 0_u8 };
            let req_id = parse_req_id(&body);
            let src = parse_required_str(&body, &["src", "srcLang", "src_lang"])?;
            let des = parse_required_str(&body, &["des", "desLang", "des_lang"])?;
            let raw_msgs = parse_required_array(&body, &["msgs"])?;
            if raw_msgs.is_empty() {
                return Err(bad("thieu msgs"));
            }
            let mut msgs = Vec::with_capacity(raw_msgs.len());
            for item in &raw_msgs {
                msgs.push(parse_translate_msg_item(item)?);
            }
            let params =
                build_translate_message_params(req_id, thread_type, tid, &src, &des, &msgs)
                    .map_err(|e| bad(&e.to_string()))?;
            socket_checked(
                app,
                session_gen,
                CMD_TRANSLATE_MESSAGE,
                SUBCMD_TRANSLATE_MESSAGE,
                params,
            )
            .await
        }
        "translate_message" => execute_translate_message(app, session_gen, &session, &body).await,
        "clear_unread_friend_requests" => {
            let uids = parse_optional_ids_i32(
                &body,
                &["uids", "uids_seen", "uidsSeen", "user_ids", "userIds"],
            )?;
            let params = build_clear_unread_friend_requests_params(&uids)
                .map_err(|e| bad(&e.to_string()))?;
            socket_checked(
                app,
                session_gen,
                CMD_CLEAR_UNREAD_FRIEND_REQ,
                SUBCMD_CLEAR_UNREAD_FRIEND_REQ,
                params,
            )
            .await
        }
        "get_archived_chat_list" => {
            execute_get_archived_chat_list(app, session_gen, &body).await
        }
        "update_archived_chat_list" => {
            execute_update_archived_chat_list(app, session_gen, &body).await
        }
        "update_pin_conversations" => {
            execute_update_pin_conversations(app, session_gen, &body).await
        }
        "translate_message_suggest" => {
            execute_translate_message_suggest(app, session_gen, &session, &body).await
        }
        "ack_cloud_onboarding" => execute_ack_cloud_onboarding(app, session_gen, &session, &body).await,
        "set_mute" => {
            let kind = parse_thread_kind_or_is_group(&body)?;
            let is_group = kind == "group";
            let tid = parse_positive_i32(&body, &["thread_id", "threadId", "toid"])?;
            let unmute = parse_bool_default(&body, "unmute", false)?;
            let action_opt = parse_optional_i64(&body, &["action"])?;
            let duration_i64 = parse_i64_default(&body, &["duration"], -1)?;
            if unmute || action_opt == Some(3) || duration_i64 == 0 {
                let params = build_remove_mute_params(is_group, tid, r#"{"srcId":0}"#)
                    .map_err(|e| bad(&e.to_string()))?;
                socket_checked(
                    app,
                    session_gen,
                    CMD_MUTE_REMOVE,
                    SUBCMD_MUTE_REMOVE,
                    params,
                )
                .await
            } else {
                let start_i64 = parse_optional_i64(&body, &["startTime", "start_time"])?
                    .unwrap_or_else(|| crate::auth::now() as i64);
                let start_secs =
                    i32::try_from(start_i64).map_err(|_| bad("startTime vuot qua gioi han"))?;
                let dur_secs = if duration_i64 < 0 {
                    -1_i32
                } else {
                    i32::try_from(duration_i64).map_err(|_| bad("duration vuot qua gioi han"))?
                };
                let exc_i64 =
                    parse_i64_default(&body, &["mute_exceptions", "muteExceptions"], 0)?;
                let mute_exc =
                    u8::try_from(exc_i64).map_err(|_| bad("mute_exceptions khong hop le"))?;
                let params = build_set_mute_params(
                    is_group,
                    tid,
                    start_secs,
                    dur_secs,
                    r#"{"srcId":0}"#,
                    0_u8,
                    mute_exc,
                )
                .map_err(|e| bad(&e.to_string()))?;
                socket_checked(app, session_gen, CMD_MUTE_SET, SUBCMD_MUTE_SET, params).await
            }
        }
        _ => Err(super::super::error(
            axum::http::StatusCode::NOT_IMPLEMENTED,
            "chua_ho_tro_dien_thoai",
        )),
    }
}

// ---------------------------------------------------------------------------
// Complex action executors
// ---------------------------------------------------------------------------

async fn execute_delete_chat(
    app: &App,
    session_gen: u64,
    session: &MobileSession,
    body: &Value,
) -> Result<Value, Response> {
    let kind = parse_thread_kind_or_is_group(body)?;
    let is_group = kind == "group";
    let tid = parse_positive_i64(body, &["thread_id", "threadId"])?;

    let last_msg_val: Option<Value> = match body.get("last_msg").or_else(|| body.get("lastMsg")) {
        None | Some(Value::Null) => None,
        Some(Value::Object(_)) => body.get("last_msg").or_else(|| body.get("lastMsg")).cloned(),
        Some(Value::String(s)) if !s.trim().is_empty() => {
            Some(serde_json::from_str::<Value>(s.trim()).map_err(|_| bad("last_msg khong hop le"))?)
        }
        Some(_) => return Err(bad("last_msg khong hop le")),
    };
    let lm_ref = last_msg_val.as_ref();

    let mut cli_str = parse_optional_str(body, &["cli_msg_id", "cliMsgId"])?
        .or_else(|| pick_str(lm_ref, &["cli_msg_id", "cliMsgId", "client_id"]));
    let mut gmi_str = parse_optional_str(
        body,
        &["global_msg_id", "globalMsgId", "msg_id", "msgId"],
    )?
    .or_else(|| pick_str(lm_ref, &["global_msg_id", "globalMsgId", "msg_id", "msgId", "id"]));
    let mut sender_str = parse_optional_str(body, &["sender_id", "senderId", "uidFrom"])?
        .or_else(|| pick_str(lm_ref, &["sender_id", "senderId", "uidFrom"]));
    let mut msg_type_str = parse_optional_str(body, &["msg_type", "msgType"])?
        .or_else(|| pick_str(lm_ref, &["msg_type", "msgType", "kind"]));

    let ingress_opt = app.zalo.local_ingress();
    let ingress_own_uid = ingress_opt.as_ref().map(|ing| ing.own_uid().to_owned());
    if (cli_str.is_none() || gmi_str.is_none())
        && let Some(ingress) = ingress_opt
    {
        let store = ingress.store.clone();
        let k = kind.to_owned();
        let id_kind = if is_group {
            IdKind::Group
        } else {
            IdKind::User
        };
        let t = tid.to_string();
        let mut aliases = app.zalo.mobile.id_map().alias_ids(id_kind, &t);
        if aliases.is_empty() {
            aliases.push(t);
        }
        if let Ok(Ok((msgs, _))) =
            tokio::task::spawn_blocking(move || store.history_many(&k, &aliases, 1, 0, None)).await
            && let Some(last) = msgs.into_iter().last()
        {
            let raw = last.get("raw");
            if cli_str.is_none() {
                cli_str = pick_str(Some(&last), &["client_id", "cli_msg_id", "cliMsgId"])
                    .or_else(|| pick_str(raw, &["cliMsgId", "cliMsgID"]));
            }
            if gmi_str.is_none() {
                gmi_str = pick_str(Some(&last), &["global_msg_id", "id"])
                    .or_else(|| pick_str(raw, &["globalMsgId", "msgId"]));
            }
            if sender_str.is_none() {
                sender_str = pick_str(Some(&last), &["sender_id"])
                    .or_else(|| pick_str(raw, &["uidFrom"]));
            }
            if msg_type_str.is_none() {
                msg_type_str = pick_str(raw, &["msgType"])
                    .or_else(|| pick_str(Some(&last), &["kind"]));
            }
        }
    }

    let now_ms = (crate::auth::now() * 1000.0) as i64;
    let cmi_val = cli_str
        .as_deref()
        .map(str_to_json_i64_or_str)
        .unwrap_or_else(|| json!(now_ms));
    let gmi_val = gmi_str
        .as_deref()
        .map(str_to_json_i64_or_str)
        .unwrap_or_else(|| json!(0));
    let sender_id = sender_str
        .as_deref()
        .and_then(|s| {
            let trimmed = s.trim();
            if is_pc_id(trimmed) {
                if ingress_own_uid.as_deref() == Some(trimmed) {
                    Some(session.uid)
                } else {
                    let wire = app.zalo.mobile.id_map().wire_mobile_id(IdKind::User, trimmed);
                    if is_pc_id(&wire) {
                        None
                    } else {
                        wire.trim().parse::<i64>().ok()
                    }
                }
            } else {
                trimmed.parse::<i64>().ok()
            }
        })
        .filter(|&n| n > 0)
        .unwrap_or(session.uid);
    let wire_mt = match msg_type_str.as_deref() {
        Some(mt) if !mt.trim().is_empty() => {
            if let Ok(n) = mt.trim().parse::<i32>() {
                n
            } else {
                wire_server_msg_type(mt.trim())
            }
        }
        _ => 1,
    };

    let cmd = if is_group {
        CMD_DELETE_CHAT_GROUP
    } else {
        CMD_DELETE_CHAT_1TO1
    };
    let payload = build_delete_chat_body(is_group, tid, sender_id, &cmi_val, &gmi_val, wire_mt);
    socket_checked(app, session_gen, cmd, SUBCMD_DELETE_CHAT, payload).await
}

async fn execute_update_recent_search(
    app: &App,
    session_gen: u64,
    session: &MobileSession,
    body: &Value,
) -> Result<Value, Response> {
    let clear = parse_bool_default(body, "clear", false)?;
    let explicit_version = parse_optional_i64(body, &["version"])?;
    let items_opt = if body
        .get("items")
        .or_else(|| body.get("listRecent"))
        .or_else(|| body.get("list_recent"))
        .is_some_and(|v| !v.is_null())
    {
        Some(parse_required_array(
            body,
            &["items", "listRecent", "list_recent"],
        )?)
    } else {
        None
    };
    let keywords_opt = if body
        .get("listKeyword")
        .or_else(|| body.get("list_keyword"))
        .is_some_and(|v| !v.is_null())
    {
        let arr = parse_required_array(body, &["listKeyword", "list_keyword"])?;
        let mut kws = Vec::with_capacity(arr.len());
        for v in arr {
            match v {
                Value::String(s) => kws.push(s),
                Value::Number(n) => kws.push(n.to_string()),
                _ => return Err(bad("list_keyword phai la mang chuoi")),
            }
        }
        Some(kws)
    } else {
        None
    };

    if !clear && items_opt.is_none() && keywords_opt.is_none() && explicit_version.is_none() {
        return Err(bad("thieu items hoac list_recent"));
    }

    let uid = app
        .zalo
        .active_uid()
        .unwrap_or_else(|| session.uid.to_string());
    let path = recent_search_path(&app.config.data_dir, &uid);
    match tokio::task::spawn_blocking(move || {
        update_recent_search_file(&path, items_opt, keywords_opt, explicit_version, clear)
    })
    .await
    {
        Ok(Ok(val)) => Ok(val),
        Ok(Err(e)) => Err(mobile_error_response(app, session_gen, e).await),
        Err(e) => Err(mobile_error_response(
            app,
            session_gen,
            MobileError::Storage(format!("Tac vu luu lich su tim kiem that bai: {e}")),
        )
        .await),
    }
}

async fn execute_translate_message(
    app: &App,
    session_gen: u64,
    session: &MobileSession,
    body: &Value,
) -> Result<Value, Response> {
    if let Some(api_key) = parse_optional_str(body, &["api_key", "apiKey"])? {
        let hosts =
            resolve_hosts(app, session_gen, resolve_google_translation_hosts(session)).await?;
        let text = parse_required_str(body, &["text", "q"])?;
        let des = parse_required_str(body, &["des", "desLang", "des_lang", "target"])?;
        let src = parse_optional_str(body, &["src", "srcLang", "src_lang", "source"])?;
        let client = match app.zalo.mobile.http_client() {
            Ok(c) => c,
            Err(e) => return Err(mobile_error_response(app, session_gen, e).await),
        };
        return match http_post_google_translate_hosts(
            &client,
            &hosts,
            &api_key,
            &text,
            src.as_deref(),
            &des,
        )
        .await
        {
            Ok(v) => Ok(v),
            Err(e) => Err(mobile_error_response(app, session_gen, e).await),
        };
    }

    let tid = parse_positive_i32(body, &["thread_id", "threadId"])?;
    let kind = parse_thread_kind_or_is_group(body)?;
    let thread_type = if kind == "group" { 1_u8 } else { 0_u8 };
    let req_id = parse_req_id(body);
    let src = parse_required_str(body, &["src", "srcLang", "src_lang"])?;
    let des = parse_required_str(body, &["des", "desLang", "des_lang"])?;
    let item = parse_translate_msg_item(body)?;
    let params = build_translate_message_params(req_id, thread_type, tid, &src, &des, &[item])
        .map_err(|e| bad(&e.to_string()))?;
    socket_checked(
        app,
        session_gen,
        CMD_TRANSLATE_MESSAGE,
        SUBCMD_TRANSLATE_MESSAGE,
        params,
    )
    .await
}

async fn execute_ack_cloud_onboarding(
    app: &App,
    session_gen: u64,
    session: &MobileSession,
    body: &Value,
) -> Result<Value, Response> {
    let hosts = resolve_hosts(app, session_gen, resolve_zalo_cloud_hosts(session)).await?;
    let provided_key = parse_optional_str(body, &["viewer_key", "viewerKey"])?.or_else(|| {
        ["viewerKeyInfo", "viewer_key_info"]
            .iter()
            .find_map(|k| body.get(*k).and_then(extract_viewer_key))
    });

    let viewer_key = match provided_key {
        Some(k) => k,
        None => {
            let auth_resp = http_get(
                app,
                session_gen,
                session,
                &hosts,
                "/cloudmedia/keys/v1/authenticate",
                &BTreeMap::new(),
            )
            .await?;
            match extract_viewer_key(&auth_resp) {
                Some(k) => k,
                None => {
                    return Err(mobile_error_response(
                        app,
                        session_gen,
                        MobileError::Transport("thieu_viewer_key".into()),
                    )
                    .await);
                }
            }
        }
    };

    let ack_type = parse_optional_str(body, &["type"])?
        .or_else(|| {
            body.get("payload")
                .and_then(|p| p.get("type"))
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
        })
        .unwrap_or_else(|| "onboarding".to_owned());

    let mut params = BTreeMap::new();
    params.insert("type".to_owned(), ack_type);
    http_get_with_headers(
        app,
        session_gen,
        session,
        &hosts,
        "/cloudmedia/onboarding/ack/v1",
        &params,
        &[("cloud-viewer-key", viewer_key.as_str())],
    )
    .await
}

async fn resolve_read_later_label_id(
    app: &App,
    session_gen: u64,
    body: &Value,
) -> Result<i32, Response> {
    if let Some(raw_id) = parse_optional_i64(body, &["label_id", "labelId"])? {
        let label_id =
            i32::try_from(raw_id).map_err(|_| bad("label_id vuot qua gioi han"))?;
        if label_id <= 0 {
            return Err(bad("label_id phai la so nguyen duong"));
        }
        return Ok(label_id);
    }
    let params = build_get_inbox_labels_params().map_err(|e| bad(&e.to_string()))?;
    let resp = socket_checked(
        app,
        session_gen,
        CMD_INBOX_LABELS_GET,
        SUBCMD_INBOX_LABELS_GET,
        params,
    )
    .await?;
    let root = resp.get("data").filter(|v| v.is_object()).unwrap_or(&resp);
    let id = root
        .get("labels")
        .and_then(Value::as_array)
        .and_then(|arr| arr.first())
        .and_then(|item| item.get("id"))
        .and_then(|v| {
            v.as_i64()
                .or_else(|| v.as_str()?.trim().parse::<i64>().ok())
        })
        .and_then(|n| i32::try_from(n).ok())
        .filter(|&id| id > 0)
        .unwrap_or(1);
    Ok(id)
}

async fn execute_get_archived_chat_list(
    app: &App,
    session_gen: u64,
    body: &Value,
) -> Result<Value, Response> {
    let label_id = resolve_read_later_label_id(app, session_gen, body).await?;
    let mut cursor = String::new();
    let mut req_version = parse_i64_default(body, &["version"], 0)?;
    let mut last_ver = req_version;
    let mut convs: Vec<Value> = Vec::new();
    for _ in 0..20 {
        let params = build_get_archived_chat_list_params(label_id, &cursor, req_version)
            .map_err(|e| bad(&e.to_string()))?;
        let resp = socket_checked(
            app,
            session_gen,
            CMD_LABEL_CONVERSATIONS_GET,
            SUBCMD_LABEL_CONVERSATIONS_GET,
            params,
        )
        .await?;
        let data = resp.get("data").filter(|v| v.is_object()).unwrap_or(&resp);
        if let Some(arr) = data
            .get("conversations")
            .or_else(|| data.get("items"))
            .and_then(Value::as_array)
        {
            convs.extend(arr.iter().cloned());
        }
        if let Some(v) = data
            .get("version")
            .and_then(|v| v.as_i64().or_else(|| v.as_str()?.trim().parse::<i64>().ok()))
        {
            last_ver = v;
        }
        let next_cursor = data
            .get("cursor")
            .and_then(Value::as_str)
            .map(str::trim)
            .unwrap_or("");
        if next_cursor.is_empty() || next_cursor == cursor {
            break;
        }
        cursor = next_cursor.to_owned();
        req_version = 0;
    }
    Ok(json!({
        "items": &convs,
        "conversations": convs,
        "labelId": label_id,
        "version": last_ver,
    }))
}

async fn execute_update_archived_chat_list(
    app: &App,
    session_gen: u64,
    body: &Value,
) -> Result<Value, Response> {
    let is_archived = if ["is_archived", "isArchived"]
        .iter()
        .any(|&k| body.get(k).is_some_and(|v| !v.is_null() && *v != ""))
    {
        parse_required_bool(body, &["is_archived", "isArchived"])?
    } else if ["actionType", "action_type"]
        .iter()
        .any(|&k| body.get(k).is_some_and(|v| !v.is_null() && *v != ""))
    {
        match parse_i64_default(body, &["actionType", "action_type"], 0)? {
            0 => true,
            1 => false,
            _ => return Err(bad("actionType phai la 0 hoac 1")),
        }
    } else {
        true
    };
    let targets = parse_conversation_targets(
        body,
        &[
            "ids",
            "conversations",
            "thread_ids",
            "threadIds",
            "thread_id",
            "threadId",
        ],
    )?;
    let mut convs_i32 = Vec::with_capacity(targets.len());
    for (is_group, id) in targets {
        let tid = i32::try_from(id).map_err(|_| bad("thread_id vuot qua gioi han"))?;
        convs_i32.push((is_group, tid));
    }
    let label_id = resolve_read_later_label_id(app, session_gen, body).await?;
    let params = build_update_archived_chat_list_params(label_id, &convs_i32)
        .map_err(|e| bad(&e.to_string()))?;
    let (cmd, sub_cmd) = if is_archived {
        (CMD_ARCHIVE_CONVERSATIONS, SUBCMD_ARCHIVE_CONVERSATIONS)
    } else {
        (CMD_UNARCHIVE_CONVERSATIONS, SUBCMD_UNARCHIVE_CONVERSATIONS)
    };
    socket_checked(app, session_gen, cmd, sub_cmd, params).await
}

async fn execute_update_pin_conversations(
    app: &App,
    session_gen: u64,
    body: &Value,
) -> Result<Value, Response> {
    let targets = parse_conversation_targets(
        body,
        &["conversations", "thread_ids", "threadIds", "thread_id", "threadId"],
    )?;
    let conv_strings: Vec<String> = targets
        .iter()
        .map(|&(is_g, id)| format!("{}{id}", if is_g { 'g' } else { 'u' }))
        .collect();
    let use_v1 = parse_bool_default(body, "use_v1", false)?
        || parse_bool_default(body, "useV1", false)?;
    let version = parse_optional_i64(body, &["version"])?;

    if !use_v1 && version.is_none() {
        let (pinned, action_type) = if body
            .get("pinned")
            .is_some_and(|v| !v.is_null() && *v != "")
        {
            let p = parse_required_bool(body, &["pinned"])?;
            (p, if p { 1_i64 } else { 2_i64 })
        } else if ["action_type", "actionType"]
            .iter()
            .any(|&k| body.get(k).is_some_and(|v| !v.is_null() && *v != ""))
        {
            match parse_i64_default(body, &["action_type", "actionType"], 1)? {
                1 => (true, 1_i64),
                2 => (false, 2_i64),
                _ => return Err(bad("action_type phai la 1 hoac 2")),
            }
        } else {
            (true, 1_i64)
        };
        let mut results = Vec::with_capacity(targets.len());
        for &(is_group, tid) in &targets {
            let res = socket_checked(
                app,
                session_gen,
                CMD_PIN_CONVERSATION_SET,
                SUBCMD_PIN_CONVERSATION_SET,
                build_set_pinned_conversation_params(pinned, is_group, tid),
            )
            .await?;
            results.push(res);
        }
        return Ok(json!({
            "pinned": pinned,
            "action_type": action_type,
            "conversations": conv_strings,
            "results": results,
        }));
    }

    let current_resp = socket_checked(
        app,
        session_gen,
        CMD_PIN_CONVERSATIONS_GET,
        SUBCMD_PIN_CONVERSATIONS_GET,
        build_get_pin_conversations_params(),
    )
    .await?;
    let current_list = extract_pinned_set(&current_resp);
    let desired_set: HashSet<(bool, i64)> = targets.iter().copied().collect();
    let current_set: HashSet<(bool, i64)> = current_list.iter().copied().collect();

    let mut results = Vec::new();
    let mut unpinned = Vec::new();
    let mut pinned_added = Vec::new();

    for (is_group, tid) in current_list {
        if !desired_set.contains(&(is_group, tid)) {
            let res = socket_checked(
                app,
                session_gen,
                CMD_PIN_CONVERSATION_SET,
                SUBCMD_PIN_CONVERSATION_SET,
                build_set_pinned_conversation_params(false, is_group, tid),
            )
            .await?;
            results.push(res);
            unpinned.push(format!("{}{tid}", if is_group { 'g' } else { 'u' }));
        }
    }
    for (is_group, tid) in targets {
        if !current_set.contains(&(is_group, tid)) {
            let res = socket_checked(
                app,
                session_gen,
                CMD_PIN_CONVERSATION_SET,
                SUBCMD_PIN_CONVERSATION_SET,
                build_set_pinned_conversation_params(true, is_group, tid),
            )
            .await?;
            results.push(res);
            pinned_added.push(format!("{}{tid}", if is_group { 'g' } else { 'u' }));
        }
    }

    Ok(json!({
        "pinned": true,
        "action_type": 1,
        "version": version.unwrap_or(0),
        "conversations": conv_strings,
        "unpinned": unpinned,
        "pinned_added": pinned_added,
        "results": results,
    }))
}

async fn execute_translate_message_suggest(
    app: &App,
    session_gen: u64,
    session: &MobileSession,
    body: &Value,
) -> Result<Value, Response> {
    let msg_obj = body.get("msg").filter(|v| v.is_object());
    let text = match parse_optional_str(body, &["text"])? {
        Some(t) => t,
        None => match msg_obj {
            Some(m) => parse_required_str(m, &["text"])?,
            None => return Err(bad("thieu text")),
        },
    };
    if text.chars().count() >= 3000 {
        return Err(bad("text qua dai (toi da 2999 ky tu)"));
    }
    let src = parse_required_str(body, &["src", "srcLang", "src_lang"])?;
    let des = parse_required_str(body, &["des", "desLang", "des_lang"])?;
    let tid = parse_positive_i32(body, &["thread_id", "threadId"])?;
    let send_to_me_id = if session.send_to_me_id > 0 {
        session.send_to_me_id
    } else {
        crate::mobile::constants::DEFAULT_SEND_TO_ME_ID
    };
    let mobile_thread_type = parse_suggest_thread_type(body, tid, send_to_me_id)?;

    let now_ms = (crate::auth::now() * 1000.0) as i64;
    let session_id = parse_i64_any(
        body,
        &["session_id", "sessionId", "reqId", "req_id"],
        now_ms,
    );
    let ts = parse_optional_i64(body, &["ts"])?.unwrap_or(now_ms);
    let meta_json = parse_suggest_meta_json(body, msg_obj)?;

    let params = build_translate_message_suggest_params(
        session_id,
        ts,
        mobile_thread_type,
        tid,
        &src,
        &des,
        &meta_json,
        &text,
    )
    .map_err(|e| bad(&e.to_string()))?;
    socket_checked(
        app,
        session_gen,
        CMD_TRANSLATE_MESSAGE_SUGGEST,
        SUBCMD_TRANSLATE_MESSAGE_SUGGEST,
        params,
    )
    .await
}

// ---------------------------------------------------------------------------
// Input parsing helpers
// ---------------------------------------------------------------------------

fn require_confirm(body: &Value) -> Result<(), Response> {
    let ok = matches!(body.get("confirm"), Some(Value::Bool(true)))
        || body["confirm"] == "true"
        || body["confirm"] == "1"
        || body["confirm"] == 1;
    if !ok {
        return Err(bad("can confirm: true"));
    }
    Ok(())
}

fn parse_required_bool(body: &Value, keys: &[&str]) -> Result<bool, Response> {
    let first_key = keys[0];
    let Some((key, val)) = keys.iter().find_map(|&k| {
        body.get(k)
            .filter(|v| !v.is_null() && *v != "")
            .map(|v| (k, v))
    }) else {
        return Err(bad(&format!("thieu {first_key}")));
    };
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

fn parse_thread_kind_or_is_group(body: &Value) -> Result<&'static str, Response> {
    if ["type", "thread_type", "threadType"]
        .iter()
        .any(|&k| body.get(k).is_some_and(|v| !v.is_null() && *v != ""))
    {
        return parse_thread_kind(body);
    }
    for key in ["isGroup", "is_group"] {
        if body.get(key).is_some_and(|v| !v.is_null() && *v != "") {
            return Ok(if parse_bool_default(body, key, false)? {
                "group"
            } else {
                "user"
            });
        }
    }
    Ok("user")
}

fn parse_optional_ids_i32(body: &Value, keys: &[&str]) -> Result<Vec<i32>, Response> {
    let Some((key, val)) = keys.iter().find_map(|&k| body.get(k).map(|v| (k, v))) else {
        return Ok(Vec::new());
    };
    match val {
        Value::Null => Ok(Vec::new()),
        Value::Array(arr) if arr.is_empty() => Ok(Vec::new()),
        Value::String(s) if s.trim().is_empty() => Ok(Vec::new()),
        _ => parse_ids_i32(body, &[key]),
    }
}

fn parse_optional_str_ids(body: &Value, keys: &[&str]) -> Result<Vec<String>, Response> {
    let Some((key, val)) = keys
        .iter()
        .find_map(|&k| body.get(k).filter(|v| !v.is_null()).map(|v| (k, v)))
    else {
        return Ok(Vec::new());
    };
    let out: Vec<String> = match val {
        Value::Array(items) if items.is_empty() => return Ok(Vec::new()),
        Value::String(s) if s.trim().is_empty() => return Ok(Vec::new()),
        Value::String(s) => s
            .split(',')
            .map(str::trim)
            .filter(|p| !p.is_empty())
            .map(str::to_owned)
            .collect(),
        Value::Number(n) if n.as_i64().is_some() || n.as_u64().is_some() => {
            vec![n.to_string()]
        }
        Value::Array(items) => {
            let mut out = Vec::with_capacity(items.len());
            for item in items {
                match item {
                    Value::String(s) => {
                        let t = s.trim();
                        if t.is_empty() {
                            return Err(bad(&format!("{key} khong hop le")));
                        }
                        out.push(t.to_owned());
                    }
                    Value::Number(n) if n.as_i64().is_some() || n.as_u64().is_some() => {
                        out.push(n.to_string());
                    }
                    _ => return Err(bad(&format!("{key} khong hop le"))),
                }
            }
            out
        }
        _ => return Err(bad(&format!("{key} khong hop le"))),
    };
    if out.len() > 200 {
        return Err(bad("qua_nhieu_id"));
    }
    Ok(out)
}

fn body_has_non_null_any(body: &Value, keys: &[&str]) -> bool {
    keys.iter()
        .any(|&k| body.get(k).is_some_and(|v| !v.is_null()))
}

fn parse_json_object_param(val: &Value, key: &str) -> Result<Value, Response> {
    match val {
        Value::Object(_) => Ok(val.clone()),
        Value::String(s) => {
            let trimmed = s.trim();
            if trimmed.is_empty() {
                return Err(bad(&format!("{key} khong hop le")));
            }
            let parsed = serde_json::from_str::<Value>(trimmed)
                .map_err(|_| bad(&format!("{key} khong hop le")))?;
            if parsed.is_object() {
                Ok(parsed)
            } else {
                Err(bad(&format!("{key} khong hop le")))
            }
        }
        _ => Err(bad(&format!("{key} khong hop le"))),
    }
}

fn parse_last_seen_reaction_filter(
    body: &Value,
) -> Result<(bool, Vec<String>, Vec<String>), Response> {
    const USER_KEYS: &[&str] = &["user_ids", "userIds", "oneone"];
    const GROUP_KEYS: &[&str] = &["group_ids", "groupIds", "group"];
    const FILTER_KEYS: &[&str] = &[
        "user_ids",
        "userIds",
        "oneone",
        "group_ids",
        "groupIds",
        "group",
    ];

    let mut user_ids = parse_optional_str_ids(body, USER_KEYS)?;
    let mut group_ids = parse_optional_str_ids(body, GROUP_KEYS)?;
    let mut has_filter = body_has_non_null_any(body, FILTER_KEYS);

    if let Some(params_val) = body.get("params").filter(|v| !v.is_null()) {
        let params_obj = parse_json_object_param(params_val, "params")?;
        if body_has_non_null_any(&params_obj, FILTER_KEYS) {
            has_filter = true;
            user_ids.extend(parse_optional_str_ids(&params_obj, USER_KEYS)?);
            group_ids.extend(parse_optional_str_ids(&params_obj, GROUP_KEYS)?);
        }
        if let Some(param_val) = params_obj.get("param").filter(|v| !v.is_null()) {
            let param_obj = parse_json_object_param(param_val, "param")?;
            has_filter = true;
            user_ids.extend(parse_optional_str_ids(&param_obj, USER_KEYS)?);
            group_ids.extend(parse_optional_str_ids(&param_obj, GROUP_KEYS)?);
        }
    }

    if let Some(param_val) = body.get("param").filter(|v| !v.is_null()) {
        let param_obj = parse_json_object_param(param_val, "param")?;
        has_filter = true;
        user_ids.extend(parse_optional_str_ids(&param_obj, USER_KEYS)?);
        group_ids.extend(parse_optional_str_ids(&param_obj, GROUP_KEYS)?);
    }

    if !has_filter && user_ids.is_empty() && group_ids.is_empty() {
        let thread_ids = parse_optional_str_ids(
            body,
            &["thread_id", "threadId", "thread_ids", "threadIds"],
        )?;
        if !thread_ids.is_empty() {
            has_filter = true;
            if parse_thread_kind_or_is_group(body)? == "group" {
                group_ids = thread_ids;
            } else {
                user_ids = thread_ids;
            }
        }
    }

    for uid in &mut user_ids {
        let cleaned = uid.trim();
        let cleaned = cleaned.strip_suffix("_0").unwrap_or(cleaned).trim().to_owned();
        *uid = cleaned;
    }
    for gid in &mut group_ids {
        let cleaned = gid.trim();
        let cleaned = cleaned.strip_prefix("group_").unwrap_or(cleaned).trim();
        let cleaned = cleaned.strip_suffix("_0").unwrap_or(cleaned).trim().to_owned();
        *gid = cleaned;
    }
    user_ids.retain(|u| !u.is_empty());
    group_ids.retain(|g| !g.is_empty());

    if user_ids.len() > 200 || group_ids.len() > 200 {
        return Err(bad("qua_nhieu_id"));
    }

    Ok((has_filter, user_ids, group_ids))
}

fn insert_max_last_seen(map: &mut BTreeMap<String, String>, key: String, msg_id: String) {
    match map.get_mut(&key) {
        None => {
            map.insert(key, msg_id);
        }
        Some(cur) => {
            if let (Ok(cur_num), Ok(new_num)) = (cur.parse::<u64>(), msg_id.parse::<u64>())
                && new_num > cur_num
            {
                *cur = msg_id;
            }
        }
    }
}

fn parse_u8_flag(body: &Value, key: &str, default: u8) -> Result<u8, Response> {
    let Some(val) = body.get(key).filter(|v| !v.is_null() && *v != "") else {
        return Ok(default);
    };
    match val {
        Value::Bool(b) => Ok(u8::from(*b)),
        Value::Number(n) => n
            .as_i64()
            .and_then(|v| u8::try_from(v).ok())
            .ok_or_else(|| bad(&format!("{key} khong hop le"))),
        Value::String(s) => match s.trim().to_ascii_lowercase().as_str() {
            "true" => Ok(1),
            "false" => Ok(0),
            t => t
                .parse::<u8>()
                .map_err(|_| bad(&format!("{key} khong hop le"))),
        },
        _ => Err(bad(&format!("{key} khong hop le"))),
    }
}

fn parse_optional_json_array_or_list(body: &Value, keys: &[&str]) -> Result<Vec<Value>, Response> {
    let Some((key, val)) = keys.iter().find_map(|&k| {
        body.get(k)
            .filter(|v| !v.is_null())
            .map(|v| (k, v))
    }) else {
        return Ok(Vec::new());
    };
    match val {
        Value::Array(arr) => Ok(arr.clone()),
        Value::String(s) => {
            let trimmed = s.trim();
            if trimmed.is_empty() {
                return Ok(Vec::new());
            }
            if trimmed.starts_with('[') {
                let parsed: Value = serde_json::from_str(trimmed)
                    .map_err(|_| bad(&format!("{key} phai la mang JSON")))?;
                return parsed
                    .as_array()
                    .cloned()
                    .ok_or_else(|| bad(&format!("{key} phai la mang JSON")));
            }
            Ok(trimmed
                .split(',')
                .map(str::trim)
                .filter(|p| !p.is_empty())
                .map(|p| json!(p))
                .collect())
        }
        Value::Number(n) => Ok(vec![Value::Number(n.clone())]),
        _ => Err(bad(&format!("{key} phai la mang"))),
    }
}

fn parse_required_array(body: &Value, keys: &[&str]) -> Result<Vec<Value>, Response> {
    let first_key = keys[0];
    let Some((key, val)) = keys.iter().find_map(|&k| {
        body.get(k)
            .filter(|v| !v.is_null())
            .map(|v| (k, v))
    }) else {
        return Err(bad(&format!("thieu {first_key}")));
    };
    match val {
        Value::Array(arr) => Ok(arr.clone()),
        Value::String(s) => {
            let trimmed = s.trim();
            if trimmed.is_empty() {
                return Err(bad(&format!("thieu {key}")));
            }
            let parsed: Value = serde_json::from_str(trimmed)
                .map_err(|_| bad(&format!("{key} phai la mang JSON")))?;
            parsed
                .as_array()
                .cloned()
                .ok_or_else(|| bad(&format!("{key} phai la mang JSON")))
        }
        _ => Err(bad(&format!("{key} phai la mang JSON"))),
    }
}

fn parse_optional_json_object(
    body: &Value,
    keys: &[&str],
) -> Result<Option<Map<String, Value>>, Response> {
    let Some((key, val)) = keys.iter().find_map(|&k| {
        body.get(k)
            .filter(|v| !v.is_null())
            .map(|v| (k, v))
    }) else {
        return Ok(None);
    };
    match val {
        Value::Object(map) => Ok(Some(map.clone())),
        Value::String(s) => {
            let trimmed = s.trim();
            if trimmed.is_empty() {
                return Ok(None);
            }
            let parsed: Value = serde_json::from_str(trimmed)
                .map_err(|_| bad(&format!("{key} phai la object JSON")))?;
            parsed
                .as_object()
                .cloned()
                .map(Some)
                .ok_or_else(|| bad(&format!("{key} phai la object JSON")))
        }
        _ => Err(bad(&format!("{key} phai la object JSON"))),
    }
}

fn parse_unread_targets(
    body: &Value,
    ts: i64,
) -> Result<(Vec<(i64, i64)>, Vec<(i64, i64)>), Response> {
    if body.get("convsGroup").is_some() || body.get("convsUser").is_some() {
        let mut groups = Vec::new();
        let mut users = Vec::new();
        for (field, out) in [("convsGroup", &mut groups), ("convsUser", &mut users)] {
            if let Some(arr) = body.get(field).and_then(Value::as_array) {
                for entry in arr {
                    let id = if entry.is_object() {
                        parse_positive_i64(entry, &["id"])?
                    } else {
                        let tmp = json!({"id": entry});
                        parse_positive_i64(&tmp, &["id"])?
                    };
                    let entry_ts = entry
                        .as_object()
                        .and_then(|o| o.get("ts"))
                        .and_then(Value::as_i64)
                        .unwrap_or(ts);
                    out.push((id, entry_ts));
                }
            }
        }
        if groups.is_empty() && users.is_empty() {
            return Err(bad("thieu thread_id"));
        }
        return Ok((groups, users));
    }

    let kind = parse_thread_kind_or_is_group(body)?;
    let tids = parse_ids_i64(
        body,
        &["thread_id", "threadId", "thread_ids", "threadIds"],
    )?;
    let entries: Vec<(i64, i64)> = tids.into_iter().map(|id| (id, ts)).collect();
    if kind == "group" {
        Ok((entries, Vec::new()))
    } else {
        Ok((Vec::new(), entries))
    }
}

fn validate_auto_delete_ttl_ms(body: &Value) -> Result<u64, Response> {
    let has_ttl = body
        .get("ttl")
        .is_some_and(|v| !v.is_null() && v.as_str().is_none_or(|s| !s.trim().is_empty()));
    let has_ngay = body
        .get("ngay")
        .is_some_and(|v| !v.is_null() && v.as_str().is_none_or(|s| !s.trim().is_empty()));
    if has_ttl && has_ngay {
        return Err(bad("Chỉ chọn ttl hoặc ngay"));
    }
    let ttl_ms: u64 = if has_ngay {
        let days = parse_nonneg_u64(body, "ngay")?;
        days.checked_mul(86_400_000)
            .ok_or_else(|| bad("Tự xoá hội thoại chỉ hỗ trợ 0/1/7/14/30 ngày"))?
    } else if has_ttl {
        parse_nonneg_u64(body, "ttl")?
    } else {
        0
    };
    if ![
        0_u64,
        86_400_000,
        604_800_000,
        1_209_600_000,
        2_592_000_000,
    ]
    .contains(&ttl_ms)
    {
        return Err(bad("Tự xoá hội thoại chỉ hỗ trợ 0/1/7/14/30 ngày"));
    }
    Ok(ttl_ms)
}

fn parse_nonneg_u64(body: &Value, key: &str) -> Result<u64, Response> {
    let Some(val) = body.get(key).filter(|v| !v.is_null() && *v != "") else {
        return Ok(0);
    };
    crate::zalo::chat::integer(val)
        .ok_or_else(|| bad(&format!("{key} phai la so nguyen khong am")))
}

fn parse_update_label_args(body: &Value) -> Result<(i32, bool, Vec<i32>, Vec<i32>), Response> {
    let label_obj = parse_optional_json_object(body, &["labelData", "label_data"])
        .ok()
        .flatten();
    let src_val = label_obj
        .as_ref()
        .filter(|m| {
            m.contains_key("thread_id")
                || m.contains_key("threadId")
                || m.contains_key("add_ids")
                || m.contains_key("addIds")
        })
        .map(|m| Value::Object(m.clone()));
    let effective = src_val.as_ref().unwrap_or(body);

    let kind = parse_thread_kind_or_is_group(effective)?;
    let is_group = kind == "group";
    let tid = parse_positive_i32(effective, &["thread_id", "threadId"])?;

    let mut adds = parse_optional_ids_i32(
        effective,
        &[
            "add_ids",
            "add_label_ids",
            "addIds",
            "addLabelIds",
            "add",
        ],
    )?;
    let removes = parse_optional_ids_i32(
        effective,
        &[
            "remove_ids",
            "remove_label_ids",
            "removeIds",
            "removeLabelIds",
            "remove",
        ],
    )?;

    if adds.is_empty() && removes.is_empty() {
        let parsed_arr = match body.get("labelData").or_else(|| body.get("label_data")) {
            Some(Value::Array(arr)) => Some(arr.clone()),
            Some(Value::String(s)) if s.trim().starts_with('[') => {
                serde_json::from_str::<Vec<Value>>(s.trim()).ok()
            }
            _ => None,
        };
        if let Some(arr) = parsed_arr {
            let mut seen = HashSet::new();
            for item in &arr {
                if let Ok(id) = parse_positive_i32(item, &["id", "label_id", "labelId"])
                    && seen.insert(id)
                {
                    adds.push(id);
                }
            }
        }
    }

    Ok((tid, is_group, adds, removes))
}

fn parse_translate_setting_fields(body: &Value) -> Result<(bool, bool, String, String), Response> {
    let mut settings_obj =
        parse_optional_json_object(body, &["settings"])?.unwrap_or_default();
    for key in ["incoming", "auto", "send", "suggest"] {
        if let Some(v) = body.get(key).filter(|v| !v.is_null() && *v != "") {
            let b = parse_required_bool(body, &[key])?;
            settings_obj.insert(key.to_owned(), json!(b));
        }
    }
    for key in ["src", "srcLang", "des", "desLang"] {
        if let Some(s) = parse_optional_str(body, &[key])? {
            settings_obj.insert(key.to_owned(), json!(s));
        }
    }
    if settings_obj.is_empty() {
        return Err(bad("thieu settings"));
    }
    let settings_val = Value::Object(settings_obj);
    let incoming = if settings_val
        .get("incoming")
        .or_else(|| settings_val.get("auto"))
        .is_some_and(|v| !v.is_null() && *v != "")
    {
        parse_required_bool(&settings_val, &["incoming", "auto"])?
    } else {
        false
    };
    let send = if settings_val
        .get("send")
        .or_else(|| settings_val.get("suggest"))
        .is_some_and(|v| !v.is_null() && *v != "")
    {
        parse_required_bool(&settings_val, &["send", "suggest"])?
    } else {
        false
    };
    let src = parse_optional_str(&settings_val, &["src", "srcLang"])?.unwrap_or_default();
    let des = parse_optional_str(&settings_val, &["des", "desLang"])?.unwrap_or_default();
    Ok((incoming, send, src, des))
}

fn parse_req_id(body: &Value) -> i64 {
    for k in ["req_id", "reqId"] {
        if let Some(v) = body.get(k) {
            if let Some(n) = v.as_i64() {
                return n;
            }
            if let Some(s) = v.as_str()
                && let Ok(n) = s.trim().parse::<i64>()
            {
                return n;
            }
        }
    }
    (crate::auth::now() * 1000.0) as i64
}

fn parse_translate_msg_item(val: &Value) -> Result<TranslateMsgItem, Response> {
    let text = parse_required_str(val, &["text", "msg"])?;
    let gmi = parse_i64_default(
        val,
        &["gmi", "global_msg_id", "globalMsgId", "msg_id", "msgId"],
        0,
    )?;
    let cmi = parse_i64_default(val, &["cmi", "cli_msg_id", "cliMsgId"], 0)?;
    let meta = match val.get("meta").or_else(|| val.get("metadata")) {
        None | Some(Value::Null) => {
            if let Some(imm) = val.get("immutableItems").filter(|v| !v.is_null()) {
                json!({ "immutableItems": imm }).to_string()
            } else {
                String::new()
            }
        }
        Some(Value::String(s)) => s.trim().to_owned(),
        Some(other) => other.to_string(),
    };
    Ok(TranslateMsgItem {
        gmi,
        cmi,
        meta,
        text,
    })
}

fn pick_str(val: Option<&Value>, keys: &[&str]) -> Option<String> {
    let obj = val?.as_object()?;
    for &k in keys {
        match obj.get(k) {
            Some(Value::String(s)) => {
                let t = s.trim();
                if !t.is_empty() {
                    return Some(t.to_owned());
                }
            }
            Some(Value::Number(n)) => return Some(n.to_string()),
            _ => {}
        }
    }
    None
}

fn str_to_json_i64_or_str(s: &str) -> Value {
    let trimmed = s.trim();
    if let Ok(n) = trimmed.parse::<i64>() {
        json!(n)
    } else {
        json!(trimmed)
    }
}

fn normalize_hidden_conversations_response(mut val: Value, id_map: &IdMapStore) -> Value {
    let Value::Object(ref mut map) = val else {
        return val;
    };
    let pin_hash = ["pin", "pin_hash", "pinHash"]
        .iter()
        .find_map(|k| map.get(*k).and_then(Value::as_str))
        .map(str::trim)
        .filter(|s| s.len() == 32 && s.bytes().all(|b| b.is_ascii_hexdigit()))
        .map(str::to_ascii_lowercase)
        .unwrap_or_default();
    let has_pin = pin_hash.len() == 32;
    map.insert("pin_hash".to_owned(), json!(pin_hash));
    map.insert("has_pin".to_owned(), json!(has_pin));

    if let Some(hiddens) = map.get("hiddens").and_then(Value::as_array) {
        let mut hidden_items = Vec::with_capacity(hiddens.len());
        let mut threads = Vec::with_capacity(hiddens.len());
        for entry in hiddens {
            let Some(obj) = entry.as_object() else {
                continue;
            };
            let source_id = obj
                .get("sourceId")
                .or_else(|| obj.get("source_id"))
                .or_else(|| obj.get("id"))
                .or_else(|| obj.get("threadId"))
                .or_else(|| obj.get("thread_id"))
                .and_then(|v| match v {
                    Value::String(s) => {
                        let t = s.trim();
                        (!t.is_empty()).then(|| t.to_owned())
                    }
                    Value::Number(n) => Some(n.to_string()),
                    _ => None,
                });
            let Some(source_id) = source_id else {
                continue;
            };
            let (id_kind, kind_str) = match obj.get("type") {
                Some(Value::Number(n)) if n.as_i64() == Some(2) => (IdKind::Group, "group"),
                Some(Value::String(s))
                    if matches!(s.trim().to_ascii_lowercase().as_str(), "2" | "group") =>
                {
                    (IdKind::Group, "group")
                }
                _ => (IdKind::User, "user"),
            };
            let canonical_id = id_map.canonical_id(id_kind, &source_id);
            threads.push(json!(canonical_id.clone()));
            hidden_items.push(json!({
                "thread_id": canonical_id,
                "type": kind_str,
            }));
        }
        map.insert("hidden_items".to_owned(), Value::Array(hidden_items));
        if !map.get("threads").is_some_and(|v| !v.is_null()) {
            map.insert("threads".to_owned(), Value::Array(threads));
        }
    }
    val
}

fn normalize_pin_conversations_response(mut val: Value) -> Value {
    if let Value::Object(ref mut map) = val
        && !map.get("conversations").is_some_and(Value::is_array)
        && (map.contains_key("listMsg") || map.contains_key("listMsgTabOther"))
    {
        let mut seen = HashSet::new();
        let mut convs = Vec::new();
        for key in ["listMsg", "listMsgTabOther"] {
            if let Some(items) = map.get(key).and_then(Value::as_array) {
                for item in items {
                    if let Some(id) = item.as_str().map(str::trim).filter(|s| !s.is_empty())
                        && seen.insert(id.to_owned())
                    {
                        convs.push(Value::String(id.to_owned()));
                    }
                }
            }
        }
        map.insert("conversations".into(), Value::Array(convs));
    }
    val
}

fn parse_conv_id_token(raw: &str, default_is_group: bool) -> Result<(bool, i64), Response> {
    let t = raw.trim();
    if t.is_empty() {
        return Err(bad("danh sach hoi thoai khong hop le"));
    }
    let (is_group, rest) = if let Some(r) = t.strip_prefix('u').or_else(|| t.strip_prefix('U')) {
        (false, r)
    } else if let Some(r) = t.strip_prefix('g').or_else(|| t.strip_prefix('G')) {
        (true, r)
    } else {
        (default_is_group, t)
    };
    let bare = rest.strip_suffix("_0").unwrap_or(rest).trim();
    let id = bare
        .parse::<i64>()
        .ok()
        .filter(|&n| n > 0)
        .ok_or_else(|| bad("id hoi thoai khong hop le"))?;
    Ok((is_group, id))
}

fn parse_conv_entry(entry: &Value, default_is_group: bool) -> Result<(bool, i64), Response> {
    match entry {
        Value::Number(n) => {
            let id = n
                .as_i64()
                .filter(|&x| x > 0)
                .ok_or_else(|| bad("id hoi thoai khong hop le"))?;
            Ok((default_is_group, id))
        }
        Value::String(s) => parse_conv_id_token(s, default_is_group),
        Value::Object(obj) => {
            let Some((id_key, id_val)) = [
                "id",
                "thread_id",
                "threadId",
                "conversation_id",
                "conversationId",
                "uid",
                "gid",
                "group_id",
                "groupId",
            ]
            .iter()
            .find_map(|&k| {
                obj.get(k)
                    .filter(|v| !v.is_null() && *v != "")
                    .map(|v| (k, v))
            }) else {
                return Err(bad("thieu id hoi thoai"));
            };
            let has_type = ["type", "thread_type", "threadType", "isGroup", "is_group"]
                .iter()
                .any(|&k| obj.get(k).is_some_and(|v| !v.is_null() && *v != ""));
            let entry_is_group = if has_type {
                parse_thread_kind_or_is_group(entry)? == "group"
            } else if matches!(id_key, "gid" | "group_id" | "groupId") {
                true
            } else if id_key == "uid" {
                false
            } else {
                default_is_group
            };
            match id_val {
                Value::Number(n) => {
                    let id = n
                        .as_i64()
                        .filter(|&x| x > 0)
                        .ok_or_else(|| bad("id hoi thoai khong hop le"))?;
                    Ok((entry_is_group, id))
                }
                Value::String(s) => parse_conv_id_token(s, entry_is_group),
                _ => Err(bad("id hoi thoai khong hop le")),
            }
        }
        _ => Err(bad("phan tu hoi thoai khong hop le")),
    }
}

fn parse_conversation_targets(
    body: &Value,
    keys: &[&str],
) -> Result<Vec<(bool, i64)>, Response> {
    let default_is_group = parse_thread_kind_or_is_group(body)? == "group";
    let first_key = keys[0];
    let Some((key, val)) = keys.iter().find_map(|&k| {
        body.get(k)
            .filter(|v| !v.is_null() && *v != "")
            .map(|v| (k, v))
    }) else {
        return Err(bad(&format!("thieu {first_key}")));
    };

    let mut raw_entries: Vec<(bool, i64)> = Vec::new();
    match val {
        Value::Array(arr) => {
            for item in arr {
                raw_entries.push(parse_conv_entry(item, default_is_group)?);
            }
        }
        Value::Object(_) | Value::Number(_) => {
            raw_entries.push(parse_conv_entry(val, default_is_group)?);
        }
        Value::String(s) => {
            let trimmed = s.trim();
            if trimmed.is_empty() {
                return Err(bad(&format!("thieu {key}")));
            }
            if trimmed.starts_with('[') || trimmed.starts_with('{') {
                let parsed: Value = serde_json::from_str(trimmed)
                    .map_err(|_| bad(&format!("{key} khong hop le")))?;
                match parsed {
                    Value::Array(arr) => {
                        for item in &arr {
                            raw_entries.push(parse_conv_entry(item, default_is_group)?);
                        }
                    }
                    Value::Object(_) => {
                        raw_entries.push(parse_conv_entry(&parsed, default_is_group)?);
                    }
                    _ => return Err(bad(&format!("{key} khong hop le"))),
                }
            } else {
                for part in trimmed.split(',').map(str::trim).filter(|p| !p.is_empty()) {
                    raw_entries.push(parse_conv_id_token(part, default_is_group)?);
                }
            }
        }
        _ => return Err(bad(&format!("{key} khong hop le"))),
    }

    if raw_entries.is_empty() {
        return Err(bad(&format!("thieu {key}")));
    }
    if raw_entries.len() > 200 {
        return Err(bad("qua_nhieu_id"));
    }
    let mut seen = HashSet::with_capacity(raw_entries.len());
    let mut out = Vec::with_capacity(raw_entries.len());
    for entry in raw_entries {
        if seen.insert(entry) {
            out.push(entry);
        }
    }
    Ok(out)
}

fn extract_pinned_set(val: &Value) -> Vec<(bool, i64)> {
    let arr_opt = val
        .as_array()
        .or_else(|| val.get("conversations").and_then(Value::as_array))
        .or_else(|| val.get("pins").and_then(Value::as_array))
        .or_else(|| {
            val.get("data").and_then(|d| {
                d.as_array()
                    .or_else(|| d.get("conversations").and_then(Value::as_array))
                    .or_else(|| d.get("pins").and_then(Value::as_array))
            })
        });
    let Some(arr) = arr_opt else {
        return Vec::new();
    };
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for item in arr {
        if let Ok(pair) = parse_conv_entry(item, false)
            && seen.insert(pair)
        {
            out.push(pair);
        }
    }
    out
}

fn parse_suggest_thread_type(
    body: &Value,
    tid: i32,
    send_to_me_id: i64,
) -> Result<u8, Response> {
    let user_or_send2me = if i64::from(tid) == send_to_me_id {
        4_u8
    } else {
        1_u8
    };
    if let Some(val) = ["type", "thread_type", "threadType"]
        .iter()
        .find_map(|&k| body.get(k).filter(|v| !v.is_null() && *v != ""))
    {
        return match val {
            Value::Number(n) => match n.as_i64() {
                Some(0) => Ok(user_or_send2me),
                Some(1) => Ok(2),
                _ => Err(bad("type phai la user|group|oa|send2me|community")),
            },
            Value::String(s) => match s.trim().to_ascii_lowercase().as_str() {
                "0" | "user" => Ok(user_or_send2me),
                "1" | "group" => Ok(2),
                "oa" => Ok(3),
                "send2me" | "send_to_me" => Ok(4),
                "community" => Ok(5),
                _ => Err(bad("type phai la user|group|oa|send2me|community")),
            },
            _ => Err(bad("type phai la user|group|oa|send2me|community")),
        };
    }
    let kind = parse_thread_kind_or_is_group(body)?;
    Ok(if kind == "group" { 2 } else { user_or_send2me })
}

fn parse_i64_any(body: &Value, keys: &[&str], default: i64) -> i64 {
    for &k in keys {
        if let Some(v) = body.get(k) {
            if let Some(n) = v.as_i64() {
                return n;
            }
            if let Some(s) = v.as_str()
                && let Ok(n) = s.trim().parse::<i64>()
            {
                return n;
            }
        }
    }
    default
}

fn parse_suggest_meta_json(body: &Value, msg_obj: Option<&Value>) -> Result<String, Response> {
    let val = ["metaData", "metadata", "meta", "immutableItems"]
        .iter()
        .find_map(|&k| body.get(k).filter(|v| !v.is_null()))
        .or_else(|| {
            msg_obj.and_then(|m| {
                ["metaData", "metadata", "meta", "immutableItems"]
                    .iter()
                    .find_map(|&k| m.get(k).filter(|v| !v.is_null()))
            })
        });
    match val {
        None => Ok(String::new()),
        Some(Value::String(s)) => Ok(s.trim().to_owned()),
        Some(Value::Array(_)) | Some(Value::Object(_)) => Ok(val.unwrap().to_string()),
        Some(_) => Err(bad("metaData khong hop le")),
    }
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
    id_map: &crate::mobile::id_map::IdMapStore,
    sync_entries: &mut Vec<(&str, String, i64, Option<f64>)>,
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
                let (kind_str, id_kind) = if is_group {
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
                    let ttl_ms = extract_ttl_entry_ms(val).unwrap_or(0).max(0) as u64;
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

fn normalize_and_sync_auto_delete_chat_response(app: &App, mut resp: Value) -> Value {
    if let Some(ec) = resp
        .get("error_code")
        .and_then(|v| v.as_i64().or_else(|| v.as_str().and_then(|s| s.trim().parse::<i64>().ok())))
        && ec != 0_i64
    {
        return resp;
    }
    let id_map = app.zalo.mobile.id_map();
    let now = crate::auth::now();
    let mut sync_entries: Vec<(&str, String, i64, Option<f64>)> = Vec::new();
    let mut has_container = false;
    if let Some(obj) = resp.as_object_mut() {
        let top_has = remap_auto_delete_container(obj, id_map.as_ref(), &mut sync_entries);
        let data_has = if let Some(Value::Object(data_obj)) = obj.get_mut("data") {
            remap_auto_delete_container(data_obj, id_map.as_ref(), &mut sync_entries)
        } else {
            false
        };
        has_container = top_has || data_has;
    }
    if has_container
        && let Ok(ingress) = app
            .zalo
            .mobile
            .configure_chat(&app.zalo.dir, app.zalo.hooks.clone())
        && let Ok(changed) = ingress.store.sync_conversation_ttl_snapshot(&sync_entries)
    {
        for (kind_str, canon_id, new_ttl) in changed {
            app.zalo.events.publish_for(
                ingress.own_uid(),
                json!({
                    "type": "auto_delete_ttl",
                    "thread_type": kind_str,
                    "thread_id": canon_id,
                    "ttl": new_ttl,
                    "at": now,
                }),
            );
        }
    }
    resp
}
