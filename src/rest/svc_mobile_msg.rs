//! Mobile-mode dispatch for `/api/svc/{action}` (Domain D: messages, cloud history, media store, quick messages).

use std::{collections::HashSet, sync::Arc};

use axum::{
    extract::Request,
    http::StatusCode,
    response::Response,
};
use serde_json::{Value, json};

use super::super::{
    App, error,
    send::{
        EffectiveTtl, attach_effective_ttl_fields, attach_mobile_svc_ttl_envelope_fields,
        attach_ralo_auto_delete, bad, effective_server_ttl, explicit_ttl_given,
        parse_ralo_auto_delete, resolve_mobile_send_ttl, send_json_response,
    },
};
use super::mobile_common::{
    dispatch_with, http_post, mobile_error_response, parse_bool_default, parse_i64_default,
    parse_ids_i64, parse_optional_i64, parse_optional_str, parse_page_param, parse_positive_i32,
    parse_positive_i64, parse_required_str, parse_str_list, parse_thread_kind, resolve_hosts,
    socket_checked,
};
use crate::mobile::{
    id_map::{IdKind, IdMapStore, is_pc_id},
    msg_ops::*,
    session::MobileSession,
    svc_common::resolve_mfetch_hosts,
};

/// Domain D actions routed through the native Mobile runtime (`mobile: true` in capability matrix).
pub(super) const ACTIONS: &[&str] = &[
    "get_group_chat_history",
    "parse_link",
    "get_conv_offline_messages",
    "get_group_cloud_message_jump",
    "get_group_cloud_message_path",
    "get_multi_group_cloud_messages",
    "get_conversation_media",
    "get_media_store_preview",
    "get_personal_media",
    "get_personal_media_preview",
    "get_quick_message",
    "add_quick_message",
    "update_quick_message",
    "remove_quick_message",
    "quote_message",
    "forward_message",
    "send_delivered_event",
    "undo_multi_message",
    "remove_conversation_media",
    "remove_personal_media",
    "get_direct_message_status",
    "get_group_message_status",
];

pub(super) async fn dispatch(app: &Arc<App>, action: &str, request: Request) -> Response {
    dispatch_with(app, action, request, |session_gen, session, body| async move {
        execute(app, action, session_gen, session, &body).await
    })
    .await
}

async fn mfetch_post(
    app: &App,
    session_gen: u64,
    session: &MobileSession,
    path: &str,
    inner_params: &Value,
) -> Result<Value, Response> {
    let hosts = resolve_hosts(app, session_gen, resolve_mfetch_hosts(session)).await?;
    let device = app.zalo.mobile.login_snapshot().device;
    http_post(
        app,
        session_gen,
        session,
        device.as_ref(),
        &hosts,
        path,
        inner_params,
    )
    .await
}

fn parse_mfetch_entry(obj: &Value, default_load: i64) -> Result<MfetchGroupRange, Response> {
    let gid = parse_positive_i64(obj, &["gId", "groupId", "group_id", "grid", "gid", "id"])?;
    let from_gmi = parse_i64_default(obj, &["fGmi", "from_gmi", "f_gmi"], 0)?;
    let from_cmi = parse_i64_default(obj, &["fCmi", "from_cmi", "f_cmi"], 0)?;
    let to_gmi = parse_i64_default(obj, &["tGmi", "to_gmi", "t_gmi"], 0)?;
    let to_cmi = parse_i64_default(obj, &["tCmi", "to_cmi", "t_cmi"], 0)?;
    let load = parse_i64_default(obj, &["load", "count"], default_load)?.clamp(1, 1000);
    Ok(MfetchGroupRange {
        gid,
        from_gmi,
        from_cmi,
        to_gmi,
        to_cmi,
        load,
    })
}

fn parse_mfetch_entries_array(arr: &[Value], default_load: i64) -> Result<Vec<MfetchGroupRange>, Response> {
    if arr.is_empty() {
        return Err(bad("danh sach nhom rong"));
    }
    if arr.len() > 200 {
        return Err(bad("qua_nhieu_id"));
    }
    let mut entries = Vec::with_capacity(arr.len());
    for item in arr {
        if !item.is_object() {
            return Err(bad("moi phan tu phai la object"));
        }
        entries.push(parse_mfetch_entry(item, default_load)?);
    }
    Ok(entries)
}

fn build_offline_group_payload(
    preload: bool,
    entries: &[MfetchGroupRange],
) -> Result<Value, Response> {
    let res = if preload {
        let gids: Vec<i64> = entries.iter().map(|e| e.gid).collect();
        build_preload_groups_payload(&gids)
    } else {
        build_mfetch_payload(entries)
    };
    res.map_err(|e| bad(&e.to_string()))
}

fn normalize_offline_json_value(
    val: &Value,
    raw_passthrough: Option<&str>,
    preload: bool,
    load: i64,
) -> Result<Value, Response> {
    let passthrough = || -> Result<Value, Response> {
        let s = raw_passthrough
            .map(|raw| raw.to_owned())
            .unwrap_or_else(|| val.to_string());
        Ok(json!({ "data": s }))
    };
    match val {
        Value::Array(arr) => {
            let entries = parse_mfetch_entries_array(arr, load)?;
            build_offline_group_payload(preload, &entries)
        }
        Value::Object(obj) => {
            if preload && obj.contains_key("gIds") {
                let arr = obj
                    .get("gIds")
                    .and_then(Value::as_array)
                    .ok_or_else(|| bad("gIds khong hop le"))?;
                let entries = parse_mfetch_entries_array(arr, load)?;
                build_offline_group_payload(true, &entries)
            } else if obj.contains_key("gIds") {
                passthrough()
            } else if obj.contains_key("gId") || obj.contains_key("groupId") {
                let entry = parse_mfetch_entry(val, load)?;
                build_offline_group_payload(preload, &[entry])
            } else {
                passthrough()
            }
        }
        _ => passthrough(),
    }
}

fn normalize_offline_payload_input(
    raw: &Value,
    preload: bool,
    load: i64,
    empty_err: &str,
    invalid_err: &str,
) -> Result<Value, Response> {
    match raw {
        Value::String(s) => {
            let t = s.trim();
            if t.is_empty() {
                return Err(bad(empty_err));
            }
            match serde_json::from_str::<Value>(t) {
                Ok(parsed) if parsed.is_object() || parsed.is_array() => {
                    normalize_offline_json_value(&parsed, Some(t), preload, load)
                }
                _ => Ok(json!({ "data": t })),
            }
        }
        Value::Object(_) | Value::Array(_) => {
            normalize_offline_json_value(raw, None, preload, load)
        }
        _ => Err(bad(invalid_err)),
    }
}

fn parse_media_json_param(body: &Value) -> Result<String, Response> {
    let Some(val) = ["media_json", "mediaJson", "media"]
        .iter()
        .find_map(|&k| body.get(k).filter(|v| !v.is_null()))
    else {
        return Ok(String::new());
    };
    match val {
        Value::String(s) => Ok(s.trim().to_owned()),
        Value::Object(_) | Value::Array(_) => Ok(val.to_string()),
        _ => Err(bad("media_json phai la chuoi hoac object")),
    }
}

fn parse_media_type_i32(body: &Value) -> Result<i32, Response> {
    let n = parse_i64_default(body, &["media_type", "mediaType"], 0)?;
    i32::try_from(n).map_err(|_| bad("media_type vuot qua gioi han"))
}

fn prepare_qmsg_text(msg_type: &str, content: &Value) -> String {
    if let Some(s) = content.as_str() {
        return s.to_owned();
    }
    if msg_type == "chat.todo" {
        return content
            .get("params")
            .and_then(Value::as_str)
            .and_then(|raw| serde_json::from_str::<Value>(raw).ok())
            .and_then(|parsed| {
                parsed
                    .pointer("/item/content")
                    .and_then(Value::as_str)
                    .map(str::to_owned)
            })
            .unwrap_or_default();
    }
    String::new()
}

fn prepare_qmsg_attach(
    msg_type: &str,
    content: &Value,
    property_ext: Option<&Value>,
) -> Option<Value> {
    if content.is_string() {
        return property_ext.filter(|v| v.is_object()).cloned();
    }
    if msg_type == "chat.todo" {
        return Some(json!({
            "properties": {
                "color": 0,
                "size": 0,
                "type": 0,
                "subType": 0,
                "ext": r#"{"shouldParseLinkOrContact":0}"#
            }
        }));
    }
    let obj = content.as_object()?;
    let mut out = obj.clone();
    if let Some(thumb) = obj.get("thumb").filter(|v| !v.is_null()) {
        out.insert("thumbUrl".into(), thumb.clone());
    }
    if let Some(href) = obj.get("href").filter(|v| !v.is_null()) {
        out.insert("oriUrl".into(), href.clone());
        out.insert("normalUrl".into(), href.clone());
    }
    Some(Value::Object(out))
}

fn parse_json_array_param(val: &Value, err_msg: &str) -> Result<Vec<Value>, Response> {
    match val {
        Value::Array(arr) => Ok(arr.clone()),
        Value::String(s) => {
            let trimmed = s.trim();
            if trimmed.is_empty() {
                return Err(bad(err_msg));
            }
            match serde_json::from_str::<Value>(trimmed) {
                Ok(Value::Array(arr)) => Ok(arr),
                _ => Err(bad(err_msg)),
            }
        }
        _ => Err(bad(err_msg)),
    }
}

