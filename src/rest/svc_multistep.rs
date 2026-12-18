use std::{
    sync::{LazyLock, Mutex},
    time::Duration,
};

use axum::{Json, http::StatusCode, response::{IntoResponse, Response}};
use serde_json::{Map, Value, json};

use super::{bad, send, wire::Host};
use crate::bounded_cache::BoundedCache;
use crate::{
    receive::Receive,
    zalo::{
        chat::{Chat, Error as ChatError},
        svc_transport::{self, Method},
    },
};

const VIEWER_CACHE_TTL: Duration = Duration::from_secs(900);
/// Auth domain của Zalo (wpa.zalo.me) — PC gọi viewer key ở đây (K7, P1-11a).
const AUTH_HOST: &str = "https://wpa.zalo.me";
const ZNOISE_BATCH_LIMIT: usize = 100_usize;
const MAX_ID_LIST_LEN: usize = 200_usize;

#[derive(Clone)]
struct ViewerKeyPair {
    viewer_key: String,
    enk: Option<String>,
}

/// Trần số khoá viewer-key đệm mỗi loại (khoá = `uid|device|session_fp|host`; vài tài khoản × vài host).
const VIEWER_CACHE_MAX: usize = 128;
static ZCLOUD_VIEWER_CACHE: LazyLock<Mutex<BoundedCache<ViewerKeyPair>>> =
    LazyLock::new(|| Mutex::new(BoundedCache::new(VIEWER_CACHE_MAX, VIEWER_CACHE_TTL)));
static ZFAMILY_VIEWER_CACHE: LazyLock<Mutex<BoundedCache<ViewerKeyPair>>> =
    LazyLock::new(|| Mutex::new(BoundedCache::new(VIEWER_CACHE_MAX, VIEWER_CACHE_TTL)));

/// Xoá viewer-key đệm của một uid (đăng xuất / xoá / đổi tài khoản) — khoá bắt đầu bằng `uid|`.
pub(super) fn clear_viewer_cache_for_uid(uid: &str) {
    let prefix = format!("{uid}|");
    for cache in [&*ZCLOUD_VIEWER_CACHE, &*ZFAMILY_VIEWER_CACHE] {
        cache.lock().unwrap().remove_prefix(&prefix);
    }
}

pub(super) async fn run(receive: &Receive, action: &str, body: &Value) -> Result<Value, Response> {
    match action {
        "get_noised_ids" => get_noised_ids(receive, body).await,
        "get_cloud_info"
        | "get_cloud_settings"
        | "get_usage_my_cloud"
        | "get_usage_z_cloud"
        | "get_family_usage"
        | "get_family_profile"
        | "get_cloud_upload_url"
        | "get_cloud_download_urls"
        | "verify_cloud_media"
        | "ack_cloud_onboarding"
        | "submit_cloud_verify_action"
        | "migrate_cloud_recent"
        | "reset_cloud_queue"
        | "submit_cloud_media_ext_info" => run_zcloud(receive, action, body).await,
        _ => Err((StatusCode::NOT_IMPLEMENTED, Json(json!({"error": "chua_trien_khai"}))).into_response()),
    }
}

fn parse_json_object_opt(v: Option<&Value>, key: &str) -> Result<Option<Map<String, Value>>, Response> {
    let Some(val) = v.filter(|v| !v.is_null()) else {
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
            let map = parsed
                .as_object()
                .ok_or_else(|| bad(&format!("{key} phai la object JSON")))?;
            Ok(Some(map.clone()))
        }
        _ => Err(bad(&format!("{key} phai la object JSON"))),
    }
}

