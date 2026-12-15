//! Mobile-mode dispatch for `/api/svc/{action}` Domain E (stickers, GIFs, Guggy, Tenor, message effects).

use std::{collections::HashSet, sync::Arc};

use axum::{extract::Request, http::StatusCode, response::Response};
use serde_json::{Value, json};

use super::super::{App, error, send::bad};
use super::mobile_common::{
    dispatch_with, http_get, mobile_error_response, parse_bool_default, parse_i64_default,
    parse_optional_i64, parse_optional_str, parse_page_param, parse_positive_i32,
    parse_required_str, parse_thread_kind, resolve_hosts, socket_call_checked, socket_checked,
};
use crate::mobile::{
    crypto::extract_zcid_identity,
    login::MobileError,
    session::MobileSession,
    sticker_ops::*,
    svc_common::resolve_suggest_sticker_hosts,
};

/// Domain E actions supported in Mobile mode (`mobile: true` in capability matrix).
pub(super) const ACTIONS: &[&str] = &[
    "get_stickers",
    "get_sticker_categories_v2",
    "get_stickers_detail",
    "get_sticker_category_detail",
    "get_recommended_stickers",
    "get_sticker_suggest_keywords",
    "get_sticker_suggestion",
    "get_sticker_hello",
    "get_a_i_sticker_list",
    "get_personalized_sticker_list",
    "update_personalized_sticker_list",
    "search_sticker",
    "get_tenor_sticker_mapping",
    "get_message_effects",
    "get_message_effect_by_id",
    "search_gifs",
    "get_trending_gifs",
    "search_guggy_gifs",
    "get_default_guggy_gifs",
];

pub(super) async fn dispatch(app: &Arc<App>, action: &str, request: Request) -> Response {
    dispatch_with(app, action, request, |session_gen, session, body| async move {
        execute(app, action, session_gen, session, &body).await
    })
    .await
}

