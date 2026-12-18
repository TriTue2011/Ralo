//! Mobile-mode dispatch for `/api/svc/{action}` (personal settings, profile, block/alias, and friends).

use std::{
    collections::{BTreeMap, HashSet},
    sync::Arc,
};

use axum::{
    Json,
    extract::Request,
    http::StatusCode,
    response::{IntoResponse, Response},
};
use serde_json::{Value, json};

use super::super::{
    App, authenticated, error,
    send::{self, bad, text},
};
use crate::mobile::{
    constants::{
        CLIENT_TYPE_IOS, CLIENT_VERSION_IOS, DEFAULT_DEVICE_TYPE, ERR_FEMC_INVALID_SESSION,
        ERR_SESSION_EXPIRED,
    },
    contacts::{
        CMD_BATCH_PROFILES, CMD_SINGLE_PROFILE, SUBCMD_BATCH_PROFILES, SUBCMD_SINGLE_PROFILE,
        build_batch_profiles_socket_params, build_single_profile_socket_params,
    },
    crypto::extract_zcid_identity,
    login::MobileError,
    personal::*,
    session::{MobileDeviceIdentity, MobileSession},
};

/// Hành động mục Cá nhân chạy qua phiên Điện thoại (khớp bảng capability `account_mode.rs`).
pub(super) const ACTIONS: &[&str] = &[
    "get_settings", "update_settings", "get_block_list", "block_user", "unblock_user",
    "get_alias_list", "change_friend_alias", "remove_friend_alias", "get_friend_recommends", "block_view_feed",
    "get_my_profile", "update_profile", "get_avatar_list", "reuse_avatar", "last_online",
    "find_user", "get_user_info", "get_user_by_phone", "send_friend_request", "accept_friend_request",
    "reject_friend_request", "undo_friend_request", "get_sent_friend_requests", "remove_friend",
];

pub(super) async fn dispatch(app: &Arc<App>, action: &str, request: Request) -> Response {
    if !authenticated(app, request.headers()) {
        return error(StatusCode::UNAUTHORIZED, "chua_dang_nhap_app");
    }
    if action.is_empty()
        || !action
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
        || !include_str!("svc_actions.txt")
            .split_whitespace()
            .any(|a| a == action)
    {
        return error(StatusCode::NOT_FOUND, "action_khong_hop_le");
    }
    if let Err(resp) = super::super::account_mode::require(app.zalo.mode(), action) {
        return resp;
    }
    let Some((session_gen, session)) = app.zalo.mobile.session_with_gen() else {
        return error(StatusCode::UNAUTHORIZED, "chua_dang_nhap_mobile");
    };
    let body = match send::body(request).await {
        Ok(v) => v,
        Err(e) => return e,
    };

    match execute(app, action, session_gen, session, &body).await {
        Ok(data) => Json(json!({ "ok": true, "action": action, "data": data })).into_response(),
        Err(resp) => resp,
    }
}

