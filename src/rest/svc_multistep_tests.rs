use super::*;
use std::{
    collections::{HashMap, VecDeque},
    sync::atomic::{AtomicUsize, Ordering},
};
use axum::{
    body::to_bytes,
    extract::Request,
    http::Method,
    routing::any,
};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use crate::zalo::crypto;

const SESSION_KEY: &str = "MDEyMzQ1Njc4OWFiY2RlZg==";
const ZCLOUD_RAW_KEY: &[u8; 32] = b"0123456789abcdef0123456789abcdef";
const ZCLOUD_PC_IV: [u8; 16] = *b"zalo-pc-98yS-iv2";
const ZFAMILY_RAW_KEY: &[u8; 32] = b"fedcba9876543210fedcba9876543210";

const ALL_18_ACTIONS: [&str; 18] = [
    "get_stickers",
    "get_sticker_categories_v2",
    "update_translate_setting",
    "get_noised_ids",
    "get_cloud_info",
    "get_cloud_settings",
    "get_usage_my_cloud",
    "get_usage_z_cloud",
    "get_family_usage",
    "get_family_profile",
    "get_cloud_upload_url",
    "get_cloud_download_urls",
    "verify_cloud_media",
    "ack_cloud_onboarding",
    "submit_cloud_verify_action",
    "migrate_cloud_recent",
    "reset_cloud_queue",
    "submit_cloud_media_ext_info",
];

fn query_map(request: &Request) -> HashMap<String, String> {
    reqwest::Url::parse(&format!("http://fake.invalid{}", request.uri()))
        .unwrap()
        .query_pairs()
        .into_owned()
        .collect()
}

async fn extract_params(request: Request) -> (String, String, HashMap<String, String>, String) {
    let method = request.method().to_string();
    let path = request.uri().path().to_owned();
    let q = query_map(&request);
    assert_eq!(q.get("zpw_ver").map(String::as_str), Some("697"));
    assert_eq!(q.get("zpw_type").map(String::as_str), Some("24"));
    assert_eq!(request.headers()[header::COOKIE], "zpw_sek=fake-cookie");
    let encoded = if request.method() == Method::GET {
        q.get("params").cloned().unwrap_or_default()
    } else {
        let bytes = to_bytes(request.into_body(), 1024 * 1024).await.unwrap();
        let form = reqwest::Url::parse(&format!(
            "http://fake.invalid/?{}",
            String::from_utf8(bytes.to_vec()).unwrap()
        ))
        .unwrap();
        form.query_pairs()
            .find(|(k, _)| k == "params")
            .map(|(_, v)| v.into_owned())
            .unwrap_or_default()
    };
    (method, path, q, encoded)
}

#[derive(Clone)]
struct SingleStepState {
    calls: Arc<Mutex<Vec<(String, String, String, Value)>>>,
}

async fn fake_single_step(State(state): State<SingleStepState>, request: Request) -> Response {
    let (method, path, _q, encoded) = extract_params(request).await;
    let empty_cipher = crypto::session_encrypt_bytes(SESSION_KEY, b"").unwrap();
    let decoded = if encoded == empty_cipher {
        Value::Null
    } else {
        crypto::postlogin(&json!({"data": encoded}), SESSION_KEY).unwrap()
    };
    state
        .calls
        .lock()
        .unwrap()
        .push((method, path.clone(), encoded, decoded));
    Json(json!({
        "error_code": 0,
        "data": crypto::session_encrypt(SESSION_KEY, &json!({"error_code": 0, "data": {"ok_path": path}})).unwrap()
    }))
    .into_response()
}