async fn execute(
    app: &App,
    action: &str,
    session_gen: u64,
    session: MobileSession,
    body: &Value,
) -> Result<Value, Response> {
    match action {
        "get_stickers" | "get_sticker_categories_v2" => {
            let params = build_sticker_categories_params();
            socket_checked(
                app,
                session_gen,
                CMD_STICKER_CATEGORIES,
                SUBCMD_STICKER_CATEGORIES,
                params,
            )
            .await
        }
        "get_stickers_detail" => {
            if let Some(cid_i64) =
                parse_optional_i64(body, &["cate_id", "cid", "sticker_album", "cateId", "id"])?
            {
                if cid_i64 <= 0 {
                    return Err(bad("cate_id phai la so nguyen duong"));
                }
                let cate_id =
                    i32::try_from(cid_i64).map_err(|_| bad("cate_id vuot qua gioi han"))?;
                return fetch_category_detail(app, session_gen, body, cate_id).await;
            }
            let Some(sid_i64) = parse_optional_i64(body, &["sticker_id", "sid", "stickerId"])?
            else {
                return Err(bad("thieu cate_id"));
            };
            if sid_i64 <= 0 {
                return Err(bad("sticker_id phai la so nguyen duong"));
            }
            let sid = i32::try_from(sid_i64).map_err(|_| bad("sticker_id vuot qua gioi han"))?;
            mobile_sticker_detail_by_sid(app, session_gen, &session, sid).await
        }
        "get_sticker_category_detail" => {
            let cate_id =
                parse_positive_i32(body, &["cateId", "cate_id", "cid", "sticker_album", "id"])?;
            fetch_category_detail(app, session_gen, body, cate_id).await
        }
        "get_recommended_stickers" => mobile_recommended_stickers(app, session_gen).await,
        "get_sticker_suggest_keywords" => {
            let hosts =
                resolve_hosts(app, session_gen, resolve_suggest_sticker_hosts(&session)).await?;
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
            let params = build_suggest_keywords_query(&imei, &model);
            http_get(
                app,
                session_gen,
                &session,
                &hosts,
                "/suggestion/v3/getListKeyword",
                &params,
            )
            .await
        }
        "get_sticker_suggestion" => {
            let keyword = parse_sticker_keyword(body)?;
            let params = match build_sticker_suggestion_params(&keyword) {
                Ok(p) => p,
                Err(e) => return Err(mobile_error_response(app, session_gen, e).await),
            };
            socket_checked(
                app,
                session_gen,
                CMD_STICKER_SUGGESTION,
                SUBCMD_STICKER_SUGGESTION,
                params,
            )
            .await
        }
        "get_sticker_hello" => {
            let keyword = parse_optional_str(body, &["keyword", "q", "text"])?
                .unwrap_or_else(|| "hello".to_owned());
            let params = match build_sticker_suggestion_params(&keyword) {
                Ok(p) => p,
                Err(e) => return Err(mobile_error_response(app, session_gen, e).await),
            };
            socket_checked(
                app,
                session_gen,
                CMD_STICKER_SUGGESTION,
                SUBCMD_STICKER_SUGGESTION,
                params,
            )
            .await
        }
        "get_a_i_sticker_list" => {
            let params = build_ai_sticker_list_params();
            socket_checked(
                app,
                session_gen,
                CMD_AI_STICKER_LIST,
                SUBCMD_AI_STICKER_LIST,
                params,
            )
            .await
        }
        "get_personalized_sticker_list" => {
            let params = build_personalized_sticker_list_params();
            socket_checked(
                app,
                session_gen,
                CMD_PERSONALIZED_STICKER_LIST,
                SUBCMD_PERSONALIZED_STICKER_LIST,
                params,
            )
            .await
        }
        "update_personalized_sticker_list" => {
            let cates = parse_i32_list(
                body,
                &[
                    "stickerCateIds",
                    "sticker_cates",
                    "cate_ids",
                    "cateIds",
                    "cates",
                ],
                200,
                false,
            )?
            .ok_or_else(|| bad("thieu stickerCateIds"))?;
            let version = parse_i32_default(body, &["version"], 0)?;
            let params = match build_update_personalized_sticker_list_params(version, &cates) {
                Ok(p) => p,
                Err(e) => return Err(mobile_error_response(app, session_gen, e).await),
            };
            socket_checked(
                app,
                session_gen,
                CMD_UPDATE_PERSONALIZED_STICKER_LIST,
                SUBCMD_UPDATE_PERSONALIZED_STICKER_LIST,
                params,
            )
            .await
        }
        "search_sticker" => {
            run_sticker_search_complete(
                app,
                session_gen,
                body,
                COMPLETION_TYPE_STICKER,
                50,
                true,
            )
            .await
        }
        "get_tenor_sticker_mapping" => {
            let params = build_tenor_sticker_mapping_params();
            socket_checked(
                app,
                session_gen,
                CMD_TENOR_STICKER_MAPPING,
                SUBCMD_TENOR_STICKER_MAPPING,
                params,
            )
            .await
        }
        "get_message_effects" => {
            let mut effect_ids = parse_i32_list(
                body,
                &["effect_ids", "effectIds", "ids", "id"],
                255,
                true,
            )?
            .unwrap_or_default();
            if effect_ids.is_empty() {
                let settings = match app.zalo.mobile.fetch_remote_settings(&["emoticonEffect"]).await
                {
                    Ok(val) => val,
                    Err(e) => return Err(mobile_error_response(app, session_gen, e).await),
                };
                effect_ids = extract_emoticon_effect_ids(&settings);
                if effect_ids.is_empty() {
                    return Ok(json!({ "effects": [], "data": [] }));
                }
            }
            let params = match build_message_effects_params(&effect_ids) {
                Ok(p) => p,
                Err(e) => return Err(mobile_error_response(app, session_gen, e).await),
            };
            match socket_call_checked(
                app,
                session_gen,
                CMD_MESSAGE_EFFECTS,
                SUBCMD_MESSAGE_EFFECTS,
                params,
            )
            .await
            {
                Ok(val) => Ok(val),
                Err((_, MobileError::Server { code: 1001, .. })) => {
                    Ok(json!({ "effects": [], "data": [] }))
                }
                Err((err_gen, err)) => Err(mobile_error_response(app, err_gen, err).await),
            }
        }
        "get_message_effect_by_id" => {
            let id = parse_positive_i32(body, &["id", "effect_id", "effectId"])?;
            let params = match build_message_effects_params(&[id]) {
                Ok(p) => p,
                Err(e) => return Err(mobile_error_response(app, session_gen, e).await),
            };
            let raw = socket_checked(
                app,
                session_gen,
                CMD_MESSAGE_EFFECTS,
                SUBCMD_MESSAGE_EFFECTS,
                params,
            )
            .await?;
            Ok(extract_single_effect(&raw, id))
        }
        "search_gifs" => {
            run_sticker_search_complete(
                app,
                session_gen,
                body,
                COMPLETION_TYPE_GIF,
                10,
                true,
            )
            .await
        }
        "get_trending_gifs" => {
            run_sticker_search_complete(
                app,
                session_gen,
                body,
                COMPLETION_TYPE_GIF,
                10,
                false,
            )
            .await
        }
        "search_guggy_gifs" => {
            run_sticker_search_complete(
                app,
                session_gen,
                body,
                COMPLETION_TYPE_GUGGY,
                10,
                true,
            )
            .await
        }
        "get_default_guggy_gifs" => {
            run_sticker_search_complete(
                app,
                session_gen,
                body,
                COMPLETION_TYPE_GUGGY,
                10,
                false,
            )
            .await
        }
        _ => Err(error(
            StatusCode::NOT_IMPLEMENTED,
            "chua_ho_tro_dien_thoai",
        )),
    }
}