async fn execute(
    app: &App,
    action: &str,
    session_gen: u64,
    session: MobileSession,
    body: &Value,
) -> Result<Value, Response> {
    match action {
        "get_settings" => {
            let hosts = resolve_hosts(app, session_gen, resolve_setting_hosts(&session)).await?;
            let mut params = BTreeMap::new();
            params.insert("inc_mute".to_owned(), "0".to_owned());
            let raw = http_get(
                app,
                session_gen,
                &session,
                &hosts,
                "/api/setting/getAll?",
                &params,
            )
            .await?;
            Ok(normalize_settings(&raw))
        }
        "update_settings" => {
            let key = match body.get("setting_type") {
                Some(Value::String(s)) => {
                    let t = s.trim();
                    if t.is_empty() {
                        return Err(bad("thieu setting_type"));
                    }
                    if !t.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_') {
                        return Err(bad("setting_type khong hop le"));
                    }
                    t.to_owned()
                }
                None | Some(Value::Null) => return Err(bad("thieu setting_type")),
                Some(_) => return Err(bad("setting_type phai la chuoi")),
            };
            let status_val = body
                .get("status")
                .filter(|v| !v.is_null() && *v != "")
                .ok_or_else(|| bad("thieu status"))?;
            let status_i64 = match status_val {
                Value::Number(num) => num
                    .as_i64()
                    .ok_or_else(|| bad("status phai la so nguyen"))?,
                Value::String(s) => {
                    let t = s.trim();
                    if t.is_empty() {
                        return Err(bad("thieu status"));
                    }
                    t.parse::<i64>()
                        .map_err(|_| bad("status phai la so nguyen"))?
                }
                _ => return Err(bad("status phai la so nguyen")),
            };
            if !(0..=65535).contains(&status_i64) {
                return Err(bad("status phai tu 0 den 65535"));
            }
            let val = status_i64 as u16;
            let Some(target) = resolve_setting_target(&key) else {
                return Err(error(
                    StatusCode::NOT_IMPLEMENTED,
                    "chua_ho_tro_dien_thoai",
                ));
            };
            let params = if target.cmd == CMD_SETTING_PRIVACY {
                build_update_privacy_setting_params(target.id, val)
            } else {
                build_update_app_setting_params(target.id, val)
            };
            socket_checked(app, session_gen, target.cmd, target.sub_cmd, params).await?;
            Ok(json!({ "setting_type": key, "status": val }))
        }
        "get_block_list" => {
            let page = parse_page_param(body, "page", 1, usize::MAX)?;
            let count = parse_page_param(body, "count", 50, 200)?;
            let hosts = resolve_hosts(app, session_gen, resolve_friend_hosts(&session)).await?;
            let mut params = BTreeMap::new();
            params.insert("actiontime".to_owned(), "1".to_owned());
            params.insert("isSorted".to_owned(), "1".to_owned());
            let raw = http_get(
                app,
                session_gen,
                &session,
                &hosts,
                "/api/friend/getblocklist?",
                &params,
            )
            .await?;
            Ok(normalize_block_list(&raw, page, count))
        }
        "block_user" => {
            let uid = parse_positive_i32(&app.zalo.mobile.id_map(), body, &["user_id"])?;
            let params = build_block_user_params(uid, &session.api_key, 10);
            socket_checked(app, session_gen, CMD_BLOCK_USER, SUBCMD_BLOCK_USER, params).await?;
            Ok(json!({ "user_id": uid.to_string() }))
        }
        "unblock_user" => {
            let uid = parse_positive_i32(&app.zalo.mobile.id_map(), body, &["user_id"])?;
            let params = build_unblock_user_params(uid, 2);
            socket_checked(
                app,
                session_gen,
                CMD_UNBLOCK_USER,
                SUBCMD_UNBLOCK_USER,
                params,
            )
            .await?;
            Ok(json!({ "user_id": uid.to_string() }))
        }
        "get_alias_list" => {
            let page = parse_page_param(body, "page", 1, usize::MAX)?;
            let hosts = resolve_hosts(app, session_gen, resolve_alias_hosts(&session)).await?;
            let mut params = BTreeMap::new();
            params.insert("page".to_owned(), page.to_string());
            let raw = http_get(app, session_gen, &session, &hosts, "/api/list-v2", &params).await?;
            Ok(normalize_alias_list(&raw))
        }
        "change_friend_alias" => {
            let uid = parse_positive_i32(&app.zalo.mobile.id_map(), body, &["friend_id", "user_id"])?;
            let raw_alias = text(body, "alias")?;
            let replaced = raw_alias.trim().replace(['\r', '\n'], " ");
            let clean_alias = replaced.trim();
            if clean_alias.is_empty() {
                return Err(bad("thieu alias"));
            }
            if clean_alias.chars().count() > 40 {
                return Err(bad("alias qua dai (toi da 40 ky tu)"));
            }
            let params = build_change_alias_params(uid, clean_alias, 1);
            socket_checked(
                app,
                session_gen,
                CMD_CHANGE_ALIAS,
                SUBCMD_CHANGE_ALIAS,
                params,
            )
            .await?;
            Ok(json!({ "friend_id": uid.to_string(), "alias": clean_alias }))
        }
        "remove_friend_alias" => {
            let uid = parse_positive_i32(&app.zalo.mobile.id_map(), body, &["friend_id", "user_id"])?;
            let params = build_change_alias_params(uid, "", 1);
            socket_checked(
                app,
                session_gen,
                CMD_CHANGE_ALIAS,
                SUBCMD_CHANGE_ALIAS,
                params,
            )
            .await?;
            Ok(json!({ "friend_id": uid.to_string() }))
        }
        "get_friend_recommends" => {
            let params = build_friend_recommends_params(120, 10);
            let raw = socket_checked(
                app,
                session_gen,
                CMD_FRIEND_RECOMMENDS,
                SUBCMD_FRIEND_RECOMMENDS,
                params,
            )
            .await?;
            Ok(normalize_friend_recommends(&raw))
        }
        "block_view_feed" => {
            let uid = parse_positive_i32(&app.zalo.mobile.id_map(), body, &["user_id"])?;
            let is_block = parse_bool_default(body, "is_block_feed", false)?;
            let hosts = resolve_hosts(app, session_gen, resolve_api_talk_hosts(&session)).await?;
            let mut params = BTreeMap::new();
            params.insert("sourceType".to_owned(), "19".to_owned());
            params.insert("sourceParams".to_owned(), String::new());
            let path = if is_block {
                params.insert("userIds".to_owned(), format!("[{uid}]"));
                params.insert("lang".to_owned(), "vi".to_owned());
                "/api/feed/blacklist/add?"
            } else {
                params.insert("userId".to_owned(), uid.to_string());
                "/api/feed/blacklist/delete?"
            };
            http_get(app, session_gen, &session, &hosts, path, &params).await?;
            Ok(json!({ "user_id": uid.to_string(), "is_block_feed": is_block }))
        }
        "get_my_profile" => {
            let socket_raw = if let Some(uid_u32) = u32::try_from(session.uid).ok().filter(|&u| u > 0)
            {
                let params = build_single_profile_socket_params(
                    uid_u32 as i32,
                    0,
                    DEFAULT_DEVICE_TYPE,
                );
                match socket_call_checked(
                    app,
                    session_gen,
                    CMD_SINGLE_PROFILE,
                    SUBCMD_SINGLE_PROFILE,
                    params,
                )
                .await
                {
                    Ok(v) => Some(v),
                    Err((err_gen, err)) if is_mobile_auth_error(&err) => {
                        return Err(mobile_error_response(app, err_gen, err).await);
                    }
                    Err(_) => None,
                }
            } else {
                None
            };
            let raw = match socket_raw {
                Some(v) => v,
                None => {
                    let hosts =
                        resolve_hosts(app, session_gen, resolve_tapi_hosts(&session)).await?;
                    let mut params = BTreeMap::new();
                    params.insert("id".to_owned(), session.uid.to_string());
                    params.insert("avatarSize".to_owned(), "240".to_owned());
                    params.insert("method".to_owned(), "getProfile".to_owned());
                    params.insert("fromProfilePage".to_owned(), "1".to_owned());
                    http_get(
                        app,
                        session_gen,
                        &session,
                        &hosts,
                        "/api/contact/getProfile?",
                        &params,
                    )
                    .await?
                }
            };
            let data = normalize_my_profile(&raw, session.uid);
            let uid_str = app
                .zalo
                .mobile
                .routing_uid()
                .unwrap_or_else(|| session.uid.to_string());
            super::remember_account_profile_for_uid(app, &uid_str, &data);
            Ok(data)
        }
        "update_profile" => {
            let name = match body.get("name") {
                None | Some(Value::Null) => None,
                Some(Value::String(s)) => {
                    if s.is_empty() {
                        None
                    } else {
                        let t = s.trim();
                        if t.is_empty() {
                            return Err(bad("name khong duoc rong"));
                        }
                        Some(t.to_owned())
                    }
                }
                Some(_) => return Err(bad("name phai la chuoi")),
            };
            let dob = match body.get("dob").filter(|v| !v.is_null() && *v != "") {
                None => None,
                Some(Value::String(s)) => Some(parse_dob_ymd(s.trim())?),
                Some(_) => return Err(bad("dob phai la chuoi YYYY-MM-DD")),
            };
            let gender = match body.get("gender").filter(|v| !v.is_null() && *v != "") {
                None => None,
                Some(gv) => {
                    let n = match gv {
                        Value::Number(num) => {
                            num.as_i64().ok_or_else(|| bad("gender phai la 0|1"))?
                        }
                        Value::String(s) => s
                            .trim()
                            .parse::<i64>()
                            .map_err(|_| bad("gender phai la 0|1"))?,
                        _ => return Err(bad("gender phai la 0|1")),
                    };
                    if !(0..=1).contains(&n) {
                        return Err(bad("gender phai la 0|1"));
                    }
                    Some(n)
                }
            };
            if name.is_none() && dob.is_none() && gender.is_none() {
                return Err(bad("can name, dob hoac gender"));
            }

            let device = app.zalo.mobile.login_snapshot().device;
            let (zcid_imei, zcid_model) = extract_zcid_identity(&session.zcid);
            let imei = device
                .as_ref()
                .map(|d| d.idfa.trim().to_owned())
                .filter(|s| !s.is_empty())
                .unwrap_or(zcid_imei);
            let model = device
                .as_ref()
                .map(|d| d.platform_model.trim().to_owned())
                .filter(|s| !s.is_empty())
                .unwrap_or(zcid_model);
            let (year, month, day) = dob.unwrap_or_default();
            let inner = json!({
                "first_name": "",
                "last_name": name.clone().unwrap_or_default(),
                "day": day,
                "month": month,
                "year": year,
                "gender": gender.map(|g| g.to_string()).unwrap_or_default(),
                "email": "",
                "type": "1",
                "client_version": CLIENT_VERSION_IOS,
                "old_last_name": "",
                "old_day": "",
                "old_month": "",
                "old_year": "",
                "old_gender": "",
                "old_email": "",
                "error_code_fallback": "1",
                "model": model,
                "imei": imei,
                "advertising_id": imei,
                "zcid": session.zcid,
            });
            let hosts = resolve_hosts(app, session_gen, resolve_register_hosts(&session)).await?;
            let raw = http_post(
                app,
                session_gen,
                &session,
                device.as_ref(),
                &hosts,
                "/api/update.UpdateAccount",
                &inner,
            )
            .await?;
            if let Some(ref new_name) = name {
                let uid_str = app
                    .zalo
                    .mobile
                    .routing_uid()
                    .unwrap_or_else(|| session.uid.to_string());
                super::remember_account_profile_for_uid(
                    app,
                    &uid_str,
                    &json!({ "displayName": new_name }),
                );
            }
            Ok(raw)
        }
        "get_avatar_list" => {
            let page = parse_page_param(body, "page", 1, i32::MAX as usize)? as i32;
            let count = parse_page_param(body, "count", 20, 200)? as i32;
            let own_uid = i32::try_from(session.uid).map_err(|_| bad("uid_khong_hop_le"))?;
            let params = build_avatar_list_params(own_uid, page, count);
            let raw = socket_checked(
                app,
                session_gen,
                CMD_AVATAR_LIST,
                SUBCMD_AVATAR_LIST,
                params,
            )
            .await?;
            Ok(normalize_avatar_list(&raw))
        }
        "reuse_avatar" => {
            if !matches!(body.get("confirm"), Some(Value::Bool(true)))
                && body["confirm"] != "true"
                && body["confirm"] != "1"
                && body["confirm"] != 1
            {
                return Err(bad("can confirm: true"));
            }
            let photo_id = parse_positive_i64(body, &["photoId", "photo_id"])?;
            let params = build_reuse_avatar_params(photo_id);
            socket_unwrapped(
                app,
                session_gen,
                CMD_REUSE_AVATAR,
                SUBCMD_REUSE_AVATAR,
                params,
            )
            .await
        }
        "last_online" => {
            let uid = parse_positive_i32(&app.zalo.mobile.id_map(), body, &["user_id"])?;
            let params = build_last_online_params(uid);
            let raw = socket_checked(
                app,
                session_gen,
                CMD_LAST_ONLINE,
                SUBCMD_LAST_ONLINE,
                params,
            )
            .await?;
            Ok(normalize_last_online(&raw))
        }
        "find_user" | "get_user_by_phone" => {
            let raw_phone = match body.get("phone") {
                Some(Value::String(s)) => {
                    let t = s.trim();
                    if t.is_empty() {
                        return Err(bad("thieu phone"));
                    }
                    t.to_owned()
                }
                None | Some(Value::Null) => return Err(bad("thieu phone")),
                Some(_) => return Err(bad("phone phai la chuoi")),
            };
            let wire_phone = super::wire::phone_wire(&raw_phone)
                .ok_or_else(|| bad("so_dien_thoai_khong_hop_le"))?;
            let params = build_find_user_phone_params(&wire_phone, "VN");
            match socket_call_checked(
                app,
                session_gen,
                CMD_FIND_USER_PHONE,
                SUBCMD_FIND_USER_PHONE,
                params,
            )
            .await
            {
                Ok(raw) => Ok(normalize_phone_lookup(&raw)),
                Err((_, MobileError::Server { code: 2027, .. })) => Err((
                    StatusCode::TOO_MANY_REQUESTS,
                    Json(json!({
                        "error": "tim_kiem_sdt_bi_gioi_han",
                        "retry_after_seconds": 60
                    })),
                )
                    .into_response()),
                Err((err_gen, err)) => Err(mobile_error_response(app, err_gen, err).await),
            }
        }
        "get_user_info" => {
            let id_map = app.zalo.mobile.id_map();
            let targets = parse_user_ids_list(&id_map, body)?;
            let socket_uids: Vec<i32> = targets
                .iter()
                .filter_map(|(_, uid)| {
                    u32::try_from(*uid)
                        .ok()
                        .filter(|&u| u > 0)
                        .map(|u| u as i32)
                })
                .collect();
            if socket_uids.len() == targets.len() {
                let params = build_batch_profiles_socket_params(
                    CLIENT_TYPE_IOS,
                    CLIENT_VERSION_IOS,
                    &socket_uids,
                );
                match socket_call_checked(
                    app,
                    session_gen,
                    CMD_BATCH_PROFILES,
                    SUBCMD_BATCH_PROFILES,
                    params,
                )
                .await
                {
                    Ok(raw) => {
                        let requested_uids: Vec<i64> =
                            targets.iter().map(|(_, u)| *u).collect();
                        let entries = extract_batch_profile_entries(&raw, &requested_uids)
                            .into_iter()
                            .map(|(uid_i64, item)| {
                                canonicalize_profile_entry(
                                    &id_map,
                                    &uid_i64.to_string(),
                                    uid_i64,
                                    &item,
                                )
                            })
                            .collect();
                        return Ok(normalize_user_info_map(entries));
                    }
                    Err((err_gen, err)) if is_mobile_auth_error(&err) => {
                        return Err(mobile_error_response(app, err_gen, err).await);
                    }
                    Err(_) => {}
                }
            }
            let hosts = resolve_hosts(app, session_gen, resolve_tapi_hosts(&session)).await?;
            let client = match app.zalo.mobile.http_client() {
                Ok(c) => c,
                Err(e) => return Err(mobile_error_response(app, session_gen, e).await),
            };
            let mut entries = Vec::with_capacity(targets.len());
            for (bare_uid, uid_i64) in targets {
                let mut params = BTreeMap::new();
                params.insert("id".to_owned(), bare_uid.clone());
                params.insert("avatarSize".to_owned(), "240".to_owned());
                params.insert("method".to_owned(), "getProfile".to_owned());
                params.insert("fromProfilePage".to_owned(), "1".to_owned());
                let raw = match http_get_signed_hosts(
                    &client,
                    &session,
                    &hosts,
                    "/api/contact/getProfile?",
                    &params,
                )
                .await
                {
                    Ok(v) => v,
                    Err(e) => return Err(mobile_error_response(app, session_gen, e).await),
                };
                entries.push(canonicalize_profile_entry(&id_map, &bare_uid, uid_i64, &raw));
            }
            Ok(normalize_user_info_map(entries))
        }
        "send_friend_request" => {
            let uid = parse_positive_i32(&app.zalo.mobile.id_map(), body, &["user_id"])?;
            let msg = text(body, "message")?;
            let params = build_send_friend_request_params(uid, msg, -1);
            match socket_call_checked(
                app,
                session_gen,
                CMD_SEND_FRIEND_REQUEST,
                SUBCMD_SEND_FRIEND_REQUEST,
                params,
            )
            .await
            {
                Ok(val) => Ok(val),
                Err((_, MobileError::Server { code: ec @ (222 | 225), .. })) => {
                    Ok(json!({ "code": ec, "already": true }))
                }
                Err((err_gen, err)) => Err(mobile_error_response(app, err_gen, err).await),
            }
        }
        "accept_friend_request" => {
            let uid = parse_positive_i32(&app.zalo.mobile.id_map(), body, &["user_id"])?;
            let params = build_accept_friend_request_params(uid);
            match socket_call_checked(
                app,
                session_gen,
                CMD_ACCEPT_FRIEND_REQUEST,
                SUBCMD_ACCEPT_FRIEND_REQUEST,
                params,
            )
            .await
            {
                Ok(val) => Ok(val),
                Err((_, MobileError::Server { code: ec @ (222 | 225), .. })) => {
                    Ok(json!({ "code": ec, "already": true }))
                }
                Err((err_gen, err)) => Err(mobile_error_response(app, err_gen, err).await),
            }
        }
        "reject_friend_request" => {
            let uid = parse_positive_i32(&app.zalo.mobile.id_map(), body, &["user_id"])?;
            let params = build_reject_friend_request_params(uid);
            socket_checked(
                app,
                session_gen,
                CMD_REJECT_FRIEND_REQUEST,
                SUBCMD_REJECT_FRIEND_REQUEST,
                params,
            )
            .await
        }
        "undo_friend_request" => {
            let uid = parse_positive_i32(&app.zalo.mobile.id_map(), body, &["friend_id", "user_id"])?;
            let params = build_undo_friend_request_params(uid);
            socket_checked(
                app,
                session_gen,
                CMD_UNDO_FRIEND_REQUEST,
                SUBCMD_UNDO_FRIEND_REQUEST,
                params,
            )
            .await
        }
        "get_sent_friend_requests" => {
            let page = parse_page_param(body, "page", 1, i32::MAX as usize)? as i32;
            let count = parse_page_param(body, "count", 50, 200)? as i32;
            let params = build_sent_friend_requests_params(page, count);
            match socket_call_checked(
                app,
                session_gen,
                CMD_SENT_FRIEND_REQUESTS,
                SUBCMD_SENT_FRIEND_REQUESTS,
                params,
            )
            .await
            {
                Ok(raw) => Ok(normalize_sent_friend_requests(&raw)),
                Err((_, MobileError::Server { code: 112, .. })) => {
                    Ok(json!({ "requests": [], "hasMore": false }))
                }
                Err((err_gen, err)) => Err(mobile_error_response(app, err_gen, err).await),
            }
        }
        "remove_friend" => {
            let uid = parse_positive_i32(&app.zalo.mobile.id_map(), body, &["friend_id", "user_id"])?;
            let params = build_remove_friend_params(uid, 30);
            socket_checked(
                app,
                session_gen,
                CMD_REMOVE_FRIEND,
                SUBCMD_REMOVE_FRIEND,
                params,
            )
            .await
        }
        _ => Err(error(
            StatusCode::NOT_IMPLEMENTED,
            "chua_ho_tro_dien_thoai",
        )),
    }
}

