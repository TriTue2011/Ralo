//! Mobile-mode dispatch for the remaining `/api/svc/{action}` domains:
//! Cloud/ZFamily, Backup/Sync Media, OA/Business/Catalog/Auto-Reply/Bank,
//! Extended Profile/Avatar/Bio/Lang/QR, Extended Friends/Contacts/Presence, and Device/Report/Upload.

use std::{
    collections::{BTreeMap, HashSet},
    sync::Arc,
};

use axum::{
    Json,
    extract::Request,
    http::{StatusCode, header},
    response::{IntoResponse, Response},
};
use serde_json::{Map, Value, json};

use super::super::{
    App, authenticated, error,
    attachment::{self, MAX_PHOTO},
    send::{self, bad},
    upload_policy,
};
use crate::mobile::{
    biz_catalog::*,
    cloud_sync::*,
    constants::{DEFAULT_DEVICE_TYPE, ERR_FEMC_INVALID_SESSION, ERR_SESSION_EXPIRED},
    contacts::{CMD_SINGLE_PROFILE, SUBCMD_SINGLE_PROFILE, build_single_profile_socket_params},
    crypto::extract_zcid_identity,
    login::MobileError,
    personal::{
        CMD_FIND_USER_PHONE, CMD_FRIEND_RECOMMENDS, CMD_SETTING_APP,
        SUBCMD_FIND_USER_PHONE, SUBCMD_FRIEND_RECOMMENDS, SUBCMD_SETTING_APP,
        build_find_user_phone_params, build_friend_recommends_params,
        build_update_app_setting_params, check_inner_code, http_get_signed_hosts,
        http_post_encrypted_hosts, normalize_block_list, normalize_friend_recommends,
        normalize_my_profile, normalize_phone_lookup, normalize_profile_obj, resolve_alias_hosts,
        resolve_friend_hosts, resolve_tapi_hosts, unwrap_socket_value,
    },
    profile_friends::*,
    session::MobileSession,
    upload::{ChatUploadKind, upload_chat_media},
};

/// 69 hành động bổ sung chạy qua phiên Điện thoại (khớp bảng capability `account_mode.rs`).
pub(super) const ACTIONS: &[&str] = &[
    // Cloud, ZFamily, Backup & Sync Media (14)
    "get_cloud_viewer_key",
    "get_family_viewer_key",
    "get_cloud_info",
    "get_cloud_settings",
    "get_usage_my_cloud",
    "get_usage_z_cloud",
    "get_family_usage",
    "submit_cloud_media_ext_info",
    "get_cloud_download_urls",
    "get_family_profile",
    "reset_cloud_queue",
    "verify_cloud_media",
    "get_backup_msg_info",
    "submit_sync_media_actions",
    // OA, Business, Catalog/Product, Auto-Reply & Bank (22)
    "get_o_a_profile",
    "block_o_a",
    "unblock_o_a",
    "get_biz_account",
    "get_catalog_list",
    "create_catalog",
    "update_catalog",
    "delete_catalog",
    "get_product_catalog_list",
    "get_product_detail",
    "create_product_catalog",
    "update_product_catalog",
    "delete_product_catalog",
    "delete_single_product",
    "get_auto_reply_list",
    "create_auto_reply",
    "update_auto_reply",
    "delete_auto_reply",
    "create_bank_account",
    "get_list_bank",
    "send_bank_card",
    "upload_product_photo",
    // Extended Profile, Avatar, Bio, Language & QR (12)
    "fetch_account_info",
    "get_mini_profile",
    "get_profile_extra",
    "get_profile_verification_status",
    "update_profile_bio",
    "update_lang",
    "sync_profiles",
    "delete_avatar",
    "get_avatar_url_profile",
    "get_full_avatar",
    "get_q_r",
    "get_multi_user_q_r_codes",
    // Extended Friends, Contacts, Presence & Recommendations (15)
    "get_alias_list_v2",
    "get_block_friends",
    "get_close_friends",
    "update_close_friend",
    "get_friend_onlines",
    "get_friend_recommendations",
    "remove_friend_recommendation",
    "remove_friend_recommendation_v2",
    "get_friend_request_status",
    "get_last_read_contact_tab",
    "read_contact_tab",
    "get_multi_users_by_phones",
    "get_phonebook_v2",
    "verify_friend",
    "find_user_by_username",
    // Device, Report, Active Status & Upload Attachment (4)
    "get_list_device",
    "send_report",
    "update_active_status",
    "upload_attachment",
    // Global ID Mapping (2)
    "encrypt_gids",
    "decrypt_gids",
];

const BLOCKED_UPLOAD_SOURCE_KEYS: &[&str] = &[
    "path",
    "file_path",
    "filePath",
    "filepath",
    "url",
    "file_url",
    "fileUrl",
    "source_url",
    "sourceUrl",
];

const MAX_VERIFY_FRIEND_BATCH: usize = 200;
const MAX_MULTI_PHONE_BATCH: usize = 20;
const MAX_PRODUCT_SCAN_CATALOGS: usize = 20;
const MAX_PRODUCT_SCAN_PAGES: usize = 10;

pub(super) fn clear_viewer_cache_for_uid(uid: &str) {
    clear_cloud_viewer_cache_for_uid(uid);
}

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

    if action == "upload_attachment" {
        return match handle_upload_attachment(app, session_gen, &session, request).await {
            Ok(data) => Json(json!({ "ok": true, "action": action, "data": data })).into_response(),
            Err(resp) => resp,
        };
    }
    if action == "upload_product_photo" {
        return match handle_upload_product_photo(app, session_gen, &session, request).await {
            Ok(data) => Json(json!({ "ok": true, "action": action, "data": data })).into_response(),
            Err(resp) => resp,
        };
    }

    let body = match send::body(request).await {
        Ok(v) => v,
        Err(e) => return e,
    };
    match execute(app, action, session_gen, session, &body).await {
        Ok(data) => Json(json!({ "ok": true, "action": action, "data": data })).into_response(),
        Err(resp) => resp,
    }
}

async fn read_validated_upload_file(
    request: Request,
) -> Result<(std::collections::HashMap<String, String>, String, attachment::Part), Response> {
    let is_multipart = request
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .map(str::trim_start)
        .is_some_and(|v| {
            let bytes = v.as_bytes();
            bytes.len() >= 19
                && bytes[..19].eq_ignore_ascii_case(b"multipart/form-data")
                && matches!(bytes.get(19), None | Some(b';') | Some(b' ') | Some(b'\t'))
        });
    if !is_multipart {
        return Err(bad("chi_nhan_upload_multipart"));
    }

    let mut att = attachment::read(request).await?;
    for key in BLOCKED_UPLOAD_SOURCE_KEYS {
        if att.fields.get(*key).is_some_and(|v| !v.trim().is_empty()) {
            return Err(bad("khong_nhan_duong_dan_hoac_url_ngoai"));
        }
    }

    let Some(file) = att.files.remove("file") else {
        return Err(bad("thieu file (field 'file')"));
    };
    if file.data.is_empty() {
        return Err(bad("file rong (0 byte)"));
    }
    let clean_name = clean_upload_filename(&file.filename)?;
    Ok((att.fields, clean_name, file))
}

fn validate_photo_bytes(data: &[u8], mime: &str) -> Result<(), Response> {
    if data.len() > MAX_PHOTO {
        return Err(bad("anh qua lon"));
    }
    if !matches!(
        crate::zalo::image_size::format(data),
        Some("jpg" | "png" | "webp")
    ) {
        return Err(bad("file khong phai anh that (JPEG/PNG/WebP)"));
    }
    upload_policy::validate_image_mime(mime).map_err(bad)?;
    Ok(())
}

async fn handle_upload_attachment(
    app: &App,
    session_gen: u64,
    session: &MobileSession,
    request: Request,
) -> Result<Value, Response> {
    let (fields, clean_name, file) = read_validated_upload_file(request).await?;
    let ext = upload_policy::extension_of(&clean_name);
    if matches!(ext.as_str(), "jpg" | "jpeg" | "png" | "webp") {
        validate_photo_bytes(&file.data, &file.mime)?;
    } else {
        upload_policy::validate_file_part(&clean_name, &file.mime).map_err(bad)?;
    }

    let is_group = match fields
        .get("type")
        .map(|s| s.trim().to_ascii_lowercase())
        .as_deref()
        .unwrap_or("")
    {
        "" | "user" | "0" => false,
        "group" | "1" => true,
        _ => return Err(bad("type phai la user|group")),
    };

    let thread_raw = fields
        .get("thread_id")
        .or_else(|| fields.get("threadId"))
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .ok_or_else(|| bad("thieu thread_id"))?;
    let id_kind = if is_group {
        crate::mobile::id_map::IdKind::Group
    } else {
        crate::mobile::id_map::IdKind::User
    };
    let wire = app.zalo.mobile.id_map().wire_mobile_id(id_kind, thread_raw);
    let resolved = if crate::mobile::id_map::is_pc_id(&wire) {
        let own_uid = app
            .zalo
            .local_ingress()
            .map(|ing| ing.own_uid().to_owned())
            .or_else(|| app.zalo.active_uid());
        if !is_group
            && own_uid.as_deref().map(str::trim) == Some(thread_raw)
            && session.uid > 0
        {
            session.uid.to_string()
        } else {
            return Err(error(StatusCode::CONFLICT, "chua_anh_xa_id_dien_thoai"));
        }
    } else {
        wire
    };
    let tid32 = resolved
        .trim()
        .parse::<i32>()
        .ok()
        .filter(|&n| n > 0)
        .ok_or_else(|| bad("thread_id phai la so nguyen duong"))?;
    let tid = i64::from(tid32);

    let upload_kind = if matches!(ext.as_str(), "jpg" | "jpeg" | "png" | "webp") {
        ChatUploadKind::Photo
    } else if matches!(ext.as_str(), "mp4" | "mov" | "m4v" | "webm" | "mkv" | "3gp") {
        ChatUploadKind::Video
    } else if matches!(ext.as_str(), "aac" | "m4a" | "ogg" | "amr" | "mp3" | "wav") {
        ChatUploadKind::Voice
    } else {
        ChatUploadKind::File
    };
    let (w, h) = if matches!(upload_kind, ChatUploadKind::Photo) {
        crate::zalo::image_size::image_size(&file.data)
    } else {
        (0, 0)
    };

    let dest_id = if !is_group && tid == session.uid && session.send_to_me_id > 0 {
        session.send_to_me_id
    } else {
        tid
    };

    let client = mobile_http_client(app, session_gen).await?;
    let uploaded = match upload_chat_media(
        &client,
        session,
        &file.data,
        &clean_name,
        dest_id,
        is_group,
        upload_kind,
        w,
        h,
        None,
        Some((&app.zalo.mobile, session_gen)),
    )
    .await
    {
        Ok(uploaded) => uploaded,
        Err(e) => return Err(mobile_error_response(app, session_gen, e).await),
    };

    let file_type = match upload_kind {
        ChatUploadKind::Photo => "image",
        ChatUploadKind::Voice => "voice",
        ChatUploadKind::Video => "video",
        ChatUploadKind::File => "others",
    };
    let mut entry = json!({
        "fileType": file_type,
        "fileName": clean_name,
        "totalSize": file.data.len(),
        "width": w,
        "height": h,
        "finished": 1,
        "raw": uploaded.raw,
    });
    if matches!(upload_kind, ChatUploadKind::Photo) {
        entry["normalUrl"] = json!(uploaded.url);
        entry["hdUrl"] = json!(uploaded.url);
        entry["thumbUrl"] = json!(if uploaded.thumb_url.is_empty() {
            uploaded.url.clone()
        } else {
            uploaded.thumb_url.clone()
        });
    } else {
        entry["fileUrl"] = json!(uploaded.url);
        if matches!(upload_kind, ChatUploadKind::Video) && !uploaded.thumb_url.is_empty() {
            entry["thumbUrl"] = json!(uploaded.thumb_url);
        }
        if !uploaded.m4a_url.is_empty() {
            entry["m4aUrl"] = json!(uploaded.m4a_url);
        }
    }
    Ok(json!([entry]))
}