async fn fetch_category_detail(
    app: &App,
    session_gen: u64,
    body: &Value,
    cate_id: i32,
) -> Result<Value, Response> {
    let icon_size = parse_i32_default(body, &["icon_size", "iconSize"], DEFAULT_STICKER_ICON_SIZE)?;
    let version = parse_i32_default(body, &["version"], DEFAULT_STICKER_VERSION)?;
    let info_params = build_sticker_category_info_params(cate_id);
    let cate_raw = socket_checked(
        app,
        session_gen,
        CMD_STICKER_CATEGORY_INFO,
        SUBCMD_STICKER_CATEGORY_INFO,
        info_params,
    )
    .await?;
    let list_params = build_sticker_category_stickers_params(cate_id, icon_size, version);
    let list_raw = socket_checked(
        app,
        session_gen,
        CMD_STICKER_CATEGORY_LIST,
        SUBCMD_STICKER_CATEGORY_LIST,
        list_params,
    )
    .await?;
    Ok(merge_sticker_category_detail(cate_id, &cate_raw, &list_raw))
}

pub(in crate::rest) async fn mobile_search_stickers(
    app: &App,
    session_gen: u64,
    keyword: &str,
    limit: i16,
) -> Result<Value, Response> {
    let params = match build_sticker_search_params(
        COMPLETION_TYPE_STICKER,
        keyword,
        limit,
        0,
        "",
    ) {
        Ok(p) => p,
        Err(e) => return Err(mobile_error_response(app, session_gen, e).await),
    };
    socket_checked(
        app,
        session_gen,
        CMD_STICKER_SEARCH_COMPLETE,
        SUBCMD_STICKER_SEARCH_COMPLETE,
        params,
    )
    .await
}

pub(in crate::rest) async fn mobile_recommended_stickers(
    app: &App,
    session_gen: u64,
) -> Result<Value, Response> {
    let params = build_recommended_stickers_params();
    socket_checked(
        app,
        session_gen,
        CMD_RECOMMENDED_STICKERS,
        SUBCMD_RECOMMENDED_STICKERS,
        params,
    )
    .await
}

pub(in crate::rest) async fn mobile_category_detail(
    app: &App,
    session_gen: u64,
    cate_id: i32,
) -> Result<Value, Response> {
    fetch_category_detail(app, session_gen, &json!({}), cate_id).await
}

pub(in crate::rest) async fn mobile_sticker_detail_by_sid(
    app: &App,
    session_gen: u64,
    session: &MobileSession,
    sid: i32,
) -> Result<Value, Response> {
    let client = match app.zalo.mobile.http_client() {
        Ok(c) => c,
        Err(e) => return Err(mobile_error_response(app, session_gen, e).await),
    };
    match fetch_sticker_detail_by_sid(&client, session, sid).await {
        Ok(val) => Ok(val),
        Err(e) => Err(mobile_error_response(app, session_gen, e).await),
    }
}