async fn mobile_error_response(app: &App, session_gen: u64, err: MobileError) -> Response {
    match &err {
        MobileError::SessionExpired { code, message } => {
            app.zalo
                .mobile
                .mark_session_expired_for_gen(session_gen, *code, message)
                .await;
        }
        MobileError::Server { code, message }
            if *code == ERR_SESSION_EXPIRED || *code == ERR_FEMC_INVALID_SESSION =>
        {
            app.zalo
                .mobile
                .mark_session_expired_for_gen(session_gen, *code, message)
                .await;
        }
        _ => {}
    }
    let status = err.status_code();
    let code = err.code();
    (
        status,
        Json(json!({
            "error": err.to_string(),
            "code": code,
        })),
    )
        .into_response()
}

fn is_mobile_auth_error(err: &MobileError) -> bool {
    matches!(
        err,
        MobileError::SessionExpired { .. }
            | MobileError::Server {
                code: ERR_SESSION_EXPIRED | ERR_FEMC_INVALID_SESSION,
                ..
            }
    )
}

fn canonicalize_profile_entry(
    id_map: &crate::mobile::id_map::IdMapStore,
    uid_str: &str,
    uid_i64: i64,
    raw: &Value,
) -> (String, Value) {
    let mut norm = normalize_profile_obj(raw, uid_i64);
    let canon = id_map.canonical_id(crate::mobile::id_map::IdKind::User, uid_str);
    if let Some(obj) = norm.as_object_mut() {
        for k in ["id", "userId", "uid"] {
            if obj.contains_key(k) {
                obj.insert(k.to_owned(), json!(canon));
            }
        }
    }
    (canon, norm)
}

