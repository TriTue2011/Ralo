//! REST handlers for thread message pinning (1-1 & group) and hidden conversation state / PIN verification.

use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
    sync::{Arc, LazyLock, Mutex},
};

use axum::{
    Json,
    extract::{Path as AxumPath, Request, State},
    http::StatusCode,
    response::{IntoResponse, Response},
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::{
    App, authenticated, error,
    send::{self, bad},
    svc::mobile_common::{mobile_error_response, socket_checked},
};
use crate::{
    accounts::SessionMode,
    mobile::{
        board_ops::{
            BoardTopicRef, CMD_BOARD_TOPIC_UNPIN, CMD_FRIEND_BOARD_LIST, CMD_FRIEND_BOARD_PIN,
            CMD_FRIEND_BOARD_REORDER, CMD_FRIEND_BOARD_UNPIN, CMD_GROUP_TOPIC_CREATE,
            CMD_PIN_TOPICS_LIST, CMD_PIN_TOPICS_REORDER, FriendPinTopicInput,
            GroupMessagePinInput, SUBCMD_BOARD_TOPIC_UNPIN, SUBCMD_FRIEND_BOARD_LIST,
            SUBCMD_FRIEND_BOARD_PIN, SUBCMD_FRIEND_BOARD_REORDER, SUBCMD_FRIEND_BOARD_UNPIN,
            SUBCMD_GROUP_TOPIC_CREATE, SUBCMD_PIN_TOPICS_LIST, SUBCMD_PIN_TOPICS_REORDER,
            TOPIC_TYPE_MESSAGE, build_get_friend_board_list_params,
            build_get_list_pin_topics_params, build_pin_friend_message_params,
            build_pin_group_message_params, build_reorder_board_topics_params,
            build_unpin_board_topic_params, build_unpin_friend_message_params,
        },
        id_map::{IdKind, is_pc_id},
        login::MobileError,
        personal::{http_get_signed_hosts, resolve_setting_hosts},
        svc_common::{check_inner_code, unwrap_socket_value},
    },
    storage::write_private_atomic,
    zalo::{
        chat::Error as ChatError,
        crypto::{Error as CryptoError, md5_hex},
        cursor::text as cursor_text,
        svc_transport::{self, Host, Method},
    },
};

const GROUP_BOARD_HOST: &str = "https://groupboard-wpa.api.zalo.me";
const HIDDEN_STATE_FILE: &str = "hidden_convers.json";

static HIDDEN_STATE_LOCK: LazyLock<Mutex<()>> = LazyLock::new(|| Mutex::new(()));

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
pub(super) struct HiddenThread {
    pub(super) thread_id: String,
    #[serde(rename = "type")]
    pub(super) kind: String,
}

fn default_synced() -> bool {
    true
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
pub(super) struct HiddenState {
    #[serde(default)]
    pub(super) pin_hash: String,
    pub(super) threads: Vec<HiddenThread>,
    #[serde(default = "default_synced")]
    pub(super) synced: bool,
}

fn hidden_state_path(dir: &Path) -> PathBuf {
    dir.join(HIDDEN_STATE_FILE)
}

enum HiddenStateLoadError {
    Missing,
    Unreadable,
    Corrupt,
}

fn load_hidden_state_checked(dir: &Path) -> Result<HiddenState, HiddenStateLoadError> {
    let path = hidden_state_path(dir);
    let bytes = match fs::read(path) {
        Ok(b) => b,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Err(HiddenStateLoadError::Missing);
        }
        Err(_) => return Err(HiddenStateLoadError::Unreadable),
    };
    serde_json::from_slice(&bytes).map_err(|_| HiddenStateLoadError::Corrupt)
}

fn save_hidden_state(dir: &Path, state: &HiddenState) {
    let path = hidden_state_path(dir);
    if let Ok(bytes) = serde_json::to_vec_pretty(state) {
        let _ = write_private_atomic(&path, &bytes);
    }
}

fn normalize_hex_hash(raw: &str) -> Option<String> {
    let t = raw.trim();
    if t.len() == 32 && t.bytes().all(|b| b.is_ascii_hexdigit()) {
        Some(t.to_ascii_lowercase())
    } else {
        None
    }
}

fn is_valid_four_digit_pin(raw: &str) -> bool {
    let t = raw.trim();
    t.len() == 4 && t.bytes().all(|b| b.is_ascii_digit())
}

fn strip_pc_group_prefix(raw: &str) -> Option<&str> {
    let t = raw.trim();
    t.strip_prefix("group_")
        .or_else(|| t.strip_prefix('g'))
        .filter(|rest| !rest.is_empty() && rest.bytes().all(|b| b.is_ascii_digit()))
}

fn normalize_pc_group_id(raw: &str) -> String {
    strip_pc_group_prefix(raw)
        .unwrap_or_else(|| raw.trim())
        .to_owned()
}

fn canonicalize_thread(app: &App, kind: &str, raw_id: &str) -> String {
    let trimmed = if kind == "group" {
        normalize_pc_group_id(raw_id)
    } else {
        raw_id.trim().to_owned()
    };
    if trimmed.is_empty() {
        return trimmed;
    }
    if app.zalo.mode() == SessionMode::Mobile {
        let id_kind = if kind == "group" {
            IdKind::Group
        } else {
            IdKind::User
        };
        let canon = app.zalo.mobile.id_map().canonical_id(id_kind, &trimmed);
        if !canon.is_empty() {
            return canon;
        }
    }
    trimmed
}

fn thread_aliases(app: &App, kind: &str, raw_id: &str) -> Vec<String> {
    let trimmed = if kind == "group" {
        normalize_pc_group_id(raw_id)
    } else {
        raw_id.trim().to_owned()
    };
    if trimmed.is_empty() {
        return Vec::new();
    }
    if app.zalo.mode() == SessionMode::Mobile {
        let id_kind = if kind == "group" {
            IdKind::Group
        } else {
            IdKind::User
        };
        let aliases = app.zalo.mobile.id_map().alias_ids(id_kind, &trimmed);
        if !aliases.is_empty() {
            return aliases;
        }
    }
    vec![trimmed]
}

fn parse_hidden_kind_opt(obj: &Value) -> Option<&'static str> {
    if obj.get("sourceId").is_some() || obj.get("source_id").is_some() {
        if let Some(v) = obj.get("type") {
            if v.as_i64() == Some(2_i64)
                || v.as_str()
                    .is_some_and(|s| matches!(s.trim().to_ascii_lowercase().as_str(), "2" | "group"))
            {
                return Some("group");
            }
            return Some("user");
        }
    }
    for key in ["type", "thread_type", "threadType"] {
        if let Some(v) = obj.get(key) {
            match v.as_str().map(str::trim).map(str::to_ascii_lowercase).as_deref() {
                Some("group" | "1") => return Some("group"),
                Some("user" | "0") => return Some("user"),
                _ => {}
            }
            if let Some(n) = v.as_i64() {
                if n == 1 {
                    return Some("group");
                } else if n == 0 {
                    return Some("user");
                }
            }
        }
    }
    for key in ["isGroup", "is_group"] {
        if let Some(v) = obj.get(key) {
            if v.as_bool() == Some(true) || v.as_i64() == Some(1) || v.as_str().is_some_and(|s| s.trim() == "1" || s.trim().eq_ignore_ascii_case("true")) {
                return Some("group");
            }
            if v.as_bool() == Some(false) || v.as_i64() == Some(0) || v.as_str().is_some_and(|s| s.trim() == "0" || s.trim().eq_ignore_ascii_case("false")) {
                return Some("user");
            }
        }
    }
    None
}

fn parse_hidden_threads(app: &App, data: &Value) -> Option<Vec<HiddenThread>> {
    let raw_list = ["hidden_items", "hiddens", "threads", "items", "list"]
        .iter()
        .find_map(|k| data.get(*k).and_then(Value::as_array))
        .or_else(|| {
            data.get("data").and_then(|inner| {
                ["hidden_items", "hiddens", "threads", "items", "list"]
                    .iter()
                    .find_map(|k| inner.get(*k).and_then(Value::as_array))
            })
        })?;

    let mut out = Vec::with_capacity(raw_list.len());
    for item in raw_list {
        let (raw_id, kind) = match item {
            Value::String(s) => {
                let t = s.trim();
                if t.is_empty() {
                    continue;
                }
                let kind = if strip_pc_group_prefix(t).is_some() {
                    "group"
                } else {
                    "user"
                };
                (t.to_owned(), kind)
            }
            Value::Number(n) => (n.to_string(), "user"),
            Value::Object(_) => {
                let raw_id = [
                    "thread_id",
                    "threadId",
                    "sourceId",
                    "source_id",
                    "id",
                    "uid",
                    "grid",
                    "toid",
                ]
                .iter()
                .map(|k| cursor_text(&item[*k]))
                .find(|s| !s.trim().is_empty())
                .unwrap_or_default();
                if raw_id.is_empty() {
                    continue;
                }
                let kind = parse_hidden_kind_opt(item).unwrap_or_else(|| {
                    if strip_pc_group_prefix(&raw_id).is_some() {
                        "group"
                    } else {
                        "user"
                    }
                });
                (raw_id, kind)
            }
            _ => continue,
        };
        let canon = canonicalize_thread(app, kind, &raw_id);
        if canon.is_empty() {
            continue;
        }
        if !out
            .iter()
            .any(|t: &HiddenThread| t.thread_id == canon && t.kind == kind)
        {
            out.push(HiddenThread {
                thread_id: canon,
                kind: kind.to_owned(),
            });
        }
    }
    Some(out)
}

fn extract_pin_hash_from_container(container: &Value) -> Option<String> {
    ["pin_hash", "pinHash", "pin", "new_pin"]
        .iter()
        .find_map(|k| {
            container
                .get(*k)
                .and_then(|v| normalize_hex_hash(&cursor_text(v)))
        })
}

pub(super) fn sync_hidden_state(app: &App, data: &mut Value) {
    let _guard = HIDDEN_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut state = load_hidden_state_checked(&app.zalo.dir).unwrap_or_default();

    if let Some(hex) = extract_pin_hash_from_container(data)
        .or_else(|| data.get("data").and_then(extract_pin_hash_from_container))
    {
        state.pin_hash = hex;
    }

    if let Some(threads) = parse_hidden_threads(app, data) {
        state.threads = threads;
        state.synced = true;
    }

    save_hidden_state(&app.zalo.dir, &state);

    if let Some(obj) = data.as_object_mut() {
        obj.insert("has_pin".to_owned(), json!(!state.pin_hash.is_empty()));
        if !state.pin_hash.is_empty() {
            obj.insert("pin_hash".to_owned(), json!(state.pin_hash));
        }
    }
}

fn extract_req_thread_ids(body: &Value) -> Vec<String> {
    let mut out = Vec::new();
    for key in ["thread_id", "threadId", "thread_ids", "threadIds"] {
        let Some(v) = body.get(key) else { continue };
        match v {
            Value::String(s) => {
                for part in s.split(',') {
                    let t = part.trim();
                    if !t.is_empty() {
                        out.push(t.to_owned());
                    }
                }
            }
            Value::Number(n) => out.push(n.to_string()),
            Value::Array(arr) => {
                for item in arr {
                    let t = cursor_text(item);
                    let t = t.trim();
                    if !t.is_empty() {
                        out.push(t.to_owned());
                    }
                }
            }
            _ => {}
        }
    }
    out
}

pub(super) fn sync_hidden_toggled(app: &App, body: &Value) {
    let hidden = match body.get("hidden") {
        None | Some(Value::Null) => true,
        Some(Value::Bool(b)) => *b,
        Some(Value::Number(n)) => n.as_i64() != Some(0),
        Some(Value::String(s)) => !matches!(
            s.trim().to_ascii_lowercase().as_str(),
            "false" | "0" | "no" | "off"
        ),
        Some(_) => true,
    };
    let kind = parse_hidden_kind_opt(body).unwrap_or("user");
    let tids = extract_req_thread_ids(body);
    let pin_raw = cursor_text(&body["pin"]);

    let _guard = HIDDEN_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut state = load_hidden_state_checked(&app.zalo.dir).unwrap_or_default();
    if is_valid_four_digit_pin(&pin_raw) {
        state.pin_hash = md5_hex(pin_raw.trim());
    }
    for raw_tid in tids {
        let canon = canonicalize_thread(app, kind, &raw_tid);
        if canon.is_empty() {
            continue;
        }
        if hidden {
            if !state
                .threads
                .iter()
                .any(|t| t.thread_id == canon && t.kind == kind)
            {
                state.threads.push(HiddenThread {
                    thread_id: canon,
                    kind: kind.to_owned(),
                });
            }
        } else {
            let aliases = thread_aliases(app, kind, &raw_tid);
            state
                .threads
                .retain(|t| !(t.kind == kind && (t.thread_id == canon || aliases.contains(&t.thread_id))));
        }
    }
    state.synced = true;
    save_hidden_state(&app.zalo.dir, &state);
}

pub(super) fn sync_pin_updated(app: &App, body: &Value) {
    let pin = cursor_text(&body["pin"]);
    if !is_valid_four_digit_pin(&pin) {
        return;
    }
    let _guard = HIDDEN_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut state = load_hidden_state_checked(&app.zalo.dir).unwrap_or_default();
    state.pin_hash = md5_hex(pin.trim());
    save_hidden_state(&app.zalo.dir, &state);
}