async fn run_sticker_search_complete(
    app: &App,
    session_gen: u64,
    body: &Value,
    completion_type: i32,
    default_limit: usize,
    require_keyword: bool,
) -> Result<Value, Response> {
    let mut keyword = if require_keyword {
        parse_required_str(body, &["keyword", "q", "text"])?
    } else {
        parse_optional_str(body, &["keyword", "q", "text"])?.unwrap_or_default()
    };
    let limit = parse_page_param(body, "limit", default_limit, i16::MAX as usize)? as i16;
    let is_group = parse_is_group_flag(body)?;
    let mut tracking_json =
        parse_optional_str(body, &["tracking_json", "trackingJson", "tracking"])?
            .unwrap_or_default();

    if !require_keyword && keyword.trim().is_empty() {
        match app.zalo.mobile.fetch_remote_settings(&["searchFunctions"]).await {
            Ok(settings) => {
                if let Some(default_kw) =
                    extract_default_search_keyword(&settings, completion_type)
                {
                    keyword = default_kw;
                    if tracking_json.is_empty() {
                        tracking_json =
                            build_default_search_tracking_json(completion_type, &keyword);
                    }
                }
            }
            Err(e @ MobileError::SessionExpired { .. }) => {
                return Err(mobile_error_response(app, session_gen, e).await);
            }
            Err(_) => {}
        }
        if keyword.trim().is_empty() {
            let offset = parse_page_param(body, "offset", 0, usize::MAX)?;
            let params = build_trending_stickers_params();
            let raw = socket_checked(
                app,
                session_gen,
                CMD_TRENDING_STICKERS,
                SUBCMD_TRENDING_STICKERS,
                params,
            )
            .await?;
            return match extract_trending_gifs_response(
                &raw,
                completion_type,
                offset,
                usize::try_from(limit).unwrap_or(0),
            ) {
                Ok(val) => Ok(val),
                Err(e) => Err(mobile_error_response(app, session_gen, e).await),
            };
        }
    }

    let params = match build_sticker_search_params(
        completion_type,
        &keyword,
        limit,
        is_group,
        &tracking_json,
    ) {
        Ok(p) => p,
        Err(e) => return Err(mobile_error_response(app, session_gen, e).await),
    };
    let raw = socket_checked(
        app,
        session_gen,
        CMD_STICKER_SEARCH_COMPLETE,
        SUBCMD_STICKER_SEARCH_COMPLETE,
        params,
    )
    .await?;
    if matches!(completion_type, COMPLETION_TYPE_GIF | COMPLETION_TYPE_GUGGY) {
        match normalize_search_complete_gifs_response(&raw, completion_type) {
            Ok(val) => Ok(val),
            Err(e) => Err(mobile_error_response(app, session_gen, e).await),
        }
    } else {
        Ok(raw)
    }
}

fn parse_i32_default(body: &Value, keys: &[&str], default: i32) -> Result<i32, Response> {
    let v = parse_i64_default(body, keys, i64::from(default))?;
    i32::try_from(v).map_err(|_| bad(&format!("{} vuot qua gioi han", keys[0])))
}

fn parse_is_group_flag(body: &Value) -> Result<u8, Response> {
    if body
        .get("is_group")
        .is_some_and(|v| !v.is_null() && *v != "")
    {
        Ok(u8::from(parse_bool_default(body, "is_group", false)?))
    } else {
        Ok(u8::from(parse_thread_kind(body)? == "group"))
    }
}