#[tokio::test]
async fn stickers_empty_aes_and_update_translate_setting() {
    let state = SingleStepState {
        calls: Arc::new(Mutex::new(Vec::new())),
    };
    let fake = FakeZalo::spawn(Router::new().fallback(any(fake_single_step)).with_state(state.clone())).await;
    let root = Fixture::new();
    write_private_atomic(
        &root.0.join("session.json"),
        &serde_json::to_vec(&json!({
            "zpw_sek": "fake-cookie",
            "uid": "fake-own-single",
            "client": "pc",
            "device_id": "fake-dev-single",
            "zpw_enk": SESSION_KEY,
            "service_map": {
                "ai_features": [format!("http://{}", fake.addr)]
            }
        }))
        .unwrap(),
    )
    .unwrap();
    let app = router_with_endpoints(
        root.config(&[("ZALO_PC_WS", "0")]).unwrap(),
        ZaloEndpoints::loopback(fake.addr),
    );
    let cookie = login_ok(&app).await;

    let expected_empty = crypto::session_encrypt_bytes(SESSION_KEY, b"").unwrap();
    let empty_json_str = crypto::session_encrypt(SESSION_KEY, &json!("")).unwrap();
    assert_ne!(expected_empty, empty_json_str);

    for action in ["get_stickers", "get_sticker_categories_v2"] {
        let res = send(&app, "POST", &format!("/api/svc/{action}"), &cookie, "{}").await;
        assert_eq!(res.0, 200, "{action}: {}", res.2);
        let calls = state.calls.lock().unwrap();
        let (method, _path, raw_params, _) = calls.last().unwrap();
        assert_eq!(method, "GET", "{action}");
        assert_eq!(raw_params, &expected_empty, "{action} must encrypt raw empty bytes");
    }

    let custom_cats = send(
        &app,
        "POST",
        "/api/svc/get_sticker_categories_v2",
        &cookie,
        r#"{"params":{"cateType":2,"version":5}}"#,
    )
    .await;
    assert_eq!(custom_cats.0, 200, "{}", custom_cats.2);
    {
        let calls = state.calls.lock().unwrap();
        let (method, _path, raw_params, decoded) = calls.last().unwrap();
        assert_eq!(method, "GET");
        assert_ne!(raw_params, &expected_empty);
        assert_eq!(decoded, &json!({"cateType": 2, "version": 5}));
    }

    // update_translate_setting: settings object + type
    let res_obj = send(
        &app,
        "POST",
        "/api/svc/update_translate_setting",
        &cookie,
        r#"{"threadId":"fake-thread-1","type":"group","settings":{"auto":true,"srcLang":"vi","desLang":"en"}}"#,
    )
    .await;
    assert_eq!(res_obj.0, 200, "{}", res_obj.2);
    {
        let calls = state.calls.lock().unwrap();
        let (method, path, _raw, decoded) = calls.last().unwrap();
        assert_eq!(method, "POST");
        assert_eq!(path, "/api/aifeatures/translate/v1/setting");
        assert_eq!(decoded["threadId"], json!("fake-thread-1"));
        assert_eq!(decoded["type"], json!(1));
        assert_eq!(decoded["settings"]["auto"], json!(true));
        assert_eq!(decoded["settings"]["srcLang"], json!("vi"));
        assert_eq!(decoded["settings"]["desLang"], json!("en"));
    }

    // update_translate_setting: flat fields
    let res_flat = send(
        &app,
        "POST",
        "/api/svc/update_translate_setting",
        &cookie,
        r#"{"thread_id":"fake-thread-2","auto":false,"suggest":1,"srcLang":"en","desLang":"vi"}"#,
    )
    .await;
    assert_eq!(res_flat.0, 200, "{}", res_flat.2);
    {
        let calls = state.calls.lock().unwrap();
        let (method, path, _raw, decoded) = calls.last().unwrap();
        assert_eq!(method, "POST");
        assert_eq!(path, "/api/aifeatures/translate/v1/setting");
        assert_eq!(decoded["threadId"], json!("fake-thread-2"));
        assert_eq!(decoded["type"], json!(0));
        assert_eq!(decoded["settings"]["auto"], json!(false));
        assert_eq!(decoded["settings"]["suggest"], json!(true));
        assert_eq!(decoded["settings"]["srcLang"], json!("en"));
        assert_eq!(decoded["settings"]["desLang"], json!("vi"));
    }

    // update_translate_setting: raw params
    let res_raw = send(
        &app,
        "POST",
        "/api/svc/update_translate_setting",
        &cookie,
        r#"{"params":{"threadId":"fake-thread-3","type":0,"settings":{"auto":true,"desLang":"ja"}}}"#,
    )
    .await;
    assert_eq!(res_raw.0, 200, "{}", res_raw.2);
    {
        let calls = state.calls.lock().unwrap();
        let (method, path, _raw, decoded) = calls.last().unwrap();
        assert_eq!(method, "POST");
        assert_eq!(path, "/api/aifeatures/translate/v1/setting");
        assert_eq!(
            decoded,
            &json!({"threadId": "fake-thread-3", "type": 0, "settings": {"auto": true, "desLang": "ja"}})
        );
    }

    // Invalid types -> 400 without network calls
    let before = state.calls.lock().unwrap().len();
    for bad_body in [
        r#"{}"#,
        r#"{"threadId":"fake-thread"}"#,
        r#"{"settings":{"auto":true}}"#,
        r#"{"threadId":"fake-thread","settings":123}"#,
        r#"{"threadId":"fake-thread","settings":[]}"#,
        r#"{"threadId":"fake-thread","settings":"{broken"}"#,
        r#"{"threadId":"fake-thread","type":"invalid","auto":true}"#,
        r#"{"params":[]}"#,
        r#"{"params":"{broken"}"#,
    ] {
        let res = send(&app, "POST", "/api/svc/update_translate_setting", &cookie, bad_body).await;
        assert_eq!(res.0, 400, "expected 400 for {bad_body}, got {}", res.2);
    }
    assert_eq!(state.calls.lock().unwrap().len(), before);
}

#[derive(Clone)]
struct ZnoiseState {
    calls: Arc<Mutex<Vec<(String, String, Value)>>>,
    replies: Arc<Mutex<VecDeque<(u16, Value)>>>,
}

async fn fake_znoise(State(state): State<ZnoiseState>, request: Request) -> Response {
    let (method, path, _q, encoded) = extract_params(request).await;
    let body = crypto::postlogin(&json!({"data": encoded}), SESSION_KEY).unwrap();
    state.calls.lock().unwrap().push((method, path, body.clone()));
    if let Some((status, val)) = state.replies.lock().unwrap().pop_front() {
        return (StatusCode::from_u16(status).unwrap(), Json(val)).into_response();
    }
    let fids_out: Vec<String> = body["fids"]
        .as_array()
        .unwrap_or(&Vec::new())
        .iter()
        .map(|v| format!("n_u_{}", v.as_i64().unwrap()))
        .collect();
    let gids_out: Vec<String> = body["gids"]
        .as_array()
        .unwrap_or(&Vec::new())
        .iter()
        .map(|v| format!("n_g_{}", v.as_i64().unwrap()))
        .collect();
    Json(json!({
        "error_code": 0,
        "data": crypto::session_encrypt(SESSION_KEY, &json!({
            "error_code": 0,
            "data": {"fids": fids_out, "gids": gids_out}
        }))
        .unwrap()
    }))
    .into_response()
}