pub(super) fn sync_pin_reset(app: &App) {
    let _guard = HIDDEN_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut state = load_hidden_state_checked(&app.zalo.dir).unwrap_or_default();
    state.pin_hash.clear();
    state.threads.clear();
    state.synced = true;
    save_hidden_state(&app.zalo.dir, &state);
}

pub(super) fn sync_from_svc_action(app: &App, action: &str, req_body: &Value, data: &mut Value) {
    match action {
        "get_hidden_conversations" => sync_hidden_state(app, data),
        "set_hidden_conversations" => sync_hidden_toggled(app, req_body),
        "update_hidden_convers_pin" => sync_pin_updated(app, req_body),
        "reset_hidden_convers_pin" => sync_pin_reset(app),
        _ => {}
    }
}

fn parse_query_map(raw_query: &str) -> BTreeMap<String, String> {
    let mut map = BTreeMap::new();
    if let Ok(url) = reqwest::Url::parse(&format!("http://local.invalid/?{raw_query}")) {
        for (k, v) in url.query_pairs() {
            map.insert(k.into_owned(), v.into_owned());
        }
    }
    map
}

fn parse_thread_kind_str(raw: Option<&str>) -> Result<&'static str, Response> {
    match raw.map(str::trim).unwrap_or("user") {
        "" | "user" => Ok("user"),
        "group" => Ok("group"),
        _ => Err(bad("type phai la user|group")),
    }
}

fn parse_i64_any(body: &Value, keys: &[&str], default: i64) -> Result<i64, Response> {
    for &key in keys {
        let Some(v) = body.get(key).filter(|v| !v.is_null() && *v != "") else {
            continue;
        };
        let parsed = match v {
            Value::Number(n) => n.as_i64(),
            Value::String(s) => s.trim().parse::<i64>().ok(),
            _ => None,
        };
        return parsed.ok_or_else(|| bad(&format!("{key} phai la so nguyen")));
    }
    Ok(default)
}

fn parse_i32_any(body: &Value, keys: &[&str], default: i32) -> Result<i32, Response> {
    let n = parse_i64_any(body, keys, i64::from(default))?;
    i32::try_from(n).map_err(|_| bad(&format!("{} vuot qua gioi han", keys[0])))
}

fn optional_text_any(body: &Value, keys: &[&str]) -> String {
    for &key in keys {
        let Some(v) = body.get(key).filter(|v| !v.is_null()) else {
            continue;
        };
        let t = cursor_text(v);
        if !t.is_empty() {
            return t;
        }
    }
    String::new()
}

fn resolve_mobile_thread_i32(
    app: &App,
    kind: &str,
    raw_id: &str,
) -> Result<(String, i32), Response> {
    let id_kind = if kind == "group" {
        IdKind::Group
    } else {
        IdKind::User
    };
    let trimmed = if kind == "group" {
        normalize_pc_group_id(raw_id)
    } else {
        let t = raw_id.trim();
        t.strip_suffix("_0").unwrap_or(t).trim().to_owned()
    };
    if trimmed.is_empty() {
        return Err(bad("thieu thread_id"));
    }
    let id_map = app.zalo.mobile.id_map();
    let canonical = id_map.canonical_id(id_kind, &trimmed);
    let canonical = if canonical.is_empty() {
        trimmed.clone()
    } else {
        canonical
    };
    let wire = id_map.wire_mobile_id(id_kind, &trimmed);
    if is_pc_id(&wire) {
        return Err(error(StatusCode::CONFLICT, "chua_anh_xa_id_dien_thoai"));
    }
    let n = wire
        .trim()
        .parse::<i64>()
        .ok()
        .filter(|&v| v > 0 && v <= i64::from(u32::MAX))
        .ok_or_else(|| bad("thread_id phai la so"))?;
    let target_i32 = u32::try_from(n)
        .map(|u| u as i32)
        .map_err(|_| bad("thread_id vuot qua gioi han"))?;
    Ok((canonical, target_i32))
}

fn resolve_mobile_sender_uid(app: &App, own_mobile_uid: i64, raw_sender: &str) -> String {
    let t = raw_sender.trim();
    let trimmed = t.strip_suffix("_0").unwrap_or(t).trim();
    if trimmed.is_empty() || trimmed == "0" {
        return own_mobile_uid.to_string();
    }
    let own_str = app
        .zalo
        .local_ingress()
        .map(|i| i.own_uid().to_owned())
        .or_else(|| app.zalo.active_uid())
        .unwrap_or_default();
    let own_trimmed = own_str.trim();
    let own_clean = own_trimmed.strip_suffix("_0").unwrap_or(own_trimmed).trim();
    if !own_clean.is_empty() && trimmed == own_clean {
        return own_mobile_uid.to_string();
    }
    let mapped = app
        .zalo
        .mobile
        .id_map()
        .wire_mobile_id(IdKind::User, trimmed);
    if is_pc_id(&mapped) {
        return own_mobile_uid.to_string();
    }
    mapped
}

fn mobile_own_uid(app: &App, session_uid: i64) -> String {
    app.zalo
        .local_ingress()
        .map(|i| i.own_uid().to_owned())
        .or_else(|| app.zalo.active_uid())
        .unwrap_or_else(|| session_uid.to_string())
}