fn parse_numeric_id_item(item: &Value, key: &str) -> Result<i64, Response> {
    let invalid = || bad(&format!("{key} phai la so nguyen khong am"));
    match item {
        Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                if i >= 0_i64 {
                    return Ok(i);
                }
            } else if let Some(u) = n.as_u64() {
                if let Ok(i) = i64::try_from(u) {
                    return Ok(i);
                }
            }
            Err(invalid())
        }
        Value::String(s) => {
            let trimmed = s.trim();
            if trimmed.is_empty() || !trimmed.bytes().all(|b| b.is_ascii_digit()) {
                return Err(invalid());
            }
            trimmed.parse::<i64>().map_err(|_| invalid())
        }
        _ => Err(invalid()),
    }
}

fn parse_numeric_ids(v: Option<&Value>, key: &str) -> Result<Vec<i64>, Response> {
    let out = match v {
        None | Some(Value::Null) => Vec::new(),
        Some(Value::String(s)) => {
            let trimmed = s.trim();
            if trimmed.is_empty() {
                Vec::new()
            } else if trimmed.starts_with('[') {
                let parsed: Value = serde_json::from_str(trimmed)
                    .map_err(|_| bad(&format!("{key} phai la mang so")))?;
                let arr = parsed
                    .as_array()
                    .ok_or_else(|| bad(&format!("{key} phai la mang so")))?;
                arr.iter()
                    .map(|item| parse_numeric_id_item(item, key))
                    .collect::<Result<Vec<_>, _>>()?
            } else {
                let mut out = Vec::new();
                for part in trimmed.split(',').map(str::trim).filter(|p| !p.is_empty()) {
                    if !part.bytes().all(|b| b.is_ascii_digit()) {
                        return Err(bad(&format!("{key} phai la so nguyen khong am")));
                    }
                    let n = part
                        .parse::<i64>()
                        .map_err(|_| bad(&format!("{key} phai la so nguyen khong am")))?;
                    if n < 0_i64 {
                        return Err(bad(&format!("{key} phai la so nguyen khong am")));
                    }
                    out.push(n);
                }
                out
            }
        }
        Some(Value::Array(arr)) => arr
            .iter()
            .map(|item| parse_numeric_id_item(item, key))
            .collect::<Result<Vec<_>, _>>()?,
        _ => return Err(bad(&format!("{key} phai la mang hoac chuoi"))),
    };
    if out.len() > MAX_ID_LIST_LEN {
        return Err(bad("qua_nhieu_id"));
    }
    Ok(out)
}

async fn send_znoise(receive: &Receive, payload: Value) -> Result<Value, Response> {
    let first = receive
        .chat
        .request(true, "https://profile-wpa.zalo.me", "/api/znoise", payload.clone())
        .await;
    match first {
        Ok(data) => Ok(data),
        Err(err) if !matches!(err, ChatError::LoggedOut) => receive
            .chat
            .request(true, "https://zwid.api.zalo.me", "/api/znoise", payload)
            .await
            .map_err(send::upstream),
        Err(err) => Err(send::upstream(err)),
    }
}

async fn get_noised_ids(receive: &Receive, body: &Value) -> Result<Value, Response> {
    let params_obj = parse_json_object_opt(body.get("params"), "params")?;
    let fids_val = body
        .get("fids")
        .filter(|v| !v.is_null())
        .or_else(|| params_obj.as_ref().and_then(|p| p.get("fids")));
    let gids_val = body
        .get("gids")
        .filter(|v| !v.is_null())
        .or_else(|| params_obj.as_ref().and_then(|p| p.get("gids")));

    let fids = parse_numeric_ids(fids_val, "fids")?;
    let gids = parse_numeric_ids(gids_val, "gids")?;

    if !receive.chat.is_active() {
        return Err(send::upstream(ChatError::LoggedOut));
    }
    if fids.is_empty() && gids.is_empty() {
        return Ok(json!({"fids": [], "gids": []}));
    }

    if fids.len() <= ZNOISE_BATCH_LIMIT && gids.len() <= ZNOISE_BATCH_LIMIT {
        return send_znoise(receive, json!({"fids": fids, "gids": gids})).await;
    }

    let mut out_fids = Vec::new();
    let mut out_gids = Vec::new();
    for chunk in fids.chunks(ZNOISE_BATCH_LIMIT) {
        let res = send_znoise(receive, json!({"fids": chunk, "gids": []})).await?;
        if let Some(arr) = res.get("fids").and_then(Value::as_array) {
            out_fids.extend(arr.iter().cloned());
        }
    }
    for chunk in gids.chunks(ZNOISE_BATCH_LIMIT) {
        let res = send_znoise(receive, json!({"fids": [], "gids": chunk})).await?;
        if let Some(arr) = res.get("gids").and_then(Value::as_array) {
            out_gids.extend(arr.iter().cloned());
        }
    }
    Ok(json!({"fids": out_fids, "gids": out_gids}))
}