#[tokio::test]
async fn get_noised_ids_primary_fallback_empty_validation_and_endpoint_policy() {
    assert!(
        ZaloEndpoints::default()
            .server_url("https://zwid.api.zalo.me/api/znoise")
            .is_ok()
    );

    let state = ZnoiseState {
        calls: Arc::new(Mutex::new(Vec::new())),
        replies: Arc::new(Mutex::new(VecDeque::new())),
    };
    let fake = FakeZalo::spawn(Router::new().fallback(any(fake_znoise)).with_state(state.clone())).await;
    let root = Fixture::new();
    write_private_atomic(
        &root.0.join("session.json"),
        &serde_json::to_vec(&json!({
            "zpw_sek": "fake-cookie",
            "uid": "fake-own-znoise",
            "client": "pc",
            "device_id": "fake-dev-znoise",
            "zpw_enk": SESSION_KEY
        }))
        .unwrap(),
    )
    .unwrap();
    let app = router_with_endpoints(
        root.config(&[("ZALO_PC_WS", "0")]).unwrap(),
        ZaloEndpoints::loopback(fake.addr),
    );
    let cookie = login_ok(&app).await;

    // (c) empty input returns empty without network call
    for empty_input in ["{}", r#"{"fids":[],"gids":null}"#, r#"{"fids":"","gids":"  "}"#] {
        let res = send(&app, "POST", "/api/svc/get_noised_ids", &cookie, empty_input).await;
        assert_eq!(res.0, 200, "{}", res.2);
        assert_eq!(res.2["data"], json!({"fids": [], "gids": []}));
    }
    assert!(state.calls.lock().unwrap().is_empty());

    // (d) invalid inputs return 400 without network call
    for invalid_input in [
        json!({"fids": [-1]}),
        json!({"fids": ["abc"]}),
        json!({"fids": true}),
        json!({"fids": 123}),
        json!({"fids": "[broken"}),
        json!({"gids": (0_i64..201_i64).collect::<Vec<_>>()}),
    ] {
        let res = send(&app, "POST", "/api/svc/get_noised_ids", &cookie, invalid_input.to_string()).await;
        assert_eq!(res.0, 400, "expected 400 for {invalid_input}: {}", res.2);
    }
    assert!(state.calls.lock().unwrap().is_empty());

    // (a) primary succeeds on attempt 1 (and supports CSV / params string)
    let res = send(
        &app,
        "POST",
        "/api/svc/get_noised_ids",
        &cookie,
        r#"{"fids":"101, 102","gids":[201]}"#,
    )
    .await;
    assert_eq!(res.0, 200, "{}", res.2);
    assert_eq!(
        res.2["data"],
        json!({"fids": ["n_u_101", "n_u_102"], "gids": ["n_g_201"]})
    );
    assert_eq!(state.calls.lock().unwrap().len(), 1);
    assert_eq!(
        state.calls.lock().unwrap()[0],
        (
            "POST".to_owned(),
            "/api/znoise".to_owned(),
            json!({"fids": [101, 102], "gids": [201]})
        )
    );

    // (b) attempt 1 returns 503, fallback attempt 2 succeeds 200
    state.calls.lock().unwrap().clear();
    state.replies.lock().unwrap().push_back((503, json!({})));
    let res_503 = send(
        &app,
        "POST",
        "/api/svc/get_noised_ids",
        &cookie,
        r#"{"fids":[301],"gids":[]}"#,
    )
    .await;
    assert_eq!(res_503.0, 200, "{}", res_503.2);
    assert_eq!(res_503.2["data"], json!({"fids": ["n_u_301"], "gids": []}));
    assert_eq!(state.calls.lock().unwrap().len(), 2);

    // (b2) attempt 1 returns error_code 114, fallback attempt 2 succeeds 200
    state.calls.lock().unwrap().clear();
    state
        .replies
        .lock()
        .unwrap()
        .push_back((200, json!({"error_code": 114, "data": ""})));
    let res_114 = send(
        &app,
        "POST",
        "/api/svc/get_noised_ids",
        &cookie,
        r#"{"params":"{\"fids\":[401],\"gids\":[402]}"}"#,
    )
    .await;
    assert_eq!(res_114.0, 200, "{}", res_114.2);
    assert_eq!(
        res_114.2["data"],
        json!({"fids": ["n_u_401"], "gids": ["n_g_402"]})
    );
    assert_eq!(state.calls.lock().unwrap().len(), 2);

    // Batching > 100 items
    state.calls.lock().unwrap().clear();
    let many_fids: Vec<i64> = (1_i64..=105_i64).collect();
    let res_batch = send(
        &app,
        "POST",
        "/api/svc/get_noised_ids",
        &cookie,
        json!({"fids": many_fids, "gids": [900]}).to_string(),
    )
    .await;
    assert_eq!(res_batch.0, 200, "{}", res_batch.2);
    assert_eq!(res_batch.2["data"]["fids"].as_array().unwrap().len(), 105);
    assert_eq!(res_batch.2["data"]["gids"], json!(["n_g_900"]));
    assert_eq!(state.calls.lock().unwrap().len(), 3);
}

#[derive(Clone)]
struct ZCloudState {
    zcloud_key_calls: Arc<AtomicUsize>,
    zfamily_key_calls: Arc<AtomicUsize>,
    override_enk: Arc<Mutex<Option<(String, String)>>>,
    calls: Arc<Mutex<Vec<(String, String, String, Value)>>>,
}

fn pc_zcloud_encrypt(b64_key: &str, value: &Value) -> String {
    let key = STANDARD.decode(b64_key).unwrap();
    let plain = serde_json::to_vec(value).unwrap();
    let cipher = crypto::encrypt_with_iv(&key, &ZCLOUD_PC_IV, &plain).unwrap();
    let mut out = Vec::with_capacity(16 + cipher.len());
    out.extend_from_slice(&ZCLOUD_PC_IV);
    out.extend_from_slice(&cipher);
    STANDARD.encode(&out)
}

fn pc_zcloud_decrypt_params(b64_key: &str, encoded: &str) -> Value {
    if encoded.is_empty() {
        return Value::Null;
    }
    let key = STANDARD.decode(b64_key).unwrap();
    let mut raw = STANDARD.decode(encoded).unwrap();
    assert!(
        raw.len() >= 32,
        "PC 98yS params phai ghep 16 byte IV dau + ciphertext (>=32 byte), co {}",
        raw.len()
    );
    let (iv, ct) = raw.split_at_mut(16);
    let plain = crypto::decrypt_with_iv(&key, iv, ct).unwrap();
    serde_json::from_slice(plain).unwrap()
}

async fn fake_zcloud(State(state): State<ZCloudState>, request: Request) -> Response {
    let (cloud_hdr, family_hdr, origin) = {
        let header = |name: &str| request.headers().get(name).and_then(|v| v.to_str().ok()).map(str::to_owned);
        (header("cloud-viewer-key"), header("zfamily-viewer-key"), header("origin"))
    };
    let (method, path, q, encoded) = extract_params(request).await;
    if path == "/api/getCloudViewerKey" {
        assert_eq!(method, "GET");
        let req_body = crypto::postlogin(&json!({"data": encoded}), SESSION_KEY).unwrap();
        assert_eq!(req_body, json!({}));
        state.zcloud_key_calls.fetch_add(1, Ordering::SeqCst);
        return Json(json!({
            "error_code": 0,
            "data": crypto::session_encrypt(SESSION_KEY, &json!({
                "error_code": 0,
                "data": {"viewer_key": "vk-zcloud-1", "enk": STANDARD.encode(ZCLOUD_RAW_KEY)}
            }))
            .unwrap()
        }))
        .into_response();
    }
    if path == "/api/getFamilyViewerKey" {
        assert_eq!(method, "GET");
        let req_body = crypto::postlogin(&json!({"data": encoded}), SESSION_KEY).unwrap();
        assert_eq!(req_body, json!({}));
        state.zfamily_key_calls.fetch_add(1, Ordering::SeqCst);
        let b64_key = STANDARD.encode(ZFAMILY_RAW_KEY);
        return Json(json!({
            "error_code": 0,
            "data": crypto::session_encrypt(SESSION_KEY, &json!({
                "error_code": 0,
                "data": {"viewer_key": "vk-zfamily-1", "enk": b64_key}
            }))
            .unwrap()
        }))
        .into_response();
    }

    // PC gửi viewer key bằng header (cloud-viewer-key / zfamily-viewer-key), KHÔNG qua query —
    // query viewer_key là gốc lỗi outer -205 (invalid_cloud_viewer_key) trên máy thật.
    assert!(!q.contains_key("viewer_key"), "{path}: viewer key khong duoc nam trong query");
    assert_eq!(origin.as_deref(), Some("https://chat.zalo.me"), "{path}: giu Origin nhu moi loi goi khac");
    let viewer_key = if path.starts_with("/zfamily/") {
        assert!(cloud_hdr.is_none(), "{path}: family khong mang header cloud");
        family_hdr.unwrap_or_default()
    } else {
        assert!(family_hdr.is_none(), "{path}: cloud khong mang header family");
        cloud_hdr.unwrap_or_default()
    };
    let expected_key = if let Some((vk, enk)) = state.override_enk.lock().unwrap().clone() {
        assert_eq!(viewer_key, vk);
        enk
    } else if path.starts_with("/zfamily/") {
        assert_eq!(viewer_key, "vk-zfamily-1");
        STANDARD.encode(ZFAMILY_RAW_KEY)
    } else {
        assert_eq!(viewer_key, "vk-zcloud-1");
        STANDARD.encode(ZCLOUD_RAW_KEY)
    };

    let req_body = pc_zcloud_decrypt_params(&expected_key, &encoded);
    state
        .calls
        .lock()
        .unwrap()
        .push((method, path.clone(), viewer_key, req_body));
    let encrypted_reply = pc_zcloud_encrypt(&expected_key, &json!({"ok_path": path}));
    Json(json!({"error_code": 0, "data": encrypted_reply})).into_response()
}