async fn handle_upload_product_photo(
    app: &App,
    session_gen: u64,
    session: &MobileSession,
    request: Request,
) -> Result<Value, Response> {
    let (_, clean_name, file) = read_validated_upload_file(request).await?;
    if upload_policy::is_blocked_exec_ext(&upload_policy::extension_of(&clean_name)) {
        return Err(bad("dinh_dang_tep_bi_chan"));
    }
    validate_photo_bytes(&file.data, &file.mime)?;

    let (w, h) = crate::zalo::image_size::image_size(&file.data);
    let dest_id = if session.send_to_me_id > 0 {
        session.send_to_me_id
    } else {
        session.uid
    };

    let client = mobile_http_client(app, session_gen).await?;
    let uploaded = match upload_chat_media(
        &client,
        session,
        &file.data,
        &clean_name,
        dest_id,
        false,
        ChatUploadKind::Photo,
        w,
        h,
        None,
        Some((&app.zalo.mobile, session_gen)),
    )
    .await
    {
        Ok(uploaded) => uploaded,
        Err(e) => return Err(mobile_error_response(app, session_gen, e).await),
    };

    let thumb = if uploaded.thumb_url.is_empty() {
        uploaded.url.clone()
    } else {
        uploaded.thumb_url.clone()
    };
    Ok(json!({
        "normalUrl": uploaded.url,
        "hdUrl": uploaded.url,
        "thumbUrl": thumb,
        "org": uploaded.url,
        "hd": uploaded.url,
        "thumb": thumb,
        "fileName": clean_name,
        "totalSize": file.data.len(),
        "width": w,
        "height": h,
        "raw": uploaded.raw,
    }))
}

fn clean_upload_filename(raw: &str) -> Result<String, Response> {
    if raw.bytes().any(|b| b < 0x20 || b == 0x7f) {
        return Err(bad("ten_file_khong_hop_le"));
    }
    let base = raw.rsplit(['/', '\\']).next().unwrap_or("").trim();
    if base.is_empty() || base == "." || base == ".." || base.chars().count() > 255 {
        return Err(bad("ten_file_khong_hop_le"));
    }
    Ok(base.to_owned())
}