fn resolve_service_host(
    chat: &Chat,
    primary: &str,
    secondary: Option<&str>,
    fallback: &str,
) -> Result<String, Response> {
    if let Some(host) = (Host::Service {
        service: primary.to_owned(),
        fallback: None,
    })
    .resolve(chat)
    .map_err(send::upstream)?
    {
        return Ok(host);
    }
    if let Some(sec) = secondary {
        if let Some(host) = (Host::Service {
            service: sec.to_owned(),
            fallback: None,
        })
        .resolve(chat)
        .map_err(send::upstream)?
        {
            return Ok(host);
        }
    }
    (Host::Service {
        service: primary.to_owned(),
        fallback: Some(fallback.to_owned()),
    })
    .resolve(chat)
    .map_err(send::upstream)?
    .ok_or_else(|| send::upstream(ChatError::Protocol("thieu_domain_dich_vu")))
}

fn parse_bool_flag(v: Option<&Value>, key: &str, default: bool) -> Result<bool, Response> {
    let invalid = || bad(&format!("{key} phai la bool"));
    match v {
        None | Some(Value::Null) => Ok(default),
        Some(Value::Bool(b)) => Ok(*b),
        Some(Value::String(s)) => match s.trim().to_ascii_lowercase().as_str() {
            "true" | "1" | "yes" | "on" => Ok(true),
            "false" | "0" | "no" | "off" => Ok(false),
            _ => Err(invalid()),
        },
        Some(Value::Number(n)) => match n.as_i64() {
            Some(1_i64) => Ok(true),
            Some(0_i64) => Ok(false),
            _ => Err(invalid()),
        },
        _ => Err(invalid()),
    }
}

fn parse_viewer_info_override(body: &Value) -> Result<Option<ViewerKeyPair>, Response> {
    let raw = ["viewerKeyInfo", "viewer_key_info", "familyKeyInfo", "family_key_info"]
        .iter()
        .find_map(|k| body.get(*k).filter(|v| !v.is_null() && *v != ""));
    let Some(val) = raw else {
        return Ok(None);
    };
    let obj = parse_json_object_opt(Some(val), "viewerKeyInfo")?
        .ok_or_else(|| bad("viewerKeyInfo phai la object JSON"))?;
    let viewer_key = match ["viewer_key", "viewerKey", "key"]
        .iter()
        .find_map(|k| obj.get(*k).filter(|v| !v.is_null()))
    {
        Some(Value::String(s)) => {
            let trimmed = s.trim();
            if trimmed.is_empty() {
                return Err(bad("thieu viewer_key"));
            }
            trimmed.to_owned()
        }
        Some(Value::Number(n)) => n.to_string(),
        Some(_) => return Err(bad("viewer_key phai la chuoi")),
        None => return Err(bad("thieu viewer_key")),
    };
    let enk = match ["enk", "enc_key", "encKey", "secretKey"]
        .iter()
        .find_map(|k| obj.get(*k).filter(|v| !v.is_null()))
    {
        Some(Value::String(s)) => {
            let trimmed = s.trim();
            (!trimmed.is_empty()).then(|| trimmed.to_owned())
        }
        Some(_) => return Err(bad("enk phai la chuoi")),
        None => None,
    };
    Ok(Some(ViewerKeyPair { viewer_key, enk }))
}

