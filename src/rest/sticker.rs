use std::sync::Arc;

use axum::{Json, extract::{Path, Request, State}, http::StatusCode, response::{IntoResponse, Response}};
use serde_json::{Value, json};

use super::{App, m7_account};
use crate::zalo::{chat::{Chat, Error}, cursor};

const HOST: &str = "https://sticker-wpa.zalo.me";
const MAX_DETAIL: usize = 24;

fn list(value: &Value, depth: u8) -> &[Value] {
    if let Some(items) = value.as_array() {
        return items;
    }
    if let Some(object) = value.as_object().filter(|_| depth < 3) {
        for key in ["stickers", "data", "list", "items", "sticker", "result"] {
            let items = list(&value[key], depth + 1);
            if !items.is_empty() {
                return items;
            }
        }
        if let Some(items) = object.values().find_map(Value::as_array) {
            return items;
        }
    }
    &[]
}

fn pick_str<'a>(item: &'a Value, keys: &[&str]) -> &'a str {
    keys.iter()
        .find_map(|key| item.get(*key).and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()))
        .unwrap_or("")
}

fn pick_opt_u64(item: &Value, keys: &[&str]) -> Option<u64> {
    keys.iter().find_map(|key| {
        let val = item.get(*key)?;
        val.as_u64()
            .or_else(|| val.as_i64().and_then(|n| u64::try_from(n).ok()))
            .or_else(|| val.as_str().and_then(|s| s.trim().parse::<u64>().ok()))
    })
}

fn pick_u64(item: &Value, keys: &[&str]) -> u64 {
    pick_opt_u64(item, keys).unwrap_or(0_u64)
}

fn is_static_webpc(url: &str) -> bool {
    url.to_ascii_lowercase().contains("/api/emoticon/sticker/webpc")
}

fn is_animated_webp_sprite_url(url: &str) -> bool {
    let lower = url.trim().to_ascii_lowercase();
    let (path, query) = lower.split_once('?').unwrap_or((lower.as_str(), ""));
    path.ends_with(".webp")
        || query
            .split('&')
            .any(|pair| pair.split('#').next().unwrap_or("") == "ext=2")
}

fn normalize(item: &Value) -> Option<Value> {
    let outer_has_id = !cursor::text(
        item.get("id")
            .or_else(|| item.get("sticker_id"))
            .or_else(|| item.get("stickerId"))
            .unwrap_or(&item["sid"]),
    )
    .is_empty();
    let (inner, outer_fallback) = if !outer_has_id && item.get("content").is_some_and(Value::is_object) {
        (&item["content"], Some(item))
    } else {
        (item, None)
    };
    let id = cursor::text(
        inner.get("id")
            .or_else(|| inner.get("sticker_id"))
            .or_else(|| inner.get("stickerId"))
            .unwrap_or(&inner["sid"]),
    );
    if id.is_empty() {
        return None;
    }
    let webp_url = pick_str(inner, &["stickerWebpUrl", "webp_url"]);
    let sprite_url = pick_str(inner, &["stickerSpriteUrl", "sprite_url"]);
    let gif_url = pick_str(inner, &["stickerGifUrl", "gif_url"]);
    let static_url = pick_str(inner, &["stickerUrl", "static_url"]);
    let raw_url = {
        let u = pick_str(inner, &["url", "thumbUrl", "uri"]);
        if u.is_empty() {
            outer_fallback.map_or("", |o| pick_str(o, &["url", "thumbUrl", "uri"]))
        } else {
            u
        }
    };
    let total_frames = pick_u64(inner, &["totalFrames", "total_frames", "frames"]);
    let duration = pick_u64(inner, &["duration"]);
    let ext = pick_opt_u64(inner, &["ext"]);
    let fkey = pick_opt_u64(inner, &["fkey"]);
    let source = pick_opt_u64(inner, &["source"]);
    let checksum = pick_str(inner, &["checksum"]);
    let version = pick_opt_u64(inner, &["version"]);
    let stype_num = pick_opt_u64(inner, &["type", "stickerType", "sticker_type"])
        .or_else(|| outer_fallback.and_then(|o| pick_opt_u64(o, &["type", "stickerType", "sticker_type"])));
    let url = if !sprite_url.is_empty()
        && (ext == Some(2_u64)
            || total_frames > 1_u64
            || (total_frames <= 1_u64 && is_animated_webp_sprite_url(sprite_url)))
    {
        sprite_url
    } else if !sprite_url.is_empty()
        && total_frames == 0_u64
        && stype_num != Some(1_u64)
        && (webp_url.is_empty() || is_static_webpc(webp_url))
    {
        sprite_url
    } else if !gif_url.is_empty() {
        gif_url
    } else if !webp_url.is_empty() && !is_static_webpc(webp_url) {
        webp_url
    } else if !webp_url.is_empty() {
        webp_url
    } else if !static_url.is_empty() {
        static_url
    } else {
        raw_url
    };
    let mut category = cursor::text(
        inner.get("cateId")
            .or_else(|| inner.get("cate_id"))
            .or_else(|| inner.get("catId"))
            .or_else(|| inner.get("cat_id"))
            .unwrap_or(&inner["cid"]),
    );
    if category.is_empty() {
        if let Some(outer) = outer_fallback {
            category = cursor::text(
                outer.get("cateId")
                    .or_else(|| outer.get("cate_id"))
                    .or_else(|| outer.get("catId"))
                    .or_else(|| outer.get("cat_id"))
                    .unwrap_or(&outer["cid"]),
            );
        }
    }
    let stype_val = inner
        .get("type")
        .filter(|v| !v.is_null())
        .or_else(|| outer_fallback.and_then(|o| o.get("type")).filter(|v| !v.is_null()))
        .cloned()
        .unwrap_or_else(|| json!(0));
    let text_val = inner
        .get("text")
        .filter(|v| !v.is_null())
        .or_else(|| outer_fallback.and_then(|o| o.get("text")).filter(|v| !v.is_null()))
        .cloned()
        .unwrap_or_else(|| json!(""));
    let mut out = json!({"id":id,"cate_id":category,"type":stype_val,"text":text_val,"url":url});
    if !webp_url.is_empty() { out["webp_url"] = json!(webp_url); }
    if !sprite_url.is_empty() { out["sprite_url"] = json!(sprite_url); }
    if !gif_url.is_empty() { out["gif_url"] = json!(gif_url); }
    if !static_url.is_empty() { out["static_url"] = json!(static_url); }
    if total_frames > 0_u64 { out["total_frames"] = json!(total_frames); }
    if duration > 0_u64 { out["duration"] = json!(duration); }
    if let Some(v) = ext { out["ext"] = json!(v); }
    if let Some(v) = fkey { out["fkey"] = json!(v); }
    if let Some(v) = source { out["source"] = json!(v); }
    if !checksum.is_empty() { out["checksum"] = json!(checksum); }
    if let Some(v) = version { if v > 0_u64 { out["version"] = json!(v); } }
    Some(out)
}