async fn execute(
    app: &App,
    action: &str,
    session_gen: u64,
    session: MobileSession,
    body: &Value,
) -> Result<Value, Response> {
    match action {
        // -------------------------------------------------------------------
        // Cloud, ZFamily, Backup & Sync Media
        // -------------------------------------------------------------------
        "get_cloud_viewer_key" => {
            let force = parse_bool_any(body, &["force_refresh", "forceRefresh"], false)?;
            let client = mobile_http_client(app, session_gen).await?;
            http_res(app, session_gen, fetch_cloud_viewer_key(&client, &session, force).await).await
        }
        "get_family_viewer_key" => {
            let force = parse_bool_any(body, &["force_refresh", "forceRefresh"], false)?;
            let client = mobile_http_client(app, session_gen).await?;
            let mut val = http_res(
                app,
                session_gen,
                fetch_cloud_viewer_key(&client, &session, force).await,
            )
            .await?;
            if let Some(obj) = val.as_object_mut() {
                if let Some(key) = obj
                    .get("cloud_viewer_key")
                    .or_else(|| obj.get("viewer_key"))
                    .or_else(|| obj.get("key"))
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned)
                {
                    obj.insert("viewer_key".to_owned(), Value::String(key.clone()));
                    obj.insert("cloud_viewer_key".to_owned(), Value::String(key.clone()));
                    obj.insert("family_viewer_key".to_owned(), Value::String(key));
                }
            }
            Ok(val)
        }
        "get_cloud_info" => {
            let force = parse_bool_any(body, &["forceRefresh", "force_refresh"], false)?;
            let trigger_source = optional_str(body, &["trigger_source", "triggerSource"]).unwrap_or_default();
            let client = mobile_http_client(app, session_gen).await?;
            http_res(app, session_gen, get_cloud_info(&client, &session, &trigger_source, force).await).await
        }
        "get_cloud_settings" => {
            let force = parse_bool_any(body, &["forceRefresh", "force_refresh"], false)?;
            let client = mobile_http_client(app, session_gen).await?;
            http_res(app, session_gen, get_cloud_settings(&client, &session, force).await).await
        }
        "get_usage_my_cloud" => {
            let force = parse_bool_any(body, &["forceRefresh", "force_refresh"], false)?;
            let client = mobile_http_client(app, session_gen).await?;
            http_res(app, session_gen, get_usage_my_cloud(&client, &session, force).await).await
        }
        "get_usage_z_cloud" => {
            let force = parse_bool_any(body, &["forceRefresh", "force_refresh"], false)?;
            let client = mobile_http_client(app, session_gen).await?;
            http_res(app, session_gen, get_usage_z_cloud(&client, &session, force).await).await
        }
        "get_family_usage" => {
            let force = parse_bool_any(body, &["forceRefresh", "force_refresh"], false)?;
            let client = mobile_http_client(app, session_gen).await?;
            http_res(app, session_gen, get_family_usage(&client, &session, force).await).await
        }
        "submit_cloud_media_ext_info" => {
            let src = unwrap_params_obj(body);
            let info_val = src
                .get("info")
                .or_else(|| body.get("info"))
                .ok_or_else(|| bad("thieu info (phai la mang)"))?;
            let info_arr: Vec<Value> = match info_val {
                Value::Array(arr) => arr.clone(),
                Value::String(s) => {
                    let trimmed = s.trim();
                    if trimmed.is_empty() {
                        return Err(bad("info khong duoc rong"));
                    }
                    serde_json::from_str::<Vec<Value>>(trimmed)
                        .map_err(|_| bad("info phai la mang JSON"))?
                }
                _ => return Err(bad("info phai la mang JSON")),
            };
            if info_arr.is_empty() {
                return Err(bad("info khong duoc rong"));
            }
            if info_arr.len() > 200 {
                return Err(bad("qua_nhieu_phan_tu"));
            }
            let force = if has_non_empty_any(src, &["forceRefresh", "force_refresh"]) {
                parse_bool_any(src, &["forceRefresh", "force_refresh"], false)?
            } else {
                parse_bool_any(body, &["forceRefresh", "force_refresh"], false)?
            };
            let client = mobile_http_client(app, session_gen).await?;
            http_res(
                app,
                session_gen,
                submit_cloud_media_ext_info(&client, &session, &info_arr, force).await,
            )
            .await
        }
        "get_cloud_download_urls" => {
            let noise_ids = parse_string_list(body, &["listNoiseIds", "list_noise_ids", "noiseIds"], 200)?;
            let force = parse_bool_any(body, &["forceRefresh", "force_refresh"], false)?;
            let client = mobile_http_client(app, session_gen).await?;
            http_res(app, session_gen, get_cloud_download_urls(&client, &session, &noise_ids, force).await).await
        }
        "get_family_profile" => {
            let force = parse_bool_any(body, &["forceRefresh", "force_refresh"], false)?;
            let client = mobile_http_client(app, session_gen).await?;
            http_res(app, session_gen, get_family_profile(&client, &session, force).await).await
        }
        "reset_cloud_queue" => {
            require_confirm(body)?;
            let force = parse_bool_any(body, &["forceRefresh", "force_refresh"], false)?;
            let client = mobile_http_client(app, session_gen).await?;
            http_res(app, session_gen, reset_cloud_queue(&client, &session, force).await).await
        }
        "verify_cloud_media" => {
            let force = parse_bool_any(body, &["forceRefresh", "force_refresh"], false)?;
            let opts = body.get("options").filter(|v| v.is_object()).unwrap_or(body);
            let load_type = optional_str(opts, &["load_type", "loadType"]).unwrap_or_else(|| "1".to_owned());
            let last_noise_id = optional_str(opts, &["last_noise_id", "lastNoiseId"]);
            let list_noise_ids = parse_optional_string_list(opts, &["list_noise_ids", "listNoiseIds", "noiseIds"], 200)?;
            let tracking_source = optional_str(opts, &["tracking_source", "verifySource"])
                .unwrap_or_else(|| "0".to_owned());
            let client = mobile_http_client(app, session_gen).await?;
            http_res(
                app,
                session_gen,
                verify_cloud_media(
                    &client,
                    &session,
                    &load_type,
                    last_noise_id.as_deref(),
                    &list_noise_ids,
                    &tracking_source,
                    force,
                )
                .await,
            )
            .await
        }
        "get_backup_msg_info" => {
            let dev_type = match body
                .get("device_type")
                .or_else(|| body.get("deviceType"))
                .filter(|v| !v.is_null() && *v != "")
            {
                None => None,
                Some(v) => {
                    let n = match v {
                        Value::Number(num) => num
                            .as_i64()
                            .ok_or_else(|| bad("device_type khong hop le"))?,
                        Value::String(s) => s
                            .trim()
                            .parse::<i64>()
                            .map_err(|_| bad("device_type khong hop le"))?,
                        _ => return Err(bad("device_type phai la so (1 hoac 2)")),
                    };
                    match n {
                        1 => Some(1_u8),
                        2 => Some(2_u8),
                        _ => return Err(bad("device_type chi nhan 1 (Android) hoac 2 (iOS)")),
                    }
                }
            };
            let client = mobile_http_client(app, session_gen).await?;
            http_res(
                app,
                session_gen,
                get_backup_msg_info_with_device(&client, &session, dev_type).await,
            )
            .await
        }
        "submit_sync_media_actions" => {
            let arr = body
                .get("syncList")
                .or_else(|| body.get("sync_list"))
                .and_then(Value::as_array)
                .ok_or_else(|| bad("thieu syncList (phai la mang)"))?;
            if arr.is_empty() {
                return Err(bad("syncList khong duoc rong"));
            }
            let client = mobile_http_client(app, session_gen).await?;
            http_res(app, session_gen, submit_sync_media_actions(&client, &session, arr).await).await
        }

        // -------------------------------------------------------------------
        // OA, Business, Catalog/Product, Auto-Reply & Bank
        // -------------------------------------------------------------------
        "get_o_a_profile" => {
            let oa_id = parse_positive_i32(body, &["oa_id", "oaId", "thread_id"])?;
            let prof_params = build_oa_profile_params(oa_id, 0);
            let prof_raw = socket_checked(app, session_gen, CMD_OA_PROFILE, SUBCMD_OA_PROFILE, prof_params).await?;
            let detail_params = build_oa_detail_params(oa_id);
            let detail_raw = socket_checked(app, session_gen, CMD_OA_DETAIL, SUBCMD_OA_DETAIL, detail_params).await.ok();
            let norm = normalize_oa_profile(&prof_raw, detail_raw.as_ref(), oa_id);
            let raw_id = crate::zalo::cursor::text(&norm["uid"]);
            let id_str = if raw_id.is_empty() {
                oa_id.to_string()
            } else {
                raw_id
            };
            let canon_id = app
                .zalo
                .mobile
                .id_map()
                .canonical_id(crate::mobile::id_map::IdKind::User, &id_str);
            let raw_name = crate::zalo::cursor::text(&norm["displayName"]);
            let name = if raw_name.is_empty() {
                crate::zalo::cursor::text(&norm["username"])
            } else {
                raw_name
            };
            let avatar = crate::zalo::cursor::text(&norm["avatar"]);
            if !name.is_empty() || !avatar.is_empty() {
                let mut row = json!({
                    "id": canon_id,
                    "name": name,
                    "avatar": avatar,
                });
                let mut meta = crate::zalo::contacts::classify_contact_meta(&norm, false, false);
                if norm["is_oa"] == true || oa_id > 0 {
                    meta.merge(&crate::zalo::contacts::ContactMeta::oa());
                }
                meta.attach_to_value(&mut row);
                app.zalo.mobile.contact_book().update_profiles(&[row]);
            }
            Ok(norm)
        }
        "block_o_a" => {
            require_confirm(body)?;
            let oa_id = parse_positive_i32(body, &["oaId", "oa_id"])?;
            let params = build_block_oa_params(oa_id);
            socket_checked(app, session_gen, CMD_BLOCK_OA, SUBCMD_BLOCK_OA, params).await?;
            Ok(json!({ "oa_id": oa_id.to_string(), "blocked": true }))
        }
        "unblock_o_a" => {
            require_confirm(body)?;
            let oa_id = parse_positive_i32(body, &["oaId", "oa_id"])?;
            let params = build_unblock_oa_params(oa_id);
            socket_checked(app, session_gen, CMD_UNBLOCK_OA, SUBCMD_UNBLOCK_OA, params).await?;
            Ok(json!({ "oa_id": oa_id.to_string(), "blocked": false }))
        }
        "get_biz_account" => {
            let uid = parse_positive_i32(body, &["friendId", "friend_id", "user_id", "uid"])?;
            let params = build_biz_profile_params(uid);
            let raw = socket_checked(app, session_gen, CMD_BIZ_SINGLE_PROFILE, SUBCMD_BIZ_SINGLE_PROFILE, params).await?;
            Ok(normalize_biz_account(&raw, uid))
        }
        "get_catalog_list" => {
            let limit = parse_i32_default(body, &["limit"], 20, 1, 200)?;
            let last_id = parse_last_id_opt(body, &["lastProductId", "last_id"])?;
            let version = parse_i32_default(body, &["version", "versionListCatalog"], 0, 0, i32::MAX)?;
            let params = build_catalog_list_params(version, last_id, limit);
            socket_catalog_checked(
                app,
                session_gen,
                "get_catalog_list",
                CMD_CATALOG_LIST,
                SUBCMD_CATALOG_LIST,
                params,
            )
            .await
        }
        "create_catalog" => {
            let name = required_text_any(body, &["catalogName", "catalog_name", "name"])?;
            let version = parse_i32_default(body, &["version", "versionListCatalog"], 0, 0, i32::MAX)?;
            let params = build_catalog_create_params(version, &name);
            socket_catalog_checked(
                app,
                session_gen,
                "create_catalog",
                CMD_CATALOG_CREATE,
                SUBCMD_CATALOG_CREATE,
                params,
            )
            .await
        }
        "update_catalog" => {
            let catalog_id = parse_positive_i64(body, &["catalogId", "catalog_id"])?;
            let name = required_text_any(body, &["catalogName", "catalog_name", "name"])?;
            let version = parse_i32_default(body, &["version", "versionListCatalog"], 0, 0, i32::MAX)?;
            let params = build_catalog_update_params(version, catalog_id, &name);
            socket_catalog_checked(
                app,
                session_gen,
                "update_catalog",
                CMD_CATALOG_UPDATE,
                SUBCMD_CATALOG_UPDATE,
                params,
            )
            .await
        }
        "delete_catalog" => {
            require_confirm(body)?;
            let catalog_id = parse_positive_i64(body, &["catalogId", "catalog_id"])?;
            let version = parse_i32_default(body, &["version", "versionListCatalog"], 0, 0, i32::MAX)?;
            let params = build_catalog_delete_params(version, catalog_id);
            socket_catalog_checked(
                app,
                session_gen,
                "delete_catalog",
                CMD_CATALOG_DELETE,
                SUBCMD_CATALOG_DELETE,
                params,
            )
            .await
        }
        "get_product_catalog_list" => {
            let catalog_id = parse_positive_i64(body, &["catalogId", "catalog_id"])?;
            let limit = parse_i32_default(body, &["limit"], 100, 1, 200)?;
            let ver_cat = parse_i32_default(body, &["versionCatalog", "version_catalog"], 0, 0, i32::MAX)?;
            let last_id = parse_last_id_opt(body, &["lastProductId", "last_id"])?;
            let params = build_product_list_params(catalog_id, ver_cat, last_id, limit);
            socket_catalog_checked(
                app,
                session_gen,
                "get_product_catalog_list",
                CMD_PRODUCT_LIST,
                SUBCMD_PRODUCT_LIST,
                params,
            )
            .await
        }
        "get_product_detail" => handle_get_product_detail(app, session_gen, body).await,
        "create_product_catalog" => {
            let catalog_id = parse_positive_i64(body, &["catalogId", "catalog_id"])?;
            let name = required_text_any(body, &["productName", "product_name", "name"])?;
            let price = required_str_or_num(body, &["price"])?;
            let desc = optional_str(body, &["description"]).unwrap_or_default();
            let photos = parse_optional_string_list(body, &["product_photos", "productPhotos"], 5)?;
            let ver_cat = parse_i32_default(body, &["versionCatalog", "version_catalog"], 0, 0, i32::MAX)?;
            let ver_list = parse_i32_default(body, &["versionListCatalog", "version_list_catalog"], 0, 0, i32::MAX)?;
            let prod_json = build_product_json(&name, &desc, &price, &photos);
            let params = build_product_create_params(catalog_id, ver_cat, ver_list, &prod_json);
            socket_catalog_checked(
                app,
                session_gen,
                "create_product_catalog",
                CMD_PRODUCT_CREATE,
                SUBCMD_PRODUCT_CREATE,
                params,
            )
            .await
        }
        "update_product_catalog" => {
            let catalog_id = parse_positive_i64(body, &["catalogId", "catalog_id"])?;
            let product_id = parse_positive_i64(body, &["productId", "product_id"])?;
            let name = required_text_any(body, &["productName", "product_name", "name"])?;
            let price = required_str_or_num(body, &["price"])?;
            let desc = optional_str(body, &["description"]).unwrap_or_default();
            let photos = parse_optional_string_list(body, &["product_photos", "productPhotos"], 5)?;
            let ver_cat = parse_i32_default(body, &["versionCatalog", "version_catalog"], 0, 0, i32::MAX)?;
            let ver_list = parse_i32_default(body, &["versionListCatalog", "version_list_catalog"], 0, 0, i32::MAX)?;
            let image_edited = !photos.is_empty();
            let prod_json = build_product_json(&name, &desc, &price, &photos);
            let params = build_product_update_params(catalog_id, ver_cat, ver_list, product_id, &prod_json, image_edited);
            socket_catalog_checked(
                app,
                session_gen,
                "update_product_catalog",
                CMD_PRODUCT_UPDATE,
                SUBCMD_PRODUCT_UPDATE,
                params,
            )
            .await
        }
        "delete_product_catalog" => {
            require_confirm(body)?;
            let catalog_id = parse_positive_i64(body, &["catalogId", "catalog_id"])?;
            let product_ids = parse_i64_list(body, &["productIds", "product_ids"], 200)?;
            let ver_cat = parse_i32_default(body, &["versionCatalog", "version_catalog"], 0, 0, i32::MAX)?;
            let ver_list = parse_i32_default(body, &["versionListCatalog", "version_list_catalog"], 0, 0, i32::MAX)?;
            let params = build_product_delete_params(catalog_id, ver_cat, ver_list, &product_ids);
            socket_catalog_checked(
                app,
                session_gen,
                "delete_product_catalog",
                CMD_PRODUCT_DELETE,
                SUBCMD_PRODUCT_DELETE,
                params,
            )
            .await
        }
        "delete_single_product" => {
            require_confirm(body)?;
            let catalog_id = parse_positive_i64(body, &["catalogId", "catalog_id"])?;
            let product_id = parse_positive_i64(body, &["productId", "product_id"])?;
            let ver_cat = parse_i32_default(body, &["versionCatalog", "version_catalog"], 0, 0, i32::MAX)?;
            let ver_list = parse_i32_default(body, &["versionListCatalog", "version_list_catalog"], 0, 0, i32::MAX)?;
            let params = build_product_delete_params(catalog_id, ver_cat, ver_list, &[product_id]);
            socket_catalog_checked(
                app,
                session_gen,
                "delete_single_product",
                CMD_PRODUCT_DELETE,
                SUBCMD_PRODUCT_DELETE,
                params,
            )
            .await
        }
        "get_auto_reply_list" => {
            let version = parse_i64_default(body, &["version"], 0)?;
            let params = build_auto_reply_list_params(version);
            socket_checked(app, session_gen, CMD_AUTO_REPLY_LIST, SUBCMD_AUTO_REPLY_LIST, params).await
        }
        "create_auto_reply" => {
            let src = unwrap_params_obj(body);
            let content = required_text_any(src, &["content"])?;
            let is_enable = parse_bool_any(src, &["isEnable", "is_enable", "enable"], true)?;
            let start_time = parse_i64_req(src, &["startTime", "start_time"])?;
            let end_time = parse_i64_req(src, &["endTime", "end_time"])?;
            let scope_val = src.get("scope").ok_or_else(|| bad("thieu scope"))?;
            let scope = parse_auto_reply_scope(scope_val).ok_or_else(|| bad("scope khong hop le (0..3)"))?;
            let uids = parse_optional_i32_list(src, &["uids", "uidList"], 500)?;
            let recurrence = parse_recurrence_json(src)?;
            let params = build_auto_reply_create_params(start_time, end_time, &content, scope, &recurrence, &uids);
            let created = socket_checked(app, session_gen, CMD_AUTO_REPLY_CREATE, SUBCMD_AUTO_REPLY_CREATE, params).await?;
            if !is_enable {
                let item_id = extract_created_auto_reply_id(&created);
                if item_id <= 0 {
                    return Err(error(
                        StatusCode::BAD_GATEWAY,
                        "khong_lay_duoc_id_tu_dong_tra_loi_de_tat",
                    ));
                }
                let upd = build_auto_reply_update_params(
                    item_id, false, start_time, end_time, &content, scope, &recurrence, &uids,
                );
                return socket_checked(app, session_gen, CMD_AUTO_REPLY_UPDATE, SUBCMD_AUTO_REPLY_UPDATE, upd).await;
            }
            Ok(created)
        }
        "update_auto_reply" => {
            let src = unwrap_params_obj(body);
            let id = parse_positive_i64(src, &["id"])?;
            let content = required_text_any(src, &["content"])?;
            let is_enable = parse_bool_any(src, &["isEnable", "is_enable", "enable"], true)?;
            let start_time = parse_i64_req(src, &["startTime", "start_time"])?;
            let end_time = parse_i64_req(src, &["endTime", "end_time"])?;
            let scope_val = src.get("scope").ok_or_else(|| bad("thieu scope"))?;
            let scope = parse_auto_reply_scope(scope_val).ok_or_else(|| bad("scope khong hop le (0..3)"))?;
            let uids = parse_optional_i32_list(src, &["uids", "uidList"], 500)?;
            let recurrence = parse_recurrence_json(src)?;
            let params = build_auto_reply_update_params(id, is_enable, start_time, end_time, &content, scope, &recurrence, &uids);
            socket_checked(app, session_gen, CMD_AUTO_REPLY_UPDATE, SUBCMD_AUTO_REPLY_UPDATE, params).await
        }
        "delete_auto_reply" => {
            require_confirm(body)?;
            let id = parse_positive_i64(body, &["id"])?;
            let params = build_auto_reply_delete_params(id);
            socket_checked(app, session_gen, CMD_AUTO_REPLY_DELETE, SUBCMD_AUTO_REPLY_DELETE, params).await
        }
        "create_bank_account" => {
            require_confirm(body)?;
            let bin = required_str_or_num(body, &["binBank", "bin"])?;
            let num = required_str_or_num(body, &["numAccBank", "num"])?;
            let name = optional_str(body, &["nameAccBank", "name"]);
            let client = mobile_http_client(app, session_gen).await?;
            let device = app.zalo.mobile.login_snapshot().device;
            let raw = http_res(
                app,
                session_gen,
                create_bank_account(&client, &session, device.as_ref(), &bin, &num).await,
            )
            .await?;
            Ok(json!({
                "bin": bin,
                "num": num,
                "nameAccBank": name,
                "result": raw,
            }))
        }
        "get_list_bank" => {
            let client = mobile_http_client(app, session_gen).await?;
            let device = app.zalo.mobile.login_snapshot().device;
            http_res(app, session_gen, get_list_bank(&client, &session, device.as_ref()).await).await
        }
        "send_bank_card" => {
            require_confirm(body)?;
            let src = unwrap_params_obj(body);
            let payload = src.get("payload").filter(|v| v.is_object()).unwrap_or(src);
            let bin = if has_non_empty_any(payload, &["binBank", "bin"]) {
                required_str_or_num(payload, &["binBank", "bin"])?
            } else {
                required_str_or_num(src, &["binBank", "bin"])?
            };
            let num = if has_non_empty_any(payload, &["numAccBank", "num"]) {
                required_str_or_num(payload, &["numAccBank", "num"])?
            } else {
                required_str_or_num(src, &["numAccBank", "num"])?
            };
            let name = first_non_empty_str(payload, &["nameAccBank", "name"])
                .or_else(|| first_non_empty_str(src, &["nameAccBank", "name"]))
                .unwrap_or_default()
                .to_ascii_uppercase();
            let tid = if has_non_empty_any(src, &["threadId", "thread_id", "destUid"]) {
                parse_positive_i32(src, &["threadId", "thread_id", "destUid"])?
            } else {
                parse_positive_i32(payload, &["threadId", "thread_id", "destUid"])?
            };
            let is_group = if let Some(t) = find_non_empty_any(&[src, payload], &["type", "thread_type", "threadType"]) {
                match t {
                    Value::String(s) => match s.trim().to_ascii_lowercase().as_str() {
                        "group" | "1" => true,
                        "user" | "0" => false,
                        _ => return Err(bad("type phai la user|group")),
                    },
                    Value::Number(n) => match n.as_i64() {
                        Some(1) => true,
                        Some(0) => false,
                        _ => return Err(bad("type phai la user|group")),
                    },
                    _ => return Err(bad("type phai la user|group")),
                }
            } else if let Some(dt) = find_non_empty_any(&[src, payload], &["destType"]) {
                match dt {
                    Value::Number(n) => match n.as_i64() {
                        Some(1) => true,
                        Some(0) => false,
                        _ => return Err(bad("destType phai la 0|1")),
                    },
                    Value::String(s) => match s.trim() {
                        "1" => true,
                        "0" => false,
                        _ => return Err(bad("destType phai la 0|1")),
                    },
                    _ => return Err(bad("destType phai la 0|1")),
                }
            } else if has_non_empty_any(src, &["isGroup", "is_group"]) {
                parse_bool_any(src, &["isGroup", "is_group"], false)?
            } else {
                parse_bool_any(payload, &["isGroup", "is_group"], false)?
            };
            let now_ms = (crate::auth::now() * 1000.0) as i64;
            let cli_msg_id = if has_non_empty_any(src, &["cliMsgId", "cli_msg_id"]) {
                parse_i64_default(src, &["cliMsgId", "cli_msg_id"], now_ms)?
            } else {
                parse_i64_default(payload, &["cliMsgId", "cli_msg_id"], now_ms)?
            };
            let dest_type = if is_group { 6_i8 } else { 3_i8 };
            let params = build_send_bank_card_params(cli_msg_id, &bin, &num, &name, is_group, tid, 2)
                .map_err(|e| bad(&e.to_string()))?;
            super::mobile_common::socket_binary_json_checked(
                app,
                session_gen,
                CMD_SEND_BANK_CARD,
                SUBCMD_SEND_BANK_CARD,
                2_i8,
                tid,
                dest_type,
                0_i64,
                &params,
            )
            .await
        }

        // -------------------------------------------------------------------
        // Extended Profile, Avatar, Bio, Language & QR
        // -------------------------------------------------------------------
        "fetch_account_info" => {
            let raw = fetch_single_profile_prefer_socket(
                app,
                session_gen,
                &session,
                session.uid,
                "240",
            )
            .await?;
            let data = normalize_my_profile(&raw, session.uid);
            let uid_str = app.zalo.mobile.routing_uid().unwrap_or_else(|| session.uid.to_string());
            super::remember_account_profile_for_uid(app, &uid_str, &data);
            Ok(data)
        }
        "get_mini_profile" => {
            let uids = parse_i32_list(body, &["friendIds", "friend_ids", "user_ids", "uids"], 200)?;
            let params = build_mini_profile_params(&uids, -1);
            socket_checked(app, session_gen, CMD_MINI_PROFILE, SUBCMD_MINI_PROFILE, params).await
        }
        "get_profile_extra" => {
            let target_uid = match optional_positive_i32(body, &["profileId", "profile_id", "user_id", "uid"])? {
                Some(u) => u,
                None => i32::try_from(session.uid).map_err(|_| bad("uid_khong_hop_le"))?,
            };
            let wants_badge = body
                .get("fields")
                .and_then(Value::as_array)
                .is_some_and(|arr| arr.iter().any(|v| v.as_str() == Some("badge")));
            if wants_badge {
                let hosts = resolve_hosts_sync(app, session_gen, resolve_profile_user_platform_hosts(&session))?;
                let client = mobile_http_client(app, session_gen).await?;
                let device = app.zalo.mobile.login_snapshot().device;
                let inner = build_ext_profile_badge_inner(&[target_uid]);
                http_res(
                    app,
                    session_gen,
                    http_post_encrypted_hosts(&client, &session, device.as_ref(), &hosts, "/api/v1/ext-profile", &inner).await,
                )
                .await
            } else {
                let params = build_profile_extend_params(target_uid);
                socket_checked(app, session_gen, CMD_PROFILE_EXTEND, SUBCMD_PROFILE_EXTEND, params).await
            }
        }
        "get_profile_verification_status" => {
            let own_uid = i32::try_from(session.uid).map_err(|_| bad("uid_khong_hop_le"))?;
            let params = build_mini_profile_params(&[own_uid], TRACKING_SOURCE_VERIFICATION);
            let raw = socket_checked(app, session_gen, CMD_MINI_PROFILE, SUBCMD_MINI_PROFILE, params).await?;
            Ok(normalize_verification_status(&raw, session.uid))
        }
        "update_profile_bio" => {
            let status = match body.get("status").or_else(|| body.get("bio")) {
                Some(Value::String(s)) => s.trim().to_owned(),
                None | Some(Value::Null) => return Err(bad("thieu status")),
                Some(_) => return Err(bad("status phai la chuoi")),
            };
            let is_push_feed = parse_bool_any(body, &["isPushFeed", "is_push_feed"], false)?;
            let own_uid = i32::try_from(session.uid).map_err(|_| bad("uid_khong_hop_le"))?;
            let params = build_update_profile_bio_params(own_uid, &status, is_push_feed);
            socket_checked(app, session_gen, CMD_UPDATE_PROFILE_BIO, SUBCMD_UPDATE_PROFILE_BIO, params).await?;
            Ok(json!({ "status": status, "is_push_feed": is_push_feed }))
        }
        "update_lang" => {
            let (code, label) = match body.get("language").or_else(|| body.get("lang")).filter(|v| !v.is_null() && *v != "") {
                None => (0_u16, "VI"),
                Some(v) => parse_language_code(v).ok_or_else(|| bad("language khong hop le (VI|EN|MY)"))?,
            };
            let params = build_update_app_setting_params(SETTING_ID_LANGUAGE, code);
            socket_checked(app, session_gen, CMD_SETTING_APP, SUBCMD_SETTING_APP, params).await?;
            Ok(json!({ "language": label, "code": code }))
        }
        "sync_profiles" => handle_sync_profiles(app, session_gen, &session, body).await,
        "delete_avatar" => {
            require_confirm(body)?;
            let photo_ids = parse_i64_list(body, &["photoId", "photo_id", "photoIds"], 100)?;
            let mut deleted = Vec::with_capacity(photo_ids.len());
            for pid in photo_ids {
                let params = build_delete_avatar_params(pid);
                socket_checked(app, session_gen, CMD_DELETE_AVATAR, SUBCMD_DELETE_AVATAR, params).await?;
                deleted.push(pid.to_string());
            }
            Ok(json!({ "deleted": deleted }))
        }
        "get_avatar_url_profile" => {
            let uids = parse_i32_list(body, &["friendIds", "friend_ids", "user_ids", "uids"], 200)?;
            let avatar_size = parse_avatar_size(body.get("avatarSize").or_else(|| body.get("avatar_size")), 240)?;
            let entries: Vec<(i32, i32)> = uids.iter().map(|&u| (u, 0)).collect();
            let params = build_batch_profiles_params(avatar_size, &entries);
            let raw = socket_checked(app, session_gen, CMD_BATCH_PROFILES, SUBCMD_BATCH_PROFILES, params).await?;
            let map = extract_avatar_urls_map(&raw);
            Ok(json!({ "avatars": map, "raw": raw }))
        }
        "get_full_avatar" => {
            let uid = parse_positive_i64(body, &["friendId", "friend_id", "user_id", "uid"])?;
            let raw =
                fetch_single_profile_prefer_socket(app, session_gen, &session, uid, "480").await?;
            let full_avt = extract_full_avatar_url(&raw);
            Ok(json!({ "friend_id": uid.to_string(), "full_avatar": full_avt, "avatar": full_avt, "raw": raw }))
        }
        "get_q_r" | "get_multi_user_q_r_codes" => {
            let src = unwrap_params_obj(body);
            let uids = parse_i32_list(src, &["fids", "userId", "user_id", "userIds", "user_ids"], 200)?;
            let params = build_qr_batch_params(&uids);
            let raw = socket_checked(app, session_gen, CMD_QR_CODE, SUBCMD_QR_BATCH, params).await?;
            Ok(normalize_qr_response(&raw))
        }

        // -------------------------------------------------------------------
        // Extended Friends, Contacts, Presence & Recommendations
        // -------------------------------------------------------------------
        "get_alias_list_v2" => {
            let page = parse_page_param(body, "page", 1, usize::MAX)?;
            let hosts = resolve_hosts_sync(app, session_gen, resolve_alias_hosts(&session))?;
            let client = mobile_http_client(app, session_gen).await?;
            let mut params = BTreeMap::new();
            params.insert("page".to_owned(), page.to_string());
            let raw = http_res(
                app,
                session_gen,
                http_get_signed_hosts(&client, &session, &hosts, "/api/list-v2", &params).await,
            )
            .await?;
            Ok(normalize_alias_list_v2(&raw))
        }
        "get_block_friends" => {
            let page = parse_page_param(body, "page", 1, usize::MAX)?;
            let count = parse_page_param(body, "count", 50, 200)?;
            let hosts = resolve_hosts_sync(app, session_gen, resolve_friend_hosts(&session))?;
            let client = mobile_http_client(app, session_gen).await?;
            let mut params = BTreeMap::new();
            params.insert("actiontime".to_owned(), "1".to_owned());
            params.insert("isSorted".to_owned(), "1".to_owned());
            let raw = http_res(
                app,
                session_gen,
                http_get_signed_hosts(&client, &session, &hosts, "/api/friend/getblocklist?", &params).await,
            )
            .await?;
            Ok(normalize_block_list(&raw, page, count))
        }
        "get_close_friends" => {
            socket_checked(app, session_gen, CMD_CLOSE_FRIENDS_GET, SUBCMD_CLOSE_FRIENDS_GET, Vec::new()).await
        }
        "update_close_friend" => {
            let src = unwrap_params_obj(body);
            let fids = parse_i32_list(src, &["fids", "friendIds", "friend_ids", "user_id"], 200)?;
            let action_val = parse_i64_default(src, &["action"], 1)?;
            if action_val != 0 && action_val != 1 {
                return Err(bad("action phai la 0 (xoa) hoac 1 (them)"));
            }
            let is_add = action_val == 1;
            let mut updated = Vec::with_capacity(fids.len());
            for uid in fids {
                let params = build_update_close_friend_params(uid, is_add);
                socket_checked(app, session_gen, CMD_CLOSE_FRIEND_UPDATE, SUBCMD_CLOSE_FRIEND_UPDATE, params).await?;
                updated.push(uid.to_string());
            }
            Ok(json!({ "fids": updated, "action": action_val, "added": is_add }))
        }
        "get_friend_onlines" => {
            let params = build_friend_onlines_params(0, 1);
            socket_checked(app, session_gen, CMD_FRIEND_ONLINES, SUBCMD_FRIEND_ONLINES, params).await
        }
        "get_friend_recommendations" => {
            let params = build_friend_recommends_params(120, 10);
            let raw = socket_checked(app, session_gen, CMD_FRIEND_RECOMMENDS, SUBCMD_FRIEND_RECOMMENDS, params).await?;
            Ok(normalize_friend_recommends(&raw))
        }
        "remove_friend_recommendation" => {
            require_confirm(body)?;
            let uid = parse_positive_i32(body, &["uid", "user_id"])?;
            let src = parse_i32_default(body, &["src"], 0, i32::MIN, i32::MAX)?;
            let params = build_remove_friend_recommend_params(0, &[(1, src, uid)]);
            socket_checked(app, session_gen, CMD_REMOVE_FRIEND_RECOMMEND, SUBCMD_REMOVE_FRIEND_RECOMMEND, params).await
        }
        "remove_friend_recommendation_v2" => {
            require_confirm(body)?;
            let uid = parse_positive_i32(body, &["uid", "user_id"])?;
            let src = parse_i32_default(body, &["src"], 0, i32::MIN, i32::MAX)?;
            let src_type = parse_i32_default(body, &["type", "srcType"], 0, i32::MIN, i32::MAX)?;
            let params = build_remove_friend_recommend_params(0, &[(src_type, src, uid)]);
            socket_checked(app, session_gen, CMD_REMOVE_FRIEND_RECOMMEND, SUBCMD_REMOVE_FRIEND_RECOMMEND, params).await
        }
        "get_friend_request_status" => {
            let uid = parse_positive_i32(body, &["friendId", "fid", "friend_id", "user_id"])?;
            let params = build_friend_request_status_params(uid, 0);
            socket_checked(app, session_gen, CMD_FRIEND_REQUEST_STATUS, SUBCMD_FRIEND_REQUEST_STATUS, params).await
        }
        "get_last_read_contact_tab" => {
            let params = build_last_read_contact_tab_params();
            socket_checked(app, session_gen, CMD_LAST_READ_CONTACT_TAB, SUBCMD_LAST_READ_CONTACT_TAB, params).await
        }
        "read_contact_tab" => {
            let now_ms = (crate::auth::now() * 1000.0) as i64;
            let ts = parse_i64_default(body, &["ts"], now_ms)?;
            let params = build_read_contact_tab_params(ts);
            socket_checked(app, session_gen, CMD_READ_CONTACT_TAB, SUBCMD_READ_CONTACT_TAB, params).await
        }
        "get_multi_users_by_phones" => handle_multi_users_by_phones(app, session_gen, body).await,
        "get_phonebook_v2" => {
            let page = parse_page_zero_based(body, "page", 0)?;
            let uid_from = optional_positive_i64(body, &["uid_from", "uidFrom"])?;
            let hosts = resolve_hosts_sync(app, session_gen, resolve_tapi_hosts(&session))?;
            let client = mobile_http_client(app, session_gen).await?;
            let params = build_phonebook_v2_params(page, uid_from);
            http_res(
                app,
                session_gen,
                http_get_signed_hosts(&client, &session, &hosts, "/api/contact/getCurrentPhonebook", &params).await,
            )
            .await
        }
        "verify_friend" => handle_verify_friend(app, session_gen, body).await,
        "find_user_by_username" => {
            let src = unwrap_params_obj(body);
            let username = required_text_any(src, &["username", "user_name", "userName"])?;
            let avatar_size = parse_avatar_size(
                src.get("avatarSize").or_else(|| src.get("avatar_size")),
                240,
            )?;
            let q = normalize_username_query(&username).map_err(|e| bad(&e.to_string()))?;
            let params = build_search_username_params(&q, avatar_size, 1, 50, 2, 88, 1, "")
                .map_err(|e| bad(&e.to_string()))?;
            let raw = socket_checked(
                app,
                session_gen,
                CMD_SEARCH_USER_NAME,
                SUBCMD_SEARCH_USER_NAME,
                params,
            )
            .await?;
            Ok(normalize_username_search_result(&raw, &q))
        }

        // -------------------------------------------------------------------
        // Device, Report & Active Status
        // -------------------------------------------------------------------
        "get_list_device" => {
            let lang = optional_str(body, &["lang", "language"])
                .map(|s| s.to_ascii_lowercase())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| "vi".to_owned());
            let device = app.zalo.mobile.login_snapshot().device;
            let (zcid_imei, zcid_model) = extract_zcid_identity(&session.zcid);
            let dev_id = device
                .as_ref()
                .map(|d| d.idfa.trim().to_owned())
                .filter(|s| !s.is_empty())
                .or_else(|| (!zcid_imei.is_empty()).then_some(zcid_imei))
                .unwrap_or_else(|| "000000".to_owned());
            let dev_model = device
                .as_ref()
                .map(|d| d.platform_model.trim().to_owned())
                .filter(|s| !s.is_empty())
                .or_else(|| (!zcid_model.is_empty()).then_some(zcid_model))
                .unwrap_or_else(|| "UNKNOWN".to_owned());
            let params = build_list_device_params(&lang, &dev_id, &dev_model);
            let raw = socket_checked(app, session_gen, CMD_LIST_DEVICE, SUBCMD_LIST_DEVICE, params).await?;
            Ok(sanitize_device_list(&raw))
        }
        "send_report" => {
            let thread_id = required_text_any(body, &["thread_id", "threadId"])?;
            let kind_str = optional_str(body, &["type", "thread_type", "threadType"])
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| "user".to_owned());
            let is_group = match kind_str.to_ascii_lowercase().as_str() {
                "user" | "0" => false,
                "group" | "1" => true,
                _ => return Err(bad("type phai la user|group")),
            };
            let reason = parse_i64_req(body, &["reason"])?;
            if !(0..=10).contains(&reason) {
                return Err(bad("reason phai tu 0 den 10"));
            }
            let content = optional_str(body, &["content"]).unwrap_or_default();
            if reason == 0 && content.is_empty() {
                return Err(bad("reason=0 can content"));
            }
            let obj_id = optional_str(body, &["obj_id", "objId"])
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| {
                    if is_group {
                        "group.profile".to_owned()
                    } else {
                        "person.profile".to_owned()
                    }
                });
            let client = mobile_http_client(app, session_gen).await?;
            http_res(
                app,
                session_gen,
                send_report(&client, &session, &thread_id, &obj_id, reason, &content).await,
            )
            .await
        }
        "update_active_status" => {
            let is_keepalive = optional_str(body, &["mode"])
                .is_some_and(|m| m.eq_ignore_ascii_case("keepalive"));
            let want_active = if is_keepalive {
                true
            } else if let Some(v) = body.get("active").filter(|v| !v.is_null() && *v != "") {
                match v {
                    Value::Bool(b) => *b,
                    Value::Number(n) => match n.as_i64() {
                        Some(1) => true,
                        Some(0) => false,
                        _ => return Err(bad("active phai la bool")),
                    },
                    Value::String(s) => match s.trim().to_ascii_lowercase().as_str() {
                        "true" | "1" | "online" | "ping" => true,
                        "false" | "0" | "offline" | "deactive" => false,
                        _ => return Err(bad("active khong hop le")),
                    },
                    _ => return Err(bad("active phai la bool")),
                }
            } else {
                return Err(bad("thieu active hoac mode=keepalive"));
            };

            if !want_active {
                return Err(super::super::account_mode::mobile_not_applicable_response(
                    action,
                    "Phiên điện thoại duy trì trạng thái hoạt động qua vòng đời socket và không có lệnh đặt offline độc lập không ngắt kết nối",
                ));
            }
            let counter = match app.zalo.mobile.send_heartbeat().await {
                Ok(c) => c,
                Err(e) => return Err(mobile_error_response(app, session_gen, e).await),
            };
            Ok(json!({
                "ok": true,
                "mode": "keepalive",
                "active": true,
                "counter": counter,
            }))
        }
        "encrypt_gids" => {
            let uids = parse_i32_list(
                body,
                &["uids", "noiseUids", "noise_uids", "user_ids", "userIds", "ids"],
                200,
            )?;
            let raw_map = match app.zalo.mobile.resolve_uids_to_global_ids(&uids).await {
                Ok(m) => m,
                Err(e) => return Err(mobile_error_response(app, session_gen, e).await),
            };
            let map: BTreeMap<String, String> = raw_map.into_iter().collect();
            Ok(json!({ "data": &map, "gids": &map }))
        }
        "decrypt_gids" => {
            let raw_gids = parse_string_list(
                body,
                &["gids", "globalUids", "global_uids", "globalIds", "global_ids", "ids"],
                200,
            )?;
            let mut gids = Vec::with_capacity(raw_gids.len());
            for g in raw_gids {
                let Some(norm) = crate::mobile::id_map::normalize_global_id(&g) else {
                    return Err(bad("gid khong hop le (phai la chuoi 32 ky tu chu/so)"));
                };
                gids.push(norm);
            }
            let raw_map = match app.zalo.mobile.resolve_global_ids_to_uids(&gids).await {
                Ok(m) => m,
                Err(e) => return Err(mobile_error_response(app, session_gen, e).await),
            };
            let map: BTreeMap<String, String> = raw_map.into_iter().collect();
            Ok(json!({ "data": &map, "uids": &map }))
        }
        _ => Err(error(StatusCode::NOT_IMPLEMENTED, "chua_ho_tro_dien_thoai")),
    }
}