#[tokio::test]
async fn zcloud_and_zfamily_all_14_services_cache_refresh_and_override() {
    for url in [
        "https://zcloud-api.zalo.me",
        "https://zcld.chat.zalo.me",
        "https://zfml.chat.zalo.me",
    ] {
        assert!(ZaloEndpoints::default().server_url(url).is_ok(), "{url}");
    }

    let state = ZCloudState {
        zcloud_key_calls: Arc::new(AtomicUsize::new(0)),
        zfamily_key_calls: Arc::new(AtomicUsize::new(0)),
        override_enk: Arc::new(Mutex::new(None)),
        calls: Arc::new(Mutex::new(Vec::new())),
    };
    let fake = FakeZalo::spawn(Router::new().fallback(any(fake_zcloud)).with_state(state.clone())).await;
    let root = Fixture::new();
    let dev = "fake-dev-zc-all";
    write_private_atomic(
        &root.0.join("session.json"),
        &serde_json::to_vec(&json!({
            "zpw_sek": "fake-cookie",
            "uid": "fake-own-zc-all",
            "client": "pc",
            "device_id": dev,
            "zpw_enk": SESSION_KEY,
            "service_map": {
                "zcloud": [format!("http://{}", fake.addr)],
                "zfamily": [format!("http://{}", fake.addr)]
            }
        }))
        .unwrap(),
    )
    .unwrap();
    let app = router_with_endpoints(
        root.config(&[("ZALO_PC_WS", "0")]).unwrap(),
        ZaloEndpoints::loopback(fake.addr),
    );
    let cookie = login_ok(&app).await;

    let cases: Vec<(&str, Value, &str, &str, Value)> = vec![
        ("get_cloud_info", json!({}), "GET", "/zalocloud/cloudinfopcweb/v1/info", Value::Null),
        ("get_cloud_settings", json!({}), "GET", "/cloudmedia/info/pc/v1/cloud-settings", Value::Null),
        ("get_usage_my_cloud", json!({}), "GET", "/cloudmedia/info/pc/v1/usage-mycloud", Value::Null),
        ("get_usage_z_cloud", json!({}), "GET", "/cloudmedia/info/pc/v2/usage", Value::Null),
        ("get_family_usage", json!({}), "GET", "/cloudmedia/info/pc/v1/family-usage", Value::Null),
        ("get_family_profile", json!({}), "GET", "/zfamily/pc/family-profile/v1/family", Value::Null),
        ("get_cloud_upload_url", json!({"numberOfFiles": 5}), "GET", "/zalocloud/migration/v1/getuploadurl", json!({"number_of_files": 5})),
        ("get_cloud_download_urls", json!({"listNoiseIds": ["n1", "n2"]}), "GET", "/cloudmedia/downloadurls/pc/v1", json!({"list_noise_ids": ["n1", "n2"]})),
        ("verify_cloud_media", json!({"options": {"cursor": "c1"}}), "GET", "/cloudmedia/queue/pc/verify", json!({"cursor": "c1"})),
        ("ack_cloud_onboarding", json!({"payload": {"step": 1}}), "POST", "/cloudmedia/onboarding/pc/ack/v1", json!({"step": 1})),
        ("submit_cloud_verify_action", json!({"payload": {"action": "verify"}}), "POST", "/cloudmedia/onboarding/pc/ack/v2", json!({"action": "verify"})),
        ("migrate_cloud_recent", json!({"payload": {"limit": 10}}), "POST", "/zalocloud/migration/v1/migraterecent", json!({"limit": 10})),
        ("reset_cloud_queue", json!({"confirm": true}), "GET", "/cloudmedia/queue/pc/reset", Value::Null),
        ("submit_cloud_media_ext_info", json!({"info": [{"id": "m1"}]}), "POST", "/cloudmedia/queue/pc/submitMediaExtInfo", json!({"info": [{"id": "m1"}]})),
    ];

    for (action, input, expected_method, expected_path, expected_body) in &cases {
        let res = send(&app, "POST", &format!("/api/svc/{action}"), &cookie, input.to_string()).await;
        assert_eq!(res.0, 200, "{action}: {}", res.2);
        assert_eq!(res.2["ok"], true, "{action}");
        assert_eq!(res.2["data"]["ok_path"], *expected_path, "{action}");
        let calls = state.calls.lock().unwrap();
        let (method, path, viewer_key, body) = calls.last().unwrap();
        assert_eq!(method, expected_method, "{action}");
        assert_eq!(path, expected_path, "{action}");
        assert_eq!(
            viewer_key,
            if *action == "get_family_profile" { "vk-zfamily-1" } else { "vk-zcloud-1" },
            "{action}"
        );
        assert_eq!(body, expected_body, "{action}");
    }

    // Cache hit: 13 zcloud actions shared 1 zcloud get-viewer-key call, 1 zfamily action used 1 call
    assert_eq!(state.zcloud_key_calls.load(Ordering::SeqCst), 1);
    assert_eq!(state.zfamily_key_calls.load(Ordering::SeqCst), 1);

    // Subsequent call hits cache
    let cached_res = send(&app, "POST", "/api/svc/get_cloud_info", &cookie, "{}").await;
    assert_eq!(cached_res.0, 200, "{}", cached_res.2);
    assert_eq!(state.zcloud_key_calls.load(Ordering::SeqCst), 1);

    // forceRefresh: true calls get-viewer-key again
    let refresh_res = send(
        &app,
        "POST",
        "/api/svc/get_cloud_info",
        &cookie,
        r#"{"forceRefresh":true}"#,
    )
    .await;
    assert_eq!(refresh_res.0, 200, "{}", refresh_res.2);
    assert_eq!(state.zcloud_key_calls.load(Ordering::SeqCst), 2);

    // viewerKeyInfo bypasses step 1 completely
    let override_key = STANDARD.encode(b"abcdef0123456789abcdef0123456789");
    *state.override_enk.lock().unwrap() = Some(("vk-override".to_owned(), override_key.clone()));
    let override_res = send(
        &app,
        "POST",
        "/api/svc/get_cloud_settings",
        &cookie,
        json!({"viewerKeyInfo": {"viewer_key": "vk-override", "enk": &override_key}}).to_string(),
    )
    .await;
    assert_eq!(override_res.0, 200, "{}", override_res.2);
    assert_eq!(state.zcloud_key_calls.load(Ordering::SeqCst), 2);

    // Defaults and CSV edge cases (using cached viewer key)
    *state.override_enk.lock().unwrap() = None;
    for (action, input, expected_body) in [
        ("get_cloud_upload_url", json!({}), json!({"number_of_files": 1})),
        ("get_cloud_download_urls", json!({"listNoiseIds": "n3, n4"}), json!({"list_noise_ids": ["n3", "n4"]})),
        ("verify_cloud_media", json!({}), json!({})),
        ("ack_cloud_onboarding", json!({}), json!({})),
    ] {
        let res = send(&app, "POST", &format!("/api/svc/{action}"), &cookie, input.to_string()).await;
        assert_eq!(res.0, 200, "{action}: {}", res.2);
        let calls = state.calls.lock().unwrap();
        let (_, _, _, body) = calls.last().unwrap();
        assert_eq!(body, &expected_body, "{action}");
    }
    assert_eq!(state.zcloud_key_calls.load(Ordering::SeqCst), 2);
}