fn failure(status: StatusCode, message: &str) -> Response {
    (status, Json(json!({"ok":false,"error":message}))).into_response()
}

fn upstream(error: Error) -> Response {
    if matches!(error, Error::LoggedOut) {
        return super::send::upstream(error);
    }
    failure(StatusCode::BAD_GATEWAY, &error.to_string())
}

fn mobile_session(app: &App) -> Result<(u64, crate::mobile::session::MobileSession), Response> {
    app.zalo
        .mobile
        .session_with_gen()
        .filter(|(_, s)| !s.is_expired())
        .ok_or_else(|| super::error(StatusCode::UNAUTHORIZED, "chua_dang_nhap"))
}

fn flatten_recommended_packs(packs: &[Value]) -> Vec<Value> {
    let mut flat = Vec::new();
    for depth in 0..6 {
        let before = flat.len();
        for pack in packs {
            if let Some(sticker) = pack["stickers"].get(depth).filter(|item| item.is_object()) {
                flat.push(json!({"id":sticker["id"],"type":sticker.get("type").cloned().unwrap_or(json!(0)),"cate_id":pack["id"]}));
                if flat.len() == MAX_DETAIL { break; }
            }
        }
        if flat.len() == before || flat.len() == MAX_DETAIL { break; }
    }
    flat
}

fn extract_detail_item(data: &Value) -> Option<Value> {
    if data.is_object() { normalize(data).filter(|item| item["url"] != "") } else { None }
        .or_else(|| list(data, 0).iter().filter_map(normalize).find(|item| item["url"] != ""))
}

pub(super) async fn search(State(app): State<Arc<App>>, request: Request) -> Response {
    if app.zalo.mode() == crate::accounts::SessionMode::Mobile {
        if !super::authenticated(&app, request.headers()) {
            return super::error(StatusCode::UNAUTHORIZED, "chua_dang_nhap_app");
        }
        let url = reqwest::Url::parse(&format!("http://local.invalid/?{}", request.uri().query().unwrap_or(""))).unwrap();
        let keyword = url.query_pairs().find(|(key, _)| key == "q").map(|(_, value)| value.into_owned()).unwrap_or_default();
        let keyword = keyword.trim().to_owned();
        if keyword.is_empty() {
            return failure(StatusCode::BAD_REQUEST, "thieu q");
        }
        let (session_gen, session) = match mobile_session(&app) {
            Ok(pair) => pair,
            Err(resp) => return resp,
        };
        let result = match super::svc::mobile_sticker::mobile_search_stickers(&app, session_gen, &keyword, MAX_DETAIL as i16).await {
            Ok(value) => value,
            Err(resp) => return resp,
        };
        let client = match app.zalo.mobile.http_client() {
            Ok(c) => c,
            Err(e) => return super::svc::mobile_common::mobile_error_response(&app, session_gen, e).await,
        };
        return Json(json!({"ok":true,"items":with_urls_mobile(&client, &session, list(&result, 0)).await})).into_response();
    }
    let receive = match m7_account::receiving(&app, &request) { Ok(value) => value, Err(response) => return response };
    let url = reqwest::Url::parse(&format!("http://local.invalid/?{}", request.uri().query().unwrap_or(""))).unwrap();
    let keyword = url.query_pairs().find(|(key, _)| key == "q").map(|(_, value)| value.into_owned()).unwrap_or_default();
    let keyword = keyword.trim();
    if keyword.is_empty() {
        return failure(StatusCode::BAD_REQUEST, "thieu q");
    }
    let chat = &receive.chat;
    let result = match chat.request(false, HOST, "/api/message/sticker/search",
        json!({"keyword":keyword,"limit":MAX_DETAIL,"srcType":0,"imei":chat.device()})).await {
        Ok(value) => value, Err(error) => return upstream(error),
    };
    Json(json!({"ok":true,"items":with_urls(chat, list(&result, 0)).await})).into_response()
}

async fn with_urls(chat: &Chat, items: &[Value]) -> Vec<Value> {
    futures_util::future::join_all(items.iter().take(MAX_DETAIL).filter_map(normalize).map(|mut item| async move {
        if item["url"] == "" {
            let id = cursor::text(&item["id"]);
            let sid = id.parse::<u64>().map_or_else(|_| json!(id), |number| json!(number));
            let detail = chat.request(false, HOST, "/api/message/sticker/sticker_detail", json!({"sid":sid})).await.ok()?;
            let mut detail = normalize(if detail.is_object() { &detail } else { list(&detail, 0).first()? })?;
            if detail["cate_id"] == "" {
                detail["cate_id"] = item["cate_id"].take();
            }
            item = detail;
        }
        (item["url"] != "").then_some(item)
    })).await.into_iter().flatten().collect()
}

async fn with_urls_mobile(
    client: &reqwest::Client,
    session: &crate::mobile::session::MobileSession,
    items: &[Value],
) -> Vec<Value> {
    futures_util::future::join_all(items.iter().take(MAX_DETAIL).filter_map(normalize).map(|mut item| async move {
        if item["url"] == "" {
            let id = cursor::text(&item["id"]);
            let sid = id.trim().parse::<i32>().ok().filter(|&n| n > 0_i32)?;
            let detail = crate::mobile::sticker_ops::fetch_sticker_detail_by_sid(client, session, sid).await.ok()?;
            let mut detail = normalize(if detail.is_object() { &detail } else { list(&detail, 0).first()? })?;
            if detail["cate_id"] == "" {
                detail["cate_id"] = item["cate_id"].take();
            }
            item = detail;
        }
        (item["url"] != "").then_some(item)
    })).await.into_iter().flatten().collect()
}

