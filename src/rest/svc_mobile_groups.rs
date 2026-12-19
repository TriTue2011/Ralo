//! Mobile-mode dispatch for `/api/svc/{action}` (34 group actions + 4 NOT_APPLICABLE).

use std::{collections::HashSet, sync::Arc};

use axum::{extract::Request, http::StatusCode, response::Response};
use serde_json::{Map, Value, json};

use super::super::{App, error, send::bad};
use super::mobile_common::{
    dispatch_with, mobile_error_response, parse_bool_default, parse_i64_default, parse_ids_i32,
    parse_optional_str, parse_required_str, parse_str_list, resolve_hosts, socket_call_checked,
    socket_checked,
};
use crate::mobile::{
    constants::{CLIENT_TYPE_IOS, CLIENT_VERSION_IOS},
    contacts::{
        CMD_BATCH_PROFILES, SUBCMD_BATCH_PROFILES, build_batch_profiles_socket_params,
        fetch_group_info_http, fetch_groups_http,
    },
    group_ops::*,
    login::MobileError,
    session::MobileSession,
    svc_common::resolve_group_api_hosts,
};

/// 34 hành động mục Nhóm chạy qua phiên Điện thoại (`mobile: true`).
pub(super) const ACTIONS: &[&str] = &[
    "get_group_list_v3",
    "get_e2ee_group_list",
    "get_group_info_v2",
    "get_extra_group_info",
    "get_group_members_info",
    "get_group_link",
    "get_group_link_info",
    "get_group_blocked_members",
    "get_group_blocked_member",
    "get_pending_group_members",
    "get_group_invite_box_list",
    "get_group_invite_box_info",
    "get_related_friend_group",
    "create_group",
    "change_group_name",
    "change_group_owner",
    "update_group_settings",
    "add_user_to_group",
    "invite_members_v2",
    "invite_user_to_groups",
    "remove_user_from_group",
    "remove_user_from_groups",
    "add_group_deputy",
    "remove_group_deputy",
    "add_group_blocked_member",
    "remove_group_blocked_member",
    "review_pending_member_request",
    "enable_group_link",
    "disable_group_link",
    "join_group",
    "join_group_invite_box",
    "delete_group_invite_box",
    "leave_group",
    "disperse_group",
];

pub(super) async fn dispatch(app: &Arc<App>, action: &str, request: Request) -> Response {
    let app_ref: &App = app;
    dispatch_with(app_ref, action, request, |session_gen, session, body| async move {
        execute(app_ref, action, session_gen, session, &body).await
    })
    .await
}