async fn mobile_socket_call_checked(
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

fn is_pc_pin_list_empty_or_inaccessible(err: &ChatError) -> bool {
    match err {
        ChatError::Crypto(CryptoError::Inner(Some(code)) | CryptoError::Outer(Some(code))) => {
            !matches!(*code, -69 | 401 | 403 | 429 | 600)
        }
        _ => false,
    }
}

fn extract_pin_items_and_version(data: &Value) -> (Vec<Value>, i64) {
    let items = ["items", "topics", "list"]
        .iter()
        .find_map(|k| data.get(*k).and_then(Value::as_array))
        .or_else(|| {
            data.get("data").and_then(|inner| {
                ["items", "topics", "list"]
                    .iter()
                    .find_map(|k| inner.get(*k).and_then(Value::as_array))
            })
        })
        .cloned()
        .unwrap_or_default();

    let version = ["boardVersion", "version", "board_version"]
        .iter()
        .find_map(|k| {
            data.get(*k)
                .and_then(|v| v.as_i64().or_else(|| v.as_str()?.trim().parse::<i64>().ok()))
        })
        .or_else(|| {
            data.get("data").and_then(|inner| {
                ["boardVersion", "version", "board_version"]
                    .iter()
                    .find_map(|k| {
                        inner
                            .get(*k)
                            .and_then(|v| v.as_i64().or_else(|| v.as_str()?.trim().parse::<i64>().ok()))
                    })
            })
        })
        .unwrap_or(0_i64);

    (items, version)
}

fn resolve_friend_board_host(chat: &crate::zalo::chat::Chat) -> Result<String, Response> {
    match (Host::Service {
        service: "friend_board".to_owned(),
        fallback: None,
    })
    .resolve(chat)
    {
        Ok(Some(host)) => Ok(host),
        Ok(None) => Err(error(
            StatusCode::NOT_IMPLEMENTED,
            "chua_ho_tro_kenh_friend_board",
        )),
        Err(e) => Err(send::upstream(e)),
    }
}

pub(super) async fn get_pins(
    AxumPath(id): AxumPath<String>,
    State(app): State<Arc<App>>,
    request: Request,
) -> Response {
    if !authenticated(&app, request.headers()) {
        return error(StatusCode::UNAUTHORIZED, "chua_dang_nhap_app");
    }
    let query = parse_query_map(request.uri().query().unwrap_or(""));
    let kind = match parse_thread_kind_str(query.get("type").map(String::as_str)) {
        Ok(k) => k,
        Err(e) => return e,
    };
    let board_version = query
        .get("board_version")
        .or_else(|| query.get("version"))
        .and_then(|s| s.trim().parse::<i64>().ok())
        .unwrap_or(0_i64);

    if app.zalo.mode() == SessionMode::Mobile {
        let Some((session_gen, session)) = app.zalo.mobile.session_with_gen() else {
            return error(StatusCode::UNAUTHORIZED, "chua_dang_nhap_mobile");
        };
        if session.is_expired() {
            return error(StatusCode::UNAUTHORIZED, "chua_dang_nhap_mobile");
        }
        let (canonical_id, target_i32) = match resolve_mobile_thread_i32(&app, kind, &id) {
            Ok(v) => v,
            Err(e) => return e,
        };
        let (cmd, sub_cmd, params_res) = if kind == "group" {
            (
                CMD_PIN_TOPICS_LIST,
                SUBCMD_PIN_TOPICS_LIST,
                build_get_list_pin_topics_params(target_i32, board_version),
            )
        } else {
            (
                CMD_FRIEND_BOARD_LIST,
                SUBCMD_FRIEND_BOARD_LIST,
                build_get_friend_board_list_params(target_i32, board_version),
            )
        };
        let params = match params_res {
            Ok(p) => p,
            Err(e) => return mobile_error_response(&app, session_gen, e).await,
        };
        let data = match mobile_socket_call_checked(&app, session_gen, cmd, sub_cmd, params).await {
            Ok(val) => val,
            Err((_, MobileError::Server { code, .. })) if matches!(code, 265 | 1001) => {
                json!({ "items": [], "boardVersion": 0 })
            }
            Err((err_gen, err)) => return mobile_error_response(&app, err_gen, err).await,
        };
        let (items, version) = extract_pin_items_and_version(&data);
        return Json(json!({
            "ok": true,
            "thread_type": kind,
            "thread_id": canonical_id,
            "items": items,
            "boardVersion": version,
            "data": data,
        }))
        .into_response();
    }

    let receive = match send::receiving(&app, &request) {
        Ok(r) => r,
        Err(e) => return e,
    };
    let clean_id = if kind == "group" {
        normalize_pc_group_id(&id)
    } else {
        id.trim().to_owned()
    };
    if clean_id.is_empty() {
        return bad("thieu thread_id");
    }

    let data = if kind == "group" {
        let params = json!({
            "groupId": clean_id,
            "boardVersion": board_version,
            "imei": receive.chat.device(),
        });
        match svc_transport::request(
            &receive.chat,
            Method::Get,
            GROUP_BOARD_HOST,
            "/api/board/pin/list",
            Some(&params),
            true,
            &BTreeMap::new(),
        )
        .await
        {
            Ok(val) => val,
            Err(err) if is_pc_pin_list_empty_or_inaccessible(&err) => {
                json!({ "items": [], "boardVersion": 0 })
            }
            Err(err) => return send::upstream(err),
        }
    } else {
        let host = match resolve_friend_board_host(&receive.chat) {
            Ok(h) => h,
            Err(e) => return e,
        };
        let params = json!({
            "conversationId": clean_id,
            "version": board_version,
            "imei": receive.chat.device(),
        });
        match svc_transport::request(
            &receive.chat,
            Method::Get,
            &host,
            "/api/friendboard/list",
            Some(&params),
            true,
            &BTreeMap::new(),
        )
        .await
        {
            Ok(val) => val,
            Err(err) if is_pc_pin_list_empty_or_inaccessible(&err) => {
                json!({ "items": [], "boardVersion": 0 })
            }
            Err(err) => return send::upstream(err),
        }
    };

    let (items, version) = extract_pin_items_and_version(&data);
    Json(json!({
        "ok": true,
        "thread_type": kind,
        "thread_id": clean_id,
        "items": items,
        "boardVersion": version,
        "data": data,
    }))
    .into_response()
}

struct ParsedPinPayload {
    board_version: i64,
    msg_id: String,
    cli_msg_id: String,
    title: String,
    msg_type: i32,
    raw_sender_uid: String,
    sender_name: String,
    thumb: String,
    extra: String,
    native_topic: Option<Value>,
}

fn pin_text_any(topic: Option<&Value>, body: &Value, keys: &[&str]) -> String {
    if let Some(t) = topic {
        let val = optional_text_any(t, keys);
        if !val.is_empty() {
            return val;
        }
    }
    optional_text_any(body, keys)
}

fn parse_pin_msg_type(topic: Option<&Value>, body: &Value, title: &str) -> Result<i32, Response> {
    let raw_opt = topic
        .and_then(|t| {
            ["msg_type", "msgType"]
                .iter()
                .find_map(|&k| t.get(k).filter(|v| !v.is_null() && *v != ""))
        })
        .or_else(|| {
            ["msg_type", "msgType"]
                .iter()
                .find_map(|&k| body.get(k).filter(|v| !v.is_null() && *v != ""))
        });
    let mut msg_type = match raw_opt {
        Some(Value::Number(n)) => n
            .as_i64()
            .and_then(|v| i32::try_from(v).ok())
            .ok_or_else(|| bad("msg_type phai la so nguyen"))?,
        Some(Value::String(s)) => {
            let trimmed = s.trim();
            if let Ok(n) = trimmed.parse::<i32>() {
                n
            } else {
                crate::mobile::chat::wire_server_msg_type(trimmed)
            }
        }
        Some(_) => return Err(bad("msg_type phai la so nguyen")),
        None => 0,
    };
    if msg_type <= 0 && !title.trim().is_empty() {
        msg_type = 1;
    }
    Ok(msg_type)
}

fn parse_pin_payload(body: &Value, allow_native_topic: bool) -> Result<ParsedPinPayload, Response> {
    let board_version =
        parse_i64_any(body, &["board_version", "boardVersion", "version"], 0_i64)?;
    let topic = body.get("topic").filter(|v| v.is_object());
    let native_topic = if allow_native_topic {
        topic
            .filter(|t| t.get("params").is_some_and(|p| p.is_string() || p.is_object()))
            .cloned()
    } else {
        None
    };
    let msg_id = pin_text_any(
        topic,
        body,
        &["msg_id", "msgId", "global_msg_id", "globalMsgId"],
    );
    let cli_msg_id = pin_text_any(
        topic,
        body,
        &["cli_msg_id", "cliMsgId", "client_msg_id", "clientMsgId"],
    );
    if msg_id.is_empty() && cli_msg_id.is_empty() && native_topic.is_none() {
        return Err(bad("thieu msg_id hoac cli_msg_id"));
    }
    let msg_id = if msg_id.is_empty() {
        "0".to_owned()
    } else {
        msg_id
    };
    let cli_msg_id = if cli_msg_id.is_empty() {
        "0".to_owned()
    } else {
        cli_msg_id
    };
    let title = pin_text_any(topic, body, &["title", "text", "content", "msg"]);
    let msg_type = parse_pin_msg_type(topic, body, &title)?;
    let raw_sender_uid = pin_text_any(topic, body, &["sender_uid", "senderUid", "uidFrom"]);
    let sender_name = pin_text_any(topic, body, &["sender_name", "senderName", "dName"]);
    let thumb = pin_text_any(topic, body, &["thumb"]);
    let extra = pin_text_any(topic, body, &["extra"]);

    Ok(ParsedPinPayload {
        board_version,
        msg_id,
        cli_msg_id,
        title,
        msg_type,
        raw_sender_uid,
        sender_name,
        thumb,
        extra,
        native_topic,
    })
}

pub(super) async fn pin_message(
    AxumPath(id): AxumPath<String>,
    State(app): State<Arc<App>>,
    request: Request,
) -> Response {
    if !authenticated(&app, request.headers()) {
        return error(StatusCode::UNAUTHORIZED, "chua_dang_nhap_app");
    }

    if app.zalo.mode() == SessionMode::Mobile {
        let Some((session_gen, session)) = app.zalo.mobile.session_with_gen() else {
            return error(StatusCode::UNAUTHORIZED, "chua_dang_nhap_mobile");
        };
        if session.is_expired() {
            return error(StatusCode::UNAUTHORIZED, "chua_dang_nhap_mobile");
        }
        let body = match send::body(request).await {
            Ok(v) => v,
            Err(e) => return e,
        };
        let kind = match send::kind(&body) {
            Ok(k) => k,
            Err(e) => return e,
        };
        let (canonical_id, target_i32) = match resolve_mobile_thread_i32(&app, kind, &id) {
            Ok(v) => v,
            Err(e) => return e,
        };
        let payload = match parse_pin_payload(&body, false) {
            Ok(p) => p,
            Err(e) => return e,
        };
        let sender_uid = resolve_mobile_sender_uid(&app, session.uid, &payload.raw_sender_uid);

        let (cmd, sub_cmd, params_res) = if kind == "group" {
            (
                CMD_GROUP_TOPIC_CREATE,
                SUBCMD_GROUP_TOPIC_CREATE,
                build_pin_group_message_params(&GroupMessagePinInput {
                    gid: target_i32,
                    title: &payload.title,
                    msg_type: payload.msg_type,
                    global_msg_id: &payload.msg_id,
                    client_msg_id: &payload.cli_msg_id,
                    sender_uid: &sender_uid,
                    sender_name: &payload.sender_name,
                    thumb: &payload.thumb,
                    extra: &payload.extra,
                    own_uid: session.uid,
                    emoji: "📌",
                }),
            )
        } else {
            (
                CMD_FRIEND_BOARD_PIN,
                SUBCMD_FRIEND_BOARD_PIN,
                build_pin_friend_message_params(&FriendPinTopicInput {
                    friend_id: target_i32,
                    board_version: payload.board_version,
                    title: &payload.title,
                    msg_type: payload.msg_type,
                    global_msg_id: &payload.msg_id,
                    client_msg_id: &payload.cli_msg_id,
                    sender_uid: &sender_uid,
                    sender_name: &payload.sender_name,
                    thumb: &payload.thumb,
                    extra: &payload.extra,
                    topic_type: TOPIC_TYPE_MESSAGE,
                }),
            )
        };
        let params = match params_res {
            Ok(p) => p,
            Err(e) => return mobile_error_response(&app, session_gen, e).await,
        };
        let data = match socket_checked(&app, session_gen, cmd, sub_cmd, params).await {
            Ok(v) => v,
            Err(resp) => return resp,
        };

        let own = mobile_own_uid(&app, session.uid);
        app.zalo.events.publish_for(
            &own,
            json!({
                "type": "pin",
                "thread_type": kind,
                "thread_id": canonical_id,
                "action": "pin",
                "at": crate::auth::now(),
            }),
        );

        return Json(json!({
            "ok": true,
            "thread_type": kind,
            "thread_id": canonical_id,
            "data": data,
        }))
        .into_response();
    }

    let receive = match send::receiving(&app, &request) {
        Ok(r) => r,
        Err(e) => return e,
    };
    let body = match send::body(request).await {
        Ok(v) => v,
        Err(e) => return e,
    };
    let kind = match send::kind(&body) {
        Ok(k) => k,
        Err(e) => return e,
    };
    let clean_id = if kind == "group" {
        normalize_pc_group_id(&id)
    } else {
        id.trim().to_owned()
    };
    if clean_id.is_empty() {
        return bad("thieu thread_id");
    }

    let payload = match parse_pin_payload(&body, kind != "group") {
        Ok(p) => p,
        Err(e) => return e,
    };
    let sender_uid = if payload.raw_sender_uid.is_empty() {
        receive.chat.own()
    } else {
        payload.raw_sender_uid
    };

    let inner_params = json!({
        "title": payload.title,
        "msg_type": payload.msg_type,
        "global_msg_id": payload.msg_id,
        "client_msg_id": payload.cli_msg_id,
        "senderUid": sender_uid,
        "senderName": payload.sender_name,
        "thumb": payload.thumb,
        "extra": payload.extra,
    });

    let data = if kind == "group" {
        let params_str = inner_params.to_string();
        let wire_body = json!({
            "grid": clean_id,
            "type": 2,
            "color": -14540254,
            "emoji": "📌",
            "startTime": -1,
            "duration": -1,
            "params": params_str,
            "repeat": 0,
            "src": 1,
            "imei": receive.chat.device(),
            "pinAct": 1,
        });
        match svc_transport::request(
            &receive.chat,
            Method::Post,
            GROUP_BOARD_HOST,
            "/api/board/topic/createv2",
            Some(&wire_body),
            true,
            &BTreeMap::new(),
        )
        .await
        {
            Ok(v) => v,
            Err(e) => return send::upstream(e),
        }
    } else {
        let host = match resolve_friend_board_host(&receive.chat) {
            Ok(h) => h,
            Err(e) => return e,
        };
        let topic_obj = payload.native_topic.unwrap_or_else(|| {
            json!({
                "type": 2,
                "color": -14540254,
                "emoji": "📌",
                "startTime": -1,
                "duration": -1,
                "params": inner_params.to_string(),
                "repeat": 0,
                "src": 1,
            })
        });
        let wire_body = json!({
            "conversationId": clean_id,
            "topic": topic_obj,
            "version": payload.board_version,
            "lang": "vi",
        });
        match svc_transport::request(
            &receive.chat,
            Method::Get,
            &host,
            "/api/friendboard/create",
            Some(&wire_body),
            true,
            &BTreeMap::new(),
        )
        .await
        {
            Ok(v) => v,
            Err(e) => return send::upstream(e),
        }
    };

    receive.ingress.events.publish_for(
        &receive.chat.own(),
        json!({
            "type": "pin",
            "thread_type": kind,
            "thread_id": clean_id,
            "action": "pin",
            "at": crate::auth::now(),
        }),
    );

    Json(json!({
        "ok": true,
        "thread_type": kind,
        "thread_id": clean_id,
        "data": data,
    }))
    .into_response()
}

pub(super) async fn unpin_message(
    AxumPath(id): AxumPath<String>,
    State(app): State<Arc<App>>,
    request: Request,
) -> Response {
    if !authenticated(&app, request.headers()) {
        return error(StatusCode::UNAUTHORIZED, "chua_dang_nhap_app");
    }

    if app.zalo.mode() == SessionMode::Mobile {
        let Some((session_gen, session)) = app.zalo.mobile.session_with_gen() else {
            return error(StatusCode::UNAUTHORIZED, "chua_dang_nhap_mobile");
        };
        if session.is_expired() {
            return error(StatusCode::UNAUTHORIZED, "chua_dang_nhap_mobile");
        }
        let body = match send::body(request).await {
            Ok(v) => v,
            Err(e) => return e,
        };
        let kind = match send::kind(&body) {
            Ok(k) => k,
            Err(e) => return e,
        };
        let (canonical_id, target_i32) = match resolve_mobile_thread_i32(&app, kind, &id) {
            Ok(v) => v,
            Err(e) => return e,
        };
        let topic_id_str = optional_text_any(&body, &["topic_id", "topicId", "id"]);
        let topic_id = topic_id_str
            .trim()
            .parse::<i64>()
            .ok()
            .filter(|&n| n > 0)
            .ok_or_else(|| bad("topic_id phai la so nguyen duong"));
        let topic_id = match topic_id {
            Ok(v) => v,
            Err(e) => return e,
        };
        let topic_type =
            match parse_i32_any(&body, &["topic_type", "topicType"], TOPIC_TYPE_MESSAGE) {
                Ok(v) => v,
                Err(e) => return e,
            };
        let board_version =
            match parse_i64_any(&body, &["board_version", "boardVersion", "version"], 0_i64) {
                Ok(v) => v,
                Err(e) => return e,
            };

        let (cmd, sub_cmd, params_res) = if kind == "group" {
            (
                CMD_BOARD_TOPIC_UNPIN,
                SUBCMD_BOARD_TOPIC_UNPIN,
                build_unpin_board_topic_params(target_i32, topic_id, topic_type),
            )
        } else {
            (
                CMD_FRIEND_BOARD_UNPIN,
                SUBCMD_FRIEND_BOARD_UNPIN,
                build_unpin_friend_message_params(target_i32, topic_id, topic_type, board_version),
            )
        };
        let params = match params_res {
            Ok(p) => p,
            Err(e) => return mobile_error_response(&app, session_gen, e).await,
        };
        let data = match socket_checked(&app, session_gen, cmd, sub_cmd, params).await {
            Ok(v) => v,
            Err(resp) => return resp,
        };

        let own = mobile_own_uid(&app, session.uid);
        app.zalo.events.publish_for(
            &own,
            json!({
                "type": "pin",
                "thread_type": kind,
                "thread_id": canonical_id,
                "action": "unpin",
                "at": crate::auth::now(),
            }),
        );

        return Json(json!({
            "ok": true,
            "thread_type": kind,
            "thread_id": canonical_id,
            "data": data,
        }))
        .into_response();
    }

    let receive = match send::receiving(&app, &request) {
        Ok(r) => r,
        Err(e) => return e,
    };
    let body = match send::body(request).await {
        Ok(v) => v,
        Err(e) => return e,
    };
    let kind = match send::kind(&body) {
        Ok(k) => k,
        Err(e) => return e,
    };
    let clean_id = if kind == "group" {
        normalize_pc_group_id(&id)
    } else {
        id.trim().to_owned()
    };
    if clean_id.is_empty() {
        return bad("thieu thread_id");
    }

    let topic_id_str = optional_text_any(&body, &["topic_id", "topicId", "id"]);
    if topic_id_str.trim().is_empty() {
        return bad("thieu topic_id");
    }
    let topic_type =
        match parse_i32_any(&body, &["topic_type", "topicType"], TOPIC_TYPE_MESSAGE) {
            Ok(v) => v,
            Err(e) => return e,
        };
    let board_version =
        match parse_i64_any(&body, &["board_version", "boardVersion", "version"], 0_i64) {
            Ok(v) => v,
            Err(e) => return e,
        };

    let topic_val = json!({
        "topicId": topic_id_str.trim(),
        "topicType": topic_type,
    });

    let data = if kind == "group" {
        let wire_body = json!({
            "grid": clean_id,
            "topic": topic_val,
            "boardVersion": board_version,
            "imei": receive.chat.device(),
        });
        match svc_transport::request(
            &receive.chat,
            Method::Get,
            GROUP_BOARD_HOST,
            "/api/board/unpinv2",
            Some(&wire_body),
            true,
            &BTreeMap::new(),
        )
        .await
        {
            Ok(v) => v,
            Err(e) => return send::upstream(e),
        }
    } else {
        let host = match resolve_friend_board_host(&receive.chat) {
            Ok(h) => h,
            Err(e) => return e,
        };
        let wire_body = json!({
            "conversationId": clean_id,
            "topics": [topic_val],
            "version": board_version,
            "lang": "vi",
        });
        match svc_transport::request(
            &receive.chat,
            Method::Get,
            &host,
            "/api/friendboard/multi_unpin",
            Some(&wire_body),
            true,
            &BTreeMap::new(),
        )
        .await
        {
            Ok(v) => v,
            Err(e) => return send::upstream(e),
        }
    };

    receive.ingress.events.publish_for(
        &receive.chat.own(),
        json!({
            "type": "pin",
            "thread_type": kind,
            "thread_id": clean_id,
            "action": "unpin",
            "at": crate::auth::now(),
        }),
    );

    Json(json!({
        "ok": true,
        "thread_type": kind,
        "thread_id": clean_id,
        "data": data,
    }))
    .into_response()
}

struct ParsedReorderTopic {
    raw_id: String,
    topic_type: i32,
}

fn parse_reorder_topics(body: &Value) -> Result<Vec<ParsedReorderTopic>, Response> {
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
                let raw_id = optional_text_any(item, &["topic_id", "topicId", "id"])
                    .trim()
                    .to_owned();
                if raw_id.is_empty() {
                    return Err(bad("topic_id khong hop le"));
                }
                let topic_type =
                    parse_i32_any(item, &["topic_type", "topicType", "type"], TOPIC_TYPE_MESSAGE)?;
                if topic_type < 0 {
                    return Err(bad("topic_type phai khong am"));
                }
                out.push(ParsedReorderTopic { raw_id, topic_type });
            }
            Value::String(s) => {
                let raw_id = s.trim().to_owned();
                if raw_id.is_empty() {
                    return Err(bad("topic_id khong hop le"));
                }
                out.push(ParsedReorderTopic {
                    raw_id,
                    topic_type: TOPIC_TYPE_MESSAGE,
                });
            }
            Value::Number(n) => {
                let raw_id = n
                    .as_i64()
                    .filter(|&v| v > 0)
                    .map(|v| v.to_string())
                    .or_else(|| n.as_u64().filter(|&v| v > 0).map(|v| v.to_string()))
                    .ok_or_else(|| bad("topic_id khong hop le"))?;
                out.push(ParsedReorderTopic {
                    raw_id,
                    topic_type: TOPIC_TYPE_MESSAGE,
                });
            }
            _ => return Err(bad("topics khong hop le")),
        }
    }
    Ok(out)
}