fn extract_promoted_stickers(packs: &[Value]) -> Vec<Value> {
    let mut flat = Vec::new();
    for pack in packs {
        let cate_val = pack
            .get("id")
            .or_else(|| pack.get("cateId"))
            .or_else(|| pack.get("cate_id"))
            .cloned()
            .unwrap_or_else(|| json!(0));
        let Some(promoted_val) = pack.get("stickerPromote").filter(|v| !v.is_null()) else {
            continue;
        };
        let promoted_slice: &[Value] = if let Some(arr) = promoted_val.as_array() {
            arr.as_slice()
        } else {
            std::slice::from_ref(promoted_val)
        };
        for entry in promoted_slice {
            if let Some(obj) = entry.as_object() {
                let mut cloned = obj.clone();
                let has_cate = ["cateId", "cate_id", "catId", "cat_id", "cid"]
                    .iter()
                    .any(|k| cloned.get(*k).is_some_and(|v| !v.is_null() && *v != ""));
                if !has_cate {
                    cloned.insert("cate_id".to_owned(), cate_val.clone());
                }
                flat.push(Value::Object(cloned));
            } else if let Some(sid) = entry
                .as_i64()
                .or_else(|| entry.as_str().and_then(|s| s.trim().parse::<i64>().ok()))
                .filter(|&n| n > 0_i64)
            {
                flat.push(json!({"id": sid, "type": 0, "cate_id": cate_val}));
            }
            if flat.len() >= MAX_DETAIL {
                return flat;
            }
        }
    }
    flat
}

pub(super) async fn recommended(State(app): State<Arc<App>>, request: Request) -> Response {
    if app.zalo.mode() == crate::accounts::SessionMode::Mobile {
        if !super::authenticated(&app, request.headers()) {
            return super::error(StatusCode::UNAUTHORIZED, "chua_dang_nhap_app");
        }
        let (session_gen, session) = match mobile_session(&app) {
            Ok(pair) => pair,
            Err(resp) => return resp,
        };
        let result = match super::svc::mobile_sticker::mobile_recommended_stickers(&app, session_gen).await {
            Ok(value) => value,
            Err(resp) => return resp,
        };
        let packs = list(&result, 0);
        let mut candidates = flatten_recommended_packs(packs);
        if candidates.is_empty() {
            candidates = extract_promoted_stickers(packs);
        }
        if candidates.is_empty() {
            let mut cate_ids = Vec::new();
            for pack in packs {
                if let Some(cid) = pick_opt_u64(pack, &["id", "cateId", "cate_id", "catId", "cat_id", "cid"])
                    .filter(|&n| n > 0_u64)
                    .and_then(|n| i32::try_from(n).ok())
                {
                    if !cate_ids.contains(&cid) {
                        cate_ids.push(cid);
                        if cate_ids.len() == 4 {
                            break;
                        }
                    }
                }
            }
            for cid in cate_ids {
                match super::svc::mobile_sticker::mobile_category_detail(&app, session_gen, cid).await {
                    Ok(cat_data) => {
                        for s in list(&cat_data, 0) {
                            if let Some(mut obj) = s.as_object().cloned() {
                                let has_cate = ["cateId", "cate_id", "catId", "cat_id", "cid"]
                                    .iter()
                                    .any(|k| obj.get(*k).is_some_and(|v| !v.is_null() && *v != ""));
                                if !has_cate {
                                    obj.insert("cate_id".to_owned(), json!(cid));
                                }
                                candidates.push(Value::Object(obj));
                            } else {
                                candidates.push(s.clone());
                            }
                            if candidates.len() >= MAX_DETAIL {
                                break;
                            }
                        }
                        if candidates.len() >= MAX_DETAIL {
                            break;
                        }
                    }
                    Err(resp) if resp.status() == StatusCode::UNAUTHORIZED => return resp,
                    Err(_) => continue,
                }
            }
        }
        let client = match app.zalo.mobile.http_client() {
            Ok(c) => c,
            Err(e) => return super::svc::mobile_common::mobile_error_response(&app, session_gen, e).await,
        };
        let items = with_urls_mobile(&client, &session, &candidates).await;
        return Json(json!({"ok":true,"items":items})).into_response();
    }
    let receive = match m7_account::receiving(&app, &request) { Ok(value) => value, Err(response) => return response };
    let chat = &receive.chat;
    let result = match chat.get_without_params(HOST, "/api/message/sticker/recommended").await {
        Ok(value) => value, Err(error) => return upstream(error),
    };
    let packs = list(&result, 0);
    let flat = flatten_recommended_packs(packs);
    let items = with_urls(chat, if flat.is_empty() { packs } else { &flat }).await;
    Json(json!({"ok":true,"items":items})).into_response()
}

pub(super) async fn category(State(app): State<Arc<App>>, Path(id): Path<String>, request: Request) -> Response {
    if app.zalo.mode() == crate::accounts::SessionMode::Mobile {
        if !super::authenticated(&app, request.headers()) {
            return super::error(StatusCode::UNAUTHORIZED, "chua_dang_nhap_app");
        }
        let Ok(cate_id_i64) = id.trim().parse::<i64>() else {
            return failure(StatusCode::BAD_REQUEST, "cateId phai la so");
        };
        if cate_id_i64 <= 0_i64 {
            return failure(StatusCode::BAD_REQUEST, "cate_id khong hop le");
        }
        let Ok(cate_id) = i32::try_from(cate_id_i64) else {
            return failure(StatusCode::BAD_REQUEST, "cate_id khong hop le");
        };
        let (session_gen, session) = match mobile_session(&app) {
            Ok(pair) => pair,
            Err(resp) => return resp,
        };
        let client = match app.zalo.mobile.http_client() {
            Ok(c) => c,
            Err(e) => return super::svc::mobile_common::mobile_error_response(&app, session_gen, e).await,
        };
        return match super::svc::mobile_sticker::mobile_category_detail(&app, session_gen, cate_id).await {
            Ok(data) => {
                let items = with_urls_mobile(&client, &session, list(&data, 0)).await;
                Json(json!({"ok":true,"items":items})).into_response()
            }
            Err(resp) => resp,
        };
    }
    let receive = match m7_account::receiving(&app, &request) { Ok(value) => value, Err(response) => return response };
    let Ok(id) = id.parse::<i64>() else {
        return failure(StatusCode::BAD_REQUEST, "cateId phai la so");
    };
    match receive.chat.request(false, HOST, "/api/message/sticker/category/sticker_detail", json!({"cid":id})).await {
        Ok(data) => {
            let items = list(&data, 0).iter().filter_map(normalize).filter(|item| item["url"] != "").collect::<Vec<_>>();
            Json(json!({"ok":true,"items":items})).into_response()
        }
        Err(error) => upstream(error),
    }
}