fn extract_viewer_pair_from_obj(obj: &Map<String, Value>) -> Option<ViewerKeyPair> {
    let viewer_key = ["viewer_key", "viewerKey", "key"].iter().find_map(|k| {
        obj.get(*k).and_then(|v| match v {
            Value::String(s) => {
                let trimmed = s.trim();
                (!trimmed.is_empty()).then(|| trimmed.to_owned())
            }
            Value::Number(n) => Some(n.to_string()),
            _ => None,
        })
    })?;
    let enk = ["enk", "enc_key", "encKey", "secretKey"]
        .iter()
        .find_map(|k| {
            obj.get(*k)
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
        });
    Some(ViewerKeyPair { viewer_key, enk })
}

fn extract_viewer_pair(resp: &Value) -> Option<ViewerKeyPair> {
    let obj = resp.as_object()?;
    extract_viewer_pair_from_obj(obj).or_else(|| {
        obj.get("data")
            .and_then(Value::as_object)
            .and_then(extract_viewer_pair_from_obj)
    })
}

fn viewer_cache(is_family: bool) -> &'static Mutex<BoundedCache<ViewerKeyPair>> {
    if is_family {
        &ZFAMILY_VIEWER_CACHE
    } else {
        &ZCLOUD_VIEWER_CACHE
    }
}

fn viewer_cache_key(receive: &Receive) -> String {
    format!(
        "{}|{}|{}|{AUTH_HOST}",
        receive.chat.own(),
        receive.chat.device(),
        receive.chat.session_fingerprint(),
    )
}

fn invalidate_viewer_cache(receive: &Receive, is_family: bool) {
    viewer_cache(is_family)
        .lock()
        .unwrap()
        .remove(&viewer_cache_key(receive));
}

async fn resolve_viewer_key(
    receive: &Receive,
    body: &Value,
    is_family: bool,
    force_override: bool,
) -> Result<(ViewerKeyPair, bool), Response> {
    if let Some(pair) = parse_viewer_info_override(body)? {
        return Ok((pair, true));
    }
    let force_val = body
        .get("forceRefresh")
        .filter(|v| !v.is_null())
        .or_else(|| body.get("force_refresh").filter(|v| !v.is_null()));
    let force_refresh = parse_bool_flag(force_val, "forceRefresh", false)?;

    // PC gọi viewer key trên authDomain (https://wpa.zalo.me), params rỗng (K7, P1-11a).
    let viewer_path = if is_family {
        "/api/getFamilyViewerKey"
    } else {
        "/api/getCloudViewerKey"
    };
    let cache = viewer_cache(is_family);
    let cache_key = viewer_cache_key(receive);

    if !force_refresh && !force_override {
        let cached = cache.lock().unwrap().get_cloned(&cache_key);
        if let Some(pair) = cached {
            return Ok((pair, false));
        }
    }

    let resp = receive
        .chat
        .request(false, AUTH_HOST, viewer_path, json!({}))
        .await
        .map_err(send::upstream)?;
    let pair = extract_viewer_pair(&resp)
        .ok_or_else(|| send::upstream(ChatError::Protocol("thieu_viewer_key")))?;
    cache.lock().unwrap().insert(cache_key, pair.clone());
    Ok((pair, false))
}

fn parse_upload_file_count(body: &Value) -> Result<i64, Response> {
    let raw = body
        .get("numberOfFiles")
        .filter(|v| !v.is_null() && *v != "")
        .or_else(|| body.get("number_of_files").filter(|v| !v.is_null() && *v != ""));
    let count = match raw {
        None => 1_i64,
        Some(v) => v
            .as_i64()
            .or_else(|| v.as_str().and_then(|s| s.trim().parse::<i64>().ok()))
            .ok_or_else(|| bad("numberOfFiles phai la so nguyen"))?,
    };
    if !(1_i64..=100_i64).contains(&count) {
        return Err(bad("numberOfFiles phai tu 1 den 100"));
    }
    Ok(count)
}