fn parse_item_i64(item: &Value, keys: &[&str]) -> Result<Option<i64>, Response> {
    let Some((key, val)) = keys.iter().find_map(|&k| {
        item.get(k)
            .filter(|v| !v.is_null() && *v != "")
            .map(|v| (k, v))
    }) else {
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
    Ok(Some(n))
}

fn find_history_message<'a>(history: &'a [Value], gmi_str: &str, cmi_str: &str) -> Option<&'a Value> {
    history.iter().rev().find(|m| {
        (!gmi_str.is_empty()
            && [&m["id"], &m["global_msg_id"], &m["raw"]["msgId"], &m["raw"]["globalMsgId"]]
                .iter()
                .any(|v| crate::zalo::cursor::text(v) == gmi_str))
            || (!cmi_str.is_empty()
                && [&m["client_id"], &m["raw"]["cliMsgId"], &m["raw"]["cmi"]]
                    .iter()
                    .any(|v| crate::zalo::cursor::text(v) == cmi_str))
    })
}

fn resolve_history_actor_i64(
    id_map: &IdMapStore,
    own_uid: &str,
    session_uid: i64,
    raw: &str,
) -> i64 {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed == "0" {
        return 0;
    }
    if is_pc_id(trimmed) {
        if !own_uid.trim().is_empty() && trimmed == own_uid.trim() {
            return session_uid;
        }
        let wire = id_map.wire_mobile_id(IdKind::User, trimmed);
        if is_pc_id(&wire) {
            return 0;
        }
        wire.trim().parse::<i64>().unwrap_or(0)
    } else {
        trimmed.parse::<i64>().unwrap_or(0)
    }
}

fn enrich_from_history(
    id_map: &IdMapStore,
    own_uid: &str,
    session_uid: i64,
    found: &Value,
    cmi: &mut i64,
    wire_mt: &mut i32,
    owner_id: &mut i64,
) {
    if *cmi <= 0 {
        *cmi = json_i64_field(&found["raw"], &["cliMsgId", "cmi"]);
        if *cmi <= 0 {
            *cmi = found["client_id"]
                .as_str()
                .and_then(|s| s.trim().parse::<i64>().ok())
                .unwrap_or(0);
        }
    }
    if *wire_mt == 0
        && let Some(mt) = found["raw"]["msgType"].as_str()
    {
        *wire_mt = crate::mobile::chat::wire_server_msg_type(mt);
    }
    if *owner_id <= 0 {
        let raw_sid = ["uidFrom", "fromUid", "si"].iter().find_map(|k| {
            found["raw"].get(*k).and_then(|v| {
                let s = crate::zalo::cursor::text(v);
                let t = s.trim();
                (!t.is_empty() && t != "0").then(|| t.to_owned())
            })
        });
        let sid = raw_sid
            .as_deref()
            .map(|s| resolve_history_actor_i64(id_map, own_uid, session_uid, s))
            .unwrap_or(0);
        if sid > 0 {
            *owner_id = sid;
        }
    }
}

async fn apply_local_message_changes(
    id_map: &IdMapStore,
    ingress: &crate::ingress::Ingress,
    kind: &str,
    thread_id: &str,
    aliases: Vec<String>,
    pairs: Vec<(String, String)>,
    is_delete: bool,
) -> Result<Vec<String>, Response> {
    if pairs.is_empty() {
        return Ok(Vec::new());
    }
    let id_kind = if kind == "group" { IdKind::Group } else { IdKind::User };
    let canonical_thread = id_map.canonical_id(id_kind, thread_id);
    let store = ingress.store.clone();
    let k = kind.to_owned();
    let target_threads = if aliases.is_empty() {
        vec![thread_id.to_owned()]
    } else {
        aliases
    };
    let changed = tokio::task::spawn_blocking(move || {
        let mut all = Vec::new();
        for (g, c) in pairs {
            let ids = json!({ "msgId": g, "cliMsgId": c });
            let mut list = store
                .change_message_many(&k, &target_threads, &ids, is_delete)
                .map_err(|_| ())?;
            all.append(&mut list);
        }
        Ok::<Vec<String>, ()>(all)
    })
    .await
    .map_err(|_| error(StatusCode::SERVICE_UNAVAILABLE, "loi_kho_tin"))?
    .map_err(|()| error(StatusCode::SERVICE_UNAVAILABLE, "loi_kho_tin"))?;

    ingress.events.publish_for(
        ingress.own_uid(),
        json!({
            "type": if is_delete { "delete" } else { "recall" },
            "thread_type": kind,
            "thread_id": canonical_thread,
            "msg_ids": changed,
            "at": crate::auth::now(),
        }),
    );
    Ok(changed)
}

async fn load_thread_history(
    app: &App,
    kind: &str,
    id_kind: IdKind,
    thread_id: &str,
    limit: usize,
) -> Option<(Arc<crate::ingress::Ingress>, Vec<Value>)> {
    let ingress = app.zalo.local_ingress()?;
    let store = ingress.store.clone();
    let k = kind.to_owned();
    let mut aliases = app.zalo.mobile.id_map().alias_ids(id_kind, thread_id);
    if aliases.is_empty() {
        aliases.push(thread_id.to_owned());
    }
    let history =
        tokio::task::spawn_blocking(move || store.history_many(&k, &aliases, limit, 0, None))
            .await
            .ok()?
            .ok()?
            .0;
    Some((ingress, history))
}

fn send_to_me_tid(session: &MobileSession) -> i64 {
    if session.send_to_me_id > 0 {
        session.send_to_me_id
    } else {
        crate::mobile::constants::DEFAULT_SEND_TO_ME_ID
    }
}

fn resolve_media_aliases(app: &App, kind: &str, tid: i64) -> Vec<String> {
    let id_kind = if kind == "group" {
        IdKind::Group
    } else {
        IdKind::User
    };
    let t = tid.to_string();
    let mut aliases = app.zalo.mobile.id_map().alias_ids(id_kind, &t);
    if aliases.is_empty() {
        aliases.push(t);
    }
    aliases
}

fn json_id_matches(val: Option<&Value>, cursor: &str) -> bool {
    match val {
        Some(Value::String(s)) => s.trim() == cursor,
        Some(Value::Number(n)) => n.to_string() == cursor,
        _ => false,
    }
}

fn message_matches_cursor(m: &Value, cursor: &str) -> bool {
    json_id_matches(m.get("id"), cursor)
}

fn parse_optional_media_cursor(body: &Value) -> Result<Option<String>, Response> {
    for key in ["lastId", "last_id", "lastFetchId", "last_fetch_id"] {
        if let Some(val) = parse_optional_str(body, &[key])? {
            if val != "0" {
                return Ok(Some(val));
            }
        }
    }
    Ok(None)
}

async fn query_local_media_items(
    app: &App,
    kind: &str,
    tid: i64,
    media_type: Option<&str>,
    limit: usize,
    cursor: Option<String>,
) -> Result<(Vec<Value>, bool), Response> {
    filter_conversation_media(&[], media_type, 0).map_err(|e| bad(&e.to_string()))?;
    let ingress = app
        .zalo
        .local_ingress()
        .ok_or_else(|| error(StatusCode::UNAUTHORIZED, "chua_dang_nhap"))?;
    let store = ingress.store.clone();
    let k = kind.to_owned();
    let aliases = resolve_media_aliases(app, kind, tid);
    let mt = media_type.map(str::to_owned);
    tokio::task::spawn_blocking(move || -> Result<(Vec<Value>, bool), ()> {
        let target = limit.saturating_add(1);
        let mut before: Option<(f64, i64)> = None;
        let mut seen_ids: HashSet<String> = HashSet::new();
        let mut passed_cursor = cursor.is_none();
        let mut page_size: usize = 500;
        let mut collected: Vec<Value> = Vec::new();
        loop {
            let (page, next_before) = store
                .history_many_before(&k, &aliases, page_size, before, &mut seen_ids)
                .map_err(|_| ())?;
            let slice_end = if passed_cursor {
                page.len()
            } else if let Some(pos) = cursor
                .as_deref()
                .and_then(|id| page.iter().rposition(|m| message_matches_cursor(m, id)))
            {
                passed_cursor = true;
                pos
            } else {
                0
            };
            if slice_end > 0 {
                let need = target.saturating_sub(collected.len());
                if let Ok(matched) =
                    filter_conversation_media(&page[..slice_end], mt.as_deref(), need)
                {
                    collected.extend(matched);
                }
            }
            if collected.len() >= target {
                break;
            }
            let Some(nb) = next_before else {
                break;
            };
            before = Some(nb);
            page_size = page_size.saturating_mul(2).min(8_000);
        }
        let has_more = collected.len() > limit;
        collected.truncate(limit);
        Ok((collected, has_more))
    })
    .await
    .map_err(|_| error(StatusCode::SERVICE_UNAVAILABLE, "loi_kho_tin"))?
    .map_err(|_| error(StatusCode::SERVICE_UNAVAILABLE, "loi_kho_tin"))
}