async fn map_mobile_err<T>(
    app: &App,
    session_gen: u64,
    res: Result<T, MobileError>,
) -> Result<T, Response> {
    match res {
        Ok(v) => Ok(v),
        Err(err) => Err(mobile_error_response(app, session_gen, err).await),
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
        "get_group_list_v3" => {
            let _hosts = resolve_hosts(app, session_gen, resolve_group_api_hosts(&session)).await?;
            let client = map_mobile_err(app, session_gen, app.zalo.mobile.http_client()).await?;
            let (rows, group_ids, raw) = map_mobile_err(
                app,
                session_gen,
                fetch_groups_http(&client, &session, None).await,
            )
            .await?;
            remember_groups_in_book(app, &rows);
            Ok(normalize_group_list_v3(&rows, &group_ids, &raw))
        }
        "get_e2ee_group_list" => {
            let _hosts = resolve_hosts(app, session_gen, resolve_group_api_hosts(&session)).await?;
            let client = map_mobile_err(app, session_gen, app.zalo.mobile.http_client()).await?;
            let (rows, _group_ids, raw) = map_mobile_err(
                app,
                session_gen,
                fetch_groups_http(&client, &session, None).await,
            )
            .await?;
            remember_groups_in_book(app, &rows);
            Ok(normalize_e2ee_group_list(&rows, &raw))
        }
        "get_group_info_v2" => {
            let gids = parse_gids_i64(
                body,
                &[
                    "group_id",
                    "groupId",
                    "grid",
                    "thread_id",
                    "group_ids",
                    "groupIds",
                    "grids",
                ],
            )?;
            let _hosts = resolve_hosts(app, session_gen, resolve_group_api_hosts(&session)).await?;
            let client = map_mobile_err(app, session_gen, app.zalo.mobile.http_client()).await?;
            let mut grid_info_map = Map::new();
            let mut single_detail: Option<Value> = None;
            let single = gids.len() == 1;
            let book = app.zalo.mobile.contact_book();
            let id_map = app.zalo.mobile.id_map();
            for gid in gids {
                let raw = map_mobile_err(
                    app,
                    session_gen,
                    fetch_group_info_http(&client, &session, gid, None).await,
                )
                .await?;
                let mut detail = normalize_group_detail(gid, &raw);
                canonicalize_group_detail_ids(&mut detail, &id_map);
                let canon_gid = id_map.canonical_id(
                    crate::mobile::id_map::IdKind::Group,
                    &gid.to_string(),
                );
                let name = detail.get("name").and_then(Value::as_str).unwrap_or("");
                book.add_group(&canon_gid, name);
                if single {
                    single_detail = Some(detail.clone());
                }
                grid_info_map.insert(canon_gid, detail);
            }
            if let Some(mut single_obj) = single_detail.and_then(|v| v.as_object().cloned()) {
                single_obj.insert("gridInfoMap".to_owned(), Value::Object(grid_info_map));
                Ok(Value::Object(single_obj))
            } else {
                Ok(json!({
                    "gridInfoMap": grid_info_map,
                    "unchangeds_grid": [],
                }))
            }
        }
        "get_extra_group_info" => {
            let gids = parse_gids_i64(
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
            )?;
            let _hosts = resolve_hosts(app, session_gen, resolve_group_api_hosts(&session)).await?;
            let client = map_mobile_err(app, session_gen, app.zalo.mobile.http_client()).await?;
            let mut grid_info_map = Map::new();
            let mut groups = Vec::with_capacity(gids.len());
            let id_map = app.zalo.mobile.id_map();
            for gid in gids {
                let raw = map_mobile_err(
                    app,
                    session_gen,
                    fetch_group_info_http(&client, &session, gid, None).await,
                )
                .await?;
                let mut detail = normalize_group_detail(gid, &raw);
                canonicalize_group_detail_ids(&mut detail, &id_map);
                let canon_gid = id_map.canonical_id(
                    crate::mobile::id_map::IdKind::Group,
                    &gid.to_string(),
                );
                grid_info_map.insert(canon_gid, detail.clone());
                groups.push(detail);
            }
            Ok(json!({
                "gridInfoMap": grid_info_map,
                "groups": groups,
            }))
        }
        "get_group_members_info" => {
            let uids = parse_ids_i32(
                body,
                &[
                    "member_ids",
                    "memberId",
                    "member_id",
                    "user_ids",
                    "user_id",
                    "ids",
                ],
            )?;
            let params = build_batch_profiles_socket_params(
                CLIENT_TYPE_IOS,
                CLIENT_VERSION_IOS,
                &uids,
            );
            let raw = socket_checked(
                app,
                session_gen,
                CMD_BATCH_PROFILES,
                SUBCMD_BATCH_PROFILES,
                params,
            )
            .await?;
            let mut out = normalize_group_members_info(&raw, &uids);
            canonicalize_group_members_info(&mut out, &app.zalo.mobile.id_map());
            Ok(out)
        }
        "get_group_link" => {
            let gid = parse_gid_i32(body)?;
            let params = build_get_group_link_params(gid);
            socket_checked(app, session_gen, CMD_GET_GROUP_LINK, SUBCMD_GET_GROUP_LINK, params)
                .await
        }
        "get_group_link_info" => {
            let link = parse_optional_str(body, &["link", "url"])?;
            let gid_opt = parse_optional_gid_i32(body)?;
            if let Some(url) = link {
                let params =
                    map_mobile_err(app, session_gen, build_resolve_group_link_params(&url)).await?;
                let resolved = socket_checked(
                    app,
                    session_gen,
                    CMD_RESOLVE_GROUP_LINK,
                    SUBCMD_RESOLVE_GROUP_LINK,
                    params,
                )
                .await?;
                let item_ginfo = resolved
                    .get("item")
                    .and_then(|i| i.get("ginfo"))
                    .or_else(|| {
                        resolved
                            .get("data")
                            .and_then(|d| d.get("item"))
                            .and_then(|i| i.get("ginfo"))
                    })
                    .filter(|v| v.is_object());
                let resolved_gid = extract_resolved_gid(&resolved).or(gid_opt);
                if is_already_joined_link(&resolved) {
                    if let Some(ginfo) = item_ginfo {
                        let mut out =
                            normalize_group_detail(i64::from(resolved_gid.unwrap_or(0)), ginfo);
                        if let Some(obj) = out.as_object_mut() {
                            obj.insert("alreadyJoined".to_owned(), json!(true));
                            obj.entry("isMember".to_owned()).or_insert_with(|| json!(1));
                            if let Some(t) = resolved.get("type") {
                                obj.entry("type".to_owned()).or_insert_with(|| t.clone());
                            }
                            if let Some(item) = resolved.get("item") {
                                obj.entry("item".to_owned()).or_insert_with(|| item.clone());
                            }
                        }
                        canonicalize_group_detail_ids(&mut out, &app.zalo.mobile.id_map());
                        return Ok(out);
                    }
                    if let Some(gid) = resolved_gid {
                        if let (Ok(_hosts), Ok(client)) = (
                            resolve_group_api_hosts(&session),
                            app.zalo.mobile.http_client(),
                        ) {
                            if let Ok(raw) =
                                fetch_group_info_http(&client, &session, i64::from(gid), None)
                                    .await
                            {
                                let mut out = normalize_group_detail(i64::from(gid), &raw);
                                canonicalize_group_detail_ids(&mut out, &app.zalo.mobile.id_map());
                                return Ok(out);
                            }
                        }
                    }
                    return Ok(resolved);
                }
                let Some(gid) = resolved_gid else {
                    return Ok(resolved);
                };
                let info_params = build_group_invite_box_info_params(gid);
                match socket_call_checked(
                    app,
                    session_gen,
                    CMD_GROUP_INVITE_BOX_INFO,
                    SUBCMD_GROUP_INVITE_BOX_INFO,
                    info_params,
                )
                .await
                {
                    Ok(info) => {
                        let mut out = normalize_group_detail(i64::from(gid), &info);
                        canonicalize_group_detail_ids(&mut out, &app.zalo.mobile.id_map());
                        Ok(out)
                    }
                    Err((err_gen, err)) => match (&err, item_ginfo) {
                        (MobileError::Server { code: 113, .. }, Some(ginfo)) => {
                            let mut out = normalize_group_detail(i64::from(gid), ginfo);
                            canonicalize_group_detail_ids(&mut out, &app.zalo.mobile.id_map());
                            Ok(out)
                        }
                        _ => Err(mobile_error_response(app, err_gen, err).await),
                    },
                }
            } else if let Some(gid) = gid_opt {
                let link_info = match socket_call_checked(
                    app,
                    session_gen,
                    CMD_GET_GROUP_LINK,
                    SUBCMD_GET_GROUP_LINK,
                    build_get_group_link_params(gid),
                )
                .await
                {
                    Ok(v) => Some(v),
                    Err((err_gen, err)) if err.status_code() == StatusCode::UNAUTHORIZED => {
                        return Err(mobile_error_response(app, err_gen, err).await);
                    }
                    Err(_) => None,
                };
                let _hosts =
                    resolve_hosts(app, session_gen, resolve_group_api_hosts(&session)).await?;
                let client =
                    map_mobile_err(app, session_gen, app.zalo.mobile.http_client()).await?;
                if let Ok(raw) =
                    fetch_group_info_http(&client, &session, i64::from(gid), None).await
                {
                    let mut detail = normalize_group_detail(i64::from(gid), &raw);
                    if let (Some(detail_obj), Some(link_obj)) = (
                        detail.as_object_mut(),
                        link_info.as_ref().and_then(Value::as_object),
                    ) {
                        for key in ["link", "enable", "enabled", "qrImgLink"] {
                            if let Some(val) = link_obj.get(key).filter(|v| !v.is_null()) {
                                detail_obj.insert(key.to_owned(), val.clone());
                            }
                        }
                    }
                    canonicalize_group_detail_ids(&mut detail, &app.zalo.mobile.id_map());
                    return Ok(detail);
                }
                let info_params = build_group_invite_box_info_params(gid);
                let info = socket_checked(
                    app,
                    session_gen,
                    CMD_GROUP_INVITE_BOX_INFO,
                    SUBCMD_GROUP_INVITE_BOX_INFO,
                    info_params,
                )
                .await?;
                let mut out = normalize_group_detail(i64::from(gid), &info);
                canonicalize_group_detail_ids(&mut out, &app.zalo.mobile.id_map());
                Ok(out)
            } else {
                Err(bad("thieu link hoac group_id"))
            }
        }
        "get_group_blocked_members" | "get_group_blocked_member" => {
            let gid = parse_gid_i32(body)?;
            let payload_obj = body.get("payload").filter(|v| v.is_object());
            let page_src = if body.get("page").is_some_and(|v| !v.is_null() && *v != "") {
                body
            } else {
                payload_obj.unwrap_or(body)
            };
            let page_i64 = parse_i64_default(page_src, &["page"], 0)?;
            let page = u8::try_from(page_i64).map_err(|_| bad("page phai tu 0 den 255"))?;
            let last_src = ["last_id", "lastId"]
                .iter()
                .any(|&k| body.get(k).is_some_and(|v| !v.is_null() && *v != ""))
                .then_some(body)
                .or(payload_obj)
                .unwrap_or(body);
            let last_id_i64 = parse_i64_default(last_src, &["last_id", "lastId"], 0)?;
            if last_id_i64 < 0 || last_id_i64 > i64::from(i32::MAX) {
                return Err(bad("last_id khong hop le"));
            }
            let params = build_group_blocked_members_params(gid, page, last_id_i64 as i32);
            let raw = socket_checked(
                app,
                session_gen,
                CMD_GROUP_FILTER_MEMBERS,
                SUBCMD_GROUP_FILTER_MEMBERS,
                params,
            )
            .await?;
            let mut out = normalize_member_list_response(&raw, "blocked_members");
            canonicalize_member_list_ids(&mut out, "blocked_members", &app.zalo.mobile.id_map());
            Ok(out)
        }
        "get_pending_group_members" => {
            let gid = parse_gid_i32(body)?;
            let offset_i64 = parse_i64_default(body, &["offset", "page"], 0)?;
            if offset_i64 < 0 || offset_i64 > i64::from(i32::MAX) {
                return Err(bad("offset khong hop le"));
            }
            let has_non_empty_key = |keys: &[&str]| {
                keys.iter().any(|&k| {
                    body.get(k).is_some_and(|v| {
                        !v.is_null()
                            && match v {
                                Value::String(s) => !s.trim().is_empty(),
                                _ => true,
                            }
                    })
                })
            };
            let third_arg = if has_non_empty_key(&["last_uid", "lastUid", "last_id", "lastId"]) {
                let last_uid_i64 =
                    parse_i64_default(body, &["last_uid", "lastUid", "last_id", "lastId"], 0)?;
                if last_uid_i64 < 0 || last_uid_i64 > i64::from(i32::MAX) {
                    return Err(bad("last_uid khong hop le"));
                }
                last_uid_i64 as i32
            } else if has_non_empty_key(&["count", "limit"]) {
                let count_i64 = parse_i64_default(body, &["count", "limit"], 0)?;
                if count_i64 <= 0 || count_i64 > i64::from(i32::MAX) {
                    return Err(bad("count khong hop le"));
                }
                count_i64 as i32
            } else {
                0_i32
            };
            let params =
                build_pending_group_members_params(gid, offset_i64 as i32, third_arg);
            let raw = socket_checked(
                app,
                session_gen,
                CMD_PENDING_GROUP_MEMBERS,
                SUBCMD_PENDING_GROUP_MEMBERS,
                params,
            )
            .await?;
            let mut out = normalize_member_list_response(&raw, "pending_members");
            canonicalize_member_list_ids(&mut out, "pending_members", &app.zalo.mobile.id_map());
            Ok(out)
        }
        "get_group_invite_box_list" => {
            let page_i64 = parse_i64_default(body, &["page"], 0)?;
            let page = u8::try_from(page_i64).map_err(|_| bad("page phai tu 0 den 255"))?;
            let last_gid_i64 =
                parse_i64_default(body, &["last_gid", "lastGroupId", "last_group_id"], 0)?;
            if last_gid_i64 < 0 || last_gid_i64 > i64::from(i32::MAX) {
                return Err(bad("last_gid khong hop le"));
            }
            let params = build_group_invite_box_list_params(page, last_gid_i64 as i32);
            let raw = socket_checked(
                app,
                session_gen,
                CMD_GROUP_INVITE_BOX_LIST,
                SUBCMD_GROUP_INVITE_BOX_LIST,
                params,
            )
            .await?;
            Ok(normalize_invite_box_list(&raw))
        }
        "get_group_invite_box_info" => {
            let gid = parse_gid_i32(body)?;
            let offset_i64 = parse_i64_default(body, &["offset", "mpage", "page"], 0)?;
            if offset_i64 < 0 || offset_i64 > i64::from(i32::MAX) {
                return Err(bad("offset khong hop le"));
            }
            let count_i64 = parse_i64_default(body, &["count", "mcount", "limit"], 50)?;
            if !(1..=200).contains(&count_i64) {
                return Err(bad("count khong hop le"));
            }
            let params = build_group_invite_box_info_params_with_page(
                gid,
                offset_i64 as i32,
                count_i64 as i32,
            );
            match socket_call_checked(
                app,
                session_gen,
                CMD_GROUP_INVITE_BOX_INFO,
                SUBCMD_GROUP_INVITE_BOX_INFO,
                params,
            )
            .await
            {
                Ok(raw) => Ok(normalize_group_detail(i64::from(gid), &raw)),
                Err((_, MobileError::Server { code: 113, .. })) => {
                    let gid_str = gid.to_string();
                    let mut page: u8 = 0;
                    let mut last_gid: i32 = 0;
                    let mut found_item = None;
                    for _ in 0..10 {
                        let box_raw = socket_checked(
                            app,
                            session_gen,
                            CMD_GROUP_INVITE_BOX_LIST,
                            SUBCMD_GROUP_INVITE_BOX_LIST,
                            build_group_invite_box_list_params(page, last_gid),
                        )
                        .await?;
                        let normalized = normalize_invite_box_list(&box_raw);
                        let invitations = normalized
                            .get("invitations")
                            .and_then(Value::as_array);
                        if let Some(arr) = invitations {
                            found_item = arr
                                .iter()
                                .find(|item| {
                                    ["groupId", "gid", "grid", "id"].iter().any(|k| {
                                        item.get(*k).is_some_and(|v| {
                                            v.as_str().map(str::trim) == Some(gid_str.as_str())
                                                || v.as_i64() == Some(i64::from(gid))
                                        })
                                    })
                                })
                                .cloned();
                            if found_item.is_some() {
                                break;
                            }
                            let next_last_gid = arr
                                .last()
                                .and_then(|item| {
                                    ["groupId", "gid", "grid", "id"].iter().find_map(|k| {
                                        item.get(*k).and_then(|v| {
                                            v.as_i64().or_else(|| v.as_str()?.trim().parse::<i64>().ok())
                                        })
                                    })
                                })
                                .and_then(|n| i32::try_from(n).ok())
                                .filter(|&n| n > 0);
                            let has_more = normalized
                                .get("hasMore")
                                .and_then(Value::as_bool)
                                .unwrap_or(false);
                            if !has_more || arr.is_empty() || page == u8::MAX {
                                break;
                            }
                            let Some(next_gid) = next_last_gid else {
                                break;
                            };
                            if next_gid == last_gid {
                                break;
                            }
                            last_gid = next_gid;
                            page += 1;
                        } else {
                            break;
                        }
                    }
                    if let Some(item) = found_item {
                        Ok(item)
                    } else {
                        Err(error(StatusCode::NOT_FOUND, "khong_co_loi_moi_nhom"))
                    }
                }
                Err((err_gen, err)) => Err(mobile_error_response(app, err_gen, err).await),
            }
        }
        "get_related_friend_group" => {
            let uids = parse_ids_i32(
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
            )?;
            let mut related_map = Map::new();
            let mut single_resp: Option<Value> = None;
            let single = uids.len() == 1;
            for uid in uids {
                let params = build_related_friend_group_params(uid);
                let raw = socket_checked(
                    app,
                    session_gen,
                    CMD_RELATED_FRIEND_GROUP,
                    SUBCMD_RELATED_FRIEND_GROUP,
                    params,
                )
                .await?;
                let val = raw
                    .get("suggestGroup")
                    .or_else(|| raw.get("groups"))
                    .cloned()
                    .unwrap_or_else(|| raw.clone());
                if single {
                    single_resp = Some(raw.clone());
                }
                related_map.insert(uid.to_string(), val);
            }
            let mut out = json!({ "groupRelateds": related_map });
            if let Some(raw) = single_resp {
                if let Some(sg) = raw.get("suggestGroup") {
                    out["suggestGroup"] = sg.clone();
                }
            }
            Ok(out)
        }
        "create_group" => {
            let name = parse_required_str(body, &["name", "gname", "group_name"])?;
            let desc = parse_optional_str(body, &["desc", "description"])?;
            let member_uids = parse_optional_ids_i32(
                body,
                &["member_ids", "members", "memberIds", "user_ids", "user_id"],
            )?;
            let is_e2ee = parse_optional_bool(body, &["is_e2ee", "isE2ee", "e2ee"])?;
            let params = map_mobile_err(
                app,
                session_gen,
                build_create_group_params(&name, desc.as_deref(), &member_uids, is_e2ee),
            )
            .await?;
            socket_checked(
                app,
                session_gen,
                CMD_CREATE_GROUP,
                SUBCMD_CREATE_GROUP,
                params,
            )
            .await
        }
        "change_group_name" => {
            let gid = parse_gid_i32(body)?;
            let name = parse_required_str(body, &["name", "gname", "group_name"])?;
            let params =
                map_mobile_err(app, session_gen, build_change_group_name_params(gid, &name))
                    .await?;
            let res = socket_checked(
                app,
                session_gen,
                CMD_CHANGE_GROUP_NAME,
                SUBCMD_CHANGE_GROUP_NAME,
                params,
            )
            .await?;
            let canon_gid = app
                .zalo
                .mobile
                .id_map()
                .canonical_id(crate::mobile::id_map::IdKind::Group, &gid.to_string());
            app.zalo.mobile.contact_book().add_group(&canon_gid, &name);
            Ok(res)
        }
        "change_group_owner" => {
            let gid = parse_gid_i32(body)?;
            let new_owner = parse_ids_i32(
                body,
                &[
                    "member_id",
                    "newAdminId",
                    "new_owner_id",
                    "user_id",
                    "uid",
                ],
            )?;
            if new_owner.len() != 1 {
                return Err(bad("chi duoc chon 1 chu nhom moi"));
            }
            let params = build_change_group_owner_params(gid, new_owner[0]);
            socket_checked(
                app,
                session_gen,
                CMD_CHANGE_GROUP_OWNER,
                SUBCMD_CHANGE_GROUP_OWNER,
                params,
            )
            .await
        }
        "update_group_settings" => {
            let gid = parse_gid_i32(body)?;
            let changes = parse_group_setting_changes(body)?;
            let mut updated = Map::new();
            for (key, setting_id, enabled) in changes {
                let params = build_update_group_setting_params(gid, setting_id, enabled);
                socket_checked(
                    app,
                    session_gen,
                    CMD_UPDATE_GROUP_SETTING,
                    SUBCMD_UPDATE_GROUP_SETTING,
                    params,
                )
                .await?;
                updated.insert(key.to_owned(), json!(u8::from(enabled)));
            }
            Ok(json!({
                "group_id": gid.to_string(),
                "updated": updated,
            }))
        }
        "add_user_to_group" => {
            let gid = parse_gid_i32(body)?;
            let uids = parse_ids_i32(
                body,
                &[
                    "member_id",
                    "member_ids",
                    "members",
                    "user_id",
                    "user_ids",
                    "ids",
                ],
            )?;
            let params = map_mobile_err(
                app,
                session_gen,
                build_add_user_to_group_params(gid, &uids, &[]),
            )
            .await?;
            socket_checked(
                app,
                session_gen,
                CMD_ADD_USER_TO_GROUP,
                SUBCMD_ADD_USER_TO_GROUP,
                params,
            )
            .await
        }
        "invite_members_v2" => {
            let gid = parse_gid_i32(body)?;
            let uids = parse_optional_ids_i32(
                body,
                &[
                    "members",
                    "member_ids",
                    "member_id",
                    "user_ids",
                    "user_id",
                    "ids",
                ],
            )?;
            let phones = parse_optional_str_list(body, &["phones", "phone_numbers", "phone"])?;
            if uids.is_empty() && phones.is_empty() {
                return Err(bad("thieu members"));
            }
            let member_types = parse_optional_i16_list(body, &["memberTypes", "member_types"])?;
            let params = map_mobile_err(
                app,
                session_gen,
                build_add_user_to_group_params_with_types(gid, &uids, &member_types, &phones),
            )
            .await?;
            socket_checked(
                app,
                session_gen,
                CMD_ADD_USER_TO_GROUP,
                SUBCMD_ADD_USER_TO_GROUP,
                params,
            )
            .await
        }
        "invite_user_to_groups" => {
            let src = body.get("params").filter(|v| v.is_object()).unwrap_or(body);
            let uid = parse_uid_i32(
                src,
                &["userId", "user_id", "member", "memberId", "member_id"],
            )?;
            let gids = parse_gids_i32(
                src,
                &[
                    "groupId",
                    "groupIds",
                    "group_id",
                    "group_ids",
                    "grids",
                    "grid",
                    "thread_id",
                ],
            )?;
            let mut results = Map::new();
            for gid in gids {
                let params = map_mobile_err(
                    app,
                    session_gen,
                    build_add_user_to_group_params(gid, &[uid], &[]),
                )
                .await?;
                let resp = socket_checked(
                    app,
                    session_gen,
                    CMD_ADD_USER_TO_GROUP,
                    SUBCMD_ADD_USER_TO_GROUP,
                    params,
                )
                .await?;
                results.insert(gid.to_string(), resp);
            }
            Ok(json!({
                "user_id": uid.to_string(),
                "results": results,
            }))
        }
        "remove_user_from_group" => {
            let gid = parse_gid_i32(body)?;
            let uids = parse_ids_i32(
                body,
                &[
                    "member_id",
                    "member_ids",
                    "members",
                    "user_id",
                    "user_ids",
                    "ids",
                ],
            )?;
            let params = build_remove_user_from_group_params(gid, &uids);
            socket_checked(
                app,
                session_gen,
                CMD_REMOVE_USER_FROM_GROUP,
                SUBCMD_REMOVE_USER_FROM_GROUP,
                params,
            )
            .await
        }
        "remove_user_from_groups" => {
            let gids = parse_gids_i32(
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
            )?;
            let uids = parse_ids_i32(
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
            )?;
            let mut results = Map::new();
            for gid in gids {
                let params = build_remove_user_from_group_params(gid, &uids);
                let resp = socket_checked(
                    app,
                    session_gen,
                    CMD_REMOVE_USER_FROM_GROUP,
                    SUBCMD_REMOVE_USER_FROM_GROUP,
                    params,
                )
                .await?;
                results.insert(gid.to_string(), resp);
            }
            Ok(json!({ "results": results }))
        }
        "add_group_deputy" | "remove_group_deputy" => {
            let gid = parse_gid_i32(body)?;
            let uids = parse_ids_i32(
                body,
                &[
                    "member_id",
                    "member_ids",
                    "members",
                    "user_id",
                    "user_ids",
                    "ids",
                ],
            )?;
            let is_add = action == "add_group_deputy";
            let params = build_group_deputy_params(gid, is_add, &uids);
            socket_checked(
                app,
                session_gen,
                CMD_GROUP_DEPUTY,
                SUBCMD_GROUP_DEPUTY,
                params,
            )
            .await
        }
        "add_group_blocked_member" | "remove_group_blocked_member" => {
            let gid = parse_gid_i32(body)?;
            let uids = parse_ids_i32(
                body,
                &[
                    "user_ids",
                    "user_id",
                    "member_id",
                    "member_ids",
                    "members",
                    "ids",
                ],
            )?;
            let is_block = action == "add_group_blocked_member";
            let params = build_group_blocked_member_params(gid, is_block, &uids);
            socket_checked(
                app,
                session_gen,
                CMD_GROUP_BLOCKED_MEMBER,
                SUBCMD_GROUP_BLOCKED_MEMBER,
                params,
            )
            .await
        }
        "review_pending_member_request" => {
            let (gid, uids, is_approve) = parse_review_pending_request(body)?;
            let params = build_review_pending_member_params(gid, &uids, is_approve);
            let (cmd, sub_cmd) = if is_approve {
                (CMD_APPROVE_PENDING_MEMBER, SUBCMD_APPROVE_PENDING_MEMBER)
            } else {
                (CMD_REJECT_PENDING_MEMBER, SUBCMD_REJECT_PENDING_MEMBER)
            };
            socket_checked(app, session_gen, cmd, sub_cmd, params).await
        }
        "enable_group_link" => {
            let gid = parse_gid_i32(body)?;
            let params = build_enable_group_link_params(gid);
            socket_checked(
                app,
                session_gen,
                CMD_ENABLE_GROUP_LINK,
                SUBCMD_ENABLE_GROUP_LINK,
                params,
            )
            .await
        }
        "disable_group_link" => {
            let gid = parse_gid_i32(body)?;
            let params = build_disable_group_link_params(gid);
            socket_checked(
                app,
                session_gen,
                CMD_DISABLE_GROUP_LINK,
                SUBCMD_DISABLE_GROUP_LINK,
                params,
            )
            .await
        }
        "join_group" => {
            let link = parse_optional_str(body, &["link", "url"])?;
            let gid_opt = parse_optional_gid_i32(body)?;
            if link.is_none() && gid_opt.is_none() {
                return Err(bad("thieu link hoac group_id"));
            }
            let answer = parse_optional_str(body, &["answer", "message", "msg"])?.unwrap_or_default();
            let join_src_i64 = parse_i64_default(body, &["join_src", "joinSrc", "src"], 0)?;
            if join_src_i64 < i64::from(i32::MIN) || join_src_i64 > i64::from(i32::MAX) {
                return Err(bad("join_src khong hop le"));
            }
            let pool_type_i64 = parse_i64_default(body, &["pool_type", "poolType"], 0)?;
            let pool_type = u8::try_from(pool_type_i64)
                .map_err(|_| bad("pool_type phai tu 0 den 255"))?;

            let (gid, link_str) = if let Some(gid) = gid_opt {
                (gid, link.unwrap_or_default())
            } else {
                let url = link.unwrap_or_default();
                let resolve_params =
                    map_mobile_err(app, session_gen, build_resolve_group_link_params(&url)).await?;
                let resolved = socket_checked(
                    app,
                    session_gen,
                    CMD_RESOLVE_GROUP_LINK,
                    SUBCMD_RESOLVE_GROUP_LINK,
                    resolve_params,
                )
                .await?;
                if is_already_joined_link(&resolved) {
                    return Ok(resolved);
                }
                let Some(gid) = extract_resolved_gid(&resolved) else {
                    return Err(mobile_error_response(
                        app,
                        session_gen,
                        MobileError::Server {
                            code: -1,
                            message: "Khong tim thay group_id tu link".into(),
                        },
                    )
                    .await);
                };
                (gid, url)
            };

            let params = map_mobile_err(
                app,
                session_gen,
                build_join_group_params(
                    gid,
                    &answer,
                    join_src_i64 as i32,
                    pool_type,
                    &link_str,
                ),
            )
            .await?;
            socket_checked(app, session_gen, CMD_JOIN_GROUP, SUBCMD_JOIN_GROUP, params).await
        }
        "join_group_invite_box" => {
            let gids = parse_gids_i32(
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
            )?;
            let answer = parse_optional_str(body, &["answer", "message", "msg"])?.unwrap_or_default();
            let join_src_i64 = parse_i64_default(body, &["join_src", "joinSrc", "src"], 0)?;
            if join_src_i64 < i64::from(i32::MIN) || join_src_i64 > i64::from(i32::MAX) {
                return Err(bad("join_src khong hop le"));
            }
            let pool_type_i64 = parse_i64_default(body, &["pool_type", "poolType"], 0)?;
            let pool_type = u8::try_from(pool_type_i64)
                .map_err(|_| bad("pool_type phai tu 0 den 255"))?;

            if gids.len() == 1 {
                let params = map_mobile_err(
                    app,
                    session_gen,
                    build_join_group_params(
                        gids[0],
                        &answer,
                        join_src_i64 as i32,
                        pool_type,
                        "",
                    ),
                )
                .await?;
                socket_checked(app, session_gen, CMD_JOIN_GROUP, SUBCMD_JOIN_GROUP, params).await
            } else {
                let mut results = Map::new();
                for gid in gids {
                    let params = map_mobile_err(
                        app,
                        session_gen,
                        build_join_group_params(
                            gid,
                            &answer,
                            join_src_i64 as i32,
                            pool_type,
                            "",
                        ),
                    )
                    .await?;
                    let resp = socket_checked(
                        app,
                        session_gen,
                        CMD_JOIN_GROUP,
                        SUBCMD_JOIN_GROUP,
                        params,
                    )
                    .await?;
                    results.insert(gid.to_string(), resp);
                }
                Ok(json!({ "results": results }))
            }
        }
        "delete_group_invite_box" => {
            let gids = parse_gids_i32(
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
            )?;
            let block = parse_bool_any(
                body,
                &["is_block", "block_future", "blockFutureInvite", "block"],
                false,
            )?;
            if gids.len() == 1 {
                let params = build_delete_group_invite_box_params(gids[0], block);
                socket_checked(
                    app,
                    session_gen,
                    CMD_DELETE_GROUP_INVITE_BOX,
                    SUBCMD_DELETE_GROUP_INVITE_BOX,
                    params,
                )
                .await
            } else {
                let mut results = Map::new();
                for gid in gids {
                    let params = build_delete_group_invite_box_params(gid, block);
                    let resp = socket_checked(
                        app,
                        session_gen,
                        CMD_DELETE_GROUP_INVITE_BOX,
                        SUBCMD_DELETE_GROUP_INVITE_BOX,
                        params,
                    )
                    .await?;
                    results.insert(gid.to_string(), resp);
                }
                Ok(json!({ "results": results }))
            }
        }
        "leave_group" => {
            let gid = parse_gid_i32(body)?;
            let silent = parse_bool_any(body, &["silent", "silentLeave", "silent_leave"], false)?;
            let prevent_add = parse_bool_any(
                body,
                &["prevent_add", "preventAdd", "preventAddGroup"],
                false,
            )?;
            let new_owner_uid = parse_optional_non_negative_uid_i32(
                body,
                &["new_owner_id", "newOwnerId", "newAdminId"],
            )?;
            let resp = if silent || prevent_add || new_owner_uid > 0 {
                let params = map_mobile_err(
                    app,
                    session_gen,
                    build_leave_group_v2_params(gid, new_owner_uid, prevent_add, silent),
                )
                .await?;
                socket_checked(
                    app,
                    session_gen,
                    CMD_LEAVE_GROUP_V2,
                    SUBCMD_LEAVE_GROUP_V2,
                    params,
                )
                .await?
            } else {
                let params = build_leave_group_params(gid);
                socket_checked(app, session_gen, CMD_LEAVE_GROUP, SUBCMD_LEAVE_GROUP, params)
                    .await?
            };
            cleanup_removed_group(app, gid, "leave_group").await;
            Ok(resp)
        }
        "disperse_group" => {
            let gid = parse_gid_i32(body)?;
            let params = build_disperse_group_params(gid);
            let resp = socket_checked(
                app,
                session_gen,
                CMD_DISPERSE_GROUP,
                SUBCMD_DISPERSE_GROUP,
                params,
            )
            .await?;
            cleanup_removed_group(app, gid, "disperse_group").await;
            Ok(resp)
        }
        _ => Err(error(
            StatusCode::NOT_IMPLEMENTED,
            "chua_ho_tro_dien_thoai",
        )),
    }
}

