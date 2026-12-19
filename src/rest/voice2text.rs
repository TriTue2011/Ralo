use std::{sync::Arc, time::Duration};

use axum::{Json, extract::{Path, Request, State}, http::StatusCode, response::{IntoResponse, Response}};
use serde_json::{Value, json};

use super::{App, account_mode, authenticated, error, m7_account, send};
use crate::{
    accounts::SessionMode,
    ingress::Ingress,
    mobile::{
        login::MobileError,
        msg_ops::{
            CMD_VOICE2TEXT, SUBCMD_VOICE2TEXT, VOICE2TEXT_HTTP_FALLBACK_PATH,
            VOICE2TEXT_TIMEOUT_MS, Voice2TextReply, build_voice2text_params,
            parse_voice2text_response,
        },
        personal::http_post_encrypted_hosts,
        session::MobileSession,
        svc_common::check_inner_code,
    },
    zalo::voice2text::request_id,
};

enum Voice2TextFail {
    Mobile(u64, MobileError),
    BadReply(String),
}

impl Voice2TextFail {
    fn message(&self) -> String {
        match self {
            Self::Mobile(_, err) => err.to_string(),
            Self::BadReply(msg) => msg.clone(),
        }
    }

    async fn into_response(self, app: &App) -> Response {
        match self {
            Self::Mobile(session_gen, err) => {
                super::svc::mobile_common::mobile_error_response(app, session_gen, err).await
            }
            Self::BadReply(msg) => (
                StatusCode::BAD_GATEWAY,
                Json(json!({"ok": false, "error": msg})),
            )
                .into_response(),
        }
    }
}

fn record_and_emit(
    ingress: &Ingress,
    req_id: &str,
    text: &str,
    err: Value,
    asr: Option<&Value>,
) {
    if let Some(mut payload) = ingress
        .voice2text
        .record(&json!({"req_id": req_id, "text": text, "err": err}))
    {
        payload["event"] = json!("voice2text");
        payload["type"] = json!("voice2text.result");
        payload["account_id"] = json!(ingress.own_uid());
        payload["account"] = json!(ingress.own_uid());
        payload["sent_at"] = json!(crate::auth::now() as u64);
        if let Some(a) = asr {
            payload["asr"] = a.clone();
        }
        ingress.hooks.enqueue("message", payload);
    }
}

fn is_missing_socket_precondition(session: &MobileSession, err: &MobileError) -> bool {
    let MobileError::SafetyGate(msg) = err else {
        return false;
    };
    let missing_keyset = !session.has_valid_key_set()
        && !session.can_refresh_key_set()
        && (msg.contains("keySet") || msg.contains("key_set_id") || msg.contains("key_set_value"));
    let missing_endpoints =
        session.effective_socket_endpoints().is_empty() && msg.contains("socket endpoints");
    missing_keyset || missing_endpoints
}

