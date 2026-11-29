use axum::{Json, Router, body::{Body, to_bytes}, http::{HeaderMap, Uri, header}, response::AppendHeaders, routing::{get, post}};
use std::sync::{Arc, atomic::{AtomicUsize, Ordering}};

use super::*;
use crate::test_support::FakeZalo;

const PNG: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+aCMsAAAAASUVORK5CYII=";
const PNG_TWO: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAAAAAA6fptVAAAACklEQVR42mNkAAAAAgABSK+kcQAAAABJRU5ErkJggg==";

fn options(client: ClientKind) -> LoginOptions {
    LoginOptions { client, identity: client.identity(), device_id: "fake-device".into(),
        computer: "Fake computer".into(), logged_uid: None, cookie_name: "zpw_sek".into(), cipher_key: None,
        user_agent: String::new() }
}

fn qr(uri: &str, scan: &str, confirm: &str, attempts: u64, image: &str) -> Value {
    json!({"base64_qr": image, "chk_wait_scan": format!("{uri}{scan}"),
        "chk_wait_cfirm": format!("{uri}{confirm}"), "qr_retry": attempts, "qr_timeout": 5})
}

fn grant() -> Value {
    json!({"uid": "fake-uid", "dkey": "fake-device-key", "zpw_sek": "fake-cookie",
        "zpw_kt": "fake-refresh", "profile": {"phonenum": "fake-phone"}})
}

fn response(data: Value) -> Json<Value> { Json(json!({"error_code": 0, "data": data})) }

#[tokio::test]
async fn signed_pc_login_uses_cookie_and_merges_flat_over_nested_config() {
    let fake = FakeZalo::spawn(Router::new()
        .route("/api/login/getServerInfo", get(|| async {
            response(json!({"setttings": {"authen": {"trusted_device": "{\"logo_qr\":1}"}}}))
        }))
        .route("/api/login/reqqr", get(|headers: HeaderMap, uri: Uri| async move {
            assert_eq!(headers[header::USER_AGENT], "ZaloPC-win32-24v697");
            let query = uri.query().unwrap();
            assert!(query.contains("self_g=0&qr_form=0&type=24&client_version=697&signkey="));
            let base = format!("http://{}", headers[header::HOST].to_str().unwrap());
            response(qr(&base, "/scan", "/confirm", 2, PNG))
        }))
        .route("/scan", get(|| async { response(json!({"display_name":"Fake account"})) }))
        .route("/confirm", get(|| async { response(grant()) }))
        .route("/api/login/getLoginInfo", get(|headers: HeaderMap, uri: Uri| async move {
            assert_eq!(headers[header::COOKIE], "zpw_sek=fake-cookie");
            let query = uri.query().unwrap();
            let ts = query.split('&').find_map(|field| field.strip_prefix("ts=")).unwrap().parse::<u64>().unwrap();
            assert!(now_ms().abs_diff(ts) < 10_000);
            assert!(!query.contains("zpw_sek"));
            response(json!({"zpw_enk":"fake-aes", "zpw_chts_new":["flat"],
                "config":{"zpw_chts_new":["nested"],"zpw_ctrs_new":["nested"]}}))
        }))).await;
    let mut seen = Vec::new();
    let result = login(&ZaloEndpoints::loopback(fake.addr), options(ClientKind::Pc), |progress| {
        seen.push(match progress {
            Progress::Flags(flags) => { assert!(flags.known && flags.logo); "flags" }
            Progress::Image { data_url, countdown } => {
                assert_eq!(data_url, format!("data:image/png;base64,{PNG}"));
                assert_eq!(countdown, 5);
                "image"
            }
            Progress::Scanned => "scanned",
        });
    }).await.unwrap();
    assert_eq!(seen, ["flags", "image", "scanned"]);
    assert_eq!(result.grant, grant());
    assert_eq!(result.config["zpw_chts_new"], json!(["flat"]));
    assert_eq!(result.config["zpw_ctrs_new"], json!(["nested"]));
}

fn request_qr(router: Router, attempts: u64) -> Router {
    router.route("/api/login/reqqr", get(move |headers: HeaderMap| async move {
        let base = format!("http://{}", headers[header::HOST].to_str().unwrap());
        response(qr(&base, "/scan", "/confirm", attempts, PNG))
    }))
}

async fn failed(router: Router) -> Error {
    let fake = FakeZalo::spawn(router).await;
    login(&ZaloEndpoints::loopback(fake.addr), options(ClientKind::Pc), |_| {}).await.err().unwrap()
}