async fn query_local_media_preview(
    app: &App,
    kind: &str,
    tid: i64,
    limit: usize,
) -> Result<Value, Response> {
    let ingress = app
        .zalo
        .local_ingress()
        .ok_or_else(|| error(StatusCode::UNAUTHORIZED, "chua_dang_nhap"))?;
    let store = ingress.store.clone();
    let k = kind.to_owned();
    let aliases = resolve_media_aliases(app, kind, tid);
    let (medias, files, links, items, has_more) = tokio::task::spawn_blocking(
        move || -> Result<(Vec<Value>, Vec<Value>, Vec<Value>, Vec<Value>, bool), ()> {
            let target = limit.saturating_add(1);
            let mut before: Option<(f64, i64)> = None;
            let mut seen_ids: HashSet<String> = HashSet::new();
            let mut page_size: usize = 500;
            let mut medias: Vec<Value> = Vec::new();
            let mut files: Vec<Value> = Vec::new();
            let mut links: Vec<Value> = Vec::new();
            let mut items: Vec<Value> = Vec::new();
            loop {
                let (page, next_before) = store
                    .history_many_before(&k, &aliases, page_size, before, &mut seen_ids)
                    .map_err(|_| ())?;
                if !page.is_empty() {
                    for (bucket, mt) in [
                        (&mut medias, "media"),
                        (&mut files, "file"),
                        (&mut links, "link"),
                        (&mut items, "all"),
                    ] {
                        if bucket.len() < target {
                            let need = target.saturating_sub(bucket.len());
                            if let Ok(matched) = filter_conversation_media(&page, Some(mt), need) {
                                bucket.extend(matched);
                            }
                        }
                    }
                }
                if medias.len() >= target
                    && files.len() >= target
                    && links.len() >= target
                    && items.len() >= target
                {
                    break;
                }
                let Some(nb) = next_before else {
                    break;
                };
                before = Some(nb);
                page_size = page_size.saturating_mul(2).min(8_000);
            }
            let has_more = medias.len() > limit
                || files.len() > limit
                || links.len() > limit
                || items.len() > limit;
            medias.truncate(limit);
            files.truncate(limit);
            links.truncate(limit);
            items.truncate(limit);
            Ok((medias, files, links, items, has_more))
        },
    )
    .await
    .map_err(|_| error(StatusCode::SERVICE_UNAVAILABLE, "loi_kho_tin"))?
    .map_err(|_| error(StatusCode::SERVICE_UNAVAILABLE, "loi_kho_tin"))?;
    Ok(json!({
        "medias": medias,
        "files": files,
        "links": links,
        "items": items,
        "hasMore": has_more,
    }))
}

async fn remove_media_for_thread(
    app: &App,
    session_gen: u64,
    session: &MobileSession,
    kind: &str,
    tid: i64,
    body: &Value,
) -> Result<Value, Response> {
    let is_group = kind == "group";
    let delete_for = match parse_optional_str(body, &["delete_for", "deleteFor"])? {
        Some(s) => match s.to_ascii_lowercase().as_str() {
            "me" => "me",
            "all" => "all",
            _ => return Err(bad("delete_for phai la me|all")),
        },
        None => {
            if parse_bool_default(body, "only_me", true)? {
                "me"
            } else {
                "all"
            }
        }
    };
    let delete_all = delete_for == "all";

    let raw_items: Vec<Value> = if let Some(arr_val) = body
        .get("items")
        .or_else(|| body.get("msgs"))
        .filter(|v| !v.is_null())
    {
        let arr = parse_json_array_param(arr_val, "items phai la danh sach JSON")?;
        if arr.is_empty() || arr.len() > 50 {
            return Err(bad("items phai co tu 1 den 50 muc"));
        }
        arr
    } else {
        let ids = parse_ids_i64(
            body,
            &["media_id", "mediaId", "media_ids", "msg_id", "msgId", "msg_ids"],
        )?;
        let top_cmi = parse_optional_i64(body, &["cli_msg_id", "cliMsgId"])?;
        let top_owner = parse_optional_i64(body, &["owner_id", "ownerId", "sender_id"])?;
        let top_mt = parse_optional_str(body, &["msg_type", "msgType"])?;
        ids.into_iter()
            .map(|mid| {
                let mut obj = json!({ "msg_id": mid });
                if let Some(c) = top_cmi {
                    obj["cli_msg_id"] = json!(c);
                }
                if let Some(o) = top_owner {
                    obj["owner_id"] = json!(o);
                }
                if let Some(ref mt) = top_mt {
                    obj["msg_type"] = json!(mt);
                }
                obj
            })
            .collect()
    };

    let tid_str = tid.to_string();
    let id_kind = if is_group { IdKind::Group } else { IdKind::User };
    let id_map = app.zalo.mobile.id_map();
    let mut aliases = id_map.alias_ids(id_kind, &tid_str);
    if aliases.is_empty() {
        aliases.push(tid_str.clone());
    }
    let loaded = load_thread_history(app, kind, id_kind, &tid_str, 500).await;
    let own_uid_str = loaded
        .as_ref()
        .map(|(ing, _)| ing.own_uid().to_owned())
        .unwrap_or_default();
    let own_uid_num = loaded
        .as_ref()
        .and_then(|(ing, _)| {
            let own = ing.own_uid();
            if is_pc_id(own) {
                None
            } else {
                own.parse::<i64>().ok()
            }
        })
        .unwrap_or(session.uid);
    let history_ref = loaded.as_ref().map(|(_, h)| h.as_slice()).unwrap_or(&[]);

    let mut resolved = Vec::with_capacity(raw_items.len());
    for item in &raw_items {
        if !item.is_object() {
            return Err(bad("moi muc media phai la object"));
        }
        let gmi = parse_item_i64(
            item,
            &["msg_id", "msgId", "globalMsgId", "global_msg_id", "media_id", "mediaId"],
        )?
        .unwrap_or(0);
        let mut cmi = parse_item_i64(item, &["cli_msg_id", "cliMsgId", "cmi"])?.unwrap_or(0);
        if gmi <= 0 && cmi <= 0 {
            return Err(bad("thieu msg_id hoac cli_msg_id"));
        }
        let mut owner_id =
            parse_item_i64(item, &["owner_id", "ownerId", "sender_id", "senderId", "uidFrom"])?
                .unwrap_or(0);
        let msg_type_str = parse_optional_str(item, &["msg_type", "msgType"])?;
        let mut wire_mt = match msg_type_str {
            Some(ref mt) => resolve_qmsg_wire_type(mt, None) as i32,
            None => 0,
        };

        let gmi_lookup = if gmi > 0 { gmi.to_string() } else { String::new() };
        let cmi_lookup = if cmi > 0 { cmi.to_string() } else { String::new() };
        if let Some(found) = find_history_message(history_ref, &gmi_lookup, &cmi_lookup) {
            enrich_from_history(
                &id_map,
                &own_uid_str,
                session.uid,
                found,
                &mut cmi,
                &mut wire_mt,
                &mut owner_id,
            );
        }
        if delete_all && (gmi <= 0 || cmi <= 0) {
            return Err(bad("thu hoi media can du msg_id va cli_msg_id"));
        }
        if owner_id <= 0 {
            owner_id = own_uid_num;
        }
        if wire_mt == 0 {
            wire_mt = 32;
        }
        resolved.push((gmi, cmi, wire_mt, owner_id));
    }

    let mut results = Vec::with_capacity(resolved.len());
    let mut local_pairs = Vec::with_capacity(resolved.len());
    for (gmi, cmi, wire_mt, owner_id) in resolved {
        let gmi_str = if gmi > 0 { gmi.to_string() } else { String::new() };
        let cmi_str = if cmi > 0 { cmi.to_string() } else { String::new() };
        let call_res = if delete_all {
            app.zalo
                .mobile
                .recall_message(is_group, tid, cmi, gmi, wire_mt, owner_id)
                .await
        } else {
            app.zalo
                .mobile
                .delete_message(is_group, tid, owner_id, &cmi_str, &gmi_str, wire_mt, true)
                .await
        };
        match call_res {
            Ok(val) => {
                local_pairs.push((gmi_str, cmi_str));
                results.push(val);
            }
            Err(e) => {
                if let Some((ref ingress, _)) = loaded {
                    let _ = apply_local_message_changes(
                        &id_map,
                        ingress,
                        kind,
                        &tid_str,
                        aliases.clone(),
                        local_pairs,
                        !delete_all,
                    )
                    .await;
                }
                return Err(mobile_error_response(app, session_gen, e).await);
            }
        }
    }

    if let Some((ingress, _)) = loaded {
        let _ = apply_local_message_changes(
            &id_map,
            &ingress,
            kind,
            &tid_str,
            aliases,
            local_pairs.clone(),
            !delete_all,
        )
        .await;
    }
    let removed_ids: Vec<String> = local_pairs
        .into_iter()
        .map(|(g, c)| if !g.is_empty() { g } else { c })
        .collect();
    Ok(json!({
        "removed": removed_ids,
        "delete_for": delete_for,
        "results": results,
    }))
}

fn parse_direct_status_uid_str(raw: &str) -> Result<i32, Response> {
    let trimmed = raw.trim();
    let no_suffix = trimmed.strip_suffix("_0").unwrap_or(trimmed).trim();
    let bare = no_suffix
        .strip_prefix('u')
        .filter(|rest| !rest.is_empty() && rest.bytes().all(|b| b.is_ascii_digit()))
        .unwrap_or(no_suffix);
    bare.parse::<i32>()
        .ok()
        .filter(|&n| n > 0)
        .ok_or_else(|| bad("uid khong hop le"))
}

fn parse_direct_status_uid_val(val: &Value) -> Result<i32, Response> {
    match val {
        Value::String(s) => parse_direct_status_uid_str(s),
        Value::Number(n) => n
            .as_i64()
            .and_then(|v| i32::try_from(v).ok())
            .filter(|&v| v > 0)
            .ok_or_else(|| bad("uid khong hop le")),
        Value::Object(obj) => {
            let inner = ["tId", "uid", "id", "user_id"]
                .iter()
                .find_map(|&k| obj.get(k).filter(|v| !v.is_null() && *v != ""))
                .ok_or_else(|| bad("thieu uid trong data"))?;
            match inner {
                Value::String(s) => parse_direct_status_uid_str(s),
                Value::Number(n) => n
                    .as_i64()
                    .and_then(|v| i32::try_from(v).ok())
                    .filter(|&v| v > 0)
                    .ok_or_else(|| bad("uid khong hop le")),
                _ => Err(bad("uid khong hop le")),
            }
        }
        _ => Err(bad("data khong hop le")),
    }
}