async fn resolve_hosts(
    app: &App,
    session_gen: u64,
    res: Result<Vec<String>, MobileError>,
) -> Result<Vec<String>, Response> {
    match res {
        Ok(hosts) => Ok(hosts),
        Err(err) => Err(mobile_error_response(app, session_gen, err).await),
    }
}

async fn http_get(
    app: &App,
    session_gen: u64,
    session: &MobileSession,
    base_urls: &[String],
    path: &str,
    extra_params: &BTreeMap<String, String>,
) -> Result<Value, Response> {
    let client = match app.zalo.mobile.http_client() {
        Ok(c) => c,
        Err(e) => return Err(mobile_error_response(app, session_gen, e).await),
    };
    match http_get_signed_hosts(&client, session, base_urls, path, extra_params).await {
        Ok(val) => Ok(val),
        Err(e) => Err(mobile_error_response(app, session_gen, e).await),
    }
}

async fn http_post(
    app: &App,
    session_gen: u64,
    session: &MobileSession,
    device: Option<&MobileDeviceIdentity>,
    base_urls: &[String],
    path: &str,
    inner_params: &Value,
) -> Result<Value, Response> {
    let client = match app.zalo.mobile.http_client() {
        Ok(c) => c,
        Err(e) => return Err(mobile_error_response(app, session_gen, e).await),
    };
    match http_post_encrypted_hosts(&client, session, device, base_urls, path, inner_params).await {
        Ok(val) => Ok(val),
        Err(e) => Err(mobile_error_response(app, session_gen, e).await),
    }
}