fn parse_sticker_keyword(body: &Value) -> Result<String, Response> {
    if let Some(kw) = parse_optional_str(body, &["keyword", "q", "text", "word"])? {
        return Ok(kw);
    }
    if let Some(opt_val) = body.get("options").filter(|v| !v.is_null()) {
        match opt_val {
            Value::String(s) => {
                let t = s.trim();
                if t.starts_with('{') {
                    let parsed: Value = serde_json::from_str(t)
                        .map_err(|_| bad("options phai la chuoi hoac JSON object"))?;
                    if let Some(kw) =
                        parse_optional_str(&parsed, &["keyword", "q", "text", "word"])?
                    {
                        return Ok(kw);
                    }
                } else if !t.is_empty() {
                    return Ok(t.to_owned());
                }
            }
            Value::Object(_) => {
                if let Some(kw) =
                    parse_optional_str(opt_val, &["keyword", "q", "text", "word"])?
                {
                    return Ok(kw);
                }
            }
            _ => return Err(bad("options phai la chuoi hoac object")),
        }
    }
    if let Some(params_val) = body.get("params").filter(|v| !v.is_null()) {
        match params_val {
            Value::Object(_) => {
                if let Some(kw) =
                    parse_optional_str(params_val, &["keyword", "q", "text", "word"])?
                {
                    return Ok(kw);
                }
            }
            Value::String(s) => {
                let t = s.trim();
                if t.starts_with('{') {
                    if let Ok(parsed) = serde_json::from_str::<Value>(t) {
                        if let Some(kw) =
                            parse_optional_str(&parsed, &["keyword", "q", "text", "word"])?
                        {
                            return Ok(kw);
                        }
                    }
                }
            }
            _ => {}
        }
    }
    Err(bad("thieu keyword"))
}

fn parse_i32_item(val: &Value, key: &str) -> Result<i32, Response> {
    let n = match val {
        Value::Number(num) => num
            .as_i64()
            .ok_or_else(|| bad(&format!("{key} khong hop le")))?,
        Value::String(s) => {
            let t = s.trim();
            if t.is_empty() {
                return Err(bad(&format!("{key} khong hop le")));
            }
            t.parse::<i64>()
                .map_err(|_| bad(&format!("{key} khong hop le")))?
        }
        _ => return Err(bad(&format!("{key} khong hop le"))),
    };
    if n <= 0 {
        return Err(bad(&format!("{key} phai la so nguyen duong")));
    }
    i32::try_from(n).map_err(|_| bad(&format!("{key} vuot qua gioi han")))
}

fn parse_i32_list(
    body: &Value,
    keys: &[&str],
    max_items: usize,
    allow_params_fallback: bool,
) -> Result<Option<Vec<i32>>, Response> {
    let found = keys
        .iter()
        .find_map(|&k| body.get(k).filter(|v| !v.is_null() && *v != "").map(|v| (k, v)))
        .or_else(|| {
            if !allow_params_fallback {
                return None;
            }
            let params_obj = body.get("params")?.as_object()?;
            keys.iter().find_map(|&k| {
                params_obj
                    .get(k)
                    .filter(|v| !v.is_null() && *v != "")
                    .map(|v| (k, v))
            })
        });
    let Some((key, val)) = found else {
        return Ok(None);
    };

    let raw_items: Vec<i32> = match val {
        Value::Array(arr) => {
            let mut out = Vec::with_capacity(arr.len());
            for item in arr {
                out.push(parse_i32_item(item, key)?);
            }
            out
        }
        Value::Number(_) => vec![parse_i32_item(val, key)?],
        Value::String(s) => {
            let t = s.trim();
            if t.is_empty() {
                return Ok(None);
            }
            if t.starts_with('[') {
                let arr: Vec<Value> = serde_json::from_str(t)
                    .map_err(|_| bad(&format!("{key} phai la mang so nguyen")))?;
                let mut out = Vec::with_capacity(arr.len());
                for item in &arr {
                    out.push(parse_i32_item(item, key)?);
                }
                out
            } else {
                let mut out = Vec::new();
                for part in t.split(',').map(str::trim).filter(|p| !p.is_empty()) {
                    let n = part
                        .parse::<i64>()
                        .ok()
                        .filter(|&v| v > 0)
                        .and_then(|v| i32::try_from(v).ok())
                        .ok_or_else(|| bad(&format!("{key} khong hop le")))?;
                    out.push(n);
                }
                out
            }
        }
        _ => return Err(bad(&format!("{key} khong hop le"))),
    };

    if raw_items.len() > max_items {
        return Err(bad("qua_nhieu_id"));
    }

    let mut seen = HashSet::with_capacity(raw_items.len());
    let mut deduped = Vec::with_capacity(raw_items.len());
    for id in raw_items {
        if seen.insert(id) {
            deduped.push(id);
        }
    }
    Ok(Some(deduped))
}