fn parse_direct_status_uids(src: &Value) -> Result<Vec<i32>, Response> {
    let val = src
        .get("data")
        .filter(|v| !v.is_null())
        .or_else(|| {
            [
                "user_ids",
                "userIds",
                "thread_ids",
                "threadIds",
                "thread_id",
                "threadId",
                "uids",
                "uid",
            ]
            .iter()
            .find_map(|&k| src.get(k).filter(|v| !v.is_null() && *v != ""))
        })
        .ok_or_else(|| bad("thieu data"))?;

    let mut uids = match val {
        Value::Array(arr) => {
            if arr.is_empty() {
                return Err(bad("thieu data"));
            }
            if arr.len() > 200 {
                return Err(bad("qua_nhieu_id"));
            }
            let mut out = Vec::with_capacity(arr.len());
            for item in arr {
                out.push(parse_direct_status_uid_val(item)?);
            }
            out
        }
        Value::String(s) => {
            let parts: Vec<&str> = s
                .split(',')
                .map(str::trim)
                .filter(|p| !p.is_empty())
                .collect();
            if parts.is_empty() {
                return Err(bad("thieu data"));
            }
            if parts.len() > 200 {
                return Err(bad("qua_nhieu_id"));
            }
            let mut out = Vec::with_capacity(parts.len());
            for part in parts {
                out.push(parse_direct_status_uid_str(part)?);
            }
            out
        }
        Value::Number(n) => {
            let uid = n
                .as_i64()
                .and_then(|v| i32::try_from(v).ok())
                .filter(|&v| v > 0)
                .ok_or_else(|| bad("uid khong hop le"))?;
            vec![uid]
        }
        _ => return Err(bad("data khong hop le")),
    };

    let mut seen = HashSet::with_capacity(uids.len());
    uids.retain(|uid| seen.insert(*uid));
    Ok(uids)
}

fn parse_group_status_gid_val(val: &Value) -> Result<i32, Response> {
    match val {
        Value::Number(n) => n
            .as_i64()
            .and_then(|v| i32::try_from(v).ok())
            .filter(|&v| v > 0)
            .ok_or_else(|| bad("group_id khong hop le")),
        Value::String(s) => {
            let trimmed = s.trim();
            let bare = trimmed
                .strip_prefix("group_")
                .or_else(|| trimmed.strip_prefix('g'))
                .unwrap_or(trimmed)
                .trim();
            bare.parse::<i32>()
                .ok()
                .filter(|&n| n > 0)
                .ok_or_else(|| bad("group_id khong hop le"))
        }
        _ => Err(bad("group_id phai la chuoi hoac so")),
    }
}

fn parse_group_status_member_str(raw: &str, key: &str) -> Result<i32, Response> {
    let trimmed = raw.trim();
    let bare = trimmed.strip_suffix("_0").unwrap_or(trimmed).trim();
    bare.parse::<i32>()
        .ok()
        .filter(|&n| n > 0)
        .ok_or_else(|| bad(&format!("{key} khong hop le")))
}

fn parse_group_status_members(container: &Value) -> Result<Vec<i32>, Response> {
    let Some((key, val)) = ["ids", "memberIds", "member_ids", "members"]
        .iter()
        .find_map(|&k| container.get(k).filter(|v| !v.is_null()).map(|v| (k, v)))
    else {
        return Ok(Vec::new());
    };
    let mut members = match val {
        Value::String(s) => {
            let parts: Vec<&str> = s
                .split(',')
                .map(str::trim)
                .filter(|p| !p.is_empty())
                .collect();
            if parts.len() > 500 {
                return Err(bad("qua_nhieu_id"));
            }
            let mut out = Vec::with_capacity(parts.len());
            for part in parts {
                out.push(parse_group_status_member_str(part, key)?);
            }
            out
        }
        Value::Number(n) => {
            let id = n
                .as_i64()
                .and_then(|v| i32::try_from(v).ok())
                .filter(|&v| v > 0)
                .ok_or_else(|| bad(&format!("{key} khong hop le")))?;
            vec![id]
        }
        Value::Array(arr) => {
            if arr.len() > 500 {
                return Err(bad("qua_nhieu_id"));
            }
            let mut out = Vec::with_capacity(arr.len());
            for item in arr {
                match item {
                    Value::String(s) => out.push(parse_group_status_member_str(s, key)?),
                    Value::Number(n) => {
                        let id = n
                            .as_i64()
                            .and_then(|v| i32::try_from(v).ok())
                            .filter(|&v| v > 0)
                            .ok_or_else(|| bad(&format!("{key} khong hop le")))?;
                        out.push(id);
                    }
                    _ => return Err(bad(&format!("{key} khong hop le"))),
                }
            }
            out
        }
        _ => return Err(bad(&format!("{key} khong hop le"))),
    };
    let mut seen = HashSet::with_capacity(members.len());
    members.retain(|id| seen.insert(*id));
    Ok(members)
}

fn parse_group_status_item_array(arr: &[Value]) -> Result<Vec<(i32, Vec<i32>)>, Response> {
    if arr.is_empty() {
        return Err(bad("thieu groupIdOrItems"));
    }
    if arr.len() > 200 {
        return Err(bad("qua_nhieu_id"));
    }
    let mut items = Vec::with_capacity(arr.len());
    for entry in arr {
        if !entry.is_object() {
            return Err(bad("moi phan tu phai la object"));
        }
        let gid_val = ["tId", "groupId", "group_id", "grid", "id"]
            .iter()
            .find_map(|&k| entry.get(k).filter(|v| !v.is_null() && *v != ""))
            .ok_or_else(|| bad("thieu groupId"))?;
        let gid = parse_group_status_gid_val(gid_val)?;
        let members = parse_group_status_members(entry)?;
        items.push((gid, members));
    }
    Ok(items)
}

fn parse_group_status_items(src: &Value) -> Result<Vec<(i32, Vec<i32>)>, Response> {
    if let Some(val) = src.get("groupIdOrItems").filter(|v| !v.is_null()) {
        return match val {
            Value::Array(arr) => parse_group_status_item_array(arr),
            Value::String(s) => {
                if s.trim().is_empty() {
                    return Err(bad("thieu groupIdOrItems"));
                }
                let gid = parse_group_status_gid_val(val)?;
                let members = parse_group_status_members(src)?;
                Ok(vec![(gid, members)])
            }
            Value::Number(_) => {
                let gid = parse_group_status_gid_val(val)?;
                let members = parse_group_status_members(src)?;
                Ok(vec![(gid, members)])
            }
            _ => Err(bad("groupIdOrItems khong hop le")),
        };
    }
    if let Some(arr) = src
        .get("data")
        .and_then(Value::as_array)
        .filter(|a| a.iter().any(Value::is_object))
    {
        return parse_group_status_item_array(arr);
    }
    let gid_val = ["group_id", "groupId", "grid", "thread_id", "threadId"]
        .iter()
        .find_map(|&k| src.get(k).filter(|v| !v.is_null() && *v != ""))
        .ok_or_else(|| bad("thieu groupIdOrItems"))?;
    let gid = parse_group_status_gid_val(gid_val)?;
    let members = parse_group_status_members(src)?;
    Ok(vec![(gid, members)])
}

fn cloud_history_page_json(page: CloudHistoryPage) -> Value {
    json!({
        "e": page.error_code,
        "msg": page.messages,
        "msg_ids": page.msg_ids,
        "lastMsgId": page.last_global_msg_id.to_string(),
        "lastClientMsgId": page.last_cli_msg_id.to_string(),
        "hasMore": page.has_more,
        "isOld": if page.is_old { 1 } else { 0 },
        "source": "cloud",
    })
}