fn parse_noise_ids(body: &Value) -> Result<Vec<String>, Response> {
    let raw = body
        .get("listNoiseIds")
        .filter(|v| !v.is_null())
        .or_else(|| body.get("list_noise_ids").filter(|v| !v.is_null()))
        .or_else(|| body.get("noiseIds").filter(|v| !v.is_null()))
        .ok_or_else(|| bad("thieu listNoiseIds"))?;

    let list = match raw {
        Value::Array(arr) => arr
            .iter()
            .map(|item| {
                item.as_str()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned)
                    .ok_or_else(|| bad("listNoiseIds phai la mang chuoi"))
            })
            .collect::<Result<Vec<_>, _>>()?,
        Value::String(s) => {
            let trimmed = s.trim();
            if trimmed.is_empty() {
                Vec::new()
            } else if trimmed.starts_with('[') {
                let parsed: Value = serde_json::from_str(trimmed)
                    .map_err(|_| bad("listNoiseIds phai la mang chuoi"))?;
                let arr = parsed
                    .as_array()
                    .ok_or_else(|| bad("listNoiseIds phai la mang chuoi"))?;
                arr.iter()
                    .map(|item| {
                        item.as_str()
                            .map(str::trim)
                            .filter(|x| !x.is_empty())
                            .map(str::to_owned)
                            .ok_or_else(|| bad("listNoiseIds phai la mang chuoi"))
                    })
                    .collect::<Result<Vec<_>, _>>()?
            } else {
                trimmed
                    .split(',')
                    .map(str::trim)
                    .filter(|x| !x.is_empty())
                    .map(str::to_owned)
                    .collect()
            }
        }
        _ => return Err(bad("listNoiseIds phai la mang chuoi hoac CSV")),
    };
    if list.is_empty() {
        return Err(bad("thieu listNoiseIds"));
    }
    if list.len() > MAX_ID_LIST_LEN {
        return Err(bad("qua_nhieu_id"));
    }
    Ok(list)
}

fn parse_required_json_array(body: &Value, key: &str) -> Result<Value, Response> {
    let raw = body
        .get(key)
        .filter(|v| !v.is_null())
        .ok_or_else(|| bad(&format!("thieu {key}")))?;
    match raw {
        Value::Array(_) => Ok(raw.clone()),
        Value::String(s) => {
            let trimmed = s.trim();
            if trimmed.is_empty() {
                return Err(bad(&format!("thieu {key}")));
            }
            let parsed: Value = serde_json::from_str(trimmed)
                .map_err(|_| bad(&format!("{key} phai la mang JSON")))?;
            if !parsed.is_array() {
                return Err(bad(&format!("{key} phai la mang JSON")));
            }
            Ok(parsed)
        }
        _ => Err(bad(&format!("{key} phai la mang JSON"))),
    }
}