#[tokio::test]
async fn zcloud_validation_errors_never_call_network() {
    let fake = FakeZalo::spawn(Router::new().fallback(|| async {
        panic!("unexpected network call on invalid input");
        #[allow(unreachable_code)]
        Json(json!({}))
    }))
    .await;
    let root = Fixture::new();
    write_private_atomic(
        &root.0.join("session.json"),
        &serde_json::to_vec(&json!({
            "zpw_sek": "fake-cookie",
            "uid": "fake-own-zc-val",
            "client": "pc",
            "device_id": "fake-dev-zc-val",
            "zpw_enk": SESSION_KEY
        }))
        .unwrap(),
    )
    .unwrap();
    let app = router_with_endpoints(
        root.config(&[("ZALO_PC_WS", "0")]).unwrap(),
        ZaloEndpoints::loopback(fake.addr),
    );
    let cookie = login_ok(&app).await;

    // reset_cloud_queue without confirm: true
    let reset_no_confirm = send(&app, "POST", "/api/svc/reset_cloud_queue", &cookie, "{}").await;
    assert_eq!(
        (reset_no_confirm.0, reset_no_confirm.2),
        (400, json!({"error": "can confirm: true"}))
    );
    let reset_false = send(
        &app,
        "POST",
        "/api/svc/reset_cloud_queue",
        &cookie,
        r#"{"confirm":false}"#,
    )
    .await;
    assert_eq!(reset_false.0, 400);

    for (action, bad_payload) in [
        ("get_cloud_download_urls", json!({})),
        ("get_cloud_download_urls", json!({"listNoiseIds": []})),
        ("get_cloud_download_urls", json!({"listNoiseIds": ""})),
        ("get_cloud_download_urls", json!({"listNoiseIds": [123]})),
        ("get_cloud_download_urls", json!({"listNoiseIds": 42})),
        ("get_cloud_upload_url", json!({"numberOfFiles": 0})),
        ("get_cloud_upload_url", json!({"numberOfFiles": 101})),
        ("get_cloud_upload_url", json!({"numberOfFiles": "abc"})),
        ("get_cloud_upload_url", json!({"numberOfFiles": true})),
        ("submit_cloud_media_ext_info", json!({})),
        ("submit_cloud_media_ext_info", json!({"info": {}})),
        ("submit_cloud_media_ext_info", json!({"info": "{broken"})),
        ("submit_cloud_media_ext_info", json!({"info": 123})),
        ("submit_cloud_verify_action", json!({})),
        ("submit_cloud_verify_action", json!({"payload": []})),
        ("submit_cloud_verify_action", json!({"payload": "{broken"})),
        ("submit_cloud_verify_action", json!({"payload": 123})),
        ("migrate_cloud_recent", json!({})),
        ("migrate_cloud_recent", json!({"payload": []})),
        ("migrate_cloud_recent", json!({"payload": "{broken"})),
        ("migrate_cloud_recent", json!({"payload": false})),
    ] {
        let res = send(
            &app,
            "POST",
            &format!("/api/svc/{action}"),
            &cookie,
            bad_payload.to_string(),
        )
        .await;
        assert_eq!(res.0, 400, "{action} {bad_payload}: {}", res.2);
    }
}