// ---------------------------------------------------------------------------
// Local cleanup & contact book helpers
// ---------------------------------------------------------------------------

fn remember_groups_in_book(app: &App, rows: &[Value]) {
    let book = app.zalo.mobile.contact_book();
    let id_map = app.zalo.mobile.id_map();
    for row in rows {
        let id = row.get("id").and_then(Value::as_str).unwrap_or("");
        let name = row.get("name").and_then(Value::as_str).unwrap_or("");
        if !id.is_empty() {
            let canonical = id_map.canonical_id(crate::mobile::id_map::IdKind::Group, id);
            book.add_group(&canonical, name);
        }
    }
}

async fn cleanup_removed_group(app: &App, gid: i32, reason: &str) {
    let gid_str = gid.to_string();
    let id_map = app.zalo.mobile.id_map();
    let canonical = id_map.canonical_id(crate::mobile::id_map::IdKind::Group, &gid_str);
    let mut aliases = id_map.alias_ids(crate::mobile::id_map::IdKind::Group, &gid_str);
    if aliases.is_empty() {
        aliases.push(gid_str.clone());
    }
    let book = app.zalo.mobile.contact_book();
    for alias in &aliases {
        book.remove_group(alias);
    }
    if let Some(ingress) = app.zalo.local_ingress() {
        let store = ingress.store.clone();
        let aliases_for_store = aliases;
        let _ = tokio::task::spawn_blocking(move || {
            for alias in &aliases_for_store {
                let _ = store.mark_group_left(alias);
            }
        })
        .await;
        let own = ingress.own_uid().to_owned();
        ingress.events.publish_for(
            &own,
            json!({
                "type": "thread_removed",
                "thread_type": "group",
                "thread_id": canonical,
                "reason": reason,
                "at": crate::auth::now(),
            }),
        );
    }
}