async fn execute_mobile_voice2text(
    app: &App,
    session_gen: u64,
    session: &MobileSession,
    url: &str,
    file_id: i64,
    lang: u8,
    params: Vec<u8>,
) -> Result<Voice2TextReply, Voice2TextFail> {
    let data = match super::svc::mobile_common::socket_call_unwrapped_timeout(
        app,
        session_gen,
        CMD_VOICE2TEXT,
        SUBCMD_VOICE2TEXT,
        params,
        Duration::from_millis(VOICE2TEXT_TIMEOUT_MS),
    )
    .await
    {
        Ok((resp_gen, val)) => {
            check_inner_code(&val).map_err(|err| Voice2TextFail::Mobile(resp_gen, err))?;
            val
        }
        Err((err_gen, err))
            if matches!(err, MobileError::Transport(_) | MobileError::Timeout(_))
                || is_missing_socket_precondition(session, &err) =>
        {
            let mut hosts = session.resolved_service_hosts(
                &["voice2text", "voice_to_text", "speech", "asr"],
                &[],
            );
            if cfg!(test)
                && hosts
                    .iter()
                    .any(|u| crate::mobile::service_map::is_loopback_http_url(u))
            {
                hosts.retain(|u| {
                    !u.starts_with("https://")
                        || crate::mobile::service_map::is_loopback_http_url(u)
                });
            }
            if hosts.is_empty() {
                return Err(Voice2TextFail::Mobile(err_gen, err));
            }
            let client = app
                .zalo
                .mobile
                .http_client()
                .map_err(|e| Voice2TextFail::Mobile(session_gen, e))?;
            let val = http_post_encrypted_hosts(
                &client,
                session,
                None,
                &hosts,
                VOICE2TEXT_HTTP_FALLBACK_PATH,
                &json!({"url": url, "fileId": file_id, "lang": lang}),
            )
            .await
            .map_err(|e| Voice2TextFail::Mobile(session_gen, e))?;
            check_inner_code(&val).map_err(|e| Voice2TextFail::Mobile(session_gen, e))?;
            val
        }
        Err((err_gen, err)) => return Err(Voice2TextFail::Mobile(err_gen, err)),
    };
    parse_voice2text_response(&data, file_id)
        .map_err(|e| Voice2TextFail::BadReply(e.to_string()))
}

fn result(req_id: Option<&str>, item: Option<Value>) -> Response {
    let done = item.is_some();
    let mut body = item.unwrap_or_else(|| json!({}));
    body["ok"] = json!(true);
    body["done"] = json!(done);
    if let Some(req_id) = req_id { body["req_id"] = json!(req_id); }
    Json(body).into_response()
}

fn mobile_get(app: &App, id: &str, request: &Request) -> Response {
    if !authenticated(app, request.headers()) {
        return error(StatusCode::UNAUTHORIZED, "chua_dang_nhap_app");
    }
    if let Err(e) = account_mode::require(SessionMode::Mobile, "voice2text") {
        return e;
    }
    if app
        .zalo
        .mobile
        .session_with_gen()
        .filter(|(_, s)| !s.is_expired())
        .is_none()
    {
        return error(StatusCode::UNAUTHORIZED, "chua_dang_nhap");
    }
    let item = app
        .zalo
        .mobile
        .chat_ingress()
        .and_then(|ing| ing.voice2text.get(id));
    result(None, item)
}