async fn socket_call_unwrapped(
    app: &App,
    session_gen: u64,
    cmd: i16,
    sub_cmd: i8,
    params: Vec<u8>,
) -> Result<(u64, Value), (u64, MobileError)> {
    let resp = app
        .zalo
        .mobile
        .send_socket_command_with_meta(cmd, sub_cmd, params)
        .await
        .map_err(|e| (session_gen, e))?;
    let resp_gen = resp.session_gen;
    let zcid = (!resp.zcid.is_empty()).then_some(resp.zcid.as_str());
    let val = unwrap_socket_value(resp.value, zcid).map_err(|e| (resp_gen, e))?;
    Ok((resp_gen, val))
}

async fn socket_call_checked(
    app: &App,
    session_gen: u64,
    cmd: i16,
    sub_cmd: i8,
    params: Vec<u8>,
) -> Result<Value, (u64, MobileError)> {
    let (resp_gen, val) = socket_call_unwrapped(app, session_gen, cmd, sub_cmd, params).await?;
    check_inner_code(&val).map_err(|e| (resp_gen, e))?;
    Ok(val)
}

async fn socket_checked(
    app: &App,
    session_gen: u64,
    cmd: i16,
    sub_cmd: i8,
    params: Vec<u8>,
) -> Result<Value, Response> {
    match socket_call_checked(app, session_gen, cmd, sub_cmd, params).await {
        Ok(val) => Ok(val),
        Err((err_gen, err)) => Err(mobile_error_response(app, err_gen, err).await),
    }
}