// ---------------------------------------------------------------------------
// Input parameter parsers (group-specific aliases & structures)
// ---------------------------------------------------------------------------

const GID_KEYS: &[&str] = &["group_id", "groupId", "grid", "thread_id"];

fn parse_clean_gid_i64(raw: &str, key: &str) -> Result<i64, Response> {
    let trimmed = raw.trim();
    let no_g = trimmed.strip_prefix('g').unwrap_or(trimmed);
    let bare = no_g.strip_suffix("_0").unwrap_or(no_g).trim();
    bare.parse::<i64>()
        .ok()
        .filter(|&n| n > 0)
        .ok_or_else(|| bad(&format!("{key} khong hop le")))
}

fn parse_gids_i64(body: &Value, keys: &[&str]) -> Result<Vec<i64>, Response> {
    let first_key = keys[0];
    let Some((key, val)) = keys.iter().find_map(|&k| {
        body.get(k)
            .filter(|v| !v.is_null() && *v != "")
            .map(|v| (k, v))
    }) else {
        return Err(bad(&format!("thieu {first_key}")));
    };
    let raw_items: Vec<String> = match val {
        Value::String(s) => s
            .split(',')
            .map(str::trim)
            .filter(|p| !p.is_empty())
            .map(str::to_owned)
            .collect(),
        Value::Number(n) => {
            let i = n
                .as_i64()
                .ok_or_else(|| bad(&format!("{key} khong hop le")))?;
            vec![i.to_string()]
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
                        let i = n
                            .as_i64()
                            .ok_or_else(|| bad("danh sach ID khong hop le"))?;
                        out.push(i.to_string());
                    }
                    _ => return Err(bad("danh sach ID khong hop le")),
                }
            }
            out
        }
        _ => return Err(bad("danh sach ID khong hop le")),
    };
    if raw_items.is_empty() {
        return Err(bad(&format!("thieu {key}")));
    }
    if raw_items.len() > 200 {
        return Err(bad("qua_nhieu_id"));
    }
    let mut seen = HashSet::with_capacity(raw_items.len());
    let mut out = Vec::with_capacity(raw_items.len());
    for item in raw_items {
        let id = parse_clean_gid_i64(&item, key)?;
        if seen.insert(id) {
            out.push(id);
        }
    }
    Ok(out)
}