async fn handle_get_product_detail(
    app: &App,
    session_gen: u64,
    body: &Value,
) -> Result<Value, Response> {
    let product_id = parse_positive_i64(body, &["productId", "product_id"])?;
    if let Some(cat_id) = optional_positive_i64(body, &["catalogId", "catalog_id"])? {
        if let Some(found) = scan_catalog_for_product(app, session_gen, cat_id, product_id).await? {
            return Ok(found);
        }
        return Err(error(StatusCode::NOT_FOUND, "khong_tim_thay_san_pham"));
    }

    let mut cat_last_id: i64 = 0;
    for _ in 0..MAX_PRODUCT_SCAN_CATALOGS {
        let params = build_catalog_list_params(0, cat_last_id, 50);
        let cat_raw = socket_catalog_checked(
            app,
            session_gen,
            "get_product_detail",
            CMD_CATALOG_LIST,
            SUBCMD_CATALOG_LIST,
            params,
        )
        .await?;
        let catalogs = extract_items_array(&cat_raw);
        if catalogs.is_empty() {
            break;
        }
        for cat in catalogs {
            let cid = cat
                .get("id")
                .or_else(|| cat.get("catalog_id"))
                .or_else(|| cat.get("catalogId"))
                .and_then(|v| match v {
                    Value::Number(n) => n.as_i64(),
                    Value::String(s) => s.trim().parse::<i64>().ok(),
                    _ => None,
                });
            if let Some(cid) = cid.filter(|&x| x > 0) {
                if let Some(found) = scan_catalog_for_product(app, session_gen, cid, product_id).await? {
                    return Ok(found);
                }
            }
        }
        let has_more = extract_has_more(&cat_raw);
        let next_last = extract_last_id(&cat_raw);
        if !has_more || next_last <= 0 || next_last == cat_last_id {
            break;
        }
        cat_last_id = next_last;
    }
    Err(error(StatusCode::NOT_FOUND, "khong_tim_thay_san_pham"))
}

