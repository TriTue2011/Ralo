use axum::{Json, Router, http::{HeaderMap, Uri, header}, routing::get};
use std::sync::{Arc, atomic::{AtomicUsize, Ordering}};

use super::*;
use crate::test_support::FakeZalo;

const PNG: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+aCMsAAAAASUVORK5CYII=";
const PNG_TWO: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAAAAAA6fptVAAAACklEQVR42mNkAAAAAgABSK+kcQAAAABJRU5ErkJggg==";

fn options(client: ClientKind) -> LoginOptions {
    LoginOptions { client, identity: client.identity(), device_id: "fake-device".into(),
        computer: "Fake computer".into(), logged_uid: None, cookie_name: "zpw_sek".into(), cipher_key: None }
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
    login(&ZaloEndpoints::loopback(fake.addr), options(ClientKind::Web), |_| {}).await.err().unwrap()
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
    login(&ZaloEndpoints::loopback(fake.addr), options(ClientKind::Web), |progress| match progress {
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
    let result = login(&endpoints, options(ClientKind::Web), |_| {}).await;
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
                assert!(uri.query().unwrap().contains("self_g=0&qr_form=0&type=30&client_version=695"));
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
    let mut options = options(ClientKind::Web);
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
    let error = login(&ZaloEndpoints::loopback(fake.addr), options(ClientKind::Web), |progress| {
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

#[tokio::test]
async fn web_login_sends_web_ua_computer_name_imei_type_and_origin_on_every_step() {
    fn assert_web_headers(headers: &HeaderMap) {
        assert_eq!(headers[header::USER_AGENT], WEB_USER_AGENT);
        assert_eq!(headers[header::ORIGIN], "https://chat.zalo.me");
    }

    fn assert_web_query(uri: &Uri, expected_imei: &str) -> std::collections::HashMap<String, String> {
        let query = Url::parse(&format!("http://fixture.invalid{uri}"))
            .unwrap()
            .query_pairs()
            .into_owned()
            .collect::<std::collections::HashMap<_, _>>();
        assert_eq!(query.get("type").map(String::as_str), Some("30"));
        assert_eq!(query.get("client_version").map(String::as_str), Some("695"));
        assert_eq!(query.get("computer_name").map(String::as_str), Some("Web"));
        assert_eq!(query.get("imei").map(String::as_str), Some(expected_imei));
        query
    }

    let web_id = new_device_id_for(ClientKind::Web, ClientKind::Web.identity()).unwrap();
    let web_id_server = web_id.clone();
    let web_id_reqqr = web_id.clone();
    let web_id_info = web_id.clone();

    let fake = FakeZalo::spawn(Router::new()
        .route("/api/login/getServerInfo", get(move |headers: HeaderMap, uri: Uri| {
            let expected_imei = web_id_server.clone();
            async move {
                assert_web_headers(&headers);
                assert_web_query(&uri, &expected_imei);
                response(json!({"setttings": {"authen": {"trusted_device": "{\"logo_qr\":1}"}}}))
            }
        }))
        .route("/api/login/reqqr", get(move |headers: HeaderMap, uri: Uri| {
            let expected_imei = web_id_reqqr.clone();
            async move {
                assert_web_headers(&headers);
                let query = assert_web_query(&uri, &expected_imei);
                assert_eq!(query.get("logged_uids").map(String::as_str), Some("[]"));
                let base = format!("http://{}", headers[header::HOST].to_str().unwrap());
                response(qr(&base, "/scan", "/confirm", 1, PNG))
            }
        }))
        .route("/scan", get(|headers: HeaderMap| async move {
            assert_web_headers(&headers);
            response(json!({"display_name": "Fake account"}))
        }))
        .route("/confirm", get(|headers: HeaderMap| async move {
            assert_web_headers(&headers);
            response(grant())
        }))
        .route("/api/login/getLoginInfo", get(move |headers: HeaderMap, uri: Uri| {
            let expected_imei = web_id_info.clone();
            async move {
                assert_web_headers(&headers);
                assert_eq!(headers[header::COOKIE], "zpw_sek=fake-cookie");
                assert_web_query(&uri, &expected_imei);
                response(json!({"zpw_enk": "fake-aes"}))
            }
        }))).await;

    let mut login_options = options(ClientKind::Web);
    login_options.device_id = web_id;
    login_options.computer = WEB_COMPUTER_NAME.into();
    let result = login(&ZaloEndpoints::loopback(fake.addr), login_options, |_| {}).await.unwrap();
    assert_eq!(result.grant, grant());
    assert_eq!(result.config["zpw_enk"], "fake-aes");
}