fn parse_gids_i32(body: &Value, keys: &[&str]) -> Result<Vec<i32>, Response> {
    let gids = parse_gids_i64(body, keys)?;
    gids.into_iter()
        .map(|n| i32::try_from(n).map_err(|_| bad(&format!("{} vuot qua gioi han", keys[0]))))
        .collect()
}

fn parse_gid_i32(body: &Value) -> Result<i32, Response> {
    parse_optional_gid_i32(body)?.ok_or_else(|| bad("thieu group_id"))
}

fn parse_optional_gid_i32(body: &Value) -> Result<Option<i32>, Response> {
    let Some((key, val)) = GID_KEYS.iter().find_map(|&k| {
        body.get(k)
            .filter(|v| !v.is_null() && *v != "")
            .map(|v| (k, v))
    }) else {
        return Ok(None);
    };
    let n = match val {
        Value::Number(num) => num
            .as_i64()
            .filter(|&v| v > 0)
            .ok_or_else(|| bad(&format!("{key} khong hop le")))?,
        Value::String(s) => {
            let trimmed = s.trim();
            if trimmed.is_empty() {
                return Ok(None);
            }
            parse_clean_gid_i64(trimmed, key)?
        }
        _ => return Err(bad(&format!("{key} phai la chuoi hoac so"))),
    };
    let gid = i32::try_from(n).map_err(|_| bad(&format!("{key} vuot qua gioi han")))?;
    Ok(Some(gid))
}