async fn scan_catalog_for_product(
    app: &App,
    session_gen: u64,
    catalog_id: i64,
    product_id: i64,
) -> Result<Option<Value>, Response> {
    let mut last_id: i64 = 0;
    for _ in 0..MAX_PRODUCT_SCAN_PAGES {
        let params = build_product_list_params(catalog_id, 0, last_id, 100);
        let raw = socket_catalog_checked(
            app,
            session_gen,
            "get_product_detail",
            CMD_PRODUCT_LIST,
            SUBCMD_PRODUCT_LIST,
            params,
        )
        .await?;
        if let Some(found) = find_product_in_list(&raw, product_id) {
            return Ok(Some(found));
        }
        let has_more = extract_has_more(&raw);
        let next_last = extract_last_id(&raw);
        if !has_more || next_last <= 0 || next_last == last_id {
            break;
        }
        last_id = next_last;
    }
    Ok(None)
}

async fn fetch_single_profile_prefer_socket(
    app: &App,
    session_gen: u64,
    session: &MobileSession,
    uid: i64,
    avatar_size: &str,
) -> Result<Value, Response> {
    if let Some(uid_u32) = u32::try_from(uid).ok().filter(|&u| u > 0)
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
            Ok(v) => return Ok(v),
            Err((err_gen, err))
                if matches!(
                    err,
                    MobileError::SessionExpired { .. }
                        | MobileError::Server {
                            code: ERR_SESSION_EXPIRED | ERR_FEMC_INVALID_SESSION,
                            ..
                        }
                ) =>
            {
                return Err(mobile_error_response(app, err_gen, err).await);
            }
            Err(_) => {}
        }
    }
    let hosts = resolve_hosts_sync(app, session_gen, resolve_tapi_hosts(session))?;
    let client = mobile_http_client(app, session_gen).await?;
    let mut params = BTreeMap::new();
    params.insert("id".to_owned(), uid.to_string());
    params.insert("avatarSize".to_owned(), avatar_size.to_owned());
    params.insert("method".to_owned(), "getProfile".to_owned());
    params.insert("fromProfilePage".to_owned(), "1".to_owned());
    http_res(
        app,
        session_gen,
        http_get_signed_hosts(&client, session, &hosts, "/api/contact/getProfile?", &params).await,
    )
    .await
}