/// Lệnh Cloud → (verb, dùng khoá family?, đường dẫn, params). Params khớp ĐÚNG PC (lớp `L` trong
/// compact-app-pc ≈ @18846774…18850700): PC không bao giờ thêm `imei` vào lời gọi Cloud, và các
/// lệnh đọc (cloudInfo/getCloudSettings/getUsageMyCloud/getUsageZCloudV2/resetZCloud/
/// getFamilyUsage/getFamilyProfile) chỉ gửi `?zpw_ver&zpw_type` — `Value::Null` = không gửi `params`.
fn zcloud_spec_and_body(
    action: &str,
    body: &Value,
) -> Result<(Method, bool, &'static str, Value), Response> {
    let (method, is_family, path) = match action {
        "get_cloud_info" => (Method::Get, false, "/zalocloud/cloudinfopcweb/v1/info"),
        "get_cloud_settings" => (Method::Get, false, "/cloudmedia/info/pc/v1/cloud-settings"),
        "get_usage_my_cloud" => (Method::Get, false, "/cloudmedia/info/pc/v1/usage-mycloud"),
        "get_usage_z_cloud" => (Method::Get, false, "/cloudmedia/info/pc/v2/usage"),
        "get_family_usage" => (Method::Get, false, "/cloudmedia/info/pc/v1/family-usage"),
        "get_family_profile" => (Method::Get, true, "/zfamily/pc/family-profile/v1/family"),
        "get_cloud_upload_url" => (Method::Get, false, "/zalocloud/migration/v1/getuploadurl"),
        "get_cloud_download_urls" => (Method::Get, false, "/cloudmedia/downloadurls/pc/v1"),
        "verify_cloud_media" => (Method::Get, false, "/cloudmedia/queue/pc/verify"),
        "ack_cloud_onboarding" => (Method::Post, false, "/cloudmedia/onboarding/pc/ack/v1"),
        "submit_cloud_verify_action" => (Method::Post, false, "/cloudmedia/onboarding/pc/ack/v2"),
        "migrate_cloud_recent" => (Method::Post, false, "/zalocloud/migration/v1/migraterecent"),
        "reset_cloud_queue" => (Method::Get, false, "/cloudmedia/queue/pc/reset"),
        "submit_cloud_media_ext_info" => (Method::Post, false, "/cloudmedia/queue/pc/submitMediaExtInfo"),
        _ => unreachable!(),
    };

    if action == "reset_cloud_queue" {
        let confirmed = matches!(body.get("confirm"), Some(Value::Bool(true)))
            || body["confirm"] == "true"
            || body["confirm"] == "1"
            || body["confirm"] == 1_i64;
        if !confirmed {
            return Err(bad("can confirm: true"));
        }
    }

    if let Some(params_map) = parse_json_object_opt(body.get("params").filter(|v| *v != ""), "params")? {
        if !params_map.is_empty() {
            return Ok((method, is_family, path, Value::Object(params_map)));
        }
    }

    let req_body = match action {
        "get_cloud_info"
        | "get_cloud_settings"
        | "get_usage_my_cloud"
        | "get_usage_z_cloud"
        | "get_family_usage"
        | "get_family_profile"
        | "reset_cloud_queue" => Value::Null,
        "get_cloud_upload_url" => {
            let count = parse_upload_file_count(body)?;
            json!({"number_of_files": count})
        }
        "get_cloud_download_urls" => {
            let list = parse_noise_ids(body)?;
            json!({"list_noise_ids": list})
        }
        "verify_cloud_media" => {
            let obj = parse_json_object_opt(body.get("options"), "options")?.unwrap_or_default();
            Value::Object(obj)
        }
        "ack_cloud_onboarding" => {
            let obj = parse_json_object_opt(body.get("payload"), "payload")?.unwrap_or_default();
            Value::Object(obj)
        }
        "submit_cloud_verify_action" | "migrate_cloud_recent" => {
            let obj = parse_json_object_opt(body.get("payload"), "payload")?
                .ok_or_else(|| bad("thieu payload"))?;
            Value::Object(obj)
        }
        "submit_cloud_media_ext_info" => {
            let info = parse_required_json_array(body, "info")?;
            json!({"info": info})
        }
        _ => unreachable!(),
    };

    Ok((method, is_family, path, req_body))
}

fn is_invalid_viewer_key_error(err: &ChatError) -> bool {
    matches!(
        err,
        ChatError::Crypto(
            crate::zalo::crypto::Error::Outer(Some(-205))
                | crate::zalo::crypto::Error::Inner(Some(-205))
        )
    )
}