fn parse_uid_i32(body: &Value, keys: &[&str]) -> Result<i32, Response> {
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
            .filter(|&v| v > 0)
            .ok_or_else(|| bad(&format!("{key} khong hop le")))?,
        Value::String(s) => {
            let trimmed = s.trim();
            if trimmed.is_empty() {
                return Err(bad(&format!("thieu {key}")));
            }
            let bare = trimmed.strip_suffix("_0").unwrap_or(trimmed).trim();
            bare.parse::<i64>()
                .ok()
                .filter(|&v| v > 0)
                .ok_or_else(|| bad(&format!("{key} khong hop le")))?
        }
        _ => return Err(bad(&format!("{key} phai la chuoi hoac so"))),
    };
    i32::try_from(n).map_err(|_| bad(&format!("{key} vuot qua gioi han")))
}

fn parse_optional_non_negative_uid_i32(body: &Value, keys: &[&str]) -> Result<i32, Response> {
    let Some((key, val)) = keys.iter().find_map(|&k| {
        body.get(k)
            .filter(|v| !v.is_null() && *v != "")
            .map(|v| (k, v))
    }) else {
        return Ok(0);
    };
    let n = match val {
        Value::Number(num) => num
            .as_i64()
            .filter(|&v| v >= 0)
            .ok_or_else(|| bad(&format!("{key} khong hop le")))?,
        Value::String(s) => {
            let trimmed = s.trim();
            if trimmed.is_empty() {
                return Ok(0);
            }
            let bare = trimmed.strip_suffix("_0").unwrap_or(trimmed).trim();
            bare.parse::<i64>()
                .ok()
                .filter(|&v| v >= 0)
                .ok_or_else(|| bad(&format!("{key} khong hop le")))?
        }
        _ => return Err(bad(&format!("{key} phai la chuoi hoac so"))),
    };
    i32::try_from(n).map_err(|_| bad(&format!("{key} vuot qua gioi han")))
}