async fn socket_unwrapped(
    app: &App,
    session_gen: u64,
    cmd: i16,
    sub_cmd: i8,
    params: Vec<u8>,
) -> Result<Value, Response> {
    match socket_call_unwrapped(app, session_gen, cmd, sub_cmd, params).await {
        Ok((_, val)) => Ok(val),
        Err((err_gen, err)) => Err(mobile_error_response(app, err_gen, err).await),
    }
}

fn parse_positive_i64(body: &Value, keys: &[&str]) -> Result<i64, Response> {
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
            let trimmed = s.trim();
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
    Ok(n)
}

fn resolve_pc_user_id(
    id_map: &crate::mobile::id_map::IdMapStore,
    raw: &str,
) -> Result<String, Response> {
    let trimmed = raw.trim();
    if crate::mobile::id_map::is_pc_id(trimmed) {
        let wire = id_map.wire_mobile_id(crate::mobile::id_map::IdKind::User, trimmed);
        if crate::mobile::id_map::is_pc_id(&wire) {
            return Err(error(StatusCode::CONFLICT, "chua_anh_xa_id_dien_thoai"));
        }
        return Ok(wire);
    }
    Ok(trimmed.to_owned())
}

fn parse_positive_i32(
    id_map: &crate::mobile::id_map::IdMapStore,
    body: &Value,
    keys: &[&str],
) -> Result<i32, Response> {
    let first_key = keys[0];
    let Some((key, val)) = keys.iter().find_map(|&k| {
        body.get(k)
            .filter(|v| !v.is_null() && *v != "")
            .map(|v| (k, v))
    }) else {
        return Err(bad(&format!("thieu {first_key}")));
    };
    let raw_str = match val {
        Value::Number(num) => {
            if num.as_i64().is_none() && num.as_u64().is_none() {
                return Err(bad(&format!("{key} khong hop le")));
            }
            num.to_string()
        }
        Value::String(s) => {
            let trimmed = s.trim();
            if trimmed.is_empty() {
                return Err(bad(&format!("thieu {key}")));
            }
            trimmed.to_owned()
        }
        _ => return Err(bad(&format!("{key} phai la chuoi hoac so"))),
    };
    let resolved = resolve_pc_user_id(id_map, &raw_str)?;
    let n = resolved
        .trim()
        .parse::<i64>()
        .map_err(|_| bad(&format!("{key} khong hop le")))?;
    if n <= 0 {
        return Err(bad(&format!("{key} phai la so nguyen duong")));
    }
    i32::try_from(n).map_err(|_| bad(&format!("{first_key} vuot qua gioi han")))
}