#[tokio::test]
async fn zcloud_ssrf_and_18_actions_require_auth() {
    let fake = FakeZalo::spawn(Router::new().fallback(|| async {
        panic!("unexpected network call");
        #[allow(unreachable_code)]
        Json(json!({}))
    }))
    .await;
    let root = Fixture::new();
    write_private_atomic(
        &root.0.join("session.json"),
        &serde_json::to_vec(&json!({
            "zpw_sek": "fake-cookie",
            "uid": "fake-own-zc-ssrf",
            "client": "pc",
            "device_id": "fake-dev-zc-ssrf",
            "zpw_enk": SESSION_KEY,
            "service_map": {
                "zcloud": ["https://evil.invalid"]
            }
        }))
        .unwrap(),
    )
    .unwrap();
    let app = router_with_endpoints(
        root.config(&[("ZALO_PC_WS", "0")]).unwrap(),
        ZaloEndpoints::loopback(fake.addr),
    );
    let cookie = login_ok(&app).await;

    let ssrf_res = send(&app, "POST", "/api/svc/get_cloud_info", &cookie, "{}").await;
    assert_eq!(
        (ssrf_res.0, ssrf_res.2),
        (502, json!({"error": "url_zalo_bi_chan"}))
    );

    // 401 without app cookie
    for action in ALL_18_ACTIONS {
        let res = send(&app, "POST", &format!("/api/svc/{action}"), "", "{}").await;
        assert_eq!(
            (res.0, res.2),
            (401, json!({"error": "chua_dang_nhap_app"})),
            "{action} without app auth"
        );
    }

    // 401 after zalo logout
    assert_eq!(send(&app, "POST", "/api/zalo/logout", &cookie, "{}").await.0, 200);
    for action in ALL_18_ACTIONS {
        let res = send(&app, "POST", &format!("/api/svc/{action}"), &cookie, "{}").await;
        assert_eq!(
            (res.0, res.2),
            (401, json!({"error": "chua_dang_nhap"})),
            "{action} without zalo session"
        );
    }
}

#[derive(Clone)]
struct ZCloudRetryState {
    zcloud_key_calls: Arc<AtomicUsize>,
    zfamily_key_calls: Arc<AtomicUsize>,
    cloud_rotate: Arc<AtomicUsize>,
    family_rotate: Arc<AtomicUsize>,
    cloud_always_205: bool,
    reply_outer_code: i64,
    cloud_headers: Arc<Mutex<Vec<String>>>,
    family_headers: Arc<Mutex<Vec<String>>>,
}

impl ZCloudRetryState {
    fn new(cloud_always_205: bool, reply_outer_code: i64) -> Self {
        Self {
            zcloud_key_calls: Arc::new(AtomicUsize::new(0)),
            zfamily_key_calls: Arc::new(AtomicUsize::new(0)),
            cloud_rotate: Arc::new(AtomicUsize::new(0)),
            family_rotate: Arc::new(AtomicUsize::new(0)),
            cloud_always_205,
            reply_outer_code,
            cloud_headers: Arc::new(Mutex::new(Vec::new())),
            family_headers: Arc::new(Mutex::new(Vec::new())),
        }
    }
}

async fn spawn_zcloud_app(uid: &str, dev: &str, fake_router: Router) -> (Router, String, Fixture, FakeZalo) {
    let fake = FakeZalo::spawn(fake_router).await;
    let root = Fixture::new();
    write_private_atomic(
        &root.0.join("session.json"),
        &serde_json::to_vec(&json!({
            "zpw_sek": "fake-cookie",
            "uid": uid,
            "client": "pc",
            "device_id": dev,
            "zpw_enk": SESSION_KEY,
            "service_map": {
                "zcloud": [format!("http://{}", fake.addr)],
                "zfamily": [format!("http://{}", fake.addr)]
            }
        }))
        .unwrap(),
    )
    .unwrap();
    let app = router_with_endpoints(
        root.config(&[("ZALO_PC_WS", "0")]).unwrap(),
        ZaloEndpoints::loopback(fake.addr),
    );
    let cookie = login_ok(&app).await;
    (app, cookie, root, fake)
}

async fn fake_zcloud_retry(State(state): State<ZCloudRetryState>, request: Request) -> Response {
    let cloud_hdr = request
        .headers()
        .get("cloud-viewer-key")
        .and_then(|v| v.to_str().ok())
        .map(str::to_owned);
    let family_hdr = request
        .headers()
        .get("zfamily-viewer-key")
        .and_then(|v| v.to_str().ok())
        .map(str::to_owned);
    let (_method, path, _q, _encoded) = extract_params(request).await;

    if path == "/api/getCloudViewerKey" {
        let n = state.zcloud_key_calls.fetch_add(1, Ordering::SeqCst) + 1_usize;
        let (vk, raw_key) = if n == 1 {
            ("vk-stale-1", ZCLOUD_RAW_KEY)
        } else {
            ("vk-fresh-2", ZFAMILY_RAW_KEY)
        };
        return Json(json!({
            "error_code": 0,
            "data": crypto::session_encrypt(SESSION_KEY, &json!({
                "error_code": 0,
                "data": {"viewer_key": vk, "enk": STANDARD.encode(raw_key)}
            }))
            .unwrap()
        }))
        .into_response();
    }
    if path == "/api/getFamilyViewerKey" {
        let n = state.zfamily_key_calls.fetch_add(1, Ordering::SeqCst) + 1_usize;
        let (vk, raw_key) = if n == 1 {
            ("vk-fam-1", ZFAMILY_RAW_KEY)
        } else {
            ("vk-fam-2", ZCLOUD_RAW_KEY)
        };
        return Json(json!({
            "error_code": 0,
            "data": crypto::session_encrypt(SESSION_KEY, &json!({
                "error_code": 0,
                "data": {"viewer_key": vk, "enk": STANDARD.encode(raw_key)}
            }))
            .unwrap()
        }))
        .into_response();
    }

    if path.starts_with("/zfamily/") {
        assert!(cloud_hdr.is_none());
        let vk = family_hdr.unwrap_or_default();
        state.family_headers.lock().unwrap().push(vk.clone());
        let rotated = state.family_rotate.load(Ordering::SeqCst) > 0_usize;
        let expected_key = match (rotated, vk.as_str()) {
            (false, "vk-fam-1") => STANDARD.encode(ZFAMILY_RAW_KEY),
            (true, "vk-fam-1") => return Json(json!({"error_code": -205, "data": ""})).into_response(),
            (true, "vk-fam-2") => STANDARD.encode(ZCLOUD_RAW_KEY),
            _ => panic!("unexpected family viewer key: rotated={rotated} vk={vk}"),
        };
        let encrypted_reply = pc_zcloud_encrypt(&expected_key, &json!({"ok_path": path}));
        return Json(json!({"error_code": state.reply_outer_code, "data": encrypted_reply})).into_response();
    }

    assert!(family_hdr.is_none());
    let vk = cloud_hdr.unwrap_or_default();
    state.cloud_headers.lock().unwrap().push(vk.clone());
    if state.cloud_always_205 {
        return Json(json!({"error_code": -205, "data": ""})).into_response();
    }
    let rotated = state.cloud_rotate.load(Ordering::SeqCst) > 0_usize;
    let expected_key = match (rotated, vk.as_str()) {
        (false, "vk-stale-1") => STANDARD.encode(ZCLOUD_RAW_KEY),
        (true, "vk-stale-1") => return Json(json!({"error_code": -205, "data": ""})).into_response(),
        (true, "vk-fresh-2") => STANDARD.encode(ZFAMILY_RAW_KEY),
        _ => panic!("unexpected cloud viewer key: rotated={rotated} vk={vk}"),
    };
    let encrypted_reply = pc_zcloud_encrypt(&expected_key, &json!({"ok_path": path}));
    Json(json!({"error_code": state.reply_outer_code, "data": encrypted_reply})).into_response()
}