fn parse_optional_ids_i32(body: &Value, keys: &[&str]) -> Result<Vec<i32>, Response> {
    let Some((_, val)) = keys
        .iter()
        .find_map(|&k| body.get(k).filter(|v| !v.is_null()).map(|v| (k, v)))
    else {
        return Ok(Vec::new());
    };
    match val {
        Value::String(s) if s.trim().is_empty() => Ok(Vec::new()),
        Value::Array(arr) if arr.is_empty() => Ok(Vec::new()),
        _ => parse_ids_i32(body, keys),
    }
}

fn parse_optional_i16_list(body: &Value, keys: &[&str]) -> Result<Vec<i16>, Response> {
    let Some((key, val)) = keys
        .iter()
        .find_map(|&k| body.get(k).filter(|v| !v.is_null()).map(|v| (k, v)))
    else {
        return Ok(Vec::new());
    };
    let arr = match val {
        Value::Array(items) => items,
        Value::String(s) if s.trim().is_empty() => return Ok(Vec::new()),
        _ => return Err(bad(&format!("{key} phai la mang so nguyen"))),
    };
    let mut out = Vec::with_capacity(arr.len());
    for item in arr {
        let n = match item {
            Value::Number(num) => num
                .as_i64()
                .ok_or_else(|| bad(&format!("{key} khong hop le")))?,
            Value::String(s) => s
                .trim()
                .parse::<i64>()
                .map_err(|_| bad(&format!("{key} khong hop le")))?,
            _ => return Err(bad(&format!("{key} khong hop le"))),
        };
        let v = i16::try_from(n).map_err(|_| bad(&format!("{key} vuot qua gioi han")))?;
        out.push(v);
    }
    Ok(out)
}