async fn handle_sync_profiles(
    app: &App,
    session_gen: u64,
    session: &MobileSession,
    body: &Value,
) -> Result<Value, Response> {
    let requested = parse_optional_string_list(body, &["user_ids", "userIds"], 2000)?;
    let own_str = session.uid.to_string();
    let active_own = app.zalo.active_uid().unwrap_or_default();
    let id_map = app.zalo.mobile.id_map();
    let raw_strings: Vec<String> = if requested.is_empty() {
        let cached = app.zalo.mobile.contact_book().friend_ids();
        if cached.as_ref().is_none_or(HashSet::is_empty) {
            let _ = app.zalo.mobile.get_contacts(false).await;
            app.zalo
                .mobile
                .contact_book()
                .friend_ids()
                .map_or_else(Vec::new, |s| s.into_iter().collect())
        } else {
            cached.map_or_else(Vec::new, |s| s.into_iter().collect())
        }
    } else {
        requested
    };
    let mut uid_strings: Vec<String> = raw_strings
        .into_iter()
        .filter_map(|u| {
            let trimmed = u.trim();
            if trimmed.is_empty()
                || trimmed == "0"
                || trimmed == own_str
                || (!active_own.is_empty() && trimmed == active_own)
            {
                return None;
            }
            let wire = id_map.wire_mobile_id(crate::mobile::id_map::IdKind::User, trimmed);
            crate::mobile::id_map::is_mobile_id(&wire).then_some(wire)
        })
        .collect();
    uid_strings.sort();
    uid_strings.dedup();

    if uid_strings.is_empty() {
        return Ok(json!({
            "synced": 0,
            "changed": 0,
            "unchanged": 0,
            "changed_profiles": {},
            "unchanged_profiles": {},
            "phonebook_version": 0,
        }));
    }

    let mut changed_map = Map::new();
    let mut synced = 0usize;
    for chunk in uid_strings.chunks(MAX_VERIFY_FRIEND_BATCH) {
        let mut entries = Vec::with_capacity(chunk.len());
        for s in chunk {
            if let Ok(uid) = s.trim().parse::<u32>() && uid > 0 {
                entries.push((uid as i32, 0_i32));
            }
        }
        if entries.is_empty() {
            continue;
        }
        let params = build_batch_profiles_params(160, &entries);
        match socket_call_checked(app, session_gen, CMD_BATCH_PROFILES, SUBCMD_BATCH_PROFILES, params).await {
            Ok(raw) => {
                for item in extract_items_array(&raw) {
                    let uid_i64 = item
                        .get("userId")
                        .or_else(|| item.get("uid"))
                        .or_else(|| item.get("id"))
                        .and_then(|v| match v {
                            Value::Number(n) => n.as_i64(),
                            Value::String(s) => s.trim().parse::<i64>().ok(),
                            _ => None,
                        })
                        .unwrap_or(0);
                    if uid_i64 > 0 {
                        let mut norm = normalize_profile_obj(&item, uid_i64);
                        let canon = id_map.canonical_id(
                            crate::mobile::id_map::IdKind::User,
                            &uid_i64.to_string(),
                        );
                        if let Some(obj) = norm.as_object_mut() {
                            for k in ["id", "userId", "uid"] {
                                if obj.contains_key(k) {
                                    obj.insert(k.to_owned(), json!(canon));
                                }
                            }
                        }
                        changed_map.insert(canon, norm);
                    }
                }
                synced += entries.len();
            }
            Err((err_gen, err)) => {
                let is_auth_err = matches!(
                    err,
                    MobileError::SessionExpired { .. }
                        | MobileError::Server {
                            code: ERR_SESSION_EXPIRED | ERR_FEMC_INVALID_SESSION,
                            ..
                        }
                );
                if is_auth_err {
                    return Err(mobile_error_response(app, err_gen, err).await);
                }
                let fallback = app.zalo.mobile.get_profiles(chunk).await;
                if let Some(rows) = fallback.get("rows").and_then(Value::as_array) {
                    for row in rows {
                        let uid_str = row
                            .get("userId")
                            .or_else(|| row.get("uid"))
                            .or_else(|| row.get("id"))
                            .and_then(Value::as_str)
                            .unwrap_or("")
                            .trim()
                            .to_owned();
                        if !uid_str.is_empty() {
                            let canon = id_map.canonical_id(
                                crate::mobile::id_map::IdKind::User,
                                &uid_str,
                            );
                            let mut norm = row.clone();
                            if let Some(obj) = norm.as_object_mut() {
                                for k in ["id", "userId", "uid"] {
                                    if obj.contains_key(k) {
                                        obj.insert(k.to_owned(), json!(canon));
                                    }
                                }
                            }
                            changed_map.insert(canon, norm);
                            synced += 1;
                        }
                    }
                }
            }
        }
    }

    Ok(json!({
        "synced": synced,
        "changed": changed_map.len(),
        "unchanged": 0,
        "changed_profiles": Value::Object(changed_map),
        "unchanged_profiles": {},
        "phonebook_version": 0,
    }))
}