pub(super) async fn reorder_pins(
    AxumPath(id): AxumPath<String>,
    State(app): State<Arc<App>>,
    request: Request,
) -> Response {
    if !authenticated(&app, request.headers()) {
        return error(StatusCode::UNAUTHORIZED, "chua_dang_nhap_app");
    }

    if app.zalo.mode() == SessionMode::Mobile {
        let Some((session_gen, session)) = app.zalo.mobile.session_with_gen() else {
            return error(StatusCode::UNAUTHORIZED, "chua_dang_nhap_mobile");
        };
        if session.is_expired() {
            return error(StatusCode::UNAUTHORIZED, "chua_dang_nhap_mobile");
        }
        let body = match send::body(request).await {
            Ok(v) => v,
            Err(e) => return e,
        };
        let kind = match send::kind(&body) {
            Ok(k) => k,
            Err(e) => return e,
        };
        let (canonical_id, target_i32) = match resolve_mobile_thread_i32(&app, kind, &id) {
            Ok(v) => v,
            Err(e) => return e,
        };
        let board_version =
            match parse_i64_any(&body, &["board_version", "boardVersion", "version"], 0_i64) {
                Ok(v) => v,
                Err(e) => return e,
            };
        let parsed_topics = match parse_reorder_topics(&body) {
            Ok(t) => t,
            Err(e) => return e,
        };
        let topic_refs = match parsed_topics
            .iter()
            .map(|t| {
                let topic_id = t
                    .raw_id
                    .parse::<i64>()
                    .ok()
                    .filter(|&n| n > 0)
                    .ok_or_else(|| bad("topic_id phai la so nguyen duong"))?;
                Ok(BoardTopicRef {
                    topic_id,
                    topic_type: t.topic_type,
                })
            })
            .collect::<Result<Vec<BoardTopicRef>, Response>>()
        {
            Ok(v) => v,
            Err(e) => return e,
        };

        let (cmd, sub_cmd) = if kind == "group" {
            (CMD_PIN_TOPICS_REORDER, SUBCMD_PIN_TOPICS_REORDER)
        } else {
            (CMD_FRIEND_BOARD_REORDER, SUBCMD_FRIEND_BOARD_REORDER)
        };
        let params = match build_reorder_board_topics_params(target_i32, board_version, &topic_refs)
        {
            Ok(p) => p,
            Err(e) => return mobile_error_response(&app, session_gen, e).await,
        };
        let data = match socket_checked(&app, session_gen, cmd, sub_cmd, params).await {
            Ok(v) => v,
            Err(resp) => return resp,
        };

        let own = mobile_own_uid(&app, session.uid);
        app.zalo.events.publish_for(
            &own,
            json!({
                "type": "pin",
                "thread_type": kind,
                "thread_id": canonical_id,
                "action": "reorder",
                "at": crate::auth::now(),
            }),
        );

        return Json(json!({
            "ok": true,
            "thread_type": kind,
            "thread_id": canonical_id,
            "data": data,
        }))
        .into_response();
    }

    let receive = match send::receiving(&app, &request) {
        Ok(r) => r,
        Err(e) => return e,
    };
    let body = match send::body(request).await {
        Ok(v) => v,
        Err(e) => return e,
    };
    let kind = match send::kind(&body) {
        Ok(k) => k,
        Err(e) => return e,
    };
    let clean_id = if kind == "group" {
        normalize_pc_group_id(&id)
    } else {
        id.trim().to_owned()
    };
    if clean_id.is_empty() {
        return bad("thieu thread_id");
    }

    let board_version =
        match parse_i64_any(&body, &["board_version", "boardVersion", "version"], 0_i64) {
            Ok(v) => v,
            Err(e) => return e,
        };
    let parsed_topics = match parse_reorder_topics(&body) {
        Ok(t) => t,
        Err(e) => return e,
    };
    let wire_topics: Vec<Value> = parsed_topics
        .iter()
        .map(|t| {
            json!({
                "topicId": t.raw_id,
                "topicType": t.topic_type,
            })
        })
        .collect();

    let data = if kind == "group" {
        let wire_body = json!({
            "groupId": clean_id,
            "topics": wire_topics,
            "boardVersion": board_version,
        });
        match svc_transport::request(
            &receive.chat,
            Method::Post,
            GROUP_BOARD_HOST,
            "/api/board/pin/update",
            Some(&wire_body),
            true,
            &BTreeMap::new(),
        )
        .await
        {
            Ok(v) => v,
            Err(e) => return send::upstream(e),
        }
    } else {
        let host = match resolve_friend_board_host(&receive.chat) {
            Ok(h) => h,
            Err(e) => return e,
        };
        let wire_body = json!({
            "conversationId": clean_id,
            "topics": wire_topics,
            "version": board_version,
            "lang": "vi",
        });
        match svc_transport::request(
            &receive.chat,
            Method::Get,
            &host,
            "/api/friendboard/reorder",
            Some(&wire_body),
            true,
            &BTreeMap::new(),
        )
        .await
        {
            Ok(v) => v,
            Err(e) => return send::upstream(e),
        }
    };

    receive.ingress.events.publish_for(
        &receive.chat.own(),
        json!({
            "type": "pin",
            "thread_type": kind,
            "thread_id": clean_id,
            "action": "reorder",
            "at": crate::auth::now(),
        }),
    );

    Json(json!({
        "ok": true,
        "thread_type": kind,
        "thread_id": clean_id,
        "data": data,
    }))
    .into_response()
}

pub(super) async fn get_hidden_state(State(app): State<Arc<App>>, request: Request) -> Response {
    if !authenticated(&app, request.headers()) {
        return error(StatusCode::UNAUTHORIZED, "chua_dang_nhap_app");
    }
    let query = parse_query_map(request.uri().query().unwrap_or(""));
    let refresh = query
        .get("refresh")
        .is_some_and(|v| matches!(v.trim(), "1" | "true" | "yes"));

    if refresh {
        if app.zalo.mode() == SessionMode::Mobile {
            if let Some((session_gen, session)) = app.zalo.mobile.session_with_gen()
                && !session.is_expired()
            {
                let hosts = match resolve_setting_hosts(&session) {
                    Ok(h) => h,
                    Err(e) => return mobile_error_response(&app, session_gen, e).await,
                };
                let client = match app.zalo.mobile.http_client() {
                    Ok(c) => c,
                    Err(e) => return mobile_error_response(&app, session_gen, e).await,
                };
                match http_get_signed_hosts(
                    &client,
                    &session,
                    &hosts,
                    "/api/setting/hidden/getAll",
                    &BTreeMap::new(),
                )
                .await
                {
                    Ok(mut data) => sync_hidden_state(&app, &mut data),
                    Err(e) => return mobile_error_response(&app, session_gen, e).await,
                }
            }
        } else if let Ok(receive) = send::receiving(&app, &request) {
            let params = json!({ "imei": receive.chat.device() });
            match svc_transport::request(
                &receive.chat,
                Method::Get,
                "https://tt-convers-wpa.chat.zalo.me",
                "/api/hiddenconvers/get-all",
                Some(&params),
                true,
                &BTreeMap::new(),
            )
            .await
            {
                Ok(mut data) => sync_hidden_state(&app, &mut data),
                Err(e) => return send::upstream(e),
            }
        }
    }

    let loaded = {
        let _guard = HIDDEN_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        load_hidden_state_checked(&app.zalo.dir)
    };
    match loaded {
        Ok(state) if state.synced => Json(json!({
            "ok": true,
            "synced": true,
            "has_pin": !state.pin_hash.is_empty(),
            "pin_hash": state.pin_hash,
            "threads": state.threads,
        }))
        .into_response(),
        Ok(state) => (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({
                "ok": false,
                "synced": false,
                "error": "chua_dong_bo_hoi_thoai_an",
                "has_pin": !state.pin_hash.is_empty(),
                "pin_hash": state.pin_hash,
                "threads": Value::Null,
            })),
        )
            .into_response(),
        Err(HiddenStateLoadError::Missing) => (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({
                "ok": false,
                "synced": false,
                "error": "chua_dong_bo_hoi_thoai_an",
                "has_pin": false,
                "pin_hash": "",
                "threads": Value::Null,
            })),
        )
            .into_response(),
        Err(HiddenStateLoadError::Unreadable | HiddenStateLoadError::Corrupt) => (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({
                "ok": false,
                "synced": false,
                "error": "khong_doc_duoc_trang_thai_an",
                "has_pin": false,
                "pin_hash": "",
                "threads": Value::Null,
            })),
        )
            .into_response(),
    }
}

pub(super) async fn verify_hidden_pin(State(app): State<Arc<App>>, request: Request) -> Response {
    if !authenticated(&app, request.headers()) {
        return error(StatusCode::UNAUTHORIZED, "chua_dang_nhap_app");
    }
    let body = match send::body(request).await {
        Ok(v) => v,
        Err(e) => return e,
    };
    let pin = match send::text(&body, "pin") {
        Ok(s) => s.trim(),
        Err(e) => return e,
    };
    if !is_valid_four_digit_pin(pin) {
        return bad("pin phai gom dung 4 chu so");
    }
    let state = {
        let _guard = HIDDEN_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        load_hidden_state_checked(&app.zalo.dir).unwrap_or_default()
    };
    let has_pin = !state.pin_hash.is_empty();
    let valid = has_pin && md5_hex(pin).eq_ignore_ascii_case(&state.pin_hash);
    Json(json!({
        "ok": true,
        "valid": valid,
        "has_pin": has_pin,
    }))
    .into_response()
}

#[cfg(test)]
mod tests {
    use axum::{Router, body::to_bytes, http::header};

    use super::*;
    use crate::{
        mobile::{
            constants::{CLIENT_TYPE_IOS, CLIENT_VERSION_IOS},
            conv_ops::{CMD_HIDDEN_CONVERS_ADD_OR_PIN, SUBCMD_HIDDEN_CONVERS_ADD_OR_PIN},
        },
        rest::{
            mobile_test_harness::{
                FakeSocketReply, seed_mobile_account, session_with_fake_socket_and_http,
                spawn_fake_mobile_socket,
            },
            router, router_with_endpoints,
            send_tests::setup,
            tests::{login_ok, send},
        },
        test_support::{FakeZalo, Fixture},
        zalo::{crypto, http::ZaloEndpoints},
    };

    #[test]
    fn group_pin_packet_builder_encodes_expected_header_and_kdc_tags() {
        let bytes = build_pin_group_message_params(&GroupMessagePinInput {
            gid: 555,
            title: "Hello pin",
            msg_type: 1,
            global_msg_id: "10001",
            client_msg_id: "20002",
            sender_uid: "303",
            sender_name: "Alice",
            thumb: "",
            extra: "",
            own_uid: 100,
            emoji: "📌",
        })
        .unwrap();
        assert_eq!(bytes[0], CLIENT_TYPE_IOS);
        assert_eq!(&bytes[1..5], &CLIENT_VERSION_IOS.to_le_bytes());
        assert_eq!(&bytes[5..9], &0_i32.to_le_bytes());
        assert_eq!(&bytes[9..11], &0_i16.to_le_bytes());
        assert_eq!(&bytes[11..15], &555_i32.to_le_bytes());
        assert_eq!(bytes[15], 4);
        assert_eq!(bytes[16], 5);
    }