pub(super) async fn detail(State(app): State<Arc<App>>, Path(id): Path<String>, request: Request) -> Response {
    if app.zalo.mode() == crate::accounts::SessionMode::Mobile {
        if !super::authenticated(&app, request.headers()) {
            return super::error(StatusCode::UNAUTHORIZED, "chua_dang_nhap_app");
        }
        let Ok(sid_u64) = id.trim().parse::<u64>() else {
            return failure(StatusCode::BAD_REQUEST, "stickerId phai la so");
        };
        let Ok(sid) = i32::try_from(sid_u64) else {
            return failure(StatusCode::BAD_REQUEST, "stickerId phai la so");
        };
        let (session_gen, session) = match mobile_session(&app) {
            Ok(pair) => pair,
            Err(resp) => return resp,
        };
        return match super::svc::mobile_sticker::mobile_sticker_detail_by_sid(&app, session_gen, &session, sid).await {
            Ok(data) => match extract_detail_item(&data) {
                Some(item) => Json(json!({"ok":true,"item":item})).into_response(),
                None => failure(StatusCode::NOT_FOUND, "khong_tim_thay_sticker"),
            },
            Err(resp) => resp,
        };
    }
    let receive = match m7_account::receiving(&app, &request) { Ok(value) => value, Err(response) => return response };
    let Ok(sid) = id.trim().parse::<u64>() else {
        return failure(StatusCode::BAD_REQUEST, "stickerId phai la so");
    };
    match receive.chat.request(false, HOST, "/api/message/sticker/sticker_detail", json!({"sid":sid})).await {
        Ok(data) => match extract_detail_item(&data) {
            Some(item) => Json(json!({"ok":true,"item":item})).into_response(),
            None => failure(StatusCode::NOT_FOUND, "khong_tim_thay_sticker"),
        },
        Err(error) => upstream(error),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rest::{send_tests::setup, tests::send};
    use crate::zalo::crypto;

    #[tokio::test]
    async fn recommended_reads_packs_without_params_and_loads_details_in_pack_order() {
        use axum::{Router, routing::get, http::{HeaderMap, Uri}};
        use crate::{rest::{router_with_endpoints, tests::login_ok}, storage::write_private_atomic,
            test_support::{FakeZalo, Fixture}, zalo::http::ZaloEndpoints};

        const KEY: &str = "MDEyMzQ1Njc4OWFiY2RlZg==";
        fn query(uri: &Uri) -> std::collections::HashMap<String, String> {
            reqwest::Url::parse(&format!("http://fake.invalid{uri}")).unwrap().query_pairs().into_owned().collect()
        }
        async fn packs(uri: Uri, headers: HeaderMap) -> Json<Value> {
            let query = query(&uri);
            assert_eq!(headers["cookie"], "zpw_sek=fake-recommended-cookie");
            assert_eq!(query.len(), 2);
            assert_eq!((&query["zpw_ver"][..], &query["zpw_type"][..]), ("697", "24"));
            Json(json!({"error_code":0,"data":{"items":[
                {"id":3,"stickers":[{"id":8},{"id":9}]},{"id":4,"stickers":[{"id":10}]}
            ]}}))
        }
        async fn detail(uri: Uri, headers: HeaderMap) -> Json<Value> {
            let query = query(&uri);
            assert_eq!(headers["cookie"], "zpw_sek=fake-recommended-cookie");
            let body = crypto::postlogin(&json!({"data":query["params"]}), KEY).unwrap();
            let id = body["sid"].as_u64().unwrap();
            Json(json!({"error_code":0,"data":{"id":id,"url":format!("https://example.invalid/{id}.webp")}}))
        }
        let fake = FakeZalo::spawn(Router::new().route("/api/message/sticker/recommended", get(packs))
            .route("/api/message/sticker/sticker_detail", get(detail))).await;
        let root = Fixture::new();
        let session = json!({"uid":"fake-own","zpw_sek":"fake-recommended-cookie","zpw_enk":KEY,"client":"pc"});
        write_private_atomic(&root.0.join("session.json"), session.to_string().as_bytes()).unwrap();
        let app = router_with_endpoints(root.config(&[("ZALO_PC_WS","0")]).unwrap(), ZaloEndpoints::loopback(fake.addr));
        let cookie = login_ok(&app).await;
        let path = "/api/stickers/recommended";
        assert_eq!(send(&app, "GET", path, "", "").await.0, 401);
        assert_eq!(send(&app, "GET", &format!("{path}?account=unknown"), &cookie, "").await.0, 404);
        let (status, _, body) = send(&app, "GET", &format!("{path}?account=fake-own"), &cookie, "").await;
        assert_eq!(status, 200);
        assert_eq!(body, json!({"ok":true,"items":[
            {"id":"8","cate_id":"3","type":0,"text":"","url":"https://example.invalid/8.webp"},
            {"id":"10","cate_id":"4","type":0,"text":"","url":"https://example.invalid/10.webp"},
            {"id":"9","cate_id":"3","type":0,"text":"","url":"https://example.invalid/9.webp"}
        ]}));
    }

    #[tokio::test]
    async fn sticker_auth_validation_and_encrypted_requests() {
        let (app, _, _fake, capture, cookie) = setup().await;
        let search = "/api/stickers/search";
        let category = "/api/stickers/category/3";
        for path in [search, category] {
            assert_eq!(send(&app, "GET", path, "", "").await.0, 401);
            assert_eq!(send(&app, "GET", &format!("{path}?account=unknown"), &cookie, "").await.0, 404);
        }
        let result = send(&app, "GET", search, &cookie, "").await;
        assert_eq!((result.0, result.2), (400, json!({"ok":false,"error":"thieu q"})));
        assert!(capture.calls.lock().unwrap().is_empty());
        let fake_key = "MDEyMzQ1Njc4OWFiY2RlZg==";
        let data = json!({"items":[{"stickerId":8,"cateId":3,"type":2,"stickerWebpUrl":"https://example.invalid/8.webp"},{}]});
        *capture.reply.lock().unwrap() = Some((200, json!({"error_code":0,"data":
            crypto::session_encrypt(fake_key, &json!({"error_code":0,"data":data})).unwrap()})));
        for path in ["/api/stickers/search?q=%20fake%20", category] {
            let result = send(&app, "GET", path, &cookie, "").await;
            assert_eq!((result.0, result.2), (200, json!({"ok":true,"items":[
                {"id":"8","cate_id":"3","type":2,"text":"","url":"https://example.invalid/8.webp","webp_url":"https://example.invalid/8.webp"}]})));
        }
        let calls = capture.calls.lock().unwrap();
        assert_eq!(calls.as_slice(), [
            ("GET".into(), "/api/message/sticker/search".into(), json!({"keyword":"fake","limit":24,"srcType":0,"imei":"fake-device"})),
            ("GET".into(), "/api/message/sticker/category/sticker_detail".into(), json!({"cid":3})),
        ]);
    }

    #[tokio::test]
    async fn sticker_detail_endpoint_validates_and_normalizes() {
        let (app, _, _fake, capture, cookie) = setup().await;
        assert_eq!(send(&app, "GET", "/api/stickers/detail/8", "", "").await.0, 401);
        assert_eq!(
            send(&app, "GET", "/api/stickers/detail/8?account=unknown", &cookie, "").await.0,
            404
        );
        let invalid = send(&app, "GET", "/api/stickers/detail/not-a-num", &cookie, "").await;
        assert_eq!((invalid.0, invalid.2), (400, json!({"ok":false,"error":"stickerId phai la so"})));
        assert!(capture.calls.lock().unwrap().is_empty());

        let fake_key = "MDEyMzQ1Njc4OWFiY2RlZg==";
        let data = json!({"stickerId":8,"cateId":3,"type":2,"stickerWebpUrl":"https://example.invalid/8.webp"});
        *capture.reply.lock().unwrap() = Some((200, json!({"error_code":0,"data":
            crypto::session_encrypt(fake_key, &json!({"error_code":0,"data":data})).unwrap()})));
        let ok = send(&app, "GET", "/api/stickers/detail/8", &cookie, "").await;
        assert_eq!(
            (ok.0, ok.2),
            (200, json!({"ok":true,"item":{"id":"8","cate_id":"3","type":2,"text":"","url":"https://example.invalid/8.webp","webp_url":"https://example.invalid/8.webp"}}))
        );

        let calls = capture.calls.lock().unwrap();
        assert_eq!(
            calls.as_slice(),
            [("GET".into(), "/api/message/sticker/sticker_detail".into(), json!({"sid":8}))]
        );
    }

    #[test]
    fn normalize_prefers_animated_sprite_over_static_and_preserves_metadata() {
        let case1 = normalize(&json!({
            "stickerId": 42,
            "cateId": 7,
            "type": 3,
            "stickerWebpUrl": Value::Null,
            "stickerUrl": "https://api.zaloapp.com/api/emoticon/sticker/webpc?eid=42&size=130",
            "stickerSpriteUrl": "https://zalo-api.zadn.vn/api/emoticon/sprite?eid=42&size=130",
            "totalFrames": 12,
            "duration": 960
        })).unwrap();
        assert_eq!(case1, json!({
            "id": "42",
            "cate_id": "7",
            "type": 3,
            "text": "",
            "url": "https://zalo-api.zadn.vn/api/emoticon/sprite?eid=42&size=130",
            "sprite_url": "https://zalo-api.zadn.vn/api/emoticon/sprite?eid=42&size=130",
            "static_url": "https://api.zaloapp.com/api/emoticon/sticker/webpc?eid=42&size=130",
            "total_frames": 12,
            "duration": 960
        }));
        assert!(case1.get("webp_url").is_none());

        let case2 = normalize(&json!({
            "stickerId": 43,
            "cateId": 7,
            "type": 3,
            "stickerWebpUrl": "https://api.zaloapp.com/api/emoticon/sticker/webpc?eid=43&size=130",
            "stickerSpriteUrl": "https://zalo-api.zadn.vn/api/emoticon/sprite?eid=43&size=130",
            "totalFrames": 8,
            "duration": 640
        })).unwrap();
        assert_eq!(case2, json!({
            "id": "43",
            "cate_id": "7",
            "type": 3,
            "text": "",
            "url": "https://zalo-api.zadn.vn/api/emoticon/sprite?eid=43&size=130",
            "webp_url": "https://api.zaloapp.com/api/emoticon/sticker/webpc?eid=43&size=130",
            "sprite_url": "https://zalo-api.zadn.vn/api/emoticon/sprite?eid=43&size=130",
            "total_frames": 8,
            "duration": 640
        }));

        let case3 = normalize(&json!({
            "stickerId": 44,
            "cateId": 7,
            "type": 2,
            "stickerWebpUrl": "https://example.invalid/anim.webp",
            "stickerSpriteUrl": "https://zalo-api.zadn.vn/api/emoticon/sprite?eid=44&size=130",
            "stickerUrl": "https://api.zaloapp.com/api/emoticon/sticker/webpc?eid=44&size=130"
        })).unwrap();
        assert_eq!(case3, json!({
            "id": "44",
            "cate_id": "7",
            "type": 2,
            "text": "",
            "url": "https://example.invalid/anim.webp",
            "webp_url": "https://example.invalid/anim.webp",
            "sprite_url": "https://zalo-api.zadn.vn/api/emoticon/sprite?eid=44&size=130",
            "static_url": "https://api.zaloapp.com/api/emoticon/sticker/webpc?eid=44&size=130"
        }));
    }

    #[test]
    fn normalize_matches_zalo_pc_ext_webp_and_sprite_over_thumb() {
        let animated_webp = normalize(&json!({
            "id": 101,
            "cateId": 9,
            "type": 2,
            "ext": 2,
            "totalFrames": 0,
            "checksum": "abc123",
            "stickerWebpUrl": "https://api.zaloapp.com/api/emoticon/sticker/webpc?eid=101&size=130",
            "stickerSpriteUrl": "https://zalo-api.zadn.vn/api/emoticon/sprite?eid=101&size=130&ext=2"
        })).unwrap();
        assert_eq!(animated_webp["url"], "https://zalo-api.zadn.vn/api/emoticon/sprite?eid=101&size=130&ext=2");
        assert_eq!(animated_webp["ext"], 2);
        assert_eq!(animated_webp["checksum"], "abc123");
        assert_eq!(animated_webp["webp_url"], "https://api.zaloapp.com/api/emoticon/sticker/webpc?eid=101&size=130");
        assert!(animated_webp.get("total_frames").is_none());

        let sprite_sheet = normalize(&json!({
            "stickerId": 102,
            "catId": 9,
            "type": 3,
            "ext": 0,
            "totalFrames": 16,
            "duration": 100,
            "stickerWebpUrl": "https://zalo-api.zadn.vn/emoticon/thumb/102.webp",
            "stickerSpriteUrl": "https://zalo-api.zadn.vn/api/emoticon/sprite?eid=102&size=130"
        })).unwrap();
        assert_eq!(sprite_sheet["cate_id"], "9");
        assert_eq!(sprite_sheet["url"], "https://zalo-api.zadn.vn/api/emoticon/sprite?eid=102&size=130");
        assert_eq!(sprite_sheet["ext"], 0);
        assert_eq!(sprite_sheet["total_frames"], 16);
        assert_eq!(sprite_sheet["duration"], 100);

        let static_sticker = normalize(&json!({
            "stickerId": 103,
            "cateId": 9,
            "type": 1,
            "ext": 0,
            "totalFrames": 1,
            "stickerWebpUrl": "https://zalo-api.zadn.vn/emoticon/static/103.webp",
            "stickerSpriteUrl": "https://zalo-api.zadn.vn/api/emoticon/sprite?eid=103&size=130"
        })).unwrap();
        assert_eq!(static_sticker["url"], "https://zalo-api.zadn.vn/emoticon/static/103.webp");
        assert_eq!(static_sticker["ext"], 0);

        let type_7_sprite = normalize(&json!({
            "stickerId": 1111,
            "cateId": 50,
            "type": 7,
            "ext": 0,
            "totalFrames": 0,
            "stickerWebpUrl": "https://api.zaloapp.com/api/emoticon/sticker/webpc?eid=1111&size=130",
            "stickerSpriteUrl": "https://zalo-api.zadn.vn/api/emoticon/sprite?eid=1111&size=130"
        })).unwrap();
        assert_eq!(type_7_sprite["url"], "https://zalo-api.zadn.vn/api/emoticon/sprite?eid=1111&size=130");

        let type_7_ext2_sprite = normalize(&json!({
            "stickerId": 34838,
            "cateId": 11190,
            "type": 7,
            "ext": 0,
            "totalFrames": 0,
            "stickerWebpUrl": "https://api.zaloapp.com/api/emoticon/sticker/webpc?eid=34838&size=130",
            "stickerSpriteUrl": "https://zalo-api.zadn.vn/api/emoticon/sprite?eid=34838&size=130&ext=2"
        })).unwrap();
        assert_eq!(type_7_ext2_sprite["url"], "https://zalo-api.zadn.vn/api/emoticon/sprite?eid=34838&size=130&ext=2");
    }

    #[tokio::test]
    async fn mobile_sticker_routes_end_to_end_without_pc_requests() {
        use std::{sync::Mutex, time::Duration};
        use axum::{Router, routing::get};
        use super::super::mobile_test_harness::{
            FakeSocketReply, seed_mobile_account, session_with_fake_socket_and_http,
            spawn_fake_mobile_http, spawn_fake_mobile_socket,
        };
        use super::super::mobile_timeline_tests::sample_mobile_session;
        use super::super::{router_with_endpoints, tests::login_ok};
        use crate::{
            mobile::{
                crypto::decrypt_zcid_params,
                sticker_ops::*,
            },
            test_support::{FakeZalo, Fixture},
            zalo::http::ZaloEndpoints,
        };

        let pc_calls: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
        let pc_calls_srv = Arc::clone(&pc_calls);
        let fake_pc = FakeZalo::spawn(Router::new().fallback(move |req: Request| {
            let pc_calls_srv = Arc::clone(&pc_calls_srv);
            async move {
                pc_calls_srv.lock().unwrap().push(req.uri().to_string());
                Json(json!({"error_code": 0, "data": {}}))
            }
        }))
        .await;

        let fake_cdn = FakeZalo::spawn(Router::new().route(
            "/api/emoticon/sticker",
            get(|req: Request| async move {
                let url = reqwest::Url::parse(&format!("http://fake.invalid{}", req.uri())).unwrap();
                let eid: i32 = url
                    .query_pairs()
                    .find(|(k, _)| k == "eid")
                    .and_then(|(_, v)| v.parse::<i32>().ok())
                    .unwrap_or(0_i32);
                if eid == 502_i32 || eid == 503_i32 {
                    let mut buf = Vec::with_capacity(20);
                    buf.extend_from_slice(&20_000_i32.to_le_bytes());
                    buf.extend_from_slice(&10_i32.to_le_bytes());
                    buf.extend_from_slice(&eid.to_le_bytes());
                    buf.extend_from_slice(&3_i32.to_le_bytes());
                    buf.extend_from_slice(b"WEBP");
                    (StatusCode::OK, buf).into_response()
                } else {
                    (StatusCode::NOT_FOUND, "not found").into_response()
                }
            }),
        ))
        .await;

        let zcid = sample_mobile_session(100).zcid;
        let zcid_srv = zcid.clone();
        let (fake_http, http_calls) = spawn_fake_mobile_http(&zcid, move |path, query, _post| {
            if path == "/api/message/sticker/sticker_detail" {
                let dec = decrypt_zcid_params(query.get("data").unwrap(), &zcid_srv).unwrap();
                let sid = dec["sid"].as_i64().unwrap();
                if sid == 504_i64 {
                    (
                        StatusCode::OK,
                        json!({
                            "error_code": 0,
                            "data": {
                                "sid": 504,
                                "cid": 40,
                                "type": 2,
                                "stickerWebpUrl": "https://cdn.example.invalid/504.webp"
                            }
                        }),
                    )
                } else {
                    (StatusCode::OK, json!({"error_code": 0, "data": {}}))
                }
            } else {
                (StatusCode::NOT_FOUND, json!({"error_code": 404}))
            }
        })
        .await;

        let replies = vec![
            // 1. search?q=cat (1480/4)
            FakeSocketReply::Json(json!({
                "error_code": 0,
                "data": {
                    "stickers": [
                        {
                            "sid": 501,
                            "cid": 10,
                            "type": 2,
                            "text": "cat",
                            "stickerWebpUrl": "https://cdn.example.invalid/501.webp"
                        },
                        {
                            "sid": 502,
                            "cid": 10,
                            "type": 3
                        }
                    ]
                }
            })),
            // 2. recommended (176/1)
            FakeSocketReply::Json(json!({
                "error_code": 0,
                "data": {
                    "items": [
                        { "id": 20, "stickers": [{ "id": 503, "type": 1 }] }
                    ]
                }
            })),
            // 3. category/30 -> 175/0 + 172/4
            FakeSocketReply::Json(json!({
                "error_code": 0,
                "data": { "cate": { "id": 30, "name": "Pack 30" } }
            })),
            FakeSocketReply::Json(json!({
                "error_code": 0,
                "data": {
                    "list": [
                        {
                            "sid": 601,
                            "cid": 30,
                            "type": 7,
                            "stickerSpriteUrl": "https://cdn.example.invalid/sprite/601.webp"
                        }
                    ]
                }
            })),
        ];

        let (sock_port, fake_sock) = spawn_fake_mobile_socket(100, replies).await;
        let http_base = format!("http://{}", fake_http.addr);
        let cdn_base = format!("http://{}", fake_cdn.addr);
        let mut session = session_with_fake_socket_and_http(100, sock_port, Some(&http_base), &["suggest_sticker"]);
        session.service_hosts.insert("stickers_download".into(), cdn_base.clone());

        let root = Fixture::new();
        seed_mobile_account(&root, session);
        let app = router_with_endpoints(
            root.config(&[("ZALO_PC_WS", "0")]).unwrap(),
            ZaloEndpoints::loopback(fake_pc.addr),
        );
        let cookie = login_ok(&app).await;

        // Auth + validation checks
        assert_eq!(send(&app, "GET", "/api/stickers/search?q=cat", "", "").await.0, 401);
        let bad_q = send(&app, "GET", "/api/stickers/search", &cookie, "").await;
        assert_eq!((bad_q.0, bad_q.2), (400, json!({"ok":false,"error":"thieu q"})));
        assert_eq!(send(&app, "GET", "/api/stickers/category/bad", &cookie, "").await.0, 400);
        assert_eq!(send(&app, "GET", "/api/stickers/detail/bad", &cookie, "").await.0, 400);

        // 1. search
        let (c, _, body) = send(&app, "GET", "/api/stickers/search?q=cat", &cookie, "").await;
        assert_eq!(c, 200, "{body}");
        assert_eq!(body["ok"], true);
        let items = body["items"].as_array().unwrap();
        assert_eq!(items.len(), 2);
        assert_eq!(items[0]["id"], "501");
        assert_eq!(items[0]["cate_id"], "10");
        assert_eq!(items[0]["url"], "https://cdn.example.invalid/501.webp");
        assert_eq!(items[1]["id"], "502");
        assert_eq!(items[1]["url"], format!("{cdn_base}/api/emoticon/sticker?eid=502&size=130"));

        // 2. recommended
        let (c, _, body) = send(&app, "GET", "/api/stickers/recommended", &cookie, "").await;
        assert_eq!(c, 200, "{body}");
        assert_eq!(body["ok"], true);
        assert_eq!(body["items"][0]["id"], "503");
        assert_eq!(body["items"][0]["cate_id"], "10");
        assert_eq!(body["items"][0]["url"], format!("{cdn_base}/api/emoticon/sticker?eid=503&size=130"));

        // 3. category
        let (c, _, body) = send(&app, "GET", "/api/stickers/category/30", &cookie, "").await;
        assert_eq!(c, 200, "{body}");
        assert_eq!(body, json!({
            "ok": true,
            "items": [{
                "id": "601",
                "cate_id": "30",
                "type": 7,
                "text": "",
                "url": "https://cdn.example.invalid/sprite/601.webp",
                "sprite_url": "https://cdn.example.invalid/sprite/601.webp"
            }]
        }));

        // 4. detail (200 via suggest_sticker fallback + 404 when empty)
        let (c, _, body) = send(&app, "GET", "/api/stickers/detail/504", &cookie, "").await;
        assert_eq!(c, 200, "{body}");
        assert_eq!(body, json!({
            "ok": true,
            "item": {
                "id": "504",
                "cate_id": "40",
                "type": 2,
                "text": "",
                "url": "https://cdn.example.invalid/504.webp",
                "webp_url": "https://cdn.example.invalid/504.webp"
            }
        }));
        let (c404, _, body404) = send(&app, "GET", "/api/stickers/detail/999", &cookie, "").await;
        assert_eq!(c404, 404, "{body404}");
        assert_eq!(body404["error"], "khong_tim_thay_sticker");

        // Logout & verify recorded socket + HTTP + zero PC calls
        let (lc, _, lb) = send(&app, "POST", "/api/mobile/logout", &cookie, "{}").await;
        assert_eq!(lc, 200, "{lb}");
        tokio::time::timeout(Duration::from_secs(5), fake_sock.peer).await.unwrap().unwrap();

        let cmds: Vec<(i16, i8)> = fake_sock.recorded.lock().unwrap().iter().map(|c| (c.cmd, c.sub_cmd)).collect();
        assert_eq!(cmds, vec![
            (CMD_STICKER_SEARCH_COMPLETE, SUBCMD_STICKER_SEARCH_COMPLETE),
            (CMD_RECOMMENDED_STICKERS, SUBCMD_RECOMMENDED_STICKERS),
            (CMD_STICKER_CATEGORY_INFO, SUBCMD_STICKER_CATEGORY_INFO),
            (CMD_STICKER_CATEGORY_LIST, SUBCMD_STICKER_CATEGORY_LIST),
        ]);
        assert!(http_calls.lock().unwrap().iter().any(|c| c.path == "/api/message/sticker/sticker_detail"));
        assert!(pc_calls.lock().unwrap().is_empty(), "expected zero PC requests, got {:?}", *pc_calls.lock().unwrap());
    }

    #[tokio::test]
    async fn mobile_sticker_real_wire_shapes_and_validation() {
        use std::{sync::Mutex, time::Duration};
        use axum::{Router, routing::get};
        use super::super::mobile_test_harness::{
            FakeSocketReply, seed_mobile_account, session_with_fake_socket_and_http,
            spawn_fake_mobile_http, spawn_fake_mobile_socket,
        };
        use super::super::mobile_timeline_tests::sample_mobile_session;
        use super::super::{router, tests::login_ok};
        use crate::{
            mobile::crypto::decrypt_zcid_params,
            test_support::{FakeZalo, Fixture},
        };

        let seen_sids: Arc<Mutex<Vec<i32>>> = Arc::new(Mutex::new(Vec::new()));
        let seen_sids_cdn = Arc::clone(&seen_sids);
        let fake_cdn = FakeZalo::spawn(Router::new().route(
            "/api/emoticon/sticker",
            get(move |req: Request| {
                let seen_sids_cdn = Arc::clone(&seen_sids_cdn);
                async move {
                    let url = reqwest::Url::parse(&format!("http://fake.invalid{}", req.uri())).unwrap();
                    let eid: i32 = url
                        .query_pairs()
                        .find(|(k, _)| k == "eid")
                        .and_then(|(_, v)| v.parse::<i32>().ok())
                        .unwrap_or(0_i32);
                    seen_sids_cdn.lock().unwrap().push(eid);
                    if eid == 702_i32 || eid == 902_i32 {
                        let mut buf = Vec::with_capacity(20);
                        buf.extend_from_slice(&20_000_i32.to_le_bytes());
                        buf.extend_from_slice(&30_i32.to_le_bytes());
                        buf.extend_from_slice(&eid.to_le_bytes());
                        buf.extend_from_slice(&2_i32.to_le_bytes());
                        buf.extend_from_slice(b"WEBP");
                        (StatusCode::OK, buf).into_response()
                    } else {
                        (StatusCode::NOT_FOUND, "not found").into_response()
                    }
                }
            }),
        ))
        .await;

        let zcid = sample_mobile_session(100).zcid;
        let zcid_srv = zcid.clone();
        let seen_sids_http = Arc::clone(&seen_sids);
        let (fake_http, _http_calls) = spawn_fake_mobile_http(&zcid, move |path, query, _post| {
            if path == "/api/message/sticker/sticker_detail" {
                let dec = decrypt_zcid_params(query.get("data").unwrap(), &zcid_srv).unwrap();
                let sid = dec["sid"].as_i64().unwrap() as i32;
                seen_sids_http.lock().unwrap().push(sid);
                (StatusCode::OK, json!({"error_code": 0, "data": {}}))
            } else {
                (StatusCode::NOT_FOUND, json!({"error_code": 404}))
            }
        })
        .await;

        let replies = vec![
            // 1. search?q=cvm (1480/4) -> data.content[].content wrapper with thumbUrl / uri
            FakeSocketReply::Json(json!({
                "error_code": 0,
                "data": {
                    "content": [
                        {
                            "type": 2,
                            "cateId": 12,
                            "content": {
                                "id": 801,
                                "thumbUrl": "https://cdn.example.invalid/801_thumb.webp"
                            }
                        },
                        {
                            "type": 3,
                            "content": {
                                "sid": 802,
                                "cid": 13,
                                "uri": "https://cdn.example.invalid/802.webp"
                            }
                        }
                    ]
                }
            })),
            // 2. recommended (176/1) -> coo category packs without stickers -> 175/0 + 172/4
            FakeSocketReply::Json(json!({
                "error_code": 0,
                "data": [
                    {"id": 30, "name": "Pack 30"}
                ]
            })),
            FakeSocketReply::Json(json!({
                "error_code": 0,
                "data": {"cate": {"id": 30, "name": "Pack 30"}}
            })),
            FakeSocketReply::Json(json!({
                "error_code": 0,
                "data": {
                    "list": [
                        {
                            "id": 901,
                            "type": 2,
                            "thumbUrl": "https://cdn.example.invalid/901_thumb.webp"
                        }
                    ]
                }
            })),
            // 3. recommended (176/1) -> stickerPromote array with positive sid 702 under pack id 31
            FakeSocketReply::Json(json!({
                "error_code": 0,
                "data": {
                    "items": [
                        {"id": 31, "stickerPromote": [702]}
                    ]
                }
            })),
            // 4. category/30 -> 175/0 + 172/4 soo items (one with thumbUrl, one needing CDN fallback)
            FakeSocketReply::Json(json!({
                "error_code": 0,
                "data": {"cate": {"id": 30, "name": "Pack 30"}}
            })),
            FakeSocketReply::Json(json!({
                "error_code": 0,
                "data": {
                    "list": [
                        {
                            "id": 901,
                            "type": 2,
                            "thumbUrl": "https://cdn.example.invalid/901_thumb.webp"
                        },
                        {
                            "id": 902,
                            "cid": 30,
                            "type": 2
                        }
                    ]
                }
            })),
        ];

        let (sock_port, fake_sock) = spawn_fake_mobile_socket(100, replies).await;
        let http_base = format!("http://{}", fake_http.addr);
        let cdn_base = format!("http://{}", fake_cdn.addr);
        let mut session = session_with_fake_socket_and_http(100, sock_port, Some(&http_base), &["suggest_sticker"]);
        session.service_hosts.insert("stickers_download".into(), cdn_base.clone());

        let root = Fixture::new();
        seed_mobile_account(&root, session);
        let app = router(root.config(&[("ZALO_PC_WS", "0")]).unwrap());
        let cookie = login_ok(&app).await;

        // cate_id <= 0 validation
        for bad_path in ["/api/stickers/category/0", "/api/stickers/category/-5"] {
            let (st, _, b) = send(&app, "GET", bad_path, &cookie, "").await;
            assert_eq!((st, b), (400, json!({"ok": false, "error": "cate_id khong hop le"})));
        }

        // 1. search with 1480/4 data.content[].content wrapper + thumbUrl/uri
        let (c, _, body) = send(&app, "GET", "/api/stickers/search?q=cvm", &cookie, "").await;
        assert_eq!(c, 200, "{body}");
        assert_eq!(body["items"].as_array().unwrap().len(), 2);
        assert_eq!(body["items"][0]["id"], "801");
        assert_eq!(body["items"][0]["cate_id"], "12");
        assert_eq!(body["items"][0]["type"], 2);
        assert_eq!(body["items"][0]["url"], "https://cdn.example.invalid/801_thumb.webp");
        assert_eq!(body["items"][1]["id"], "802");
        assert_eq!(body["items"][1]["cate_id"], "13");
        assert_eq!(body["items"][1]["url"], "https://cdn.example.invalid/802.webp");

        // 2. recommended with coo category pack -> fetches 175/0 + 172/4, never treats cate_id=30 as sid
        let (c, _, body) = send(&app, "GET", "/api/stickers/recommended", &cookie, "").await;
        assert_eq!(c, 200, "{body}");
        assert_eq!(body["items"].as_array().unwrap().len(), 1);
        assert_eq!(body["items"][0]["id"], "901");
        assert_eq!(body["items"][0]["cate_id"], "30");
        assert_eq!(body["items"][0]["url"], "https://cdn.example.invalid/901_thumb.webp");

        // 3. recommended with stickerPromote -> fetches sid=702, never treats pack id=31 as sid
        let (c, _, body) = send(&app, "GET", "/api/stickers/recommended", &cookie, "").await;
        assert_eq!(c, 200, "{body}");
        assert_eq!(body["items"].as_array().unwrap().len(), 1);
        assert_eq!(body["items"][0]["id"], "702");
        assert_eq!(body["items"][0]["url"], format!("{cdn_base}/api/emoticon/sticker?eid=702&size=130"));

        // 4. category/30 -> soo items with thumbUrl + CDN fallback via with_urls_mobile
        let (c, _, body) = send(&app, "GET", "/api/stickers/category/30", &cookie, "").await;
        assert_eq!(c, 200, "{body}");
        let cat_items = body["items"].as_array().unwrap();
        assert_eq!(cat_items.len(), 2);
        assert_eq!(cat_items[0]["id"], "901");
        assert_eq!(cat_items[0]["url"], "https://cdn.example.invalid/901_thumb.webp");
        assert_eq!(cat_items[1]["id"], "902");
        assert_eq!(cat_items[1]["url"], format!("{cdn_base}/api/emoticon/sticker?eid=902&size=130"));

        let sids = seen_sids.lock().unwrap().clone();
        assert!(!sids.contains(&30_i32), "cate_id 30 must never be passed as sid: {sids:?}");
        assert!(!sids.contains(&31_i32), "cate_id 31 must never be passed as sid: {sids:?}");

        let (lc, _, lb) = send(&app, "POST", "/api/mobile/logout", &cookie, "{}").await;
        assert_eq!(lc, 200, "{lb}");
        tokio::time::timeout(Duration::from_secs(5), fake_sock.peer).await.unwrap().unwrap();
    }
}