async fn handle_multi_users_by_phones(
    app: &App,
    session_gen: u64,
    body: &Value,
) -> Result<Value, Response> {
    let phones = parse_string_list(body, &["phoneNumbers", "phone_numbers", "phones"], MAX_MULTI_PHONE_BATCH)?;
    let mut results = Map::new();
    for raw_phone in phones {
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
            Ok(raw) => {
                results.insert(raw_phone, normalize_phone_lookup(&raw));
            }
            Err((_, MobileError::Server { code: 216, .. })) => {
                results.insert(raw_phone, Value::Null);
            }
            Err((_, MobileError::Server { code: 2027, .. })) => {
                return Err((
                    StatusCode::TOO_MANY_REQUESTS,
                    Json(json!({
                        "error": "tim_kiem_sdt_bi_gioi_han",
                        "retry_after_seconds": 60
                    })),
                )
                    .into_response());
            }
            Err((err_gen, err)) => return Err(mobile_error_response(app, err_gen, err).await),
        }
    }
    Ok(json!({ "users": Value::Object(results) }))
}

async fn handle_verify_friend(
    app: &App,
    session_gen: u64,
    body: &Value,
) -> Result<Value, Response> {
    let src = unwrap_params_obj(body);
    let opts = body.get("options").filter(|v| v.is_object());
    let avatar_size = parse_avatar_size(
        src.get("avatar_size")
            .or_else(|| opts.and_then(|o| o.get("avatarSize"))),
        160,
    )?;

    let mut entries: Vec<(i32, i32)> = Vec::new();
    if let Some(pver_map) = src.get("friend_pversion_map").and_then(Value::as_object) {
        for (k, v) in pver_map {
            let uid = k
                .trim()
                .parse::<i32>()
                .ok()
                .filter(|&n| n > 0)
                .ok_or_else(|| bad("friend_pversion_map khong hop le"))?;
            let pver = v
                .as_i64()
                .and_then(|n| i32::try_from(n).ok())
                .unwrap_or(0);
            entries.push((uid, pver));
        }
    } else {
        let uids = parse_i32_list(src, &["friendIds", "friend_ids", "fids", "user_ids"], 2000)?;
        for uid in uids {
            entries.push((uid, 0));
        }
    }
    if entries.is_empty() {
        return Err(bad("thieu friendIds"));
    }

    let mut all_profiles = Vec::new();
    let mut all_valid = Vec::new();
    for chunk in entries.chunks(MAX_VERIFY_FRIEND_BATCH) {
        let params = build_batch_profiles_params(avatar_size, chunk);
        let raw = socket_checked(app, session_gen, CMD_BATCH_PROFILES, SUBCMD_BATCH_PROFILES, params).await?;
        let norm = normalize_verify_friend(&raw);
        if let Some(arr) = norm.get("profiles").and_then(Value::as_array) {
            all_profiles.extend(arr.iter().cloned());
        }
        if let Some(arr) = norm.get("valid_ids").and_then(Value::as_array) {
            all_valid.extend(arr.iter().cloned());
        }
    }
    Ok(json!({
        "profiles": all_profiles,
        "valid_ids": all_valid,
        "total": all_profiles.len(),
    }))
}

// ---------------------------------------------------------------------------
// Shared error, socket, HTTP, and parameter helpers
// ---------------------------------------------------------------------------

async fn mobile_http_client(app: &App, session_gen: u64) -> Result<reqwest::Client, Response> {
    match app.zalo.mobile.http_client() {
        Ok(c) => Ok(c),
        Err(e) => Err(mobile_error_response(app, session_gen, e).await),
    }
}

fn resolve_hosts_sync(
    app: &App,
    session_gen: u64,
    res: Result<Vec<String>, MobileError>,
) -> Result<Vec<String>, Response> {
    let _ = (app, session_gen);
    res.map_err(|e| (e.status_code(), Json(json!({ "error": e.to_string(), "code": e.code() }))).into_response())
}

async fn http_res(
    app: &App,
    session_gen: u64,
    res: Result<Value, MobileError>,
) -> Result<Value, Response> {
    match res {
        Ok(v) => Ok(v),
        Err(e) => Err(mobile_error_response(app, session_gen, e).await),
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

async fn socket_call_checked(
    app: &App,
    session_gen: u64,
    cmd: i16,
    sub_cmd: i8,
    params: Vec<u8>,
) -> Result<Value, (u64, MobileError)> {
    let resp = app
        .zalo
        .mobile
        .send_socket_command_with_meta(cmd, sub_cmd, params)
        .await
        .map_err(|e| (session_gen, e))?;
    let resp_gen = resp.session_gen;
    let zcid = (!resp.zcid.is_empty()).then_some(resp.zcid.as_str());
    let val = unwrap_socket_value(resp.value, zcid).map_err(|e| (resp_gen, e))?;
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

fn catalog_business_required_response(action: &str) -> Response {
    (
        StatusCode::FORBIDDEN,
        Json(json!({
            "error": "tai_khoan_khong_ho_tro_catalog",
            "message": "Danh mục sản phẩm chỉ khả dụng cho tài khoản Business đã bật tính năng danh mục (máy chủ trả mã 112)",
            "code": 112,
            "action": action,
        })),
    )
        .into_response()
}

async fn socket_catalog_checked(
    app: &App,
    session_gen: u64,
    action: &str,
    cmd: i16,
    sub_cmd: i8,
    params: Vec<u8>,
) -> Result<Value, Response> {
    match socket_call_checked(app, session_gen, cmd, sub_cmd, params).await {
        Ok(val) => Ok(val),
        Err((_, MobileError::Server { code: 112, .. })) => {
            Err(catalog_business_required_response(action))
        }
        Err((err_gen, err)) => Err(mobile_error_response(app, err_gen, err).await),
    }
}

fn find_non_empty_any<'a>(objs: &[&'a Value], keys: &[&str]) -> Option<&'a Value> {
    for &k in keys {
        for &obj in objs {
            if let Some(v) = obj.get(k).filter(|v| !v.is_null() && *v != "") {
                return Some(v);
            }
        }
    }
    None
}

fn first_non_empty_str(obj: &Value, keys: &[&str]) -> Option<String> {
    keys.iter().find_map(|&k| match obj.get(k) {
        Some(Value::String(s)) => {
            let t = s.trim();
            (!t.is_empty()).then(|| t.to_owned())
        }
        Some(Value::Number(n)) => Some(n.to_string()),
        _ => None,
    })
}

fn has_non_empty_any(obj: &Value, keys: &[&str]) -> bool {
    keys.iter()
        .any(|&k| obj.get(k).is_some_and(|v| !v.is_null() && *v != ""))
}

fn unwrap_params_obj(body: &Value) -> &Value {
    body.get("params").filter(|v| v.is_object()).unwrap_or(body)
}

fn require_confirm(body: &Value) -> Result<(), Response> {
    if !matches!(body.get("confirm"), Some(Value::Bool(true)))
        && body["confirm"] != "true"
        && body["confirm"] != "1"
        && body["confirm"] != 1
    {
        return Err(bad("can confirm: true"));
    }
    Ok(())
}

fn extract_created_auto_reply_id(val: &Value) -> i64 {
    val.pointer("/item/id")
        .or_else(|| val.pointer("/data/item/id"))
        .or_else(|| val.pointer("/data/id"))
        .or_else(|| val.get("itemId"))
        .or_else(|| val.get("id"))
        .and_then(|v| match v {
            Value::Number(n) => n.as_i64(),
            Value::String(s) => s.trim().parse::<i64>().ok(),
            _ => None,
        })
        .unwrap_or(0)
}

fn parse_recurrence_json(src: &Value) -> Result<String, Response> {
    let Some(v) = src.get("recurrence").filter(|v| !v.is_null() && *v != "") else {
        return Ok(DEFAULT_RECURRENCE_JSON.to_owned());
    };
    match v {
        Value::Array(arr) => {
            if arr.is_empty() {
                Ok(DEFAULT_RECURRENCE_JSON.to_owned())
            } else {
                Ok(Value::Array(arr.clone()).to_string())
            }
        }
        Value::String(s) => {
            let trimmed = s.trim();
            if trimmed.is_empty() {
                Ok(DEFAULT_RECURRENCE_JSON.to_owned())
            } else {
                Ok(trimmed.to_owned())
            }
        }
        _ => Err(bad("recurrence phai la mang hoac chuoi JSON")),
    }
}

fn extract_has_more(raw: &Value) -> bool {
    let data = raw.get("data");
    for key in ["hasMore", "has_more"] {
        if let Some(v) = raw.get(key).or_else(|| data.and_then(|d| d.get(key))) {
            match v {
                Value::Bool(b) => return *b,
                Value::Number(n) => return n.as_i64().is_some_and(|i| i != 0),
                Value::String(s) => {
                    let t = s.trim();
                    return t == "1" || t.eq_ignore_ascii_case("true");
                }
                _ => {}
            }
        }
    }
    false
}

fn extract_last_id(raw: &Value) -> i64 {
    let data = raw.get("data");
    for key in ["lastId", "last_id", "lastProductId"] {
        if let Some(v) = raw.get(key).or_else(|| data.and_then(|d| d.get(key))) {
            match v {
                Value::Number(n) => {
                    if let Some(i) = n.as_i64() {
                        return i;
                    }
                }
                Value::String(s) => {
                    if let Ok(i) = s.trim().parse::<i64>() {
                        return i;
                    }
                }
                _ => {}
            }
        }
    }
    0
}

fn extract_items_array(val: &Value) -> Vec<Value> {
    if let Some(arr) = val.as_array() {
        return arr.clone();
    }
    if let Some(arr) = val.get("items").and_then(Value::as_array) {
        return arr.clone();
    }
    if let Some(arr) = val.pointer("/data/items").and_then(Value::as_array) {
        return arr.clone();
    }
    if let Some(arr) = val.get("data").and_then(Value::as_array) {
        return arr.clone();
    }
    Vec::new()
}

fn optional_str(body: &Value, keys: &[&str]) -> Option<String> {
    keys.iter().find_map(|&k| match body.get(k) {
        Some(Value::String(s)) => Some(s.trim().to_owned()),
        Some(Value::Number(n)) => Some(n.to_string()),
        _ => None,
    })
}