    #[tokio::test]
    async fn hidden_state_persists_from_svc_and_verifies_pin_without_leaking() {
        let (app, _root, _fake, _state, cookie) = setup().await;

        // Initial hidden state is unsynced (missing file -> 503)
        let (c, _, init) = send(&app, "GET", "/api/hidden", &cookie, "").await;
        assert_eq!(c, 503);
        assert_eq!(init["ok"], false);
        assert_eq!(init["synced"], false);
        assert_eq!(init["has_pin"], false);
        assert!(init["threads"].is_null());
        assert_eq!(init["error"], "chua_dong_bo_hoi_thoai_an");

        // Set PIN via svc update_hidden_convers_pin
        let (c, _, res) = send(
            &app,
            "POST",
            "/api/svc/update_hidden_convers_pin",
            &cookie,
            r#"{"pin":"1234","confirm":true}"#,
        )
        .await;
        assert_eq!(c, 200, "{res}");

        // Hide user & group thread via svc set_hidden_conversations
        assert_eq!(
            send(
                &app,
                "POST",
                "/api/svc/set_hidden_conversations",
                &cookie,
                r#"{"thread_id":"u1","type":"user","hidden":true}"#,
            )
            .await
            .0,
            200
        );
        assert_eq!(
            send(
                &app,
                "POST",
                "/api/svc/set_hidden_conversations",
                &cookie,
                r#"{"thread_id":"g99","type":"group","hidden":true}"#,
            )
            .await
            .0,
            200
        );

        let (c, _, after) = send(&app, "GET", "/api/hidden", &cookie, "").await;
        assert_eq!(c, 200);
        assert_eq!(after["synced"], true);
        assert_eq!(after["has_pin"], true);
        assert_eq!(after["pin_hash"], md5_hex("1234"));
        assert_eq!(
            after["threads"],
            json!([
                {"thread_id": "u1", "type": "user"},
                {"thread_id": "99", "type": "group"}
            ])
        );

        // Verify valid & invalid PINs
        let (c, _, ok_v) = send(&app, "POST", "/api/hidden/verify", &cookie, r#"{"pin":"1234"}"#).await;
        assert_eq!(c, 200);
        assert_eq!(ok_v, json!({"ok": true, "valid": true, "has_pin": true}));

        let (c, _, bad_v) = send(&app, "POST", "/api/hidden/verify", &cookie, r#"{"pin":"9999"}"#).await;
        assert_eq!(c, 200);
        assert_eq!(bad_v, json!({"ok": true, "valid": false, "has_pin": true}));

        let (c, _, mal) = send(&app, "POST", "/api/hidden/verify", &cookie, r#"{"pin":"12ab"}"#).await;
        assert_eq!(c, 400);
        assert!(!mal.to_string().contains("12ab"));

        // Reset PIN clears pin_hash & threads
        assert_eq!(
            send(
                &app,
                "POST",
                "/api/svc/reset_hidden_convers_pin",
                &cookie,
                r#"{"confirm":true}"#,
            )
            .await
            .0,
            200
        );
        let (c, _, cleared) = send(&app, "GET", "/api/hidden", &cookie, "").await;
        assert_eq!(c, 200);
        assert_eq!(cleared["synced"], true);
        assert_eq!(cleared["has_pin"], false);
        assert_eq!(cleared["pin_hash"], "");
        assert_eq!(cleared["threads"], json!([]));
    }

    #[tokio::test]
    async fn get_hidden_distinguishes_missing_corrupt_unreadable_from_synced_empty() {
        let (app, root, _fake, _state, cookie) = setup().await;
        let state_path = root.0.join(HIDDEN_STATE_FILE);

        // 1. Missing file -> 503 chua_dong_bo_hoi_thoai_an
        let (c, _, missing) = send(&app, "GET", "/api/hidden", &cookie, "").await;
        assert_eq!(c, 503);
        assert_eq!(missing["ok"], false);
        assert_eq!(missing["synced"], false);
        assert_eq!(missing["error"], "chua_dong_bo_hoi_thoai_an");
        assert!(missing["threads"].is_null());

        // 2. Corrupt JSON -> 503 khong_doc_duoc_trang_thai_an
        fs::write(&state_path, b"{broken").unwrap();
        let (c, _, corrupt) = send(&app, "GET", "/api/hidden", &cookie, "").await;
        assert_eq!(c, 503);
        assert_eq!(corrupt["ok"], false);
        assert_eq!(corrupt["synced"], false);
        assert_eq!(corrupt["error"], "khong_doc_duoc_trang_thai_an");
        assert!(corrupt["threads"].is_null());

        // 3. Malformed JSON missing `threads` -> 503 khong_doc_duoc_trang_thai_an
        fs::write(&state_path, b"{}").unwrap();
        let (c, _, malformed) = send(&app, "GET", "/api/hidden", &cookie, "").await;
        assert_eq!(c, 503);
        assert_eq!(malformed["ok"], false);
        assert_eq!(malformed["synced"], false);
        assert_eq!(malformed["error"], "khong_doc_duoc_trang_thai_an");
        assert!(malformed["threads"].is_null());

        // 4. Unreadable path (directory instead of file) -> 503 khong_doc_duoc_trang_thai_an
        fs::remove_file(&state_path).unwrap();
        fs::create_dir_all(&state_path).unwrap();
        let (c, _, unreadable) = send(&app, "GET", "/api/hidden", &cookie, "").await;
        assert_eq!(c, 503);
        assert_eq!(unreadable["ok"], false);
        assert_eq!(unreadable["synced"], false);
        assert_eq!(unreadable["error"], "khong_doc_duoc_trang_thai_an");
        assert!(unreadable["threads"].is_null());

        // 5. Remove directory, call get_hidden_conversations returning no thread list -> still 503 synced: false
        fs::remove_dir_all(&state_path).unwrap();
        let (c, _, svc_get) = send(
            &app,
            "POST",
            "/api/svc/get_hidden_conversations",
            &cookie,
            "{}",
        )
        .await;
        assert_eq!(c, 200, "{svc_get}");
        let (c, _, still_unsynced) = send(&app, "GET", "/api/hidden", &cookie, "").await;
        assert_eq!(c, 503);
        assert_eq!(still_unsynced["ok"], false);
        assert_eq!(still_unsynced["synced"], false);
        assert_eq!(still_unsynced["error"], "chua_dong_bo_hoi_thoai_an");
        assert!(still_unsynced["threads"].is_null());

        // 6. Explicitly reset hidden pin/list -> 200, ok: true, synced: true, threads: []
        let (c, _, svc_reset) = send(
            &app,
            "POST",
            "/api/svc/reset_hidden_convers_pin",
            &cookie,
            r#"{"confirm":true}"#,
        )
        .await;
        assert_eq!(c, 200, "{svc_reset}");
        let (c, _, synced_empty) = send(&app, "GET", "/api/hidden", &cookie, "").await;
        assert_eq!(c, 200);
        assert_eq!(synced_empty["ok"], true);
        assert_eq!(synced_empty["synced"], true);
        assert_eq!(synced_empty["threads"], json!([]));
    }

    #[tokio::test]
    async fn pc_and_web_pin_routes_send_correct_wire_requests() {
        const TEST_KEY: &str = "MDEyMzQ1Njc4OWFiY2RlZg==";

        #[derive(Clone)]
        struct WireCall {
            method: String,
            path: String,
            zpw_type: String,
            zpw_ver: String,
            body: Value,
        }

        async fn fake_pin_upstream(
            State(calls): State<Arc<Mutex<Vec<WireCall>>>>,
            request: Request,
        ) -> Response {
            let method = request.method().as_str().to_owned();
            let path = request.uri().path().to_owned();
            if path == "/api/login/getLoginInfo" {
                return Json(json!({"error_code": 0, "data": {"zpw_enk": TEST_KEY}}))
                    .into_response();
            }
            assert_eq!(request.headers()[header::COOKIE], "zpw_sek=fake-cookie");
            let url = reqwest::Url::parse(&format!("http://fake.invalid{}", request.uri())).unwrap();
            let q: BTreeMap<String, String> = url
                .query_pairs()
                .map(|(k, v)| (k.into_owned(), v.into_owned()))
                .collect();
            if path.ends_with("/conv/autodelete/getConvers") {
                return Json(json!({
                    "error_code": 0,
                    "data": crypto::session_encrypt(
                        TEST_KEY,
                        &json!({"error_code": 0, "data": {"convers": []}})
                    ).unwrap()
                }))
                .into_response();
            }
            let zpw_type = q.get("zpw_type").cloned().unwrap_or_default();
            let zpw_ver = q.get("zpw_ver").cloned().unwrap_or_default();
            let encoded = if method == "GET" || q.contains_key("params") {
                q["params"].clone()
            } else {
                let bytes = to_bytes(request.into_body(), 1024 * 1024).await.unwrap();
                let form = reqwest::Url::parse(&format!(
                    "http://fake.invalid/?{}",
                    String::from_utf8(bytes.to_vec()).unwrap()
                ))
                .unwrap();
                form.query_pairs()
                    .find(|(k, _)| k == "params")
                    .unwrap()
                    .1
                    .into_owned()
            };
            let body = crypto::postlogin(&json!({"data": encoded}), TEST_KEY).unwrap();
            calls.lock().unwrap().push(WireCall {
                method,
                path,
                zpw_type,
                zpw_ver,
                body,
            });
            Json(json!({
                "error_code": 0,
                "data": crypto::session_encrypt(
                    TEST_KEY,
                    &json!({
                        "error_code": 0,
                        "data": {
                            "items": [{"topicId": "901"}],
                            "boardVersion": 7,
                            "topicId": "901"
                        }
                    })
                ).unwrap()
            }))
            .into_response()
        }

        for (client_name, expected_type, expected_ver) in [("pc", "24", "697"), ("web", "30", "695")] {
            let calls: Arc<Mutex<Vec<WireCall>>> = Arc::new(Mutex::new(Vec::new()));
            let fake = FakeZalo::spawn(
                Router::new()
                    .fallback(fake_pin_upstream)
                    .with_state(Arc::clone(&calls)),
            )
            .await;

            let root = Fixture::new();
            write_private_atomic(
                &root.0.join("session.json"),
                &serde_json::to_vec(&json!({
                    "service_map": {
                        "friend_board": [format!("http://{}", fake.addr)]
                    },
                    "zpw_sek": "fake-cookie",
                    "uid": "fake-own",
                    "client": client_name,
                    "device_id": "fake-device",
                    "zpw_enk": TEST_KEY
                }))
                .unwrap(),
            )
            .unwrap();

            let app = router_with_endpoints(
                root.config(&[("ZALO_PC_WS", "0")]).unwrap(),
                ZaloEndpoints::loopback(fake.addr),
            );
            let cookie = login_ok(&app).await;

            // 1. POST /api/thread/g123/pin (type: "group") -> POST /api/board/topic/createv2
            let res = send(
                &app,
                "POST",
                "/api/thread/g123/pin",
                &cookie,
                r#"{"type":"group","title":"Pinned group msg","msg_id":"1001","cli_msg_id":"2001","msg_type":1,"sender_uid":"u555","sender_name":"Alice"}"#,
            )
            .await;
            assert_eq!(res.0, 200, "{client_name} group pin: {}", res.2);
            assert_eq!(res.2["ok"], true);
            assert_eq!(res.2["thread_type"], "group");
            assert_eq!(res.2["thread_id"], "123");
            {
                let recorded = calls.lock().unwrap();
                let call = recorded.last().unwrap();
                assert_eq!(call.method, "POST", "{client_name}");
                assert_eq!(call.path, "/api/board/topic/createv2", "{client_name}");
                assert_eq!(call.zpw_type, expected_type, "{client_name}");
                assert_eq!(call.zpw_ver, expected_ver, "{client_name}");
                assert_eq!(call.body["grid"], "123");
                assert_eq!(call.body["type"], 2);
                assert_eq!(call.body["pinAct"], 1);
                let inner: Value =
                    serde_json::from_str(call.body["params"].as_str().unwrap()).unwrap();
                assert_eq!(inner["title"], "Pinned group msg");
                assert_eq!(inner["global_msg_id"], "1001");
                assert_eq!(inner["client_msg_id"], "2001");
                assert_eq!(inner["msg_type"], 1);
            }

            // 2. GET /api/thread/g123/pins?type=group -> GET /api/board/pin/list
            let res = send(&app, "GET", "/api/thread/g123/pins?type=group", &cookie, "").await;
            assert_eq!(res.0, 200, "{client_name} group pins: {}", res.2);
            assert_eq!(res.2["ok"], true);
            assert_eq!(res.2["thread_type"], "group");
            assert_eq!(res.2["thread_id"], "123");
            assert_eq!(res.2["boardVersion"], 7);
            assert_eq!(res.2["items"], json!([{"topicId": "901"}]));
            {
                let recorded = calls.lock().unwrap();
                let call = recorded.last().unwrap();
                assert_eq!(call.method, "GET", "{client_name}");
                assert_eq!(call.path, "/api/board/pin/list", "{client_name}");
                assert_eq!(call.zpw_type, expected_type, "{client_name}");
                assert_eq!(call.zpw_ver, expected_ver, "{client_name}");
                assert_eq!(call.body["groupId"], "123");
            }

            // 3. POST /api/thread/g123/unpin (type: "group") -> GET /api/board/unpinv2
            let res = send(
                &app,
                "POST",
                "/api/thread/g123/unpin",
                &cookie,
                r#"{"type":"group","topic_id":"901","board_version":7}"#,
            )
            .await;
            assert_eq!(res.0, 200, "{client_name} group unpin: {}", res.2);
            assert_eq!(res.2["ok"], true);
            {
                let recorded = calls.lock().unwrap();
                let call = recorded.last().unwrap();
                assert_eq!(call.method, "GET", "{client_name}");
                assert_eq!(call.path, "/api/board/unpinv2", "{client_name}");
                assert_eq!(call.zpw_type, expected_type, "{client_name}");
                assert_eq!(call.zpw_ver, expected_ver, "{client_name}");
                assert_eq!(call.body["grid"], "123");
                assert_eq!(call.body["topic"], json!({"topicId": "901", "topicType": 2}));
            }

            // 4. POST /api/thread/u200/pin (type: "user") -> GET /api/friendboard/create
            let res = send(
                &app,
                "POST",
                "/api/thread/u200/pin",
                &cookie,
                r#"{"type":"user","title":"Pinned friend msg","msg_id":"3001","cli_msg_id":"4001","msg_type":1,"board_version":2}"#,
            )
            .await;
            assert_eq!(res.0, 200, "{client_name} user pin: {}", res.2);
            assert_eq!(res.2["ok"], true);
            assert_eq!(res.2["thread_type"], "user");
            assert_eq!(res.2["thread_id"], "u200");
            {
                let recorded = calls.lock().unwrap();
                let call = recorded.last().unwrap();
                assert_eq!(call.method, "GET", "{client_name}");
                assert_eq!(call.path, "/api/friendboard/create", "{client_name}");
                assert_eq!(call.zpw_type, expected_type, "{client_name}");
                assert_eq!(call.zpw_ver, expected_ver, "{client_name}");
                assert_eq!(call.body["conversationId"], "u200");
                assert!(call.body["topic"].is_object());
                let inner: Value = serde_json::from_str(
                    call.body["topic"]["params"].as_str().unwrap(),
                )
                .unwrap();
                assert_eq!(inner["title"], "Pinned friend msg");
                assert_eq!(inner["global_msg_id"], "3001");
                assert_eq!(inner["client_msg_id"], "4001");
                assert_eq!(inner["msg_type"], 1);
            }

            // 5. GET /api/thread/u200/pins?type=user -> GET /api/friendboard/list
            let res = send(&app, "GET", "/api/thread/u200/pins?type=user", &cookie, "").await;
            assert_eq!(res.0, 200, "{client_name} user pins: {}", res.2);
            assert_eq!(res.2["ok"], true);
            assert_eq!(res.2["thread_type"], "user");
            assert_eq!(res.2["thread_id"], "u200");
            {
                let recorded = calls.lock().unwrap();
                let call = recorded.last().unwrap();
                assert_eq!(call.method, "GET", "{client_name}");
                assert_eq!(call.path, "/api/friendboard/list", "{client_name}");
                assert_eq!(call.zpw_type, expected_type, "{client_name}");
                assert_eq!(call.zpw_ver, expected_ver, "{client_name}");
                assert_eq!(call.body["conversationId"], "u200");
            }

            // 6. POST /api/thread/u200/unpin (type: "user") -> GET /api/friendboard/multi_unpin
            let res = send(
                &app,
                "POST",
                "/api/thread/u200/unpin",
                &cookie,
                r#"{"type":"user","topic_id":"901","board_version":3}"#,
            )
            .await;
            assert_eq!(res.0, 200, "{client_name} user unpin: {}", res.2);
            assert_eq!(res.2["ok"], true);
            {
                let recorded = calls.lock().unwrap();
                let call = recorded.last().unwrap();
                assert_eq!(call.method, "GET", "{client_name}");
                assert_eq!(call.path, "/api/friendboard/multi_unpin", "{client_name}");
                assert_eq!(call.zpw_type, expected_type, "{client_name}");
                assert_eq!(call.zpw_ver, expected_ver, "{client_name}");
                assert_eq!(call.body["conversationId"], "u200");
                assert_eq!(
                    call.body["topics"],
                    json!([{"topicId": "901", "topicType": 2}])
                );
            }

            // 7a. POST /api/svc/pin_friend_message with structured fields (no params wrapper)
            let res = send(
                &app,
                "POST",
                "/api/svc/pin_friend_message",
                &cookie,
                r#"{"conversationId":"u200","version":4,"topic":{"type":2,"params":"{\"title\":\"Svc pin\"}"}}"#,
            )
            .await;
            assert_eq!(res.0, 200, "{client_name} svc pin_friend_message: {}", res.2);
            assert_eq!(res.2["ok"], true);
            assert_eq!(res.2["source"], "zca");
            assert_eq!(res.2["unverified"], true);
            {
                let recorded = calls.lock().unwrap();
                let call = recorded.last().unwrap();
                assert_eq!(call.method, "GET", "{client_name}");
                assert_eq!(call.path, "/api/friendboard/create", "{client_name}");
                assert_eq!(call.zpw_type, expected_type, "{client_name}");
                assert_eq!(call.zpw_ver, expected_ver, "{client_name}");
                assert_eq!(
                    call.body,
                    json!({
                        "conversationId": "u200",
                        "topic": {"type": 2, "params": "{\"title\":\"Svc pin\"}"},
                        "version": 4,
                        "lang": "vi"
                    })
                );
            }

            // 7b. POST /api/svc/unpin_friend_messages with structured fields (no params wrapper)
            let res = send(
                &app,
                "POST",
                "/api/svc/unpin_friend_messages",
                &cookie,
                r#"{"conversationId":"u200","version":5,"topics":[{"topicId":"901","topicType":2}]}"#,
            )
            .await;
            assert_eq!(res.0, 200, "{client_name} svc unpin_friend_messages: {}", res.2);
            assert_eq!(res.2["ok"], true);
            assert_eq!(res.2["source"], "zca");
            assert_eq!(res.2["unverified"], true);
            {
                let recorded = calls.lock().unwrap();
                let call = recorded.last().unwrap();
                assert_eq!(call.method, "GET", "{client_name}");
                assert_eq!(call.path, "/api/friendboard/multi_unpin", "{client_name}");
                assert_eq!(call.zpw_type, expected_type, "{client_name}");
                assert_eq!(call.zpw_ver, expected_ver, "{client_name}");
                assert_eq!(
                    call.body,
                    json!({
                        "conversationId": "u200",
                        "topics": [{"topicId": "901", "topicType": 2}],
                        "version": 5,
                        "lang": "vi"
                    })
                );
            }

            // 8. POST /api/thread/group_123/pin with topic object & string msg_type ("chat.photo" -> 32)
            let res = send(
                &app,
                "POST",
                "/api/thread/group_123/pin",
                &cookie,
                r#"{"type":"group","topic":{"title":"Topic group","global_msg_id":"1101","client_msg_id":"2101","msg_type":"chat.photo","sender_uid":"u555","sender_name":"Alice","thumb":"https://img","extra":"{\"k\":1}"}}"#,
            )
            .await;
            assert_eq!(res.0, 200, "{client_name} group topic pin: {}", res.2);
            assert_eq!(res.2["thread_id"], "123");
            {
                let recorded = calls.lock().unwrap();
                let call = recorded.last().unwrap();
                assert_eq!(call.path, "/api/board/topic/createv2", "{client_name}");
                assert_eq!(call.body["grid"], "123");
                let inner: Value =
                    serde_json::from_str(call.body["params"].as_str().unwrap()).unwrap();
                assert_eq!(inner["title"], "Topic group");
                assert_eq!(inner["global_msg_id"], "1101");
                assert_eq!(inner["client_msg_id"], "2101");
                assert_eq!(inner["msg_type"], 32);
                assert_eq!(inner["senderUid"], "u555");
                assert_eq!(inner["senderName"], "Alice");
                assert_eq!(inner["thumb"], "https://img");
                assert_eq!(inner["extra"], "{\"k\":1}");
            }

            // 9. POST /api/thread/u200/pin with flat topic object & string msg_type ("webchat" -> 1)
            let res = send(
                &app,
                "POST",
                "/api/thread/u200/pin",
                &cookie,
                r#"{"type":"user","board_version":9,"topic":{"title":"Topic user","global_msg_id":"1102","client_msg_id":"2102","msg_type":"webchat"}}"#,
            )
            .await;
            assert_eq!(res.0, 200, "{client_name} user topic pin: {}", res.2);
            {
                let recorded = calls.lock().unwrap();
                let call = recorded.last().unwrap();
                assert_eq!(call.path, "/api/friendboard/create", "{client_name}");
                assert_eq!(call.body["conversationId"], "u200");
                assert_eq!(call.body["version"], 9);
                let inner: Value = serde_json::from_str(
                    call.body["topic"]["params"].as_str().unwrap(),
                )
                .unwrap();
                assert_eq!(inner["title"], "Topic user");
                assert_eq!(inner["global_msg_id"], "1102");
                assert_eq!(inner["client_msg_id"], "2102");
                assert_eq!(inner["msg_type"], 1);
            }

            // 10. POST /api/thread/u200/pin with omitted msg_type & non-empty title defaults msg_type to 1
            let res = send(
                &app,
                "POST",
                "/api/thread/u200/pin",
                &cookie,
                r#"{"type":"user","title":"Defaulted msg type","msg_id":"1103"}"#,
            )
            .await;
            assert_eq!(res.0, 200, "{client_name} user default msg_type: {}", res.2);
            {
                let recorded = calls.lock().unwrap();
                let call = recorded.last().unwrap();
                let inner: Value = serde_json::from_str(
                    call.body["topic"]["params"].as_str().unwrap(),
                )
                .unwrap();
                assert_eq!(inner["title"], "Defaulted msg type");
                assert_eq!(inner["global_msg_id"], "1103");
                assert_eq!(inner["client_msg_id"], "0");
                assert_eq!(inner["msg_type"], 1);
            }
        }
    }

    #[tokio::test]
    async fn mobile_pin_and_hidden_routes_end_to_end() {
        let replies = vec![
            // 1. POST /api/thread/42/pin (group) -> 1752/2
            FakeSocketReply::Json(json!({"error_code": 0, "data": {"topicId": 701}})),
            // 2. POST /api/thread/42/pin (user) -> 1705/0
            FakeSocketReply::Json(json!({"error_code": 0, "data": {"boardVersion": 3}})),
            // 3. GET /api/thread/42/pins?type=group -> 1703/0
            FakeSocketReply::Json(json!({"error_code": 0, "data": {"boardVersion": 4, "items": [{"topicId": 701}]}})),
            // 4. GET /api/thread/42/pins?type=user -> 1708/0
            FakeSocketReply::Json(json!({"error_code": 0, "data": {"boardVersion": 5, "items": [{"topicId": 702}]}})),
            // 5. POST /api/thread/42/unpin (group) -> 241/3
            FakeSocketReply::Json(json!({"error_code": 0, "data": {"ok": true}})),
            // 6. POST /api/thread/42/unpin (user) -> 1706/0
            FakeSocketReply::Json(json!({"error_code": 0, "data": {"boardVersion": 6}})),
            // 7. POST /api/svc/update_hidden_convers_pin -> 626/2
            FakeSocketReply::Json(json!({"error_code": 0, "data": {"ok": true}})),
            // 8. POST /api/svc/set_hidden_conversations -> 626/2
            FakeSocketReply::Json(json!({"error_code": 0, "data": {"ok": true}})),
        ];

        let (port, fake_sock) = spawn_fake_mobile_socket(100, replies).await;
        let session = session_with_fake_socket_and_http(100, port, None, &[]);
        let root = Fixture::new();
        seed_mobile_account(&root, session);

        let app = router(root.config(&[("ZALO_PC_WS", "0")]).unwrap());
        let cookie = login_ok(&app).await;

        // 1. POST /api/thread/42/pin (type: "group") -> CMD 1752/2
        let (c, _, res) = send(
            &app,
            "POST",
            "/api/thread/42/pin",
            &cookie,
            r#"{"type":"group","msg_id":"1001","cli_msg_id":"2001","title":"Mobile group pin","msg_type":1}"#,
        )
        .await;
        assert_eq!(c, 200, "{res}");
        assert_eq!(res["ok"], true);
        assert_eq!(res["thread_type"], "group");
        assert_eq!(res["thread_id"], "42");

        // 2. POST /api/thread/42/pin (type: "user") -> CMD 1705/0
        let (c, _, res) = send(
            &app,
            "POST",
            "/api/thread/42/pin",
            &cookie,
            r#"{"type":"user","msg_id":"1002","cli_msg_id":"2002","title":"Mobile user pin","msg_type":1,"board_version":2}"#,
        )
        .await;
        assert_eq!(c, 200, "{res}");
        assert_eq!(res["ok"], true);
        assert_eq!(res["thread_type"], "user");
        assert_eq!(res["thread_id"], "42");

        // 3. GET /api/thread/42/pins?type=group -> CMD 1703/0
        let (c, _, res) = send(&app, "GET", "/api/thread/42/pins?type=group", &cookie, "").await;
        assert_eq!(c, 200, "{res}");
        assert_eq!(res["ok"], true);
        assert_eq!(res["thread_type"], "group");
        assert_eq!(res["thread_id"], "42");
        assert_eq!(res["boardVersion"], 4);
        assert_eq!(res["items"], json!([{"topicId": 701}]));

        // 4. GET /api/thread/42/pins?type=user -> CMD 1708/0
        let (c, _, res) = send(&app, "GET", "/api/thread/42/pins?type=user", &cookie, "").await;
        assert_eq!(c, 200, "{res}");
        assert_eq!(res["ok"], true);
        assert_eq!(res["thread_type"], "user");
        assert_eq!(res["thread_id"], "42");
        assert_eq!(res["boardVersion"], 5);
        assert_eq!(res["items"], json!([{"topicId": 702}]));

        // 5. POST /api/thread/42/unpin (type: "group") -> CMD 241/3
        let (c, _, res) = send(
            &app,
            "POST",
            "/api/thread/42/unpin",
            &cookie,
            r#"{"type":"group","topic_id":"701"}"#,
        )
        .await;
        assert_eq!(c, 200, "{res}");
        assert_eq!(res["ok"], true);

        // 6. POST /api/thread/42/unpin (type: "user") -> CMD 1706/0
        let (c, _, res) = send(
            &app,
            "POST",
            "/api/thread/42/unpin",
            &cookie,
            r#"{"type":"user","topic_id":"702","board_version":3}"#,
        )
        .await;
        assert_eq!(c, 200, "{res}");
        assert_eq!(res["ok"], true);

        // 7. POST /api/svc/update_hidden_convers_pin (pin: "1234", confirm: true) -> CMD 626/2
        let (c, _, res) = send(
            &app,
            "POST",
            "/api/svc/update_hidden_convers_pin",
            &cookie,
            r#"{"pin":"1234","confirm":true}"#,
        )
        .await;
        assert_eq!(c, 200, "{res}");
        assert_eq!(res["ok"], true);

        // 8. POST /api/svc/set_hidden_conversations (thread_id: "42", type: "user", hidden: true) -> CMD 626/2
        let (c, _, res) = send(
            &app,
            "POST",
            "/api/svc/set_hidden_conversations",
            &cookie,
            r#"{"thread_id":"42","type":"user","hidden":true}"#,
        )
        .await;
        assert_eq!(c, 200, "{res}");
        assert_eq!(res["ok"], true);

        {
            let recorded = fake_sock.recorded.lock().unwrap();
            assert_eq!(recorded.len(), 8);
            assert_eq!(
                (recorded[0].cmd, recorded[0].sub_cmd),
                (CMD_GROUP_TOPIC_CREATE, SUBCMD_GROUP_TOPIC_CREATE)
            );
            assert_eq!(
                (recorded[1].cmd, recorded[1].sub_cmd),
                (CMD_FRIEND_BOARD_PIN, SUBCMD_FRIEND_BOARD_PIN)
            );
            assert_eq!(
                (recorded[2].cmd, recorded[2].sub_cmd),
                (CMD_PIN_TOPICS_LIST, SUBCMD_PIN_TOPICS_LIST)
            );
            assert_eq!(
                (recorded[3].cmd, recorded[3].sub_cmd),
                (CMD_FRIEND_BOARD_LIST, SUBCMD_FRIEND_BOARD_LIST)
            );
            assert_eq!(
                (recorded[4].cmd, recorded[4].sub_cmd),
                (CMD_BOARD_TOPIC_UNPIN, SUBCMD_BOARD_TOPIC_UNPIN)
            );
            assert_eq!(
                (recorded[5].cmd, recorded[5].sub_cmd),
                (CMD_FRIEND_BOARD_UNPIN, SUBCMD_FRIEND_BOARD_UNPIN)
            );
            assert_eq!(
                (recorded[6].cmd, recorded[6].sub_cmd),
                (CMD_HIDDEN_CONVERS_ADD_OR_PIN, SUBCMD_HIDDEN_CONVERS_ADD_OR_PIN)
            );
            assert!(
                recorded[6]
                    .body
                    .windows(32)
                    .any(|w| w == b"81dc9bdb52d04dc20036dbd8313ed055"),
                "expected MD5 of 1234 in 626/2 payload"
            );
            assert_eq!(
                (recorded[7].cmd, recorded[7].sub_cmd),
                (CMD_HIDDEN_CONVERS_ADD_OR_PIN, SUBCMD_HIDDEN_CONVERS_ADD_OR_PIN)
            );
            assert_eq!(&recorded[7].body[6..10], &42_i32.to_le_bytes());
            assert_eq!(recorded[7].body[10], 1);
        }

        // 9. GET /api/hidden & POST /api/hidden/verify
        let (c, _, hidden) = send(&app, "GET", "/api/hidden", &cookie, "").await;
        assert_eq!(c, 200, "{hidden}");
        assert_eq!(hidden["has_pin"], true);
        assert_eq!(hidden["pin_hash"], "81dc9bdb52d04dc20036dbd8313ed055");
        assert_eq!(hidden["threads"], json!([{"thread_id": "42", "type": "user"}]));

        let (c, _, ok_v) = send(&app, "POST", "/api/hidden/verify", &cookie, r#"{"pin":"1234"}"#).await;
        assert_eq!(c, 200, "{ok_v}");
        assert_eq!(ok_v, json!({"ok": true, "valid": true, "has_pin": true}));

        let (c, _, bad_v) = send(&app, "POST", "/api/hidden/verify", &cookie, r#"{"pin":"9999"}"#).await;
        assert_eq!(c, 200, "{bad_v}");
        assert_eq!(bad_v, json!({"ok": true, "valid": false, "has_pin": true}));

        fake_sock.peer.abort();
    }

    #[tokio::test]
    async fn mobile_pin_topic_msg_type_and_id_normalization() {
        use crate::mobile::id_map::IdMapStore;

        let replies = vec![
            FakeSocketReply::Json(json!({"error_code": 0, "data": {"topicId": 801}})),
            FakeSocketReply::Json(json!({"error_code": 0, "data": {"boardVersion": 5}})),
            FakeSocketReply::Json(json!({"error_code": 0, "data": {"topicId": 802}})),
        ];

        let (port, fake_sock) = spawn_fake_mobile_socket(100, replies).await;
        let session = session_with_fake_socket_and_http(100, port, None, &[]);
        let root = Fixture::new();
        seed_mobile_account(&root, session);

        let id_map = IdMapStore::open(&root.0);
        id_map
            .upsert_manual(
                IdKind::User,
                "7156436988918976359",
                "3000000000",
                None,
                1_700_000_000.0,
            )
            .unwrap();
        id_map
            .upsert_manual(
                IdKind::User,
                "7156436988918976360",
                "203",
                None,
                1_700_000_000.0,
            )
            .unwrap();

        let app = router(root.config(&[("ZALO_PC_WS", "0")]).unwrap());
        let cookie = login_ok(&app).await;

        // 1. Mobile group pin with topic object, string msg_type "chat.photo" -> 32, sender_uid "0" -> "100"
        let (c, _, res) = send(
            &app,
            "POST",
            "/api/thread/group_555/pin",
            &cookie,
            r#"{"type":"group","topic":{"title":"Mobile topic group","global_msg_id":"9001","client_msg_id":"8001","msg_type":"chat.photo","sender_uid":"0","sender_name":"Alice","thumb":"t1","extra":"e1"}}"#,
        )
        .await;
        assert_eq!(c, 200, "{res}");
        assert_eq!(res["thread_id"], "555");

        // 2. Mobile 1-1 pin with _0 user thread_id -> u32 > i32::MAX, omitted msg_type with title -> 1, unmapped PC sender_uid -> "100"
        let (c, _, res) = send(
            &app,
            "POST",
            "/api/thread/7156436988918976359_0/pin",
            &cookie,
            r#"{"type":"user","board_version":5,"topic":{"title":"Mobile topic user","global_msg_id":"9002","client_msg_id":"8002","sender_uid":"7999999999999999999_0"}}"#,
        )
        .await;
        assert_eq!(c, 200, "{res}");
        assert_eq!(res["thread_id"], "7156436988918976359");

        // 3. Mobile group pin with _0 mapped sender_uid -> "203" & msg_type "webchat" -> 1
        let (c, _, res) = send(
            &app,
            "POST",
            "/api/thread/42/pin",
            &cookie,
            r#"{"type":"group","msg_id":"9003","title":"Mapped sender","sender_uid":"7156436988918976360_0","msg_type":"webchat"}"#,
        )
        .await;
        assert_eq!(c, 200, "{res}");

        {
            let recorded = fake_sock.recorded.lock().unwrap();
            assert_eq!(recorded.len(), 3);
            assert_eq!(
                recorded[0].body.as_slice(),
                build_pin_group_message_params(&GroupMessagePinInput {
                    gid: 555,
                    title: "Mobile topic group",
                    msg_type: 32,
                    global_msg_id: "9001",
                    client_msg_id: "8001",
                    sender_uid: "100",
                    sender_name: "Alice",
                    thumb: "t1",
                    extra: "e1",
                    own_uid: 100,
                    emoji: "📌",
                })
                .unwrap()
                .as_slice()
            );
            assert_eq!(
                recorded[1].body.as_slice(),
                build_pin_friend_message_params(&FriendPinTopicInput {
                    friend_id: 3_000_000_000_u32 as i32,
                    board_version: 5,
                    title: "Mobile topic user",
                    msg_type: 1,
                    global_msg_id: "9002",
                    client_msg_id: "8002",
                    sender_uid: "100",
                    sender_name: "",
                    thumb: "",
                    extra: "",
                    topic_type: TOPIC_TYPE_MESSAGE,
                })
                .unwrap()
                .as_slice()
            );
            assert_eq!(
                recorded[2].body.as_slice(),
                build_pin_group_message_params(&GroupMessagePinInput {
                    gid: 42,
                    title: "Mapped sender",
                    msg_type: 1,
                    global_msg_id: "9003",
                    client_msg_id: "0",
                    sender_uid: "203",
                    sender_name: "",
                    thumb: "",
                    extra: "",
                    own_uid: 100,
                    emoji: "📌",
                })
                .unwrap()
                .as_slice()
            );
        }

        fake_sock.peer.abort();
    }

    #[tokio::test]
    async fn parse_hidden_threads_handles_bare_g_and_group_prefix() {
        let root = Fixture::new();
        let config = Arc::new(root.config(&[("ZALO_PC_WS", "0")]).unwrap());
        let endpoints = ZaloEndpoints::default();
        let zalo = Arc::new(super::super::AccountRuntime::load_with_mobile_uid(
            &config,
            &config.data_dir,
            None,
            None,
            endpoints.clone(),
            None,
            Arc::new(tokio::sync::Semaphore::new(1)),
            Arc::new(crate::events::EventHub::default()),
        ));
        let accounts = Arc::new(Mutex::new(super::super::account_registry::AccountRegistry {
            metadata: crate::accounts::Accounts::open(&config.data_dir, None),
            root: zalo.clone(),
            additional: Default::default(),
            pending_mobile: Default::default(),
        }));
        let app = super::super::App {
            devices: zalo.devices.clone(),
            auth: Arc::new(Mutex::new(crate::auth::Auth::load(&config))),
            zalo,
            accounts,
            qr: Arc::new(super::super::account_qr::AccountQr::new(endpoints)),
            privacy: Arc::new(Mutex::new(super::super::privacy::Gate::default())),
            proxy: Arc::new(crate::proxy::ProxyStore::new(&config.data_dir)),
            config,
            ingress_prefix: None,
        };

        let parsed = parse_hidden_threads(
            &app,
            &json!({
                "threads": [
                    "g",
                    "group_",
                    "group_123",
                    "g456",
                    {"thread_id": "g"},
                    {"thread_id": "group_789"}
                ]
            }),
        )
        .unwrap();

        assert_eq!(
            parsed,
            vec![
                HiddenThread {
                    thread_id: "g".to_owned(),
                    kind: "user".to_owned(),
                },
                HiddenThread {
                    thread_id: "group_".to_owned(),
                    kind: "user".to_owned(),
                },
                HiddenThread {
                    thread_id: "123".to_owned(),
                    kind: "group".to_owned(),
                },
                HiddenThread {
                    thread_id: "456".to_owned(),
                    kind: "group".to_owned(),
                },
                HiddenThread {
                    thread_id: "789".to_owned(),
                    kind: "group".to_owned(),
                },
            ]
        );
    }

    #[tokio::test]
    async fn pc_and_web_reorder_pins_and_svc_zca_routes() {
        const TEST_KEY: &str = "MDEyMzQ1Njc4OWFiY2RlZg==";

        #[derive(Clone)]
        struct WireCall {
            method: String,
            path: String,
            body: Value,
        }

        async fn fake_reorder_upstream(
            State(calls): State<Arc<Mutex<Vec<WireCall>>>>,
            request: Request,
        ) -> Response {
            let method = request.method().as_str().to_owned();
            let path = request.uri().path().to_owned();
            if path == "/api/login/getLoginInfo" {
                return Json(json!({"error_code": 0, "data": {"zpw_enk": TEST_KEY}}))
                    .into_response();
            }
            let url = reqwest::Url::parse(&format!("http://fake.invalid{}", request.uri())).unwrap();
            let q: BTreeMap<String, String> = url
                .query_pairs()
                .map(|(k, v)| (k.into_owned(), v.into_owned()))
                .collect();
            if path.ends_with("/conv/autodelete/getConvers") {
                return Json(json!({
                    "error_code": 0,
                    "data": crypto::session_encrypt(
                        TEST_KEY,
                        &json!({"error_code": 0, "data": {"convers": []}})
                    ).unwrap()
                }))
                .into_response();
            }
            let encoded = if method == "GET" || q.contains_key("params") {
                q["params"].clone()
            } else {
                let bytes = to_bytes(request.into_body(), 1024 * 1024).await.unwrap();
                let form = reqwest::Url::parse(&format!(
                    "http://fake.invalid/?{}",
                    String::from_utf8(bytes.to_vec()).unwrap()
                ))
                .unwrap();
                form.query_pairs()
                    .find(|(k, _)| k == "params")
                    .unwrap()
                    .1
                    .into_owned()
            };
            let body = crypto::postlogin(&json!({"data": encoded}), TEST_KEY).unwrap();
            calls.lock().unwrap().push(WireCall { method, path, body });
            Json(json!({
                "error_code": 0,
                "data": crypto::session_encrypt(
                    TEST_KEY,
                    &json!({"error_code": 0, "data": {"boardVersion": 10}})
                ).unwrap()
            }))
            .into_response()
        }

        for client_name in ["pc", "web"] {
            let calls: Arc<Mutex<Vec<WireCall>>> = Arc::new(Mutex::new(Vec::new()));
            let fake = FakeZalo::spawn(
                Router::new()
                    .fallback(fake_reorder_upstream)
                    .with_state(Arc::clone(&calls)),
            )
            .await;

            let root = Fixture::new();
            write_private_atomic(
                &root.0.join("session.json"),
                &serde_json::to_vec(&json!({
                    "service_map": {
                        "friend_board": [format!("http://{}", fake.addr)]
                    },
                    "zpw_sek": "fake-cookie",
                    "uid": "fake-own",
                    "client": client_name,
                    "device_id": "fake-device",
                    "zpw_enk": TEST_KEY
                }))
                .unwrap(),
            )
            .unwrap();

            let app = router_with_endpoints(
                root.config(&[("ZALO_PC_WS", "0")]).unwrap(),
                ZaloEndpoints::loopback(fake.addr),
            );
            let cookie = login_ok(&app).await;

            // 1. POST /api/thread/g123/pins/reorder (group) -> POST /api/board/pin/update
            let res = send(
                &app,
                "POST",
                "/api/thread/g123/pins/reorder",
                &cookie,
                r#"{"type":"group","board_version":7,"topics":[{"topic_id":"901","topic_type":3},{"id":"902"}]}"#,
            )
            .await;
            assert_eq!(res.0, 200, "{client_name} group reorder: {}", res.2);
            assert_eq!(res.2["ok"], true);
            assert_eq!(res.2["thread_type"], "group");
            assert_eq!(res.2["thread_id"], "123");
            {
                let recorded = calls.lock().unwrap();
                let call = recorded.last().unwrap();
                assert_eq!(call.method, "POST");
                assert_eq!(call.path, "/api/board/pin/update");
                assert_eq!(
                    call.body,
                    json!({
                        "groupId": "123",
                        "topics": [
                            {"topicId": "901", "topicType": 3},
                            {"topicId": "902", "topicType": 2}
                        ],
                        "boardVersion": 7
                    })
                );
            }

            // 2. POST /api/thread/u200/pins/reorder (user) -> GET /api/friendboard/reorder
            let res = send(
                &app,
                "POST",
                "/api/thread/u200/pins/reorder",
                &cookie,
                r#"{"type":"user","version":5,"topics":["902",{"topicId":"901"}]}"#,
            )
            .await;
            assert_eq!(res.0, 200, "{client_name} user reorder: {}", res.2);
            assert_eq!(res.2["ok"], true);
            assert_eq!(res.2["thread_type"], "user");
            assert_eq!(res.2["thread_id"], "u200");
            {
                let recorded = calls.lock().unwrap();
                let call = recorded.last().unwrap();
                assert_eq!(call.method, "GET");
                assert_eq!(call.path, "/api/friendboard/reorder");
                assert_eq!(
                    call.body,
                    json!({
                        "conversationId": "u200",
                        "topics": [
                            {"topicId": "902", "topicType": 2},
                            {"topicId": "901", "topicType": 2}
                        ],
                        "version": 5,
                        "lang": "vi"
                    })
                );
            }

            // 3. POST /api/svc/reorder_pin_topics with structured fields
            let res = send(
                &app,
                "POST",
                "/api/svc/reorder_pin_topics",
                &cookie,
                r#"{"groupId":"g123","boardVersion":8,"topics":[{"topicId":"901","topicType":2}]}"#,
            )
            .await;
            assert_eq!(res.0, 200, "{client_name} svc reorder_pin_topics: {}", res.2);
            assert_eq!(res.2["ok"], true);
            assert_eq!(res.2["source"], "zca");
            assert_eq!(res.2["unverified"], true);
            {
                let recorded = calls.lock().unwrap();
                let call = recorded.last().unwrap();
                assert_eq!(call.method, "POST");
                assert_eq!(call.path, "/api/board/pin/update");
                assert_eq!(
                    call.body,
                    json!({
                        "groupId": "123",
                        "topics": [{"topicId": "901", "topicType": 2}],
                        "boardVersion": 8
                    })
                );
            }

            // 4. POST /api/svc/reorder_friend_board with structured fields
            let res = send(
                &app,
                "POST",
                "/api/svc/reorder_friend_board",
                &cookie,
                r#"{"conversationId":"u200","version":9,"topics":[{"topicId":"901","topicType":2}]}"#,
            )
            .await;
            assert_eq!(res.0, 200, "{client_name} svc reorder_friend_board: {}", res.2);
            assert_eq!(res.2["ok"], true);
            assert_eq!(res.2["source"], "zca");
            assert_eq!(res.2["unverified"], true);
            {
                let recorded = calls.lock().unwrap();
                let call = recorded.last().unwrap();
                assert_eq!(call.method, "GET");
                assert_eq!(call.path, "/api/friendboard/reorder");
                assert_eq!(
                    call.body,
                    json!({
                        "conversationId": "u200",
                        "topics": [{"topicId": "901", "topicType": 2}],
                        "version": 9,
                        "lang": "vi"
                    })
                );
            }
        }
    }

    #[tokio::test]
    async fn mobile_reorder_pins_and_hidden_pin_preserved_when_get_all_omits_pin() {
        use crate::rest::mobile_test_harness::spawn_fake_mobile_http;

        let replies = vec![
            // 1. POST /api/thread/555/pins/reorder (group) -> 1704/0
            FakeSocketReply::Json(json!({"error_code": 0, "data": {"boardVersion": 8}})),
            // 2. POST /api/thread/201/pins/reorder (user) -> 1707/0
            FakeSocketReply::Json(json!({"error_code": 0, "data": {"boardVersion": 9}})),
            // 3. POST /api/svc/update_hidden_convers_pin -> 626/2
            FakeSocketReply::Json(json!({"error_code": 0, "data": {"ok": true}})),
        ];

        let (port, fake_sock) = spawn_fake_mobile_socket(100, replies).await;
        let zcid = session_with_fake_socket_and_http(100, port, None, &[]).zcid;
        let (fake_http, _http_calls) = spawn_fake_mobile_http(&zcid, |path, _query, _body| {
            if path == "/api/setting/hidden/getAll" {
                (
                    StatusCode::OK,
                    json!({
                        "error_code": 0,
                        "data": {
                            "hiddens": [
                                {"sourceId": 201, "type": 1},
                                {"sourceId": "901", "type": 2}
                            ]
                        }
                    }),
                )
            } else {
                (StatusCode::NOT_FOUND, json!({"error_code": -1}))
            }
        })
        .await;
        let http_base = format!("http://{}", fake_http.addr);
        let session =
            session_with_fake_socket_and_http(100, port, Some(&http_base), &["system_setting_s"]);

        let root = Fixture::new();
        seed_mobile_account(&root, session);

        let app = router(root.config(&[("ZALO_PC_WS", "0")]).unwrap());
        let cookie = login_ok(&app).await;

        // 1. Group reorder -> 1704/0
        let (c, _, res) = send(
            &app,
            "POST",
            "/api/thread/555/pins/reorder",
            &cookie,
            r#"{"type":"group","board_version":4,"topics":[{"topic_id":"701","topic_type":3},{"id":"702"}]}"#,
        )
        .await;
        assert_eq!(c, 200, "{res}");
        assert_eq!(res["ok"], true);
        assert_eq!(res["thread_type"], "group");
        assert_eq!(res["thread_id"], "555");

        // 2. User reorder -> 1707/0
        let (c, _, res) = send(
            &app,
            "POST",
            "/api/thread/201/pins/reorder",
            &cookie,
            r#"{"type":"user","version":5,"topics":["801"]}"#,
        )
        .await;
        assert_eq!(c, 200, "{res}");
        assert_eq!(res["ok"], true);
        assert_eq!(res["thread_type"], "user");
        assert_eq!(res["thread_id"], "201");

        // 3. Set PIN -> sync_pin_updated stores md5("1234")
        let (c, _, res) = send(
            &app,
            "POST",
            "/api/svc/update_hidden_convers_pin",
            &cookie,
            r#"{"pin":"1234","confirm":true}"#,
        )
        .await;
        assert_eq!(c, 200, "{res}");

        // 4. Mobile get_hidden_conversations returns hiddens WITHOUT pin; pin_hash must be preserved and returned
        let (c, _, hidden_svc) = send(
            &app,
            "POST",
            "/api/svc/get_hidden_conversations",
            &cookie,
            "{}",
        )
        .await;
        assert_eq!(c, 200, "{hidden_svc}");
        assert_eq!(hidden_svc["data"]["has_pin"], true, "{hidden_svc}");
        assert_eq!(
            hidden_svc["data"]["pin_hash"],
            md5_hex("1234"),
            "{hidden_svc}"
        );
        assert_eq!(
            hidden_svc["data"]["hidden_items"],
            json!([
                {"thread_id": "201", "type": "user"},
                {"thread_id": "901", "type": "group"}
            ])
        );

        // 5. GET /api/hidden?refresh=1 also preserves pin_hash
        let (c, _, hidden_rest) = send(&app, "GET", "/api/hidden?refresh=1", &cookie, "").await;
        assert_eq!(c, 200, "{hidden_rest}");
        assert_eq!(hidden_rest["has_pin"], true);
        assert_eq!(hidden_rest["pin_hash"], md5_hex("1234"));
        assert_eq!(
            hidden_rest["threads"],
            json!([
                {"thread_id": "201", "type": "user"},
                {"thread_id": "901", "type": "group"}
            ])
        );

        // 6. Verify PIN still succeeds
        let (c, _, verified) =
            send(&app, "POST", "/api/hidden/verify", &cookie, r#"{"pin":"1234"}"#).await;
        assert_eq!(c, 200, "{verified}");
        assert_eq!(verified, json!({"ok": true, "valid": true, "has_pin": true}));

        {
            let recorded = fake_sock.recorded.lock().unwrap();
            assert_eq!(recorded.len(), 3);
            assert_eq!(
                (recorded[0].cmd, recorded[0].sub_cmd),
                (CMD_PIN_TOPICS_REORDER, SUBCMD_PIN_TOPICS_REORDER)
            );
            assert_eq!(
                recorded[0].body.as_slice(),
                build_reorder_board_topics_params(
                    555,
                    4,
                    &[
                        BoardTopicRef {
                            topic_id: 701,
                            topic_type: 3,
                        },
                        BoardTopicRef {
                            topic_id: 702,
                            topic_type: TOPIC_TYPE_MESSAGE,
                        },
                    ],
                )
                .unwrap()
                .as_slice()
            );
            assert_eq!(
                (recorded[1].cmd, recorded[1].sub_cmd),
                (CMD_FRIEND_BOARD_REORDER, SUBCMD_FRIEND_BOARD_REORDER)
            );
            assert_eq!(
                recorded[1].body.as_slice(),
                build_reorder_board_topics_params(
                    201,
                    5,
                    &[BoardTopicRef {
                        topic_id: 801,
                        topic_type: TOPIC_TYPE_MESSAGE,
                    }],
                )
                .unwrap()
                .as_slice()
            );
        }

        fake_sock.peer.abort();
    }

    #[tokio::test]
    async fn sync_hidden_state_preserves_pin_hash_when_empty_or_false() {
        let root = Fixture::new();
        let config = Arc::new(root.config(&[("ZALO_PC_WS", "0")]).unwrap());
        let endpoints = ZaloEndpoints::default();
        let zalo = Arc::new(super::super::AccountRuntime::load_with_mobile_uid(
            &config,
            &config.data_dir,
            None,
            None,
            endpoints.clone(),
            None,
            Arc::new(tokio::sync::Semaphore::new(1)),
            Arc::new(crate::events::EventHub::default()),
        ));
        let accounts = Arc::new(Mutex::new(super::super::account_registry::AccountRegistry {
            metadata: crate::accounts::Accounts::open(&config.data_dir, None),
            root: zalo.clone(),
            additional: Default::default(),
            pending_mobile: Default::default(),
        }));
        let app = super::super::App {
            devices: zalo.devices.clone(),
            auth: Arc::new(Mutex::new(crate::auth::Auth::load(&config))),
            zalo,
            accounts,
            qr: Arc::new(super::super::account_qr::AccountQr::new(endpoints)),
            privacy: Arc::new(Mutex::new(super::super::privacy::Gate::default())),
            proxy: Arc::new(crate::proxy::ProxyStore::new(&config.data_dir)),
            config,
            ingress_prefix: None,
        };

        sync_pin_updated(&app, &json!({"pin": "5678"}));
        let mut resp_data = json!({
            "pin_hash": "",
            "has_pin": false,
            "hiddens": [{"sourceId": 201, "type": 1}]
        });
        sync_hidden_state(&app, &mut resp_data);
        assert_eq!(resp_data["has_pin"], true);
        assert_eq!(resp_data["pin_hash"], md5_hex("5678"));
        let Ok(saved) = load_hidden_state_checked(&app.zalo.dir) else { panic!("không đọc được trạng thái ẩn") };
        assert_eq!(saved.pin_hash, md5_hex("5678"));
        assert_eq!(
            saved.threads,
            vec![HiddenThread {
                thread_id: "201".to_owned(),
                kind: "user".to_owned(),
            }]
        );
    }
}