async fn send_zcloud_request(
    receive: &Receive,
    method: Method,
    target_host: &str,
    path: &str,
    req_body: &Value,
    is_family: bool,
    pair: &ViewerKeyPair,
) -> Result<Value, ChatError> {
    // PC gửi viewer key bằng HEADER, không phải query (lớp `N`, `get headers()` ≈ @18844534):
    // cloud → `cloud-viewer-key`, family → `zfamily-viewer-key`. Gửi qua query thì Zalo trả
    // outer error_code=-205 (`invalid_cloud_viewer_key`, bảng mã PC ≈ @10734420).
    let header_name = if is_family {
        "zfamily-viewer-key"
    } else {
        "cloud-viewer-key"
    };
    let headers: Vec<(&str, &str)> = if pair.viewer_key.is_empty() {
        Vec::new()
    } else {
        vec![(header_name, pair.viewer_key.as_str())]
    };

    svc_transport::request_with_key(
        &receive.chat,
        method,
        target_host,
        path,
        Some(req_body).filter(|v| !v.is_null()),
        pair.enk.as_deref(),
        &headers,
    )
    .await
}

async fn run_zcloud(receive: &Receive, action: &str, body: &Value) -> Result<Value, Response> {
    let (method, is_family, path, req_body) = zcloud_spec_and_body(action, body)?;
    // Kiểm tra host đích TRƯỚC khi lấy viewer key: host đích độc (service map trỏ
    // evil.invalid) phải lỗi url_zalo_bi_chan mà không gọi mạng lần nào — kể cả cuộc
    // gọi viewer key hợp lệ lên authDomain (P1-11a đổi host viewer key sang cố định,
    // nên thứ tự cũ sẽ gọi mạng trước khi chặn).
    let target_host = if is_family {
        resolve_service_host(&receive.chat, "zfamily", None, "https://zfml.chat.zalo.me")?
    } else {
        resolve_service_host(&receive.chat, "zcloud", None, "https://zcld.chat.zalo.me")?
    };
    let (pair, from_override) = resolve_viewer_key(receive, body, is_family, false).await?;
    match send_zcloud_request(receive, method, &target_host, path, &req_body, is_family, &pair).await {
        Ok(data) => Ok(data),
        Err(err) if !from_override && is_invalid_viewer_key_error(&err) => {
            invalidate_viewer_cache(receive, is_family);
            let (fresh_pair, _) = resolve_viewer_key(receive, body, is_family, true).await?;
            match send_zcloud_request(receive, method, &target_host, path, &req_body, is_family, &fresh_pair).await {
                Ok(data) => Ok(data),
                Err(retry_err) => {
                    if is_invalid_viewer_key_error(&retry_err) {
                        invalidate_viewer_cache(receive, is_family);
                    }
                    Err(send::upstream(retry_err))
                }
            }
        }
        Err(err) => Err(send::upstream(err)),
    }
}

#[cfg(test)]
mod viewer_cache_tests {
    use super::*;

    fn pair(key: &str) -> ViewerKeyPair {
        ViewerKeyPair { viewer_key: key.to_owned(), enk: None }
    }

    #[test]
    fn clear_viewer_cache_for_uid_only_drops_that_uid() {
        // Dùng uid riêng để không đụng test khác chạy song song với cache tĩnh dùng chung.
        for cache in [&*ZCLOUD_VIEWER_CACHE, &*ZFAMILY_VIEWER_CACHE] {
            let mut guard = cache.lock().unwrap();
            guard.insert("vm-u1|dev|fp1|host".to_owned(), pair("a"));
            guard.insert("vm-u1|dev|fp2|host".to_owned(), pair("a2"));
            guard.insert("vm-u10|dev|fp3|host".to_owned(), pair("b"));
        }
        clear_viewer_cache_for_uid("vm-u1");
        for cache in [&*ZCLOUD_VIEWER_CACHE, &*ZFAMILY_VIEWER_CACHE] {
            let mut guard = cache.lock().unwrap();
            assert!(guard.get_cloned("vm-u1|dev|fp1|host").is_none());
            assert!(guard.get_cloned("vm-u1|dev|fp2|host").is_none());
            assert_eq!(guard.get_cloned("vm-u10|dev|fp3|host").map(|p| p.viewer_key), Some("b".to_owned()));
            guard.remove("vm-u10|dev|fp3|host");
        }
    }
}