#[tokio::test]
async fn retries_408_and_adopts_image_and_urls_from_minus_20_and_18012() {
    use axum::response::IntoResponse;

    let calls = Arc::new(AtomicUsize::new(0));
    let scan_calls = calls.clone();
    let fake = FakeZalo::spawn(request_qr(Router::new()
        .route("/scan", get(move |headers: HeaderMap| {
            let count = scan_calls.fetch_add(1, Ordering::Relaxed);
            async move {
                if count < 2 { return StatusCode::REQUEST_TIMEOUT.into_response(); }
                let base = format!("http://{}", headers[header::HOST].to_str().unwrap());
                Json(json!({"error_code": -20, "data": qr(&base, "/scan-2", "/confirm-2", 0, PNG_TWO)})).into_response()
            }
        }))
        .route("/scan-2", get(|| async { response(json!({})) }))
        .route("/confirm-2", get(|headers: HeaderMap| async move {
            let base = format!("http://{}", headers[header::HOST].to_str().unwrap());
            Json(json!({"error_code": 18012, "data": qr(&base, "/scan-2", "/confirm-3", 0, "")}))
        }))
        .route("/confirm-3", get(|| async { response(grant()) }))
        .route("/api/login/getLoginInfo", get(|| async { response(json!({"zpw_enk":"fake-aes"})) })), 3)).await;
    let mut images = Vec::new();
    let mut scanned = 0;
    login(&ZaloEndpoints::loopback(fake.addr), options(ClientKind::Pc), |progress| match progress {
        Progress::Image { data_url, .. } => images.push(data_url),
        Progress::Scanned => scanned += 1,
        _ => (),
    }).await.unwrap();
    assert_eq!(calls.load(Ordering::Relaxed), 3);
    assert_eq!(scanned, 1);
    assert_eq!(images, [PNG, PNG_TWO, PNG_TWO].map(|png| format!("data:image/png;base64,{png}")));
}

#[tokio::test]
async fn confirm_18012_stops_after_three_rechecks() {
    let confirmations = Arc::new(AtomicUsize::new(0));
    let count = confirmations.clone();
    let error = failed(request_qr(Router::new()
        .route("/scan", get(|| async { response(json!({})) }))
        .route("/confirm", get(move || {
            count.fetch_add(1, Ordering::Relaxed);
            async { Json(json!({"error_code": 18012})) }
        })), 1)).await;
    assert!(matches!(error, Error::Code("wait_confirm", Some(18012))));
    assert_eq!(confirmations.load(Ordering::Relaxed), 4);
}

#[tokio::test]
async fn rejection_and_missing_cookie_never_call_login_info() {
    for (value, expected) in [
        (json!({"error_code": 18010, "error_message":"fake-secret-do-not-expose"}), "wait_confirm: error_code=18010"),
        (json!({"error_code": 0, "data": {"uid":"fake-uid", "dkey":"fake-dkey"}}), "confirm_thieu_zpw_sek"),
    ] {
        let hits = Arc::new(AtomicUsize::new(0));
        let count = hits.clone();
        let error = failed(request_qr(Router::new()
            .route("/scan", get(|| async { response(json!({})) }))
            .route("/confirm", get(move || async move { Json(value) }))
            .route("/api/login/getLoginInfo", get(move || {
                count.fetch_add(1, Ordering::Relaxed);
                async { response(json!({})) }
            })), 1)).await;
        assert_eq!(error.to_string(), expected);
        assert_eq!(hits.load(Ordering::Relaxed), 0);
    }
}

#[tokio::test]
async fn expiry_rate_limit_and_network_errors_are_distinct() {
    let expired = failed(request_qr(Router::new().route("/scan", get(|| async { StatusCode::REQUEST_TIMEOUT })), 2)).await;
    assert!(matches!(expired, Error::Expired));
    let limited = failed(Router::new().route("/api/login/reqqr", get(|| async {
        Json(json!({"error_code":18011,"data":{"time_left":42_000}}))
    }))).await;
    assert!(matches!(limited, Error::RateLimited(45)));

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let endpoints = ZaloEndpoints::loopback(listener.local_addr().unwrap());
    let peer = tokio::spawn(async move { while let Ok((connection, _)) = listener.accept().await { drop(connection); } });
    let result = login(&endpoints, options(ClientKind::Pc), |_| {}).await;
    peer.abort();
    assert!(matches!(result, Err(Error::Http(http::Error::Network))));
}

#[tokio::test]
async fn rejects_foreign_ticket_even_when_other_url_is_usable() {
    let hits = Arc::new(AtomicUsize::new(0));
    let count = hits.clone();
    let other = FakeZalo::spawn(Router::new().route("/scan", get(move || {
        count.fetch_add(1, Ordering::Relaxed);
        async { response(json!({})) }
    }))).await;
    let other_addr = other.addr;
    let error = failed(Router::new().route("/api/login/reqqr", get(move |headers: HeaderMap| async move {
        let base = format!("http://{}", headers[header::HOST].to_str().unwrap());
        let mut qr = qr(&base, "/scan", "/confirm", 1, PNG);
        qr["chk_wait_scan"] = json!(format!("http://{other_addr}/scan"));
        response(qr)
    }))).await;
    assert!(matches!(error, Error::Http(http::Error::BlockedUrl)));
    assert_eq!(hits.load(Ordering::Relaxed), 0);
}