#[tokio::test]
async fn zcloud_outer_minus_904_succeeds_end_to_end() {
    let state = ZCloudRetryState::new(false, -904_i64);
    let (app, cookie, _root, _fake) = spawn_zcloud_app(
        "fake-own-zc-904",
        "fake-dev-zc-904",
        Router::new().fallback(any(fake_zcloud_retry)).with_state(state),
    )
    .await;

    let res = send(&app, "POST", "/api/svc/get_cloud_info", &cookie, "{}").await;
    assert_eq!(res.0, 200, "{}", res.2);
    assert_eq!(res.2["ok"], true);
    assert_eq!(res.2["data"]["ok_path"], "/zalocloud/cloudinfopcweb/v1/info");
}

#[tokio::test]
async fn zcloud_minus_205_evicts_cached_viewer_key_and_retries_once() {
    let state = ZCloudRetryState::new(false, 0_i64);
    let (app, cookie, _root, _fake) = spawn_zcloud_app(
        "fake-own-zc-205-ok",
        "fake-dev-zc-205-ok",
        Router::new().fallback(any(fake_zcloud_retry)).with_state(state.clone()),
    )
    .await;

    // Lần 1: lấy vk-stale-1 + ZCLOUD_RAW_KEY và lưu vào cache
    let first = send(&app, "POST", "/api/svc/get_cloud_info", &cookie, "{}").await;
    assert_eq!(first.0, 200, "{}", first.2);
    assert_eq!(first.2["ok"], true);
    assert_eq!(state.zcloud_key_calls.load(Ordering::SeqCst), 1);

    // Đổi trạng thái máy giả: từ chối vk-stale-1 bằng -205, chỉ chấp nhận vk-fresh-2
    state.cloud_rotate.store(1_usize, Ordering::SeqCst);

    // Lần 2: đụng -205 từ khoá đệm -> xoá cache, xin vk-fresh-2 và thử lại 1 lần -> 200
    let second = send(&app, "POST", "/api/svc/get_cloud_info", &cookie, "{}").await;
    assert_eq!(second.0, 200, "{}", second.2);
    assert_eq!(second.2["ok"], true);
    assert_eq!(state.zcloud_key_calls.load(Ordering::SeqCst), 2);
    assert_eq!(
        *state.cloud_headers.lock().unwrap(),
        vec!["vk-stale-1".to_owned(), "vk-stale-1".to_owned(), "vk-fresh-2".to_owned()]
    );

    // Lần 3: dùng khoá mới vk-fresh-2 đã lưu trong cache, không gọi lại getCloudViewerKey
    let third = send(&app, "POST", "/api/svc/get_cloud_info", &cookie, "{}").await;
    assert_eq!(third.0, 200, "{}", third.2);
    assert_eq!(state.zcloud_key_calls.load(Ordering::SeqCst), 2);
    assert_eq!(
        *state.cloud_headers.lock().unwrap(),
        vec![
            "vk-stale-1".to_owned(),
            "vk-stale-1".to_owned(),
            "vk-fresh-2".to_owned(),
            "vk-fresh-2".to_owned(),
        ]
    );
}

#[tokio::test]
async fn zcloud_minus_205_retries_at_most_once_and_family_also_refreshes() {
    let state = ZCloudRetryState::new(true, 0_i64);
    let (app, cookie, _root, _fake) = spawn_zcloud_app(
        "fake-own-zc-205-max",
        "fake-dev-zc-205-max",
        Router::new().fallback(any(fake_zcloud_retry)).with_state(state.clone()),
    )
    .await;

    // Cloud luôn trả -205 kể cả với khoá mới -> thử lại đúng 1 lần rồi trả 502
    let cloud_res = send(&app, "POST", "/api/svc/get_cloud_info", &cookie, "{}").await;
    assert_eq!(
        (cloud_res.0, cloud_res.2),
        (502, json!({"error": "outer error_code=-205"}))
    );
    assert_eq!(state.zcloud_key_calls.load(Ordering::SeqCst), 2);
    assert_eq!(
        *state.cloud_headers.lock().unwrap(),
        vec!["vk-stale-1".to_owned(), "vk-fresh-2".to_owned()]
    );

    // Family trên cùng session: lần 1 lấy vk-fam-1, sau đó bị -205 -> đổi sang vk-fam-2 và 200
    let fam1 = send(&app, "POST", "/api/svc/get_family_profile", &cookie, "{}").await;
    assert_eq!(fam1.0, 200, "{}", fam1.2);
    assert_eq!(state.zfamily_key_calls.load(Ordering::SeqCst), 1);

    state.family_rotate.store(1_usize, Ordering::SeqCst);
    let fam2 = send(&app, "POST", "/api/svc/get_family_profile", &cookie, "{}").await;
    assert_eq!(fam2.0, 200, "{}", fam2.2);
    assert_eq!(fam2.2["ok"], true);
    assert_eq!(fam2.2["data"]["ok_path"], "/zfamily/pc/family-profile/v1/family");
    assert_eq!(state.zfamily_key_calls.load(Ordering::SeqCst), 2);
    assert_eq!(
        *state.family_headers.lock().unwrap(),
        vec!["vk-fam-1".to_owned(), "vk-fam-1".to_owned(), "vk-fam-2".to_owned()]
    );
}