fn required_text_any(body: &Value, keys: &[&str]) -> Result<String, Response> {
    let first = keys[0];
    for &k in keys {
        if let Some(v) = body.get(k).filter(|v| !v.is_null()) {
            if let Some(s) = v.as_str() {
                let t = s.trim();
                if t.is_empty() {
                    return Err(bad(&format!("thieu {k}")));
                }
                return Ok(t.to_owned());
            }
            return Err(bad(&format!("{k} phai la chuoi")));
        }
    }
    Err(bad(&format!("thieu {first}")))
}

fn required_str_or_num(body: &Value, keys: &[&str]) -> Result<String, Response> {
    let first = keys[0];
    for &k in keys {
        if let Some(v) = body.get(k).filter(|v| !v.is_null() && *v != "") {
            return match v {
                Value::String(s) => {
                    let t = s.trim();
                    if t.is_empty() {
                        Err(bad(&format!("thieu {k}")))
                    } else {
                        Ok(t.to_owned())
                    }
                }
                Value::Number(n) => Ok(n.to_string()),
                _ => Err(bad(&format!("{k} phai la chuoi hoac so"))),
            };
        }
    }
    Err(bad(&format!("thieu {first}")))
}

fn parse_bool_any(body: &Value, keys: &[&str], default: bool) -> Result<bool, Response> {
    let Some((key, val)) = keys
        .iter()
        .find_map(|&k| body.get(k).filter(|v| !v.is_null() && *v != "").map(|v| (k, v)))
    else {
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

fn parse_i64_req(body: &Value, keys: &[&str]) -> Result<i64, Response> {
    let first = keys[0];
    let Some((key, val)) = keys
        .iter()
        .find_map(|&k| body.get(k).filter(|v| !v.is_null() && *v != "").map(|v| (k, v)))
    else {
        return Err(bad(&format!("thieu {first}")));
    };
    match val {
        Value::Number(n) => n.as_i64().ok_or_else(|| bad(&format!("{key} khong hop le"))),
        Value::String(s) => s
            .trim()
            .parse::<i64>()
            .map_err(|_| bad(&format!("{key} khong hop le"))),
        _ => Err(bad(&format!("{key} phai la so nguyen"))),
    }
}

fn parse_i64_default(body: &Value, keys: &[&str], default: i64) -> Result<i64, Response> {
    let Some((key, val)) = keys
        .iter()
        .find_map(|&k| body.get(k).filter(|v| !v.is_null() && *v != "").map(|v| (k, v)))
    else {
        return Ok(default);
    };
    match val {
        Value::Number(n) => n.as_i64().ok_or_else(|| bad(&format!("{key} khong hop le"))),
        Value::String(s) => s
            .trim()
            .parse::<i64>()
            .map_err(|_| bad(&format!("{key} khong hop le"))),
        _ => Err(bad(&format!("{key} phai la so nguyen"))),
    }
}

fn parse_last_id_opt(body: &Value, keys: &[&str]) -> Result<i64, Response> {
    let raw = parse_i64_default(body, keys, 0)?;
    Ok(if raw <= 0 { 0 } else { raw })
}

fn parse_positive_i64(body: &Value, keys: &[&str]) -> Result<i64, Response> {
    let first = keys[0];
    let n = parse_i64_req(body, keys)?;
    if n <= 0 {
        return Err(bad(&format!("{first} phai la so nguyen duong")));
    }
    Ok(n)
}

fn optional_positive_i64(body: &Value, keys: &[&str]) -> Result<Option<i64>, Response> {
    let Some((key, val)) = keys
        .iter()
        .find_map(|&k| body.get(k).filter(|v| !v.is_null() && *v != "").map(|v| (k, v)))
    else {
        return Ok(None);
    };
    let n = match val {
        Value::Number(num) => num
            .as_i64()
            .ok_or_else(|| bad(&format!("{key} khong hop le")))?,
        Value::String(s) => s
            .trim()
            .parse::<i64>()
            .map_err(|_| bad(&format!("{key} khong hop le")))?,
        _ => return Err(bad(&format!("{key} phai la so nguyen"))),
    };
    if n <= 0 {
        return Err(bad(&format!("{key} phai la so nguyen duong")));
    }
    Ok(Some(n))
}

fn parse_positive_i32(body: &Value, keys: &[&str]) -> Result<i32, Response> {
    let n = parse_positive_i64(body, keys)?;
    i32::try_from(n).map_err(|_| bad(&format!("{} vuot qua gioi han", keys[0])))
}

fn optional_positive_i32(body: &Value, keys: &[&str]) -> Result<Option<i32>, Response> {
    let Some(n) = optional_positive_i64(body, keys)? else {
        return Ok(None);
    };
    i32::try_from(n)
        .map(Some)
        .map_err(|_| bad(&format!("{} vuot qua gioi han", keys[0])))
}

fn parse_i32_default(
    body: &Value,
    keys: &[&str],
    default: i32,
    min: i32,
    max: i32,
) -> Result<i32, Response> {
    let Some((key, val)) = keys
        .iter()
        .find_map(|&k| body.get(k).filter(|v| !v.is_null() && *v != "").map(|v| (k, v)))
    else {
        return Ok(default);
    };
    let n = match val {
        Value::Number(num) => num
            .as_i64()
            .ok_or_else(|| bad(&format!("{key} khong hop le")))?,
        Value::String(s) => s
            .trim()
            .parse::<i64>()
            .map_err(|_| bad(&format!("{key} khong hop le")))?,
        _ => return Err(bad(&format!("{key} phai la so nguyen"))),
    };
    let v = i32::try_from(n).map_err(|_| bad(&format!("{key} vuot qua gioi han")))?;
    Ok(v.clamp(min, max))
}

fn parse_page_param(body: &Value, key: &str, default: usize, max: usize) -> Result<usize, Response> {
    let Some(val) = body.get(key).filter(|v| !v.is_null() && *v != "") else {
        return Ok(default);
    };
    let n = match val {
        Value::Number(num) => num.as_i64().ok_or_else(|| bad(&format!("{key} sai kieu")))?,
        Value::String(s) => s
            .trim()
            .parse::<i64>()
            .map_err(|_| bad(&format!("{key} sai kieu")))?,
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

fn parse_page_zero_based(body: &Value, key: &str, default: usize) -> Result<usize, Response> {
    let Some(val) = body.get(key).filter(|v| !v.is_null() && *v != "") else {
        return Ok(default);
    };
    let n = match val {
        Value::Number(num) => num.as_i64().ok_or_else(|| bad(&format!("{key} sai kieu")))?,
        Value::String(s) => s
            .trim()
            .parse::<i64>()
            .map_err(|_| bad(&format!("{key} sai kieu")))?,
        _ => return Err(bad(&format!("{key} sai kieu"))),
    };
    if n < 0 {
        return Err(bad(&format!("{key} phai la so nguyen khong am")));
    }
    Ok(usize::try_from(n).unwrap_or(usize::MAX))
}

fn parse_avatar_size(val: Option<&Value>, default: i32) -> Result<i32, Response> {
    let Some(v) = val.filter(|x| !x.is_null() && *x != "") else {
        return Ok(default);
    };
    match v {
        Value::Number(n) => n
            .as_i64()
            .and_then(|i| i32::try_from(i).ok())
            .filter(|&i| i > 0)
            .ok_or_else(|| bad("avatarSize khong hop le")),
        Value::String(s) => match s.trim().to_ascii_lowercase().as_str() {
            "small" => Ok(120),
            "medium" | "standard" => Ok(160),
            "large" | "extra" => Ok(240),
            other => other
                .parse::<i32>()
                .ok()
                .filter(|&i| i > 0)
                .ok_or_else(|| bad("avatarSize khong hop le")),
        },
        _ => Err(bad("avatarSize khong hop le")),
    }
}

fn parse_optional_string_list(
    body: &Value,
    keys: &[&str],
    max_len: usize,
) -> Result<Vec<String>, Response> {
    let Some((key, val)) = keys
        .iter()
        .find_map(|&k| body.get(k).filter(|v| !v.is_null() && *v != "").map(|v| (k, v)))
    else {
        return Ok(Vec::new());
    };
    let out: Vec<String> = match val {
        Value::String(s) => s
            .split(',')
            .map(str::trim)
            .filter(|p| !p.is_empty())
            .map(str::to_owned)
            .collect(),
        Value::Number(n) => vec![n.to_string()],
        Value::Array(items) => {
            let mut v = Vec::with_capacity(items.len());
            for item in items {
                match item {
                    Value::String(s) => {
                        let t = s.trim();
                        if t.is_empty() {
                            return Err(bad(&format!("{key} chua phan tu rong")));
                        }
                        v.push(t.to_owned());
                    }
                    Value::Number(n) => v.push(n.to_string()),
                    _ => return Err(bad(&format!("{key} sai kieu phan tu"))),
                }
            }
            v
        }
        _ => return Err(bad(&format!("{key} phai la mang hoac chuoi"))),
    };
    if out.len() > max_len {
        return Err(bad("qua_nhieu_phan_tu"));
    }
    Ok(out)
}

fn parse_string_list(body: &Value, keys: &[&str], max_len: usize) -> Result<Vec<String>, Response> {
    let first = keys[0];
    let list = parse_optional_string_list(body, keys, max_len)?;
    if list.is_empty() {
        return Err(bad(&format!("thieu {first}")));
    }
    Ok(list)
}

fn parse_i64_list(body: &Value, keys: &[&str], max_len: usize) -> Result<Vec<i64>, Response> {
    let first = keys[0];
    let strings = parse_string_list(body, keys, max_len)?;
    let mut out = Vec::with_capacity(strings.len());
    for s in strings {
        let bare = s.strip_suffix("_0").unwrap_or(&s).trim();
        let val = bare
            .parse::<i64>()
            .ok()
            .filter(|&n| n > 0)
            .ok_or_else(|| bad(&format!("{first} chua ID khong hop le")))?;
        out.push(val);
    }
    Ok(out)
}

fn parse_optional_i32_list(
    body: &Value,
    keys: &[&str],
    max_len: usize,
) -> Result<Vec<i32>, Response> {
    let first = keys[0];
    let strings = parse_optional_string_list(body, keys, max_len)?;
    let mut out = Vec::with_capacity(strings.len());
    for s in strings {
        let bare = s.strip_suffix("_0").unwrap_or(&s).trim();
        let val = bare
            .parse::<i32>()
            .ok()
            .filter(|&n| n > 0)
            .ok_or_else(|| bad(&format!("{first} chua ID khong hop le")))?;
        out.push(val);
    }
    Ok(out)
}

fn parse_i32_list(body: &Value, keys: &[&str], max_len: usize) -> Result<Vec<i32>, Response> {
    let first = keys[0];
    let out = parse_optional_i32_list(body, keys, max_len)?;
    if out.is_empty() {
        return Err(bad(&format!("thieu {first}")));
    }
    Ok(out)
}