#[tokio::test]
async fn v2_reqqr_falls_back_once_and_login_info_decrypts_nested_envelope() {
    use cbc::cipher::{BlockEncryptMut, KeyIvInit, block_padding::Pkcs7};

    let calls = Arc::new(AtomicUsize::new(0));
    let reqqr_hits = calls.clone();
    let fake = FakeZalo::spawn(Router::new()
        .route("/api/login/reqqr", get(move |headers: HeaderMap, uri: Uri| {
            let attempt = reqqr_hits.fetch_add(1, Ordering::Relaxed);
            async move {
                if attempt == 0 {
                    assert!(uri.query().unwrap().contains("enc_ver=v2"));
                    return Json(json!({"error_code": 19000}));
                }
                assert_eq!(attempt, 1);
                assert!(uri.query().unwrap().contains("self_g=0&qr_form=0&type=24&client_version=697"));
                let base = format!("http://{}", headers[header::HOST].to_str().unwrap());
                response(qr(&base, "/scan", "/confirm", 1, PNG))
            }
        }))
        .route("/scan", get(|| async { response(json!({})) }))
        .route("/confirm", get(|| async { response(grant()) }))
        .route("/api/login/getLoginInfo", get(|headers: HeaderMap, uri: Uri| async move {
            assert_eq!(headers[header::COOKIE], "zpw_sek=fake-cookie");
            let url = Url::parse(&format!("http://fixture.invalid{uri}")).unwrap();
            let query: std::collections::HashMap<_, _> = url.query_pairs().collect();
            assert_eq!(query["enc_ver"], "v2");
            let hash = format!("{:X}", <md5::Md5 as md5::Digest>::digest(query["zcid_ext"].as_bytes()));
            let zcid = query["zcid"].as_bytes();
            let mut key = [0; 32];
            for i in 0..8 { key[i] = hash.as_bytes()[2 * i]; }
            for i in 0..12 {
                key[8 + i] = zcid[2 * i];
                key[20 + i] = zcid[zcid.len() - 1 - 2 * i];
            }
            let plain = br#"{"error_code":0,"data":{"config":{"zpw_enk":"fake-key","zpw_chts_new":["fake-msg"]}}}"#;
            let cipher = cbc::Encryptor::<aes::Aes256>::new((&key).into(), (&[0; 16]).into()).encrypt_padded_vec_mut::<Pkcs7>(plain);
            response(json!(STANDARD.encode(cipher)))
        }))).await;
    let mut options = options(ClientKind::Pc);
    options.cipher_key = Some(b"0123456789abcdef0123456789abcdef".to_vec());
    let result = login(&ZaloEndpoints::loopback(fake.addr), options, |_| {}).await.unwrap();
    assert_eq!(calls.load(Ordering::Relaxed), 2);
    assert_eq!(result.config["zpw_enk"], "fake-key");
    assert_eq!(result.config["zpw_chts_new"], json!(["fake-msg"]));
}

#[tokio::test]
async fn exhausted_minus_20_renewals_return_expired_without_emitting_scanned() {
    let calls = Arc::new(AtomicUsize::new(0));
    let scan_calls = calls.clone();
    let fake = FakeZalo::spawn(request_qr(Router::new()
        .route("/scan", get(move |headers: HeaderMap| {
            scan_calls.fetch_add(1, Ordering::Relaxed);
            async move {
                let base = format!("http://{}", headers[header::HOST].to_str().unwrap());
                Json(json!({"error_code": -20, "data": qr(&base, "/scan", "/confirm", 1, PNG_TWO)}))
            }
        }))
        .route("/confirm", get(|| async { response(grant()) })), 1)).await;
    let mut scanned = 0;
    let error = login(&ZaloEndpoints::loopback(fake.addr), options(ClientKind::Pc), |progress| {
        if matches!(progress, Progress::Scanned) {
            scanned += 1;
        }
    }).await.err().unwrap();
    assert!(matches!(error, Error::Expired));
    assert_eq!(scanned, 0);
    assert_eq!(calls.load(Ordering::Relaxed), 4);
}

#[test]
fn web_and_pc_device_ids_and_user_agents_are_distinct() {
    let web_ua = ClientKind::Web.user_agent((30, 695));
    assert_eq!(web_ua, WEB_USER_AGENT);
    assert!(web_ua.contains("Mozilla/5.0"));
    assert!(web_ua.contains("Chrome/"));
    assert!(!web_ua.contains("zalo-pc"));
    assert!(!web_ua.contains("ZaloPC"));

    assert_eq!(ClientKind::Pc.user_agent((24, 697)), "ZaloPC-win32-24v697");
    assert_eq!(ClientKind::Web.resolve_computer_name("DESKTOP-OLD", "WIN-PC"), "Web");
    assert_eq!(ClientKind::Pc.resolve_computer_name("DESKTOP-OLD", "WIN-PC"), "DESKTOP-OLD");
    assert_eq!(ClientKind::Pc.resolve_computer_name("", "WIN-PC"), "WIN-PC");
    assert_eq!(ClientKind::Pc.resolve_computer_name("", ""), "ZaloPC");

    let web_id = new_device_id_for(ClientKind::Web, (30, 695)).unwrap();
    let pc_id = new_device_id_for(ClientKind::Pc, (24, 697)).unwrap();
    assert_eq!(web_id.len(), 69);
    assert_eq!(pc_id.len(), 69);
    assert!(device_id_matches_client(&web_id, ClientKind::Web, (30, 695)));
    assert!(!device_id_matches_client(&web_id, ClientKind::Pc, (24, 697)));
    assert!(device_id_matches_client(&pc_id, ClientKind::Pc, (24, 697)));
    assert!(!device_id_matches_client(&pc_id, ClientKind::Web, (30, 695)));

    let legacy_id = format!(
        "11111111-2222-4333-8444-555555555555-{}",
        crypto::md5_hex("zalo-pc-qr/1.0")
    );
    assert!(!device_id_matches_client(&legacy_id, ClientKind::Web, (30, 695)));
}

