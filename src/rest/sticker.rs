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

fn normalize(item: &Value) -> Option<Value> {
    let id = cursor::text(item.get("id").or_else(|| item.get("sticker_id")).unwrap_or(&item["stickerId"]));
    if id.is_empty() {
        return None;
    }
    let url = ["stickerWebpUrl", "stickerUrl", "stickerSpriteUrl", "url"].into_iter()
        .find_map(|key| item[key].as_str().filter(|url| !url.is_empty())).unwrap_or("");
    let category = cursor::text(item.get("cateId").unwrap_or(&item["cate_id"]));
    Some(json!({"id":id,"cate_id":category,"type":item.get("type").cloned().unwrap_or(json!(0)),
        "text":item.get("text").cloned().unwrap_or(json!("")),"url":url}))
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
                {"id":"8","cate_id":"3","type":2,"text":"","url":"https://example.invalid/8.webp"}]})));
        }
        let calls = capture.calls.lock().unwrap();
        assert_eq!(calls.as_slice(), [
            ("GET".into(), "/api/message/sticker/search".into(), json!({"keyword":"fake","limit":24,"srcType":0,"imei":"fake-device"})),
            ("GET".into(), "/api/message/sticker/category/sticker_detail".into(), json!({"cid":3})),
        ]);
    }
}