#[tokio::test]
async fn multistep_viewer_cache_does_not_reuse_across_relogin_same_uid_device() {
    #[derive(Clone, Default)]
    struct ReloginMsState {
        cloud_key_calls: Arc<AtomicUsize>,
        family_key_calls: Arc<AtomicUsize>,
        cloud_headers: Arc<Mutex<Vec<String>>>,
        family_headers: Arc<Mutex<Vec<String>>>,
    }

    async fn fake_relogin_ms(State(state): State<ReloginMsState>, request: Request) -> Response {
        let cloud_hdr = request
            .headers()
            .get("cloud-viewer-key")
            .and_then(|v| v.to_str().ok())
            .map(str::to_owned);
        let family_hdr = request
            .headers()
            .get("zfamily-viewer-key")
            .and_then(|v| v.to_str().ok())
            .map(str::to_owned);
        let path = request.uri().path().to_owned();

        if path == "/api/getCloudViewerKey" {
            let n = state.cloud_key_calls.fetch_add(1, Ordering::SeqCst) + 1;
            let (vk, raw_key) = if n == 1 {
                ("vk-ms-cloud-1", ZCLOUD_RAW_KEY)
            } else {
                ("vk-ms-cloud-2", ZFAMILY_RAW_KEY)
            };
            return Json(json!({
                "error_code": 0,
                "data": crypto::session_encrypt(SESSION_KEY, &json!({
                    "error_code": 0,
                    "data": {"viewer_key": vk, "enk": STANDARD.encode(raw_key)}
                }))
                .unwrap()
            }))
            .into_response();
        }
        if path == "/api/getFamilyViewerKey" {
            let n = state.family_key_calls.fetch_add(1, Ordering::SeqCst) + 1;
            let (vk, raw_key) = if n == 1 {
                ("vk-ms-fam-1", ZFAMILY_RAW_KEY)
            } else {
                ("vk-ms-fam-2", ZCLOUD_RAW_KEY)
            };
            return Json(json!({
                "error_code": 0,
                "data": crypto::session_encrypt(SESSION_KEY, &json!({
                    "error_code": 0,
                    "data": {"viewer_key": vk, "enk": STANDARD.encode(raw_key)}
                }))
                .unwrap()
            }))
            .into_response();
        }

        if path.starts_with("/zfamily/") {
            assert!(cloud_hdr.is_none());
            let vk = family_hdr.unwrap_or_default();
            state.family_headers.lock().unwrap().push(vk.clone());
            let raw_key = match vk.as_str() {
                "vk-ms-fam-1" => ZFAMILY_RAW_KEY,
                "vk-ms-fam-2" => ZCLOUD_RAW_KEY,
                _ => panic!("unexpected family viewer key: {vk}"),
            };
            let encrypted_reply = pc_zcloud_encrypt(&STANDARD.encode(raw_key), &json!({"ok_path": path}));
            return Json(json!({"error_code": 0, "data": encrypted_reply})).into_response();
        }

        assert!(family_hdr.is_none());
        let vk = cloud_hdr.unwrap_or_default();
        state.cloud_headers.lock().unwrap().push(vk.clone());
        let raw_key = match vk.as_str() {
            "vk-ms-cloud-1" => ZCLOUD_RAW_KEY,
            "vk-ms-cloud-2" => ZFAMILY_RAW_KEY,
            _ => panic!("unexpected cloud viewer key: {vk}"),
        };
        let encrypted_reply = pc_zcloud_encrypt(&STANDARD.encode(raw_key), &json!({"ok_path": path}));
        Json(json!({"error_code": 0, "data": encrypted_reply})).into_response()
    }

    let state = ReloginMsState::default();
    let fake = FakeZalo::spawn(Router::new().fallback(any(fake_relogin_ms)).with_state(state.clone())).await;

    let root1 = Fixture::new();
    write_private_atomic(
        &root1.0.join("session.json"),
        &serde_json::to_vec(&json!({
            "zpw_sek": "cookie-ms-1",
            "uid": "relogin-same-uid-ms",
            "client": "pc",
            "device_id": "relogin-same-dev-ms",
            "zpw_enk": SESSION_KEY,
            "service_map": {
                "zcloud": [format!("http://{}", fake.addr)],
                "zfamily": [format!("http://{}", fake.addr)],
            },
        }))
        .unwrap(),
    )
    .unwrap();
    let app1 = router_with_endpoints(
        root1.config(&[("ZALO_PC_WS", "0")]).unwrap(),
        ZaloEndpoints::loopback(fake.addr),
    );
    let cookie1 = login_ok(&app1).await;

    let cloud1 = send(&app1, "POST", "/api/svc/get_cloud_info", &cookie1, "{}").await;
    assert_eq!(cloud1.0, 200, "{}", cloud1.2);
    assert_eq!(cloud1.2["ok"], true);
    let fam1 = send(&app1, "POST", "/api/svc/get_family_profile", &cookie1, "{}").await;
    assert_eq!(fam1.0, 200, "{}", fam1.2);
    assert_eq!(fam1.2["ok"], true);
    assert_eq!(state.cloud_key_calls.load(Ordering::SeqCst), 1);
    assert_eq!(state.family_key_calls.load(Ordering::SeqCst), 1);

    // Đăng nhập lại cùng uid và device_id nhưng cookie/phiên mới -> phải xin viewer key mới.
    let root2 = Fixture::new();
    write_private_atomic(
        &root2.0.join("session.json"),
        &serde_json::to_vec(&json!({
            "zpw_sek": "cookie-ms-2",
            "uid": "relogin-same-uid-ms",
            "client": "pc",
            "device_id": "relogin-same-dev-ms",
            "zpw_enk": SESSION_KEY,
            "service_map": {
                "zcloud": [format!("http://{}", fake.addr)],
                "zfamily": [format!("http://{}", fake.addr)],
            },
        }))
        .unwrap(),
    )
    .unwrap();
    let app2 = router_with_endpoints(
        root2.config(&[("ZALO_PC_WS", "0")]).unwrap(),
        ZaloEndpoints::loopback(fake.addr),
    );
    let cookie2 = login_ok(&app2).await;

    let cloud2 = send(&app2, "POST", "/api/svc/get_cloud_info", &cookie2, "{}").await;
    assert_eq!(cloud2.0, 200, "{}", cloud2.2);
    assert_eq!(cloud2.2["ok"], true);
    let fam2 = send(&app2, "POST", "/api/svc/get_family_profile", &cookie2, "{}").await;
    assert_eq!(fam2.0, 200, "{}", fam2.2);
    assert_eq!(fam2.2["ok"], true);

    assert_eq!(state.cloud_key_calls.load(Ordering::SeqCst), 2);
    assert_eq!(state.family_key_calls.load(Ordering::SeqCst), 2);
    assert_eq!(
        *state.cloud_headers.lock().unwrap(),
        vec!["vk-ms-cloud-1".to_owned(), "vk-ms-cloud-2".to_owned()]
    );
    assert_eq!(
        *state.family_headers.lock().unwrap(),
        vec!["vk-ms-fam-1".to_owned(), "vk-ms-fam-2".to_owned()]
    );

    super::super::svc::clear_viewer_caches_for_uid("relogin-same-uid-ms");
}