async fn mobile_start(app: &Arc<App>, request: Request) -> Response {
    if !authenticated(app, request.headers()) {
        return error(StatusCode::UNAUTHORIZED, "chua_dang_nhap_app");
    }
    if let Err(e) = account_mode::require(SessionMode::Mobile, "voice2text") {
        return e;
    }
    let (session_gen, session) = match app
        .zalo
        .mobile
        .session_with_gen()
        .filter(|(_, s)| !s.is_expired())
    {
        Some(v) => v,
        None => return error(StatusCode::UNAUTHORIZED, "chua_dang_nhap"),
    };
    let body = match send::body(request).await {
        Ok(v) => v,
        Err(e) => return e,
    };
    let url = body["url"].as_str().unwrap_or("").trim();
    let valid = (url.starts_with("http://") || url.starts_with("https://"))
        && reqwest::Url::parse(url).is_ok_and(|url| url.host_str().is_some());
    if !valid {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({"ok":false,"error":"can url tep ghi am (http/https)"})),
        )
            .into_response();
    }
    let file_id = match body
        .get("file_id")
        .or_else(|| body.get("fileId"))
        .filter(|v| !v.is_null())
    {
        Some(v) => match v
            .as_i64()
            .or_else(|| v.as_str().and_then(|s| s.trim().parse::<i64>().ok()))
            .filter(|&n| n > 0)
        {
            Some(id) => id,
            None => {
                return (
                    StatusCode::BAD_REQUEST,
                    Json(json!({"ok":false,"error":"file_id phai la so nguyen duong"})),
                )
                    .into_response();
            }
        },
        None => crate::zalo::chat::new_client_id() as i64,
    };
    let lang = match body
        .get("lang")
        .or_else(|| body.get("language"))
        .filter(|v| !v.is_null() && v.as_str().is_none_or(|s| !s.trim().is_empty()))
    {
        Some(v) => match crate::mobile::profile_friends::parse_language_code(v) {
            Some((code, _)) => code as u8,
            None => {
                return (
                    StatusCode::BAD_REQUEST,
                    Json(json!({"ok":false,"error":"lang khong hop le (vi/en/my)"})),
                )
                    .into_response();
            }
        },
        None => 0_u8,
    };
    let params = match build_voice2text_params(url, file_id, lang) {
        Ok(p) => p,
        Err(e) => {
            return (
                StatusCode::BAD_REQUEST,
                Json(json!({"ok":false,"error":e.to_string()})),
            )
                .into_response();
        }
    };
    let wait = body["wait"]
        .as_f64()
        .or_else(|| body["wait"].as_str()?.trim().parse::<f64>().ok())
        .filter(|wait| !wait.is_nan())
        .unwrap_or(0.0)
        .clamp(0.0, 60.0);
    let Some(ingress) = app
        .zalo
        .mobile
        .chat_ingress()
        .or_else(|| app.zalo.mobile.configure_chat(&app.zalo.dir, app.zalo.hooks.clone()).ok())
    else {
        return error(StatusCode::UNAUTHORIZED, "chua_dang_nhap");
    };
    let req_id = file_id.to_string();
    let (tx, rx) = tokio::sync::oneshot::channel::<Result<Voice2TextReply, Response>>();
    let app_bg = Arc::clone(app);
    let url_owned = url.to_owned();
    let req_id_bg = req_id.clone();
    let ingress_bg = ingress.clone();
    tokio::spawn(async move {
        match execute_mobile_voice2text(
            &app_bg,
            session_gen,
            &session,
            &url_owned,
            file_id,
            lang,
            params,
        )
        .await
        {
            Ok(parsed) => {
                let reply_id = parsed.file_id.to_string();
                record_and_emit(
                    &ingress_bg,
                    &reply_id,
                    &parsed.text,
                    json!(0),
                    parsed.asr.as_ref(),
                );
                let _ = tx.send(Ok(parsed));
            }
            Err(fail) => {
                let err_msg = fail.message();
                let resp = fail.into_response(&app_bg).await;
                record_and_emit(&ingress_bg, &req_id_bg, "", json!(err_msg), None);
                let _ = tx.send(Err(resp));
            }
        }
    });
    if wait == 0.0 {
        drop(rx);
        return result(Some(&req_id), ingress.voice2text.get(&req_id));
    }
    match tokio::time::timeout(Duration::from_secs_f64(wait), rx).await {
        Ok(Ok(Ok(parsed))) => {
            let reply_id = parsed.file_id.to_string();
            let mut item = ingress.voice2text.get(&reply_id).unwrap_or_else(|| {
                json!({
                    "text": &parsed.text,
                    "error": Value::Null,
                    "at": crate::auth::now() as u64,
                })
            });
            if let Some(asr) = parsed.asr {
                item["asr"] = asr;
            }
            result(Some(&reply_id), Some(item))
        }
        Ok(Ok(Err(resp))) => resp,
        Ok(Err(_)) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({"ok": false, "error": "tac vu voice2text bi huy"})),
        )
            .into_response(),
        Err(_) => result(Some(&req_id), ingress.voice2text.get(&req_id)),
    }
}

pub(super) async fn get(State(app): State<Arc<App>>, Path(id): Path<String>, request: Request) -> Response {
    if app.zalo.mode() == SessionMode::Mobile {
        return mobile_get(&app, &id, &request);
    }
    let receive = match m7_account::receiving(&app, &request) { Ok(value) => value, Err(error) => return error };
    result(None, receive.ingress.voice2text.get(&id))
}

pub(super) async fn start(State(app): State<Arc<App>>, request: Request) -> Response {
    if app.zalo.mode() == SessionMode::Mobile {
        return mobile_start(&app, request).await;
    }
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
