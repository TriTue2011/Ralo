use std::{sync::Arc, time::Duration};

use axum::{Json, extract::{Path, Request, State}, http::StatusCode, response::{IntoResponse, Response}};
use serde_json::{Value, json};

use super::{App, m7_account, send};
use crate::zalo::voice2text::request_id;

fn result(req_id: Option<&str>, item: Option<Value>) -> Response {
    let done = item.is_some();
    let mut body = item.unwrap_or_else(|| json!({}));
    body["ok"] = json!(true);
    body["done"] = json!(done);
    if let Some(req_id) = req_id { body["req_id"] = json!(req_id); }
    Json(body).into_response()
}

pub(super) async fn get(State(app): State<Arc<App>>, Path(id): Path<String>, request: Request) -> Response {
    let receive = match m7_account::receiving(&app, &request) { Ok(value) => value, Err(error) => return error };
    result(None, receive.ingress.voice2text.get(&id))
}

pub(super) async fn start(State(app): State<Arc<App>>, request: Request) -> Response {
    let receive = match send::receiving(&app, &request) { Ok(value) => value, Err(error) => return error };
    let body = match send::body(request).await { Ok(body) => body, Err(error) => return error };
    let url = body["url"].as_str().unwrap_or("").trim();
    let valid = (url.starts_with("http://") || url.starts_with("https://"))
        && reqwest::Url::parse(url).is_ok_and(|url| url.host_str().is_some());
    if !valid {
        return (StatusCode::BAD_REQUEST, Json(json!({"ok":false,"error":"can url tep ghi am (http/https)"}))).into_response();
    }
    let wait = body["wait"].as_f64().or_else(|| body["wait"].as_str()?.trim().parse::<f64>().ok())
        .filter(|wait| !wait.is_nan()).unwrap_or(0.0).clamp(0.0, 60.0);
    let data = match receive.chat.request_voice2text(url).await {
        Ok(data) => data, Err(error) => return send::upstream(error),
    };
    let Some(id) = request_id(&data, 0) else {
        return (StatusCode::BAD_GATEWAY, Json(json!({"ok":false,"error":"may chu khong tra req_id"}))).into_response();
    };
    let results = &receive.ingress.voice2text;
    let item = if wait == 0.0 { results.get(&id) } else { results.wait(&id, Duration::from_secs_f64(wait)).await };
    result(Some(&id), item)
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicBool, Ordering};

    use axum::{Router, extract::State, http::HeaderMap, routing::{get, post}};

    use super::*;
    use crate::{accounts::Accounts, rest::{router_with_endpoints, tests::{login_ok, send}},
        storage::write_private_atomic, test_support::{FakeZalo, Fixture}, zalo::{crypto, http::ZaloEndpoints}};

    const KEY: &str = "MDEyMzQ1Njc4OWFiY2RlZg==";

    async fn submit(State(ready): State<Arc<AtomicBool>>, headers: HeaderMap, wire: String) -> Json<Value> {
        assert_eq!(headers["cookie"], "zpw_sek=fake-two");
        let form = reqwest::Url::parse(&format!("http://fake.invalid/?{wire}")).unwrap();
        let encoded = form.query_pairs().find(|(name, _)| name == "params").unwrap().1;
        let body = crypto::postlogin(&json!({"data":encoded}), KEY).unwrap();
        if body == json!({"url":"https://example.invalid/missing.aac"}) {
            return Json(json!({"error_code":0,"data":{}}));
        }
        assert_eq!(body,json!({"url":"https://example.invalid/fake.aac"}));
        ready.store(true, Ordering::Release);
        let reply = crypto::session_encrypt(KEY, &json!({"error_code":0,"data":{"payload":{"req_id":"fake-req"}}})).unwrap();
        Json(json!({"error_code":0,"data":reply}))
    }

    async fn ctrl(State(ready): State<Arc<AtomicBool>>, headers: HeaderMap) -> Json<Value> {
        let data = if headers["cookie"] == "zpw_sek=fake-two" && ready.load(Ordering::Acquire) {
            json!({"controls":[{"content":{"act_type":"voice2text","data":
                r#"{"req_id":"fake-req","content":"fake transcript","err":"0"}"#}}]})
        } else { json!({}) };
        Json(json!({"error_code":0,"data":data}))
    }

    #[tokio::test]
    async fn voice2text_submits_encrypted_url_and_waits_for_only_selected_account() {
        let ready = Arc::new(AtomicBool::new(false));
        let fake = FakeZalo::spawn(Router::new().route("/api/aifeatures/voice2text", post(submit))
            .route("/ctrl/", get(ctrl)).with_state(ready.clone())).await;
        let root = Fixture::new();
        let second = Accounts::open(&root.0, None).prepare_additional("two").unwrap();
        for (dir, uid) in [(&root.0,"one"), (&second,"two")] {
            let session = json!({"uid":uid,"zpw_sek":format!("fake-{uid}"),"zpw_enk":KEY,"client":"pc",
                "service_map":{"ai_features":["tt-ai-features-wpa.chat.zalo.me"]},
                "poll_ctl_urls":[format!("http://{}/ctrl", fake.addr)]});
            write_private_atomic(&dir.join("session.json"), session.to_string().as_bytes()).unwrap();
        }
        let app = router_with_endpoints(root.config(&[("ZALO_PC_WS","0")]).unwrap(),ZaloEndpoints::loopback(fake.addr));
        let cookie = login_ok(&app).await;
        let query = "/api/voice2text/fake-req";
        for (method, path) in [("GET",query),("POST","/api/voice2text")] {
            assert_eq!(send(&app, method, path, "", "{}").await.0, 401);
            assert_eq!(send(&app, method, &format!("{path}?account=unknown"), &cookie, "{}").await.0, 404);
        }
        let path = "/api/voice2text?account=two";
        assert_eq!(send(&app,"POST",path,&cookie,r#"{"url":"file:///fake"}"#).await.0,400);
        assert_eq!(send(&app,"POST",path,&cookie,r#"{"url":"https://example.invalid/missing.aac"}"#).await.2,
            json!({"ok":false,"error":"may chu khong tra req_id"}));
        let (status, _, result) = send(&app,"POST",path,&cookie,r#"{"url":"https://example.invalid/fake.aac","wait":4}"#).await;
        assert_eq!(status,200);
        let expected = json!({"ok":true,"done":true,"text":"fake transcript","error":null,"at":result["at"]});
        assert!(result["at"].is_u64());
        assert_eq!(result["req_id"],"fake-req");
        assert_eq!(send(&app,"GET",&format!("{query}?account=two"),&cookie,"").await.2, expected);
        assert_eq!(send(&app,"GET",&format!("{query}?account=one"),&cookie,"").await.2, json!({"ok":true,"done":false}));
    }
}