fn query_map(uri: &Uri) -> std::collections::HashMap<String, String> {
    Url::parse(&format!("http://fixture.invalid{uri}"))
        .unwrap()
        .query_pairs()
        .into_owned()
        .collect()
}

async fn read_form(body: Body) -> std::collections::HashMap<String, String> {
    let bytes = to_bytes(body, 64 * 1024).await.unwrap();
    let text = std::str::from_utf8(&bytes).unwrap();
    Url::parse(&format!("http://fixture.invalid/?{text}"))
        .unwrap()
        .query_pairs()
        .into_owned()
        .collect()
}

fn zcid_key(zcid: &str, zcid_ext: &str) -> [u8; 32] {
    let hash = format!("{:X}", <md5::Md5 as md5::Digest>::digest(zcid_ext.as_bytes()));
    let zcid = zcid.as_bytes();
    let mut key = [0u8; 32];
    for i in 0..8 {
        key[i] = hash.as_bytes()[2 * i];
    }
    for i in 0..12 {
        key[8 + i] = zcid[2 * i];
        key[20 + i] = zcid[zcid.len() - 1 - 2 * i];
    }
    key
}

fn decrypt_zcid_params(zcid: &str, zcid_ext: &str, encoded: &str) -> ([u8; 32], Value) {
    use cbc::cipher::{BlockDecryptMut, KeyIvInit, block_padding::Pkcs7};
    let key = zcid_key(zcid, zcid_ext);
    let mut buf = STANDARD.decode(encoded).unwrap();
    let plain = cbc::Decryptor::<aes::Aes256>::new((&key).into(), (&[0u8; 16]).into())
        .decrypt_padded_mut::<Pkcs7>(&mut buf)
        .unwrap();
    (key, serde_json::from_slice(plain).unwrap())
}

fn encrypt_zcid_payload(key: &[u8; 32], plain: &[u8]) -> Json<Value> {
    use cbc::cipher::{BlockEncryptMut, KeyIvInit, block_padding::Pkcs7};
    let cipher = cbc::Encryptor::<aes::Aes256>::new(key.into(), (&[0u8; 16]).into())
        .encrypt_padded_vec_mut::<Pkcs7>(plain);
    response(json!(STANDARD.encode(cipher)))
}

struct WebMockCfg {
    expected_web_id: Option<String>,
    expected_ua: Option<String>,
    poll_pending_once: bool,
    confirm_response: Value,
    include_zpw_sek: bool,
    userinfo_response: Value,
}