async fn execute(
    app: &App,
    action: &str,
    session_gen: u64,
    session: MobileSession,
    body: &Value,
) -> Result<Value, Response> {
    match action {
        "get_group_chat_history" => {
            let gid = parse_positive_i64(body, &["thread_id", "group_id", "groupId", "grid", "gid", "gId"])?;
            let use_cloud_opt = if body
                .get("use_cloud")
                .is_some_and(|v| !v.is_null() && *v != "")
            {
                Some(parse_bool_default(body, "use_cloud", false)?)
            } else {
                None
            };
            let has_cloud_cursor = body.get("source").and_then(Value::as_str) == Some("cloud")
                || ["last_msg_id", "lastMsgId", "last_cli_msg_id", "lastClientMsgId", "is_old", "isOld"]
                    .iter()
                    .any(|&k| body.get(k).is_some_and(|v| !v.is_null() && *v != ""));
            if use_cloud_opt == Some(true) || (use_cloud_opt.is_none() && has_cloud_cursor) {
                let gid_i32 =
                    i32::try_from(gid).map_err(|_| bad("group_id khong hop le"))?;
                let last_gmi = parse_i64_default(body, &["last_msg_id", "lastMsgId"], 0)?;
                let last_cmi = parse_i64_default(body, &["last_cli_msg_id", "lastClientMsgId"], 0)?;
                let is_old = parse_bool_default(body, "is_old", false)?
                    || parse_bool_default(body, "isOld", false)?;
                let source = if last_gmi > 0 { 1 } else { 0 };
                let page = match app
                    .zalo
                    .mobile
                    .fetch_group_cloud_history_page(
                        gid_i32,
                        last_cmi,
                        last_gmi,
                        is_old,
                        CLOUD_LOAD_BACKWARD,
                        source,
                    )
                    .await
                {
                    Ok(page) => page,
                    Err(e) => return Err(mobile_error_response(app, session_gen, e).await),
                };
                Ok(cloud_history_page_json(page))
            } else {
                let load = parse_i64_default(body, &["load", "count"], 50)?.clamp(1, 1000);
                let from_gmi = parse_i64_default(body, &["from_gmi", "fGmi", "f_gmi"], 0)?;
                let from_cmi = parse_i64_default(body, &["from_cmi", "fCmi", "f_cmi"], 0)?;
                let to_gmi = parse_i64_default(body, &["to_gmi", "tGmi", "t_gmi"], 0)?;
                let to_cmi = parse_i64_default(body, &["to_cmi", "tCmi", "t_cmi"], 0)?;
                let payload = build_mfetch_payload(&[MfetchGroupRange {
                    gid,
                    from_gmi,
                    from_cmi,
                    to_gmi,
                    to_cmi,
                    load,
                }])
                .map_err(|e| bad(&e.to_string()))?;
                mfetch_post(app, session_gen, &session, "/api/cm/mfetch", &payload).await
            }
        }
        "parse_link" => {
            let raw_url = parse_required_str(body, &["link", "url"])?;
            let retry_count_i64 = parse_i64_default(body, &["retry_count", "retryCount"], 0)?;
            let retry_count = i16::try_from(retry_count_i64)
                .map_err(|_| bad("retry_count khong hop le"))?;
            let params = build_parse_link_params(&raw_url, retry_count)
                .map_err(|e| bad(&e.to_string()))?;
            socket_checked(app, session_gen, CMD_PARSE_LINK, SUBCMD_PARSE_LINK, params).await
        }
        "get_conv_offline_messages" => {
            let preload = parse_bool_default(body, "preload", false)?;
            let path = if preload { "/api/preload" } else { "/api/cm/mfetch" };
            let load = parse_i64_default(body, &["load", "count"], 50)?.clamp(1, 1000);

            let mut inner = if let Some(arr) = body
                .get("gIds")
                .or_else(|| body.get("groups"))
                .and_then(Value::as_array)
                .filter(|a| a.iter().any(Value::is_object))
            {
                let entries = parse_mfetch_entries_array(arr, load)?;
                build_offline_group_payload(preload, &entries)?
            } else if let Some(qi) = body.get("queueInfo").filter(|v| !v.is_null()) {
                normalize_offline_payload_input(
                    qi,
                    preload,
                    load,
                    "thieu queueInfo",
                    "queueInfo khong hop le",
                )?
            } else if let Some(raw_data) = body.get("data").filter(|v| !v.is_null()) {
                normalize_offline_payload_input(
                    raw_data,
                    preload,
                    load,
                    "thieu data",
                    "data khong hop le",
                )?
            } else {
                let gids = parse_ids_i64(
                    body,
                    &["group_ids", "groupIds", "thread_id", "group_id", "groupId", "grid", "gid"],
                )?;
                if preload {
                    build_preload_groups_payload(&gids).map_err(|e| bad(&e.to_string()))?
                } else {
                    let from_gmi = parse_i64_default(body, &["from_gmi", "fGmi", "f_gmi"], 0)?;
                    let from_cmi = parse_i64_default(body, &["from_cmi", "fCmi", "f_cmi"], 0)?;
                    let to_gmi = parse_i64_default(body, &["to_gmi", "tGmi", "t_gmi"], 0)?;
                    let to_cmi = parse_i64_default(body, &["to_cmi", "tCmi", "t_cmi"], 0)?;
                    let entries: Vec<MfetchGroupRange> = gids
                        .into_iter()
                        .map(|gid| MfetchGroupRange {
                            gid,
                            from_gmi,
                            from_cmi,
                            to_gmi,
                            to_cmi,
                            load,
                        })
                        .collect();
                    build_mfetch_payload(&entries).map_err(|e| bad(&e.to_string()))?
                }
            };

            if let Some(last_msg_id) = parse_optional_str(body, &["lastMsgId", "last_msg_id"])? {
                inner["lastMsgId"] = json!(last_msg_id);
            }
            if let Some(last_act_id) = parse_optional_str(body, &["lastActId", "last_act_id"])? {
                inner["lastActId"] = json!(last_act_id);
            }
            mfetch_post(app, session_gen, &session, path, &inner).await
        }
        "get_group_cloud_message_jump" => {
            let gid = parse_positive_i64(body, &["group_id", "groupId", "thread_id", "grid", "gid"])?;
            let global_msg_id =
                parse_positive_i64(body, &["global_msg_id", "globalMsgId", "msg_id", "msgId"])?;
            let load = parse_i64_default(body, &["load", "count"], 20)?.clamp(1, 200);
            let half = (load / 2).max(1);
            let from_gmi = parse_i64_default(
                body,
                &["from_gmi", "fGmi", "f_gmi"],
                global_msg_id.saturating_sub(half),
            )?;
            let to_gmi = parse_i64_default(
                body,
                &["to_gmi", "tGmi", "t_gmi"],
                global_msg_id.saturating_add(half),
            )?;
            let from_cmi = parse_i64_default(body, &["from_cmi", "fCmi", "f_cmi"], 0)?;
            let to_cmi = parse_i64_default(body, &["to_cmi", "tCmi", "t_cmi"], 0)?;
            let payload = build_mfetch_payload(&[MfetchGroupRange {
                gid,
                from_gmi,
                from_cmi,
                to_gmi,
                to_cmi,
                load,
            }])
            .map_err(|e| bad(&e.to_string()))?;
            mfetch_post(app, session_gen, &session, "/api/cm/mfetch", &payload).await
        }
        "get_group_cloud_message_path" => {
            let gid = parse_positive_i64(body, &["group_id", "groupId", "thread_id", "grid", "gid"])?;
            let load = parse_i64_default(body, &["load", "count"], 50)?.clamp(1, 1000);
            let exp_fgmi = parse_optional_i64(body, &["from_gmi", "fGmi", "f_gmi"])?;
            let exp_tgmi = parse_optional_i64(body, &["to_gmi", "tGmi", "t_gmi"])?;
            let exp_fcmi = parse_optional_i64(body, &["from_cmi", "fCmi", "f_cmi"])?;
            let exp_tcmi = parse_optional_i64(body, &["to_cmi", "tCmi", "t_cmi"])?;

            let (from_gmi, from_cmi, to_gmi, to_cmi) = match (exp_fgmi, exp_tgmi) {
                (Some(fg), Some(tg)) => (fg, exp_fcmi.unwrap_or(0), tg, exp_tcmi.unwrap_or(0)),
                _ => {
                    let global_msg_id = parse_positive_i64(
                        body,
                        &["global_msg_id", "globalMsgId", "msg_id", "msgId"],
                    )?;
                    let r_gmi = parse_optional_i64(body, &["r_global_msg_id", "rGlobalMsgId"])?;
                    let cmi = parse_i64_default(body, &["cli_msg_id", "cliMsgId"], 0)?;
                    let r_cmi = parse_i64_default(body, &["r_client_msg_id", "rClientMsgId"], 0)?;
                    let reverse = parse_bool_default(body, "reverse", false)?;
                    let (fg, fc, tg, tc) = if let Some(rg) = r_gmi {
                        if global_msg_id <= rg {
                            (global_msg_id, cmi, rg, r_cmi)
                        } else {
                            (rg, r_cmi, global_msg_id, cmi)
                        }
                    } else if reverse {
                        (0, 0, global_msg_id, cmi)
                    } else {
                        (global_msg_id, cmi, 0, r_cmi)
                    };
                    (
                        exp_fgmi.unwrap_or(fg),
                        exp_fcmi.unwrap_or(fc),
                        exp_tgmi.unwrap_or(tg),
                        exp_tcmi.unwrap_or(tc),
                    )
                }
            };

            let payload = build_mfetch_payload(&[MfetchGroupRange {
                gid,
                from_gmi,
                from_cmi,
                to_gmi,
                to_cmi,
                load,
            }])
            .map_err(|e| bad(&e.to_string()))?;
            mfetch_post(app, session_gen, &session, "/api/cm/mfetch", &payload).await
        }
        "get_multi_group_cloud_messages" => {
            let load = parse_i64_default(body, &["load", "count"], 50)?.clamp(1, 1000);
            let entries = if let Some(arr) = body
                .get("gIds")
                .or_else(|| body.get("groups"))
                .and_then(Value::as_array)
                .filter(|a| a.iter().any(Value::is_object))
            {
                parse_mfetch_entries_array(arr, load)?
            } else {
                let gids = parse_ids_i64(body, &["group_ids", "groupIds", "gIds", "groups"])?;
                let from_gmi = parse_i64_default(body, &["from_gmi", "fGmi", "f_gmi"], 0)?;
                let from_cmi = parse_i64_default(body, &["from_cmi", "fCmi", "f_cmi"], 0)?;
                let to_gmi = parse_i64_default(body, &["to_gmi", "tGmi", "t_gmi"], 0)?;
                let to_cmi = parse_i64_default(body, &["to_cmi", "tCmi", "t_cmi"], 0)?;
                gids.into_iter()
                    .map(|gid| MfetchGroupRange {
                        gid,
                        from_gmi,
                        from_cmi,
                        to_gmi,
                        to_cmi,
                        load,
                    })
                    .collect()
            };
            let payload = build_mfetch_payload(&entries).map_err(|e| bad(&e.to_string()))?;
            mfetch_post(app, session_gen, &session, "/api/cm/mfetch", &payload).await
        }
        "get_conversation_media" => {
            let has_explicit_type = ["type", "thread_type", "threadType"]
                .iter()
                .any(|&k| body.get(k).is_some_and(|v| !v.is_null() && *v != ""));
            let tid = parse_positive_i64(
                body,
                &["thread_id", "threadId", "group_id", "groupId", "grid"],
            )?;
            let kind = if has_explicit_type {
                parse_thread_kind(body)?
            } else if body
                .get("group_id")
                .or_else(|| body.get("groupId"))
                .or_else(|| body.get("grid"))
                .is_some_and(|v| !v.is_null() && *v != "")
                || session.group_ids.contains(&tid)
            {
                "group"
            } else {
                "user"
            };
            let limit = parse_page_param(body, "limit", 50, 500)?;
            let media_type = parse_optional_str(body, &["media_type", "mediaType"])?;
            let cursor = parse_optional_media_cursor(body)?;
            let (items, has_more) =
                query_local_media_items(app, kind, tid, media_type.as_deref(), limit, cursor)
                    .await?;
            Ok(json!({ "items": items, "hasMore": has_more }))
        }
        "get_media_store_preview" => {
            let gid = parse_positive_i64(
                body,
                &["group_id", "groupId", "grid", "thread_id", "threadId"],
            )?;
            let limit = parse_page_param(body, "limit", 50, 500)?;
            query_local_media_preview(app, "group", gid, limit).await
        }
        "get_personal_media" => {
            let tid = send_to_me_tid(&session);
            let limit = parse_page_param(body, "limit", 20, 500)?;
            let media_type = parse_optional_str(body, &["media_type", "mediaType"])?
                .unwrap_or_else(|| "media".to_owned());
            let cursor = parse_optional_media_cursor(body)?;
            let (items, has_more) = query_local_media_items(
                app,
                "user",
                tid,
                Some(media_type.as_str()),
                limit,
                cursor,
            )
            .await?;
            Ok(json!({ "items": items, "hasMore": has_more }))
        }
        "get_personal_media_preview" => {
            let tid = send_to_me_tid(&session);
            let limit = parse_page_param(body, "limit", 50, 500)?;
            query_local_media_preview(app, "user", tid, limit).await
        }
        "get_quick_message" => {
            let version = parse_i64_default(body, &["version"], 0)?;
            let params =
                build_get_quick_message_params(version).map_err(|e| bad(&e.to_string()))?;
            socket_checked(
                app,
                session_gen,
                CMD_GET_QUICK_MESSAGE,
                SUBCMD_GET_QUICK_MESSAGE,
                params,
            )
            .await
        }
        "add_quick_message" => {
            let keyword = parse_required_str(body, &["keyword"])?;
            let message = parse_required_str(body, &["title", "message"])?;
            let media_type = parse_media_type_i32(body)?;
            let media_json = parse_media_json_param(body)?;
            let params = build_add_quick_message_params(&keyword, &message, media_type, &media_json)
                .map_err(|e| bad(&e.to_string()))?;
            socket_checked(
                app,
                session_gen,
                CMD_ADD_QUICK_MESSAGE,
                SUBCMD_ADD_QUICK_MESSAGE,
                params,
            )
            .await
        }
        "update_quick_message" => {
            let item_id = parse_positive_i64(body, &["item_id", "itemId", "id"])?;
            let keyword = parse_optional_str(body, &["keyword"])?.unwrap_or_default();
            let message = parse_optional_str(body, &["title", "message"])?.unwrap_or_default();
            let media_type = parse_media_type_i32(body)?;
            let media_json = parse_media_json_param(body)?;
            let params = build_update_quick_message_params(
                item_id,
                &keyword,
                &message,
                media_type,
                &media_json,
            )
            .map_err(|e| bad(&e.to_string()))?;
            socket_checked(
                app,
                session_gen,
                CMD_UPDATE_QUICK_MESSAGE,
                SUBCMD_UPDATE_QUICK_MESSAGE,
                params,
            )
            .await
        }
        "remove_quick_message" => {
            let item_ids = parse_ids_i64(
                body,
                &["item_ids", "itemIds", "item_id", "itemId", "id"],
            )?;
            let mut results = Vec::with_capacity(item_ids.len());
            let mut removed = Vec::with_capacity(item_ids.len());
            for item_id in item_ids {
                let params = build_remove_quick_message_params(item_id)
                    .map_err(|e| bad(&e.to_string()))?;
                let res = socket_checked(
                    app,
                    session_gen,
                    CMD_REMOVE_QUICK_MESSAGE,
                    SUBCMD_REMOVE_QUICK_MESSAGE,
                    params,
                )
                .await?;
                removed.push(item_id.to_string());
                results.push(res);
            }
            Ok(json!({ "removed": removed, "results": results }))
        }
        "quote_message" => {
            let kind = parse_thread_kind(body)?;
            let is_group = kind == "group";
            let tid = parse_positive_i64(body, &["thread_id", "threadId"])?;
            let text = parse_required_str(body, &["text", "message"])?;
            let global_msg_id = parse_positive_i64(
                body,
                &["msg_id", "msgId", "qmsg_id", "qmsgId", "global_msg_id", "globalMsgId"],
            )?;
            let owner_id_i64 = parse_positive_i64(
                body,
                &["qmsg_owner", "qmsgOwner", "owner_id", "ownerId"],
            )?;
            let owner_id = u32::try_from(owner_id_i64)
                .map_err(|_| bad("qmsg_owner vuot qua gioi han"))? as i32;
            let cli_msg_id = parse_i64_default(
                body,
                &["qmsg_cli_id", "qmsgCliId", "cli_msg_id", "cliMsgId"],
                0,
            )?;
            let ts_ms = parse_i64_default(body, &["qmsg_ts", "qmsgTs", "ts"], 0)?;

            let qmsg_msg_type =
                parse_optional_str(body, &["qmsg_msg_type", "qmsgMsgType"])?.unwrap_or_default();
            if qmsg_msg_type == "group.poll" {
                return Err(bad("khong_ho_tro_trich_dan_binh_chon"));
            }
            let numeric_qmsg_type = parse_optional_i64(body, &["qmsg_type", "qmsgType"])?
                .map(|n| i16::try_from(n).map_err(|_| bad("qmsg_type khong hop le")))
                .transpose()?;
            let wire_mt = resolve_qmsg_wire_type(&qmsg_msg_type, numeric_qmsg_type);

            let content_val = body
                .get("qmsg_content")
                .or_else(|| body.get("qmsgContent"))
                .filter(|v| !v.is_null());
            if qmsg_msg_type == "webchat" && content_val.is_some_and(|v| !v.is_string()) {
                return Err(bad("khong_ho_tro_trich_dan_webchat"));
            }

            let (qmsg, attach_json) = if let Some(c) = content_val {
                let qmsg_text = prepare_qmsg_text(&qmsg_msg_type, c);
                let prop_ext = body
                    .get("qmsg_property_ext")
                    .or_else(|| body.get("qmsgPropertyExt"))
                    .filter(|v| !v.is_null());
                let attach = prepare_qmsg_attach(&qmsg_msg_type, c, prop_ext)
                    .map(|v| v.to_string())
                    .unwrap_or_default();
                (qmsg_text, attach)
            } else {
                let qmsg_text = parse_optional_str(body, &["qmsg"])?.unwrap_or_default();
                let attach = match body
                    .get("qmsg_attach")
                    .or_else(|| body.get("qmsgAttach"))
                    .filter(|v| !v.is_null())
                {
                    None => String::new(),
                    Some(Value::String(s)) => s.clone(),
                    Some(obj) if obj.is_object() => obj.to_string(),
                    Some(_) => return Err(bad("qmsg_attach khong hop le")),
                };
                (qmsg_text, attach)
            };

            let (ralo_seconds, ralo_mode) = parse_ralo_auto_delete(body)?;
            let ttl_arg = explicit_ttl_given(body)?;
            let explicit_qmsg_ttl = parse_optional_i64(body, &["qmsg_ttl", "qmsgTTL"])?;
            let explicit_raw_ttl = parse_optional_i64(body, &["ttl"])?;
            if let Some(qt) = explicit_qmsg_ttl
                && qt < 0
            {
                return Err(bad("qmsg_ttl phai la so nguyen khong am"));
            }
            if let Some(rt) = explicit_raw_ttl
                && rt < 0
            {
                return Err(bad("ttl phai la so nguyen khong am"));
            }
            let has_tu_xoa_sau = body.get("tu_xoa_sau").is_some_and(|v| {
                !v.is_null() && v.as_str().is_none_or(|s| !s.trim().is_empty())
            });
            let ingress_opt = app
                .zalo
                .local_ingress()
                .or_else(|| app.zalo.mobile.configure_chat(&app.zalo.dir, app.zalo.hooks.clone()).ok());
            let id_map = app.zalo.mobile.id_map();
            let id_kind = if is_group {
                IdKind::Group
            } else {
                IdKind::User
            };
            let tid_str = tid.to_string();
            let canonical_tid = id_map.canonical_id(id_kind, &tid_str);
            let (wire_ttl_u64, effective_ttl) = if let Some(ref ingress) = ingress_opt {
                resolve_mobile_send_ttl(app, ingress, is_group, &canonical_tid, &tid_str, ttl_arg)
            } else {
                (
                    ttl_arg.0,
                    effective_server_ttl(true, is_group, ttl_arg, 0_u64),
                )
            };
            let reply_ttl_ms = i64::try_from(wire_ttl_u64)
                .map_err(|_| bad("ttl vuot qua gioi han"))?;
            let applied_ttl_i64 = i64::try_from(effective_ttl.applied_ms)
                .map_err(|_| bad("ttl vuot qua gioi han"))?;
            let tag2_ttl = if let Some(qt) = explicit_qmsg_ttl {
                qt
            } else if has_tu_xoa_sau {
                explicit_raw_ttl.unwrap_or(0)
            } else {
                0_i64
            };

            let mentions = if is_group {
                crate::zalo::chat::mentions(&text, &body["mentions"]).map_err(bad)?
            } else {
                Vec::new()
            };

            let cid = crate::zalo::chat::new_client_id() as i64;
            let quote_data = QuoteData {
                owner_id,
                cli_msg_id,
                global_msg_id,
                ts_ms,
                qmsg_type: &qmsg_msg_type,
                qmsg: &qmsg,
                attach_json: &attach_json,
                qmsg_ttl: tag2_ttl,
            };

            let (cmd, sub_cmd, dest_type, frame_body) = if is_group {
                let body_bytes =
                    build_quote_group_body(&text, &quote_data, wire_mt, &mentions, reply_ttl_ms)
                        .map_err(|e| bad(&e.to_string()))?;
                (207_i16, 1_i8, 4_i8, body_bytes)
            } else {
                let (iv, tracking) = random_iv_and_tracking()
                    .map_err(|e| error(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string()))?;
                let body_bytes = build_quote_1to1_body(
                    &text,
                    &session.crypt_key,
                    &iv,
                    cid,
                    &tracking,
                    &quote_data,
                    wire_mt,
                    reply_ttl_ms,
                )
                .map_err(|e| bad(&e.to_string()))?;
                (113_i16, 41_i8, 3_i8, body_bytes)
            };

            let dest_raw = if !is_group && tid == session.uid {
                session.send_to_me_id
            } else {
                tid
            };
            let destination = u32::try_from(dest_raw)
                .map_err(|_| bad("thread_id khong hop le"))? as i32;

            let ack = match app
                .zalo
                .mobile
                .send_checked_chat_frame(
                    cmd,
                    sub_cmd,
                    2,
                    destination,
                    dest_type,
                    cid,
                    4,
                    &frame_body,
                    "Trích dẫn tin nhắn bị từ chối",
                )
                .await
            {
                Ok(frame) => frame,
                Err(e) => return Err(mobile_error_response(app, session_gen, e).await),
            };

            let mid = if ack.global_msg_id > 0 && ack.global_msg_id != cid {
                ack.global_msg_id.to_string()
            } else {
                String::new()
            };
            let mut raw = json!({
                "msgId": mid,
                "cliMsgId": cid.to_string(),
                "uidFrom": ingress_opt
                    .as_ref()
                    .map(|i| i.own_uid().to_owned())
                    .unwrap_or_else(|| session.uid.to_string()),
                "idTo": canonical_tid,
                "ts": cid,
                "msgType": "webchat",
                "content": text,
                "quote": {
                    "ownerId": owner_id_i64.to_string(),
                    "cliMsgId": cli_msg_id.to_string(),
                    "globalMsgId": global_msg_id.to_string(),
                    "cliMsgType": wire_mt,
                    "ts": ts_ms,
                    "msg": qmsg,
                    "attach": attach_json,
                }
            });
            if applied_ttl_i64 > 0_i64 {
                raw["ttl"] = json!(applied_ttl_i64);
            }
            if !mentions.is_empty() {
                raw["mentions"] = json!(mentions);
            }
            let normalized = if let Some(ref ingress) = ingress_opt {
                crate::mobile::id_map::canonicalize_mentions_and_quote(
                    &mut raw,
                    &id_map,
                    session.uid,
                    ingress.own_uid(),
                );
                let key = if is_group { "groupMsgs" } else { "msgs" };
                let payload = json!({ key: [raw] });
                let norm = crate::ingress::messages(&payload, ingress.own_uid())
                    .into_iter()
                    .next()
                    .unwrap_or_else(|| json!({
                        "id": mid,
                        "client_id": cid.to_string(),
                        "sender_id": ingress.own_uid(),
                        "sender_name": "Tôi",
                        "text": text,
                        "time": crate::auth::now() as u64,
                        "kind": "text",
                        "direction": "out",
                        "is_self": true,
                        "raw": payload[key][0].clone(),
                    }));
                let _ = ingress.handle_from(payload, "mobile").await;
                norm
            } else {
                let own_str = session.uid.to_string();
                crate::mobile::id_map::canonicalize_mentions_and_quote(
                    &mut raw,
                    &id_map,
                    session.uid,
                    &own_str,
                );
                json!({
                    "id": mid,
                    "client_id": cid.to_string(),
                    "sender_id": own_str,
                    "sender_name": "Tôi",
                    "text": text,
                    "time": crate::auth::now() as u64,
                    "kind": "text",
                    "direction": "out",
                    "is_self": true,
                    "raw": raw,
                })
            };
            if ralo_seconds > 0 {
                let mut resp = json!({
                    "ok": true,
                    "action": "quote_message",
                    "data": { "msgId": mid, "cliMsgId": cid.to_string() },
                    "message": normalized,
                });
                match attach_ralo_auto_delete(
                    &app.zalo.deletion,
                    kind,
                    &canonical_tid,
                    &mut resp,
                    ralo_seconds,
                    &ralo_mode,
                )
                .await
                {
                    Ok(()) => {
                        app.zalo.start_mobile_local_workers();
                        let mut out = json!({
                            "msgId": mid,
                            "cliMsgId": cid.to_string(),
                            "__ralo_auto_delete": resp["ralo_auto_delete"],
                            "__ralo_message": resp["message"],
                        });
                        attach_mobile_svc_ttl_envelope_fields(&mut out, effective_ttl, is_group);
                        Ok(out)
                    }
                    Err(_) => {
                        attach_effective_ttl_fields(&mut resp, effective_ttl, is_group);
                        Err(send_json_response(resp))
                    }
                }
            } else {
                let mut out = json!({ "msgId": mid, "cliMsgId": cid.to_string() });
                attach_mobile_svc_ttl_envelope_fields(&mut out, effective_ttl, is_group);
                Ok(out)
            }
        }
        "forward_message" => {
            let dest_ids = parse_ids_i64(
                body,
                &["dest_thread_ids", "destThreadIds", "thread_ids", "threadIds"],
            )?;
            let kind = parse_thread_kind(body)?;
            let is_group = kind == "group";
            let message = parse_required_str(body, &["message", "text"])?;
            let ttl_arg = explicit_ttl_given(body)?;

            let reference = body.get("reference").filter(|v| !v.is_null());
            if let Some(ref_val) = reference
                && !ref_val.is_object()
            {
                return Err(bad("reference phai la object"));
            }

            let ingress_opt = app
                .zalo
                .local_ingress()
                .or_else(|| app.zalo.mobile.configure_chat(&app.zalo.dir, app.zalo.hooks.clone()).ok());
            let id_map = app.zalo.mobile.id_map();
            let id_kind = if is_group {
                IdKind::Group
            } else {
                IdKind::User
            };
            let mut results = Vec::with_capacity(dest_ids.len());
            let mut first_ignored: Option<EffectiveTtl> = None;
            let mut last_ttl: Option<EffectiveTtl> = None;
            for dest_id in dest_ids {
                let dest_str = dest_id.to_string();
                let canonical_dest = id_map.canonical_id(id_kind, &dest_str);
                let (wire_ttl_u64, effective_ttl) = if let Some(ref ingress) = ingress_opt {
                    resolve_mobile_send_ttl(
                        app,
                        ingress,
                        is_group,
                        &canonical_dest,
                        &dest_str,
                        ttl_arg,
                    )
                } else {
                    (
                        ttl_arg.0,
                        effective_server_ttl(true, is_group, ttl_arg, 0_u64),
                    )
                };
                let wire_ttl_ms = i64::try_from(wire_ttl_u64)
                    .map_err(|_| bad("ttl vuot qua gioi han"))?;
                let applied_ttl_i64 = i64::try_from(effective_ttl.applied_ms)
                    .map_err(|_| bad("ttl vuot qua gioi han"))?;
                if first_ignored.is_none() && effective_ttl.ignored_request_ms.is_some() {
                    first_ignored = Some(effective_ttl);
                }
                last_ttl = Some(effective_ttl);
                let cid = crate::zalo::chat::new_client_id() as i64;
                let (iv, tracking) = random_iv_and_tracking()
                    .map_err(|e| error(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string()))?;
                let ref_id = reference
                    .and_then(|r| {
                        r.get("id")
                            .and_then(|v| v.as_str().map(str::to_owned).or_else(|| v.as_i64().map(|n| n.to_string())))
                    })
                    .filter(|s| !s.trim().is_empty())
                    .unwrap_or(tracking);
                let ref_ts = reference
                    .and_then(|r| parse_item_i64(r, &["ts"]).ok().flatten())
                    .unwrap_or(cid);
                let log_src_type = reference
                    .and_then(|r| parse_item_i64(r, &["logSrcType", "log_src_type"]).ok().flatten())
                    .unwrap_or(5);
                let fw_lvl = reference
                    .and_then(|r| parse_item_i64(r, &["fwLvl", "fw_lvl"]).ok().flatten())
                    .unwrap_or(1);
                let ref_json = json!({
                    "id": ref_id,
                    "ts": ref_ts,
                    "logSrcType": log_src_type,
                    "fwLvl": fw_lvl,
                })
                .to_string();

                let (cmd, sub_cmd, dest_type, frame_body) = if is_group {
                    let body_bytes = build_forward_group_body(&message, &ref_json, wire_ttl_ms)
                        .map_err(|e| bad(&e.to_string()))?;
                    (207_i16, 1_i8, 4_i8, body_bytes)
                } else {
                    let body_bytes = build_forward_1to1_body(
                        &message,
                        &session.crypt_key,
                        &iv,
                        &ref_json,
                        wire_ttl_ms,
                    )
                    .map_err(|e| bad(&e.to_string()))?;
                    (113_i16, 41_i8, 3_i8, body_bytes)
                };

                let dest_raw = if !is_group && dest_id == session.uid {
                    session.send_to_me_id
                } else {
                    dest_id
                };
                let destination = u32::try_from(dest_raw)
                    .map_err(|_| bad("dest_thread_ids khong hop le"))? as i32;

                let ack = match app
                    .zalo
                    .mobile
                    .send_checked_chat_frame(
                        cmd,
                        sub_cmd,
                        2,
                        destination,
                        dest_type,
                        cid,
                        4,
                        &frame_body,
                        "Chuyển tiếp tin nhắn bị từ chối",
                    )
                    .await
                {
                    Ok(frame) => frame,
                    Err(e) => return Err(mobile_error_response(app, session_gen, e).await),
                };

                let mid = if ack.global_msg_id > 0 && ack.global_msg_id != cid {
                    ack.global_msg_id.to_string()
                } else {
                    String::new()
                };
                if let Some(ref ingress) = ingress_opt {
                    let mut raw = json!({
                        "msgId": mid,
                        "cliMsgId": cid.to_string(),
                        "uidFrom": ingress.own_uid(),
                        "idTo": canonical_dest,
                        "ts": cid,
                        "msgType": "webchat",
                        "content": message,
                    });
                    if applied_ttl_i64 > 0_i64 {
                        raw["ttl"] = json!(applied_ttl_i64);
                    }
                    let key = if is_group { "groupMsgs" } else { "msgs" };
                    let _ = ingress.handle_from(json!({ key: [raw] }), "mobile").await;
                }
                let mut item = json!({
                    "thread_id": canonical_dest,
                    "msgId": mid,
                    "cliMsgId": cid.to_string(),
                });
                attach_effective_ttl_fields(&mut item, effective_ttl, is_group);
                results.push(item);
            }
            let mut out = json!({ "results": results });
            if let Some(summary_ttl) = first_ignored.or(last_ttl) {
                attach_mobile_svc_ttl_envelope_fields(&mut out, summary_ttl, is_group);
            }
            Ok(out)
        }
        "send_delivered_event" => {
            let kind = parse_thread_kind(body)?;
            let is_group = kind == "group";
            let tid = parse_positive_i64(body, &["thread_id", "threadId"])?;
            let msg_ids = parse_str_list(body, &["msg_ids", "msgIds", "msgs"])?;

            let id_kind = if is_group { IdKind::Group } else { IdKind::User };
            let id_map = app.zalo.mobile.id_map();
            let (own_uid_str, own_uid_i64, history) =
                match load_thread_history(app, kind, id_kind, &tid.to_string(), 200).await {
                    Some((ingress, h)) => {
                        let own = ingress.own_uid().to_owned();
                        let own_i64 = if is_pc_id(&own) {
                            session.uid
                        } else {
                            own.parse::<i64>().unwrap_or(session.uid)
                        };
                        (own, own_i64, h)
                    }
                    None => (String::new(), session.uid, Vec::new()),
                };
            let mut items = build_delivered_items_from_history(
                is_group,
                tid,
                own_uid_i64,
                &history,
                &msg_ids,
            );
            for item in &mut items {
                if let Some(si_val) = item.get("si").and_then(Value::as_i64) {
                    let si_str = si_val.to_string();
                    if is_pc_id(&si_str) {
                        let resolved_si =
                            resolve_history_actor_i64(&id_map, &own_uid_str, session.uid, &si_str);
                        item["si"] = json!(if resolved_si > 0 { resolved_si } else { tid });
                    }
                }
                if !is_group
                    && let Some(di_val) = item.get("di").and_then(Value::as_i64)
                {
                    let di_str = di_val.to_string();
                    if is_pc_id(&di_str) {
                        let resolved_di =
                            resolve_history_actor_i64(&id_map, &own_uid_str, session.uid, &di_str);
                        item["di"] = json!(if resolved_di > 0 { resolved_di } else { own_uid_i64 });
                    }
                }
            }
            let body_bytes = build_delivered_ack_body(&items).map_err(|e| bad(&e.to_string()))?;
            let cmd = if is_group { 202 } else { 102 };
            if let Err(e) = app
                .zalo
                .mobile
                .send_checked_chat_frame(
                    cmd,
                    3,
                    1,
                    0,
                    0,
                    0,
                    4,
                    &body_bytes,
                    "Gửi xác nhận đã nhận bị từ chối",
                )
                .await
            {
                return Err(mobile_error_response(app, session_gen, e).await);
            }
            Ok(json!({ "ok": true, "delivered": items.len() }))
        }
        "undo_multi_message" => {
            let tid = parse_positive_i64(body, &["thread_id", "threadId"])?;
            let kind = parse_thread_kind(body)?;
            let is_group = kind == "group";
            let msgs_val = body
                .get("msgs")
                .or_else(|| body.get("messages"))
                .filter(|v| !v.is_null())
                .ok_or_else(|| bad("thieu msgs"))?;
            let items = parse_json_array_param(msgs_val, "msgs phai la danh sach JSON")?;
            if items.is_empty() || items.len() > 50 {
                return Err(bad("msgs phai co tu 1 den 50 tin"));
            }

            let tid_str = tid.to_string();
            let ingress = app
                .zalo
                .local_ingress()
                .ok_or_else(|| error(StatusCode::UNAUTHORIZED, "chua_dang_nhap"))?;
            let own = ingress.own_uid().to_owned();
            let own_num = if is_pc_id(&own) {
                session.uid
            } else {
                own.parse::<i64>().unwrap_or(session.uid)
            };
            let id_kind = if is_group { IdKind::Group } else { IdKind::User };
            let id_map = app.zalo.mobile.id_map();
            let mut aliases = id_map.alias_ids(id_kind, &tid_str);
            if aliases.is_empty() {
                aliases.push(tid_str.clone());
            }
            let store = ingress.store.clone();
            let k = kind.to_owned();
            let aliases_for_history = aliases.clone();
            let history = tokio::task::spawn_blocking(move || {
                store.history_many(&k, &aliases_for_history, 200, 0, None)
            })
            .await
            .map_err(|_| error(StatusCode::SERVICE_UNAVAILABLE, "loi_kho_tin"))?
            .map_err(|_| error(StatusCode::SERVICE_UNAVAILABLE, "loi_kho_tin"))?
            .0;

            let mut resolved = Vec::with_capacity(items.len());
            for item in &items {
                if !item.is_object() {
                    return Err(bad("moi tin trong msgs phai la object"));
                }
                let gmi = parse_positive_i64(
                    item,
                    &["msg_id", "msgId", "globalMsgId", "global_msg_id"],
                )?;
                let gmi_str = gmi.to_string();
                let mut cmi = parse_item_i64(item, &["cli_msg_id", "cliMsgId", "cmi"])?.unwrap_or(0);
                let mut sender_id = parse_item_i64(item, &["sender_id", "senderId", "uidFrom", "owner_id"])?
                    .unwrap_or(0);
                let msg_type_str = parse_optional_str(item, &["msg_type", "msgType"])?;
                let mut wire_mt = match msg_type_str {
                    Some(ref mt) => resolve_qmsg_wire_type(mt, None) as i32,
                    None => 0,
                };

                if let Some(found) = find_history_message(&history, &gmi_str, "") {
                    enrich_from_history(
                        &id_map,
                        &own,
                        session.uid,
                        found,
                        &mut cmi,
                        &mut wire_mt,
                        &mut sender_id,
                    );
                }
                if cmi <= 0 {
                    return Err(bad("thieu cli_msg_id"));
                }
                if sender_id <= 0 {
                    sender_id = own_num;
                }
                if wire_mt == 0 {
                    wire_mt = 1;
                }
                resolved.push((gmi, cmi, wire_mt, sender_id));
            }

            let mut results = Vec::with_capacity(resolved.len());
            let mut recalled_pairs = Vec::with_capacity(resolved.len());
            for (gmi, cmi, wire_mt, sender_id) in resolved {
                match app
                    .zalo
                    .mobile
                    .recall_message(is_group, tid, cmi, gmi, wire_mt, sender_id)
                    .await
                {
                    Ok(val) => {
                        recalled_pairs.push((gmi.to_string(), cmi.to_string()));
                        results.push(val);
                    }
                    Err(e) => {
                        let _ = apply_local_message_changes(
                            &id_map,
                            &ingress,
                            kind,
                            &tid_str,
                            aliases.clone(),
                            recalled_pairs,
                            false,
                        )
                        .await;
                        return Err(mobile_error_response(app, session_gen, e).await);
                    }
                }
            }

            apply_local_message_changes(
                &id_map,
                &ingress,
                kind,
                &tid_str,
                aliases,
                recalled_pairs.clone(),
                false,
            )
            .await?;
            let recalled_ids: Vec<String> = recalled_pairs.into_iter().map(|(g, _)| g).collect();
            Ok(json!({ "recalled": recalled_ids, "results": results }))
        }
        "remove_conversation_media" => {
            let has_explicit_type = ["type", "thread_type", "threadType"]
                .iter()
                .any(|&k| body.get(k).is_some_and(|v| !v.is_null() && *v != ""));
            let tid = parse_positive_i64(
                body,
                &["thread_id", "threadId", "group_id", "groupId", "grid"],
            )?;
            let kind = if has_explicit_type {
                parse_thread_kind(body)?
            } else if body
                .get("group_id")
                .or_else(|| body.get("groupId"))
                .or_else(|| body.get("grid"))
                .is_some_and(|v| !v.is_null() && *v != "")
                || session.group_ids.contains(&tid)
            {
                "group"
            } else {
                "user"
            };
            remove_media_for_thread(app, session_gen, &session, kind, tid, body).await
        }
        "remove_personal_media" => {
            let tid = send_to_me_tid(&session);
            remove_media_for_thread(app, session_gen, &session, "user", tid, body).await
        }
        "get_direct_message_status" => {
            let src = body.get("params").filter(|v| v.is_object()).unwrap_or(body);
            let uids = parse_direct_status_uids(src)?;
            let params =
                build_get_direct_message_status_params(&uids).map_err(|e| bad(&e.to_string()))?;
            socket_checked(
                app,
                session_gen,
                CMD_GET_DIRECT_MSG_STATUS,
                SUBCMD_GET_DIRECT_MSG_STATUS,
                params,
            )
            .await
        }
        "get_group_message_status" => {
            let src = body.get("params").filter(|v| v.is_object()).unwrap_or(body);
            let items = parse_group_status_items(src)?;
            let params =
                build_get_group_message_status_params(&items).map_err(|e| bad(&e.to_string()))?;
            socket_checked(
                app,
                session_gen,
                CMD_GET_GROUP_MSG_STATUS,
                SUBCMD_GET_GROUP_MSG_STATUS,
                params,
            )
            .await
        }
        _ => Err(error(StatusCode::NOT_IMPLEMENTED, "chua_ho_tro_dien_thoai")),
    }
}
