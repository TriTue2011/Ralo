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
    let id = cursor::text(item.get("id").or_else(|| item.get("sticker_id")).unwrap_or(&item["stickerId"]));
    if id.is_empty() {
        return None;
    }
    let webp_url = pick_str(item, &["stickerWebpUrl", "webp_url"]);
    let sprite_url = pick_str(item, &["stickerSpriteUrl", "sprite_url"]);
    let gif_url = pick_str(item, &["stickerGifUrl", "gif_url"]);
    let static_url = pick_str(item, &["stickerUrl", "static_url"]);
    let raw_url = pick_str(item, &["url"]);
    let total_frames = pick_u64(item, &["totalFrames", "total_frames", "frames"]);
    let duration = pick_u64(item, &["duration"]);
    let ext = pick_opt_u64(item, &["ext"]);
    let fkey = pick_opt_u64(item, &["fkey"]);
    let source = pick_opt_u64(item, &["source"]);
    let checksum = pick_str(item, &["checksum"]);
    let version = pick_opt_u64(item, &["version"]);
    let stype_num = pick_opt_u64(item, &["type", "stickerType", "sticker_type"]);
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
    let category = cursor::text(
        item.get("cateId")
            .or_else(|| item.get("cate_id"))
            .or_else(|| item.get("catId"))
            .unwrap_or(&item["cat_id"]),
    );
    let mut out = json!({"id":id,"cate_id":category,"type":item.get("type").cloned().unwrap_or(json!(0)),
        "text":item.get("text").cloned().unwrap_or(json!("")),"url":url});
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

pub(super) async fn search(State(app): State<Arc<App>>, request: Request) -> Response {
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

pub(super) async fn recommended(State(app): State<Arc<App>>, request: Request) -> Response {
    let receive = match m7_account::receiving(&app, &request) { Ok(value) => value, Err(response) => return response };
    let chat = &receive.chat;
    let result = match chat.get_without_params(HOST, "/api/message/sticker/recommended").await {
        Ok(value) => value, Err(error) => return upstream(error),
    };
    let packs = list(&result, 0);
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
    let items = with_urls(chat, if flat.is_empty() { packs } else { &flat }).await;
    Json(json!({"ok":true,"items":items})).into_response()
}

pub(super) async fn category(State(app): State<Arc<App>>, Path(id): Path<String>, request: Request) -> Response {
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
    let receive = match m7_account::receiving(&app, &request) { Ok(value) => value, Err(response) => return response };
    let Ok(sid) = id.trim().parse::<u64>() else {
        return failure(StatusCode::BAD_REQUEST, "stickerId phai la so");
    };
    match receive.chat.request(false, HOST, "/api/message/sticker/sticker_detail", json!({"sid":sid})).await {
        Ok(data) => {
            let item = if data.is_object() { normalize(&data).filter(|item| item["url"] != "") } else { None }
                .or_else(|| list(&data, 0).iter().filter_map(normalize).find(|item| item["url"] != ""));
            match item {
                Some(item) => Json(json!({"ok":true,"item":item})).into_response(),
                None => failure(StatusCode::NOT_FOUND, "khong_tim_thay_sticker"),
            }
        }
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
}