#[derive(Default)]
struct WebMockCounters {
    reqqr_hits: Arc<AtomicUsize>,
    checksession_hits: Arc<AtomicUsize>,
    userinfo_hits: Arc<AtomicUsize>,
    login_info_hits: Arc<AtomicUsize>,
    seen_uas: Arc<std::sync::Mutex<Vec<(&'static str, String)>>>,
}

fn record_ua(seen: &std::sync::Mutex<Vec<(&'static str, String)>>, step: &'static str, headers: &HeaderMap) {
    let ua = headers
        .get(header::USER_AGENT)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_owned();
    seen.lock().unwrap().push((step, ua));
}

fn web_id_zalo_router(cfg: WebMockCfg) -> (Router, WebMockCounters) {
    let counters = WebMockCounters::default();
    let scan_calls = Arc::new(AtomicUsize::new(0));
    let confirm_calls = Arc::new(AtomicUsize::new(0));

    let reqqr_hits = counters.reqqr_hits.clone();
    let checksession_hits = counters.checksession_hits.clone();
    let userinfo_hits = counters.userinfo_hits.clone();
    let login_info_hits = counters.login_info_hits.clone();
    let seen_account = counters.seen_uas.clone();
    let seen_logininfo = counters.seen_uas.clone();
    let seen_verify_client = counters.seen_uas.clone();
    let seen_qr_generate = counters.seen_uas.clone();
    let seen_waiting_scan = counters.seen_uas.clone();
    let seen_waiting_confirm = counters.seen_uas.clone();
    let seen_checksession = counters.seen_uas.clone();
    let seen_index_html = counters.seen_uas.clone();
    let seen_userinfo = counters.seen_uas.clone();
    let seen_login_info = counters.seen_uas.clone();
    let poll_pending_scan = cfg.poll_pending_once;
    let poll_pending_confirm = cfg.poll_pending_once;
    let confirm_response = cfg.confirm_response;
    let include_zpw_sek = cfg.include_zpw_sek;
    let userinfo_response = cfg.userinfo_response;
    let expected_web_id = cfg.expected_web_id;
    let expected_ua = cfg.expected_ua;

    let router = Router::new()
        .route("/api/login/reqqr", get(move || {
            reqqr_hits.fetch_add(1, Ordering::Relaxed);
            async { (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({"error_code": -1}))) }
        }))
        .route("/account", get(move |headers: HeaderMap, uri: Uri| {
            let seen = seen_account.clone();
            let expected_ua = expected_ua.clone();
            async move {
                record_ua(&seen, "account", &headers);
                let ua = expected_ua.as_deref().unwrap_or(WEB_USER_AGENT);
                assert_eq!(headers[header::USER_AGENT], ua);
                if ua.contains("Chrome/") {
                    assert_eq!(
                        headers.get("sec-ch-ua-platform").and_then(|v| v.to_str().ok()),
                        Some("\"Windows\"")
                    );
                } else {
                    assert!(!headers.contains_key("sec-ch-ua"));
                    assert!(!headers.contains_key("sec-ch-ua-platform"));
                }
                assert_eq!(headers[header::REFERER], "https://chat.zalo.me/");
                assert_eq!(
                    query_map(&uri).get("continue").map(String::as_str),
                    Some("https://chat.zalo.me/")
                );
                (
                    StatusCode::OK,
                    [(header::CONTENT_TYPE, "text/html; charset=utf-8")],
                    r##"<!doctype html><html><head><script src="https://stc-zlogin.zdn.vn/main-2.1.4.js"></script></head><body></body></html>"##,
                )
            }
        }))
        .route("/account/logininfo", post(move |headers: HeaderMap, body: Body| {
            let seen = seen_logininfo.clone();
            async move {
                record_ua(&seen, "logininfo", &headers);
                let form = read_form(body).await;
                assert_eq!(form.get("continue").map(String::as_str), Some("https://zalo.me/pc"));
                assert_eq!(form.get("v").map(String::as_str), Some("2.1.4"));
                Json(json!({"error_code": 0}))
            }
        }))
        .route("/account/verify-client", post(move |headers: HeaderMap, body: Body| {
            let seen = seen_verify_client.clone();
            async move {
                record_ua(&seen, "verify-client", &headers);
                let form = read_form(body).await;
                assert_eq!(form.get("type").map(String::as_str), Some("device"));
                assert_eq!(form.get("continue").map(String::as_str), Some("https://zalo.me/pc"));
                assert_eq!(form.get("v").map(String::as_str), Some("2.1.4"));
                Json(json!({"error_code": 0}))
            }
        }))
        .route("/account/authen/qr/generate", post(move |headers: HeaderMap, body: Body| {
            let seen = seen_qr_generate.clone();
            async move {
                record_ua(&seen, "qr_generate", &headers);
                let form = read_form(body).await;
                assert_eq!(form.get("continue").map(String::as_str), Some("https://zalo.me/pc"));
                assert_eq!(form.get("v").map(String::as_str), Some("2.1.4"));
                response(json!({
                    "code": "fake-qr-code",
                    "image": format!("data:image/png;base64,{PNG}")
                }))
            }
        }))
        .route("/account/authen/qr/waiting-scan", post(move |headers: HeaderMap, body: Body| {
            let attempt = scan_calls.fetch_add(1, Ordering::Relaxed);
            let seen = seen_waiting_scan.clone();
            async move {
                record_ua(&seen, "waiting-scan", &headers);
                let form = read_form(body).await;
                assert_eq!(form.get("code").map(String::as_str), Some("fake-qr-code"));
                assert_eq!(form.get("continue").map(String::as_str), Some("https://chat.zalo.me/"));
                assert_eq!(form.get("v").map(String::as_str), Some("2.1.4"));
                if poll_pending_scan && attempt == 0 {
                    return Json(json!({"error_code": 8}));
                }
                response(json!({"display_name": "Web User"}))
            }
        }))
        .route("/account/authen/qr/waiting-confirm", post(move |headers: HeaderMap, body: Body| {
            let attempt = confirm_calls.fetch_add(1, Ordering::Relaxed);
            let confirm_response = confirm_response.clone();
            let seen = seen_waiting_confirm.clone();
            async move {
                record_ua(&seen, "waiting-confirm", &headers);
                let form = read_form(body).await;
                assert_eq!(form.get("code").map(String::as_str), Some("fake-qr-code"));
                assert_eq!(form.get("gToken").map(String::as_str), Some(""));
                assert_eq!(form.get("gAction").map(String::as_str), Some("CONFIRM_QR"));
                assert_eq!(form.get("continue").map(String::as_str), Some("https://chat.zalo.me/"));
                assert_eq!(form.get("v").map(String::as_str), Some("2.1.4"));
                if poll_pending_confirm && attempt == 0 {
                    return Json(json!({"error_code": 8}));
                }
                Json(confirm_response)
            }
        }))
        .route("/account/checksession", get(move |headers: HeaderMap, uri: Uri| {
            checksession_hits.fetch_add(1, Ordering::Relaxed);
            let seen = seen_checksession.clone();
            async move {
                record_ua(&seen, "checksession", &headers);
                assert_eq!(
                    query_map(&uri).get("continue").map(String::as_str),
                    Some("https://chat.zalo.me/index.html")
                );
                let mut resp_headers = vec![
                    (header::SET_COOKIE, "zpsid=fake-zpsid; Domain=.zalo.me; Path=/; Secure; HttpOnly"),
                ];
                if include_zpw_sek {
                    resp_headers.push((
                        header::SET_COOKIE,
                        "zpw_sek=K5cT.900000311.a0.webtok; Domain=.chat.zalo.me; Path=/; Secure; HttpOnly",
                    ));
                }
                resp_headers.push((header::LOCATION, "/index.html"));
                (StatusCode::FOUND, AppendHeaders(resp_headers))
            }
        }))
        .route("/index.html", get(move |headers: HeaderMap| {
            let seen = seen_index_html.clone();
            async move {
                record_ua(&seen, "index_html", &headers);
                assert_eq!(headers[header::REFERER], "https://id.zalo.me/");
                (
                    StatusCode::OK,
                    [(header::CONTENT_TYPE, "text/html; charset=utf-8")],
                    "<html><body>Zalo</body></html>",
                )
            }
        }))
        .route("/jr/userinfo", get(move |headers: HeaderMap| {
            userinfo_hits.fetch_add(1, Ordering::Relaxed);
            let userinfo_response = userinfo_response.clone();
            let seen = seen_userinfo.clone();
            async move {
                record_ua(&seen, "userinfo", &headers);
                let cookie_hdr = headers.get(header::COOKIE).and_then(|v| v.to_str().ok()).unwrap_or("");
                assert!(cookie_hdr.contains("zpsid=fake-zpsid"));
                if include_zpw_sek {
                    assert!(cookie_hdr.contains("zpw_sek=K5cT.900000311.a0.webtok"));
                }
                assert_eq!(headers[header::ORIGIN], "https://chat.zalo.me");
                assert_eq!(headers[header::REFERER], "https://chat.zalo.me/");
                Json(userinfo_response)
            }
        }))
        .route("/api/login/getLoginInfo", get(move |headers: HeaderMap, uri: Uri| {
            login_info_hits.fetch_add(1, Ordering::Relaxed);
            let expected_web_id = expected_web_id.clone();
            let seen = seen_login_info.clone();
            async move {
                record_ua(&seen, "getLoginInfo", &headers);
                let cookie_hdr = headers[header::COOKIE].to_str().unwrap();
                assert!(cookie_hdr.contains("zpsid=fake-zpsid"));
                assert!(cookie_hdr.contains("zpw_sek=K5cT.900000311.a0.webtok"));
                assert_eq!(headers[header::ORIGIN], "https://chat.zalo.me");
                assert_eq!(headers[header::REFERER], "https://chat.zalo.me/");
                let query = query_map(&uri);
                assert_eq!(query.get("enc_ver").map(String::as_str), Some("v2"));
                assert_eq!(query.get("type").map(String::as_str), Some("30"));
                assert_eq!(query.get("client_version").map(String::as_str), Some("695"));
                assert_eq!(query.get("zpw_type").map(String::as_str), Some("30"));
                assert_eq!(query.get("zpw_ver").map(String::as_str), Some("695"));
                assert_eq!(query.get("nretry").map(String::as_str), Some("0"));
                assert!(query.contains_key("signkey"));
                let (key, decrypted) = decrypt_zcid_params(&query["zcid"], &query["zcid_ext"], &query["params"]);
                assert_eq!(decrypted["computer_name"], "Web");
                if let Some(ref expected) = expected_web_id {
                    assert_eq!(decrypted["imei"], *expected);
                }
                let plain = br#"{"error_code":0,"data":{"uid":"900000000000001393","zpw_enk":"fake-web-aes","phone_number":"+84900000000","zpw_ws":["wss://ws.zalo.me/ws"],"zpw_chts_new":["https://msg.zalo.me/99100"]}}"#;
                encrypt_zcid_payload(&key, plain)
            }
        }));

    (router, counters)
}

#[test]
fn extract_login_version_parses_zlogin_main_script() {
    assert_eq!(
        super::web::extract_login_version(
            r##"<html><head><script src="https://stc-zlogin.zdn.vn/main-2.1.4.js"></script></head></html>"##
        )
        .as_deref(),
        Some("2.1.4"),
    );
    assert_eq!(
        super::web::extract_login_version(
            r##"<html><head><script src="https://stc-zlogin.zdn.vn/vendor-1.0.js"></script><script defer src="https://stc-zlogin.zdn.vn/main-2.10.3.js"></script></head></html>"##
        )
        .as_deref(),
        Some("2.10.3"),
    );
    assert_eq!(
        super::web::extract_login_version(
            r##"<html><head><script src="https://stc-zlogin.zdn.vn/main-2.1.4.json"></script></head></html>"##
        ),
        None,
    );
    assert_eq!(
        super::web::extract_login_version(
            r##"<html><head><script src="https://stc-zlogin.zdn.vn/main-2.1.4.json"></script><script src="https://stc-zlogin.zdn.vn/main-2.1.5.js"></script></head></html>"##
        )
        .as_deref(),
        Some("2.1.5"),
    );
    assert_eq!(
        super::web::extract_login_version("https://stc-zlogin.zdn.vn/main-2.1.4.js").as_deref(),
        Some("2.1.4"),
    );
    assert_eq!(
        super::web::extract_login_version(
            r##"<script src="https://stc-zlogin.zdn.vn/main-2.1.4.js?v=9"></script>"##
        )
        .as_deref(),
        Some("2.1.4"),
    );
    assert_eq!(
        super::web::extract_login_version(
            r##"<script src="https://stc-zlogin.zdn.vn/main-.js"></script>"##
        ),
        None,
    );
    assert_eq!(
        super::web::extract_login_version(
            r##"<script src="https://stc-zlogin.zdn.vn/main-..js"></script>"##
        ),
        None,
    );
    assert_eq!(
        super::web::extract_login_version("https://stc-zlogin.zdn.vn/main-2.1.4."),
        None,
    );
    assert_eq!(
        super::web::extract_login_version(
            r##"<html><head><script src="https://example.com/app.js"></script></head></html>"##
        ),
        None,
    );
    assert_eq!(super::web::extract_login_version(""), None);
}

#[tokio::test]
async fn web_id_zalo_qr_login_full_flow_builds_valid_web_session() {
    let web_id = new_device_id_for(ClientKind::Web, ClientKind::Web.identity()).unwrap();
    let (router, counters) = web_id_zalo_router(WebMockCfg {
        expected_web_id: Some(web_id.clone()),
        expected_ua: None,
        poll_pending_once: true,
        confirm_response: json!({"error_code": 0, "data": {}}),
        include_zpw_sek: true,
        userinfo_response: json!({"error_code": 0, "data": {"logged": true, "info": {"name": "Web User"}}}),
    });
    let fake = FakeZalo::spawn(router).await;

    let mut login_options = options(ClientKind::Web);
    login_options.device_id = web_id;
    login_options.computer = WEB_COMPUTER_NAME.into();
    let mut seen = Vec::new();
    let result = login(&ZaloEndpoints::loopback(fake.addr), login_options, |progress| {
        seen.push(match progress {
            Progress::Flags(_) => "flags",
            Progress::Image { data_url, countdown } => {
                assert_eq!(data_url, format!("data:image/png;base64,{PNG}"));
                assert_eq!(countdown, 100);
                "image"
            }
            Progress::Scanned => "scanned",
        });
    })
    .await
    .unwrap();

    assert_eq!(seen, ["image", "scanned"]);
    assert_eq!(counters.reqqr_hits.load(Ordering::Relaxed), 0);

    let session = crate::zalo::session::Session::from_login(result, None);
    assert_eq!(session.client(), Some(ClientKind::Web));
    assert_eq!(session.computer_name(), "Web");
    assert_eq!(session.uid_text(), "900000000000001393");
    assert_eq!(session.uin_text(), "900000311");
    assert_eq!(session.encryption_key(), "fake-web-aes");
    assert_eq!(session.cookie(), "K5cT.900000311.a0.webtok");
    let cookie_header = session.cookie_header("zpw_sek");
    assert!(cookie_header.contains("zpw_sek=K5cT.900000311.a0.webtok"));
    assert!(cookie_header.contains("zpsid=fake-zpsid"));
}

#[tokio::test]
async fn web_id_zalo_qr_login_handles_declined_unlogged_and_missing_cookie() {
    let cases = [
        (
            json!({"error_code": -13}),
            true,
            json!({"error_code": 0, "data": {"logged": true, "info": {"name": "Web User"}}}),
            "declined",
        ),
        (
            json!({"error_code": 0, "data": {}}),
            true,
            json!({"error_code": 0, "data": {"logged": false}}),
            "unlogged",
        ),
        (
            json!({"error_code": 0, "data": {}}),
            false,
            json!({"error_code": 0, "data": {"logged": true, "info": {"name": "Web User"}}}),
            "missing_cookie",
        ),
    ];

    for (confirm_response, include_zpw_sek, userinfo_response, case_name) in cases {
        let (router, counters) = web_id_zalo_router(WebMockCfg {
            expected_web_id: None,
            expected_ua: None,
            poll_pending_once: false,
            confirm_response,
            include_zpw_sek,
            userinfo_response,
        });
        let fake = FakeZalo::spawn(router).await;
        let mut login_options = options(ClientKind::Web);
        login_options.device_id = new_device_id_for(ClientKind::Web, ClientKind::Web.identity()).unwrap();
        login_options.computer = WEB_COMPUTER_NAME.into();
        let error = login(&ZaloEndpoints::loopback(fake.addr), login_options, |_| {})
            .await
            .err()
            .unwrap();

        match case_name {
            "declined" => {
                assert!(matches!(error, Error::Code("wait_confirm", Some(-13))), "got {error}");
                assert_eq!(counters.checksession_hits.load(Ordering::Relaxed), 0);
                assert_eq!(counters.userinfo_hits.load(Ordering::Relaxed), 0);
                assert_eq!(counters.login_info_hits.load(Ordering::Relaxed), 0);
            }
            "unlogged" => {
                assert!(matches!(error, Error::Protocol("web_chua_dang_nhap")), "got {error}");
                assert_eq!(counters.login_info_hits.load(Ordering::Relaxed), 0);
            }
            "missing_cookie" => {
                assert!(matches!(error, Error::Protocol("confirm_thieu_zpw_sek")), "got {error}");
                assert_eq!(counters.login_info_hits.load(Ordering::Relaxed), 0);
            }
            _ => unreachable!(),
        }
    }
}

#[test]
fn sanitize_web_user_agent_validates_boundary_rules() {
    let firefox_ua = "Mozilla/5.0 (Macintosh; Intel Mac OS X 10.15; rv:136.0) Gecko/20100101 Firefox/136.0";
    let safari_ua = "Mozilla/5.0 (Macintosh; Intel Mac OS X 14_7_4) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/18.3 Safari/605.1.15";
    assert_eq!(sanitize_web_user_agent(Some(firefox_ua)).as_deref(), Some(firefox_ua));
    assert_eq!(
        sanitize_web_user_agent(Some(&format!("  {safari_ua}  "))).as_deref(),
        Some(safari_ua)
    );

    let exact_512 = format!("Mozilla/5.0 {}", "a".repeat(MAX_WEB_USER_AGENT_LEN - "Mozilla/5.0 ".len()));
    assert_eq!(exact_512.len(), MAX_WEB_USER_AGENT_LEN);
    assert_eq!(
        sanitize_web_user_agent(Some(&exact_512)).as_deref(),
        Some(exact_512.as_str())
    );
    let too_long_513 = format!("{exact_512}b");
    assert_eq!(too_long_513.len(), MAX_WEB_USER_AGENT_LEN + 1);
    assert_eq!(sanitize_web_user_agent(Some(&too_long_513)), None);

    assert_eq!(sanitize_web_user_agent(None), None);
    for invalid in [
        "",
        "   ",
        "Chrome/134.0.0.0",
        "curl/8.0",
        "Mozilla/5.0\rBad: 1",
        "Mozilla/5.0\nBad: 1",
        "Mozilla/5.0\tBad",
        "Mozilla/5.0\0Bad",
        "Mozilla/5.0\x7fBad",
        "Mozilla/5.0 (Macintosh; Tiếng Việt)",
    ] {
        assert_eq!(sanitize_web_user_agent(Some(invalid)), None, "{invalid:?}");
    }

    assert_eq!(
        ClientKind::Pc.resolve_user_agent((24, 697), Some(firefox_ua)),
        "ZaloPC-win32-24v697"
    );

    let custom_id = new_device_id_for_ua(firefox_ua).unwrap();
    assert_eq!(custom_id.len(), 69);
    assert!(device_id_matches_ua(&custom_id, firefox_ua));
    assert!(!device_id_matches_ua(&custom_id, WEB_USER_AGENT));
    assert!(!device_id_matches_client(&custom_id, ClientKind::Web, (30, 695)));
}

#[tokio::test]
async fn web_id_zalo_login_with_custom_firefox_macos_ua_sends_it_on_every_step_and_rejects_garbage() {
    const FIREFOX_MACOS_UA: &str =
        "Mozilla/5.0 (Macintosh; Intel Mac OS X 10.15; rv:136.0) Gecko/20100101 Firefox/136.0";
    let expected_steps = [
        "account",
        "logininfo",
        "verify-client",
        "qr_generate",
        "waiting-scan",
        "waiting-confirm",
        "checksession",
        "index_html",
        "userinfo",
        "getLoginInfo",
    ];

    let custom_id = new_device_id_for_ua(FIREFOX_MACOS_UA).unwrap();
    let (router, counters) = web_id_zalo_router(WebMockCfg {
        expected_web_id: Some(custom_id.clone()),
        expected_ua: Some(FIREFOX_MACOS_UA.to_owned()),
        poll_pending_once: false,
        confirm_response: json!({"error_code": 0, "data": {}}),
        include_zpw_sek: true,
        userinfo_response: json!({"error_code": 0, "data": {"logged": true, "info": {"name": "Web User"}}}),
    });
    let fake = FakeZalo::spawn(router).await;

    let mut custom_options = options(ClientKind::Web);
    custom_options.device_id = custom_id;
    custom_options.computer = WEB_COMPUTER_NAME.into();
    custom_options.user_agent = FIREFOX_MACOS_UA.into();
    let result = login(&ZaloEndpoints::loopback(fake.addr), custom_options, |_| {})
        .await
        .unwrap();
    assert_eq!(counters.reqqr_hits.load(Ordering::Relaxed), 0);

    let seen = counters.seen_uas.lock().unwrap().clone();
    assert_eq!(
        seen.iter().map(|(step, _)| *step).collect::<Vec<_>>(),
        expected_steps
    );
    assert!(seen.iter().all(|(_, ua)| ua == FIREFOX_MACOS_UA));

    let session = crate::zalo::session::Session::from_login(result, None);
    assert_eq!(session.saved_user_agent(), Some(FIREFOX_MACOS_UA));
    assert_eq!(session.user_agent((30, 695)), FIREFOX_MACOS_UA);

    let (garbage_router, garbage_counters) = web_id_zalo_router(WebMockCfg {
        expected_web_id: None,
        expected_ua: None,
        poll_pending_once: false,
        confirm_response: json!({"error_code": 0, "data": {}}),
        include_zpw_sek: true,
        userinfo_response: json!({"error_code": 0, "data": {"logged": true, "info": {"name": "Web User"}}}),
    });
    let garbage_fake = FakeZalo::spawn(garbage_router).await;

    let mut garbage_options = options(ClientKind::Web);
    garbage_options.device_id = new_device_id_for(ClientKind::Web, ClientKind::Web.identity()).unwrap();
    garbage_options.computer = WEB_COMPUTER_NAME.into();
    garbage_options.user_agent = "curl/8.0\r\nBad: 1".into();
    let garbage_result = login(&ZaloEndpoints::loopback(garbage_fake.addr), garbage_options, |_| {})
        .await
        .unwrap();
    assert_eq!(garbage_counters.reqqr_hits.load(Ordering::Relaxed), 0);

    let garbage_seen = garbage_counters.seen_uas.lock().unwrap().clone();
    assert_eq!(
        garbage_seen.iter().map(|(step, _)| *step).collect::<Vec<_>>(),
        expected_steps
    );
    assert!(garbage_seen.iter().all(|(_, ua)| ua == WEB_USER_AGENT));

    let garbage_session = crate::zalo::session::Session::from_login(garbage_result, None);
    assert_eq!(garbage_session.user_agent((30, 695)), WEB_USER_AGENT);
}