fn parse_page_param(body: &Value, key: &str, default: usize, max: usize) -> Result<usize, Response> {
    let Some(val) = body.get(key).filter(|v| !v.is_null() && *v != "") else {
        return Ok(default);
    };
    let n = match val {
        Value::Number(num) => num
            .as_i64()
            .ok_or_else(|| bad(&format!("{key} sai kieu")))?,
        Value::String(s) => {
            let trimmed = s.trim();
            if trimmed.is_empty() {
                return Ok(default);
            }
            trimmed
                .parse::<i64>()
                .map_err(|_| bad(&format!("{key} sai kieu")))?
        }
        _ => return Err(bad(&format!("{key} sai kieu"))),
    };
    if n < 0 {
        return Err(bad(&format!("{key} phai la so nguyen khong am")));
    }
    if n == 0 {
        return Ok(default);
    }
    Ok(usize::try_from(n).unwrap_or(max).clamp(1, max))
}

fn parse_bool_default(body: &Value, key: &str, default: bool) -> Result<bool, Response> {
    let Some(val) = body.get(key).filter(|v| !v.is_null() && *v != "") else {
        return Ok(default);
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

fn parse_dob_ymd(raw: &str) -> Result<(String, String, String), Response> {
    let parts: Vec<&str> = raw.split('-').collect();
    if parts.len() != 3
        || parts[0].len() != 4
        || parts[1].len() != 2
        || parts[2].len() != 2
        || !parts
            .iter()
            .all(|p| p.bytes().all(|b| b.is_ascii_digit()))
    {
        return Err(bad("dob phai co dinh dang YYYY-MM-DD"));
    }
    let y: i32 = parts[0]
        .parse()
        .map_err(|_| bad("dob khong hop le"))?;
    let m: i32 = parts[1]
        .parse()
        .map_err(|_| bad("dob khong hop le"))?;
    let d: i32 = parts[2]
        .parse()
        .map_err(|_| bad("dob khong hop le"))?;
    let leap = y % 4 == 0 && (y % 100 != 0 || y % 400 == 0);
    let max_day = match m {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => {
            if leap {
                29
            } else {
                28
            }
        }
        _ => return Err(bad("dob khong hop le")),
    };
    if !(1..=9999).contains(&y) || !(1..=max_day).contains(&d) {
        return Err(bad("dob khong hop le"));
    }
    Ok((
        parts[0].to_owned(),
        parts[1].to_owned(),
        parts[2].to_owned(),
    ))
}

fn parse_user_ids_list(
    id_map: &crate::mobile::id_map::IdMapStore,
    body: &Value,
) -> Result<Vec<(String, i64)>, Response> {
    let Some(val) = ["user_id", "ids", "uid"]
        .iter()
        .find_map(|&k| body.get(k).filter(|v| !v.is_null() && *v != ""))
    else {
        return Err(bad("thieu user_id"));
    };
    let raw_items: Vec<String> = match val {
        Value::String(s) => s
            .split(',')
            .map(str::trim)
            .filter(|p| !p.is_empty())
            .map(str::to_owned)
            .collect(),
        Value::Number(n) => {
            if n.as_i64().is_none() && n.as_u64().is_none() {
                return Err(bad("user_id khong hop le"));
            }
            vec![n.to_string()]
        }
        Value::Array(items) => {
            let mut out = Vec::with_capacity(items.len());
            for item in items {
                match item {
                    Value::String(s) => {
                        let t = s.trim();
                        if t.is_empty() {
                            return Err(bad("danh sach ID khong hop le"));
                        }
                        out.push(t.to_owned());
                    }
                    Value::Number(n) => {
                        if n.as_i64().is_none() && n.as_u64().is_none() {
                            return Err(bad("danh sach ID khong hop le"));
                        }
                        out.push(n.to_string());
                    }
                    _ => return Err(bad("danh sach ID khong hop le")),
                }
            }
            out
        }
        _ => return Err(bad("danh sach ID khong hop le")),
    };
    if raw_items.is_empty() {
        return Err(bad("thieu user_id"));
    }
    if raw_items.len() > 200 {
        return Err(bad("qua_nhieu_id"));
    }
    let mut seen = HashSet::with_capacity(raw_items.len());
    let mut targets = Vec::with_capacity(raw_items.len());
    for item in raw_items {
        let bare = item.strip_suffix("_0").unwrap_or(&item).trim().to_owned();
        let resolved = resolve_pc_user_id(id_map, &bare)?;
        let uid_i64 = resolved
            .trim()
            .parse::<i64>()
            .ok()
            .filter(|&n| n > 0)
            .ok_or_else(|| bad("user_id khong hop le"))?;
        if seen.insert(resolved.clone()) {
            targets.push((resolved, uid_i64));
        }
    }
    Ok(targets)
}