fn parse_optional_str_list(body: &Value, keys: &[&str]) -> Result<Vec<String>, Response> {
    let Some((_, val)) = keys
        .iter()
        .find_map(|&k| body.get(k).filter(|v| !v.is_null()).map(|v| (k, v)))
    else {
        return Ok(Vec::new());
    };
    match val {
        Value::String(s) if s.trim().is_empty() => Ok(Vec::new()),
        Value::Array(arr) if arr.is_empty() => Ok(Vec::new()),
        _ => parse_str_list(body, keys),
    }
}

fn parse_optional_bool(body: &Value, keys: &[&str]) -> Result<Option<bool>, Response> {
    let Some(&key) = keys
        .iter()
        .find(|&&k| body.get(k).is_some_and(|v| !v.is_null() && *v != ""))
    else {
        return Ok(None);
    };
    parse_bool_default(body, key, false).map(Some)
}

fn parse_bool_any(body: &Value, keys: &[&str], default: bool) -> Result<bool, Response> {
    Ok(parse_optional_bool(body, keys)?.unwrap_or(default))
}

fn parse_group_setting_changes(body: &Value) -> Result<Vec<(&'static str, i16, bool)>, Response> {
    let collect_from = |obj: &Map<String, Value>| -> Result<Vec<(&'static str, i16, bool)>, Response> {
        let mut out = Vec::new();
        let val_obj = Value::Object(obj.clone());
        for &(key, setting_id) in GROUP_SETTING_MAP {
            if obj.get(key).is_some_and(|v| !v.is_null() && *v != "") {
                let enabled = parse_bool_default(&val_obj, key, false)?;
                out.push((key, setting_id, enabled));
            }
        }
        if !out.iter().any(|&(_, id, _)| id == 9)
            && obj.get("lockSetNickname").is_some_and(|v| !v.is_null() && *v != "")
        {
            let enabled = parse_bool_default(&val_obj, "lockSetNickname", false)?;
            out.push(("lockSetNickname", 9, enabled));
        }
        Ok(out)
    };

    if let Some(obj) = body.as_object() {
        let top = collect_from(obj)?;
        if !top.is_empty() {
            return Ok(top);
        }
        if let Some(nested) = obj
            .get("options")
            .or_else(|| obj.get("settings"))
            .and_then(Value::as_object)
        {
            let inner = collect_from(nested)?;
            if !inner.is_empty() {
                return Ok(inner);
            }
        }
    }
    Err(bad("can it nhat mot cai dat nhom"))
}

fn parse_review_pending_request(body: &Value) -> Result<(i32, Vec<i32>, bool), Response> {
    let gid = parse_gid_i32(body)?;
    let payload_owned: Value;
    let source = if let Some(pv) = body.get("payload").filter(|v| !v.is_null() && *v != "") {
        match pv {
            Value::Object(_) => pv,
            Value::String(s) => {
                let trimmed = s.trim();
                if trimmed.is_empty() {
                    return Err(bad("thieu payload"));
                }
                payload_owned = serde_json::from_str::<Value>(trimmed)
                    .ok()
                    .filter(Value::is_object)
                    .ok_or_else(|| bad("payload phai la object JSON"))?;
                &payload_owned
            }
            _ => return Err(bad("payload phai la object JSON")),
        }
    } else {
        body
    };

    let members_val = ["members", "member_ids", "member_id", "user_ids", "user_id", "ids"]
        .iter()
        .find_map(|k| {
            source
                .get(*k)
                .or_else(|| body.get(*k))
                .filter(|v| !v.is_null() && *v != "")
        })
        .ok_or_else(|| bad("thieu members"))?;

    let mut raw_uids = Vec::new();
    let parse_member_item = |item: &Value| -> Result<String, Response> {
        match item {
            Value::String(s) => {
                let t = s.trim();
                if t.is_empty() {
                    Err(bad("members khong hop le"))
                } else {
                    Ok(t.to_owned())
                }
            }
            Value::Number(n) => n
                .as_i64()
                .map(|i| i.to_string())
                .ok_or_else(|| bad("members khong hop le")),
            Value::Object(obj) => ["uid", "userId", "user_id", "id"]
                .iter()
                .find_map(|k| match obj.get(*k) {
                    Some(Value::String(s)) => {
                        let t = s.trim();
                        (!t.is_empty()).then(|| t.to_owned())
                    }
                    Some(Value::Number(n)) => n.as_i64().map(|i| i.to_string()),
                    _ => None,
                })
                .ok_or_else(|| bad("members khong hop le")),
            _ => Err(bad("members khong hop le")),
        }
    };

    match members_val {
        Value::Array(arr) => {
            for item in arr {
                raw_uids.push(parse_member_item(item)?);
            }
        }
        Value::String(s) => {
            let trimmed = s.trim();
            if trimmed.starts_with('[') {
                let arr: Vec<Value> =
                    serde_json::from_str(trimmed).map_err(|_| bad("members phai la danh sach"))?;
                for item in &arr {
                    raw_uids.push(parse_member_item(item)?);
                }
            } else {
                for part in trimmed.split(',').map(str::trim).filter(|p| !p.is_empty()) {
                    raw_uids.push(part.to_owned());
                }
            }
        }
        Value::Number(n) => {
            let i = n.as_i64().ok_or_else(|| bad("members khong hop le"))?;
            raw_uids.push(i.to_string());
        }
        _ => return Err(bad("members phai la danh sach")),
    }

    if raw_uids.is_empty() {
        return Err(bad("thieu members"));
    }
    if raw_uids.len() > 200 {
        return Err(bad("qua_nhieu_id"));
    }

    let mut seen = HashSet::with_capacity(raw_uids.len());
    let mut uids = Vec::with_capacity(raw_uids.len());
    for raw in raw_uids {
        let bare = raw.strip_suffix("_0").unwrap_or(&raw).trim();
        let uid = bare
            .parse::<i64>()
            .ok()
            .and_then(|n| if n > 0 { i32::try_from(n).ok() } else { None })
            .ok_or_else(|| bad("members khong hop le"))?;
        if seen.insert(uid) {
            uids.push(uid);
        }
    }

    let is_approve = match parse_optional_bool(source, &["is_approve", "isApprove"])? {
        Some(v) => v,
        None => parse_optional_bool(body, &["is_approve", "isApprove"])?
            .ok_or_else(|| bad("thieu is_approve"))?,
    };

    Ok((gid, uids, is_approve))
}
