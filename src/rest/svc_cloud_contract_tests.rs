//! Hợp đồng Cloud neo vào callsite PC (RALO-TRIEN-KHAI-1-B2).
//!
//! Fixture `tests/contract/cloud-pc-vectors.json` ghi lại 6 sai lệch tĩnh ở
//! I:79-86 (snapshot PC 26.11.12): viewer key, download URLs, verify, reset,
//! upload URL, nhãn onboarding. Máy chủ giả ở đây CHỈ GHI LẠI lời gọi
//! (method/path/query/body đã giải mã), KHÔNG tự khẳng định giá trị PC —
//! chính test đối chiếu lời gọi đã ghi với fixture. Nhờ đó mock xanh không
//! tự chứng minh giống PC (lỗi mà §2.4 chỉ ra ở test cũ).
//!
//! Nền tảng sửa mã (đã REVIEW PASS ở -1-2) được cherry-pick nguyên vẹn:
//! daff32300 + b64a46f34. Các test dưới đây ĐỎ trên mã gốc (base 8e62a49d6)
//! và XANH sau khi lấy nền tảng đó.

use super::*;
use std::{
    collections::HashMap,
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

const B2_SESSION_KEY: &str = "MDEyMzQ1Njc4OWFiY2RlZg==";
const B2_ZCLOUD_RAW_KEY: &[u8; 32] = b"0123456789abcdef0123456789abcdef";
const B2_PC_CLOUD_IV: [u8; 16] = *b"zalo-pc-98yS-iv1";
const B2_ZFAMILY_RAW_KEY: &[u8; 32] = b"fedcba9876543210fedcba9876543210";
const B2_DEV: &str = "fake-dev-b2";

fn b2_pc_encrypt(b64_key: &str, value: &Value) -> String {
    let key = STANDARD.decode(b64_key).unwrap();
    let plain = serde_json::to_vec(value).unwrap();
    let cipher = crypto::encrypt_with_iv(&key, &B2_PC_CLOUD_IV, &plain).unwrap();
    let mut out = Vec::with_capacity(16 + cipher.len());
    out.extend_from_slice(&B2_PC_CLOUD_IV);
    out.extend_from_slice(&cipher);
    STANDARD.encode(&out)
}

fn b2_pc_decrypt_params(b64_key: &str, encoded: &str) -> Value {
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

/// Toàn bộ fixture PC (6 sai lệch I:79-86, 7 ca wire).
fn b2_fixture() -> Value {
    serde_json::from_str(include_str!("../../tests/contract/cloud-pc-vectors.json")).unwrap()
}

/// Một ca trong fixture theo id.
fn b2_case(id: &str) -> Value {
    b2_fixture()["deviations"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["id"].as_str() == Some(id))
        .unwrap_or_else(|| panic!("thieu ca fixture {id}"))
        .clone()
}

/// Body kỳ vọng trong fixture, thay `<device>` bằng device_id của session.
fn b2_expected_body(c: &Value) -> Value {
    let mut body = c["expected_wire"]["body"].clone();
    if let Some(obj) = body.as_object_mut() {
        for (_, v) in obj.iter_mut() {
            if v.as_str() == Some("<device>") {
                *v = json!(B2_DEV);
            }
        }
    }
    body
}

/// Tách (method, path, query, params-đã-mã-hoá) khỏi request tới máy giả.
/// GET: params nằm trong query; POST: params nằm trong form body.
async fn b2_extract(request: Request) -> (String, String, HashMap<String, String>, String) {
    let method = request.method().to_string();
    let path = request.uri().path().to_owned();
    let q: HashMap<String, String> = reqwest::Url::parse(&format!("http://fake.invalid{}", request.uri()))
        .unwrap()
        .query_pairs()
        .into_owned()
        .collect();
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

#[derive(Clone, Default)]
struct B2State {
    /// (method, path, query, body-đã-giải-mã) của mọi lời gọi, trừ viewer key
    /// cũng được ghi ở đây để test đối chiếu toàn bộ.
    calls: Arc<Mutex<Vec<(String, String, HashMap<String, String>, Value)>>>,
    /// Đường viewer-key đã gọi (đếm lần fetch lạnh/nóng).
    key_calls: Arc<Mutex<Vec<String>>>,
    /// Nếu đặt Some(code): mọi trả lời mang error_code đó, không có viewer_key.
    business_error: Arc<Mutex<Option<i64>>>,
}

async fn fake_b2_cloud(State(state): State<B2State>, request: Request) -> Response {
    let (cloud_hdr, family_hdr) = {
        let header = |name: &str| request.headers().get(name).and_then(|v| v.to_str().ok()).map(str::to_owned);
        (header("cloud-viewer-key"), header("zfamily-viewer-key"))
    };
    let (method, path, q, encoded) = b2_extract(request).await;
    // Chấp nhận CẢ đường viewer key cũ (service map + imei) lẫn mới
    // (authDomain + params rỗng) để test ĐỎ rơi đúng vào assert fixture
    // (sai path/body), không phải vì máy giả không nhận đường cũ.
    let is_key_path = matches!(
        path.as_str(),
        "/api/getCloudViewerKey"
            | "/api/getFamilyViewerKey"
            | "/api/zcloud/get-viewer-key"
            | "/api/zfamily/get-viewer-key"
    );
    if is_key_path {
        let req_body = crypto::postlogin(&json!({"data": encoded}), B2_SESSION_KEY).unwrap();
        state
            .calls
            .lock()
            .unwrap()
            .push((method, path.clone(), q, req_body));
        state.key_calls.lock().unwrap().push(path.clone());
        if let Some(code) = *state.business_error.lock().unwrap() {
            let reply = crypto::session_encrypt(
                B2_SESSION_KEY,
                &json!({"error_code": code, "data": {}}),
            )
            .unwrap();
            return Json(json!({"error_code": 0, "data": reply})).into_response();
        }
        let (vk, enk) = if path.contains("Family") || path.contains("zfamily") {
            ("vk-zfamily-1", STANDARD.encode(B2_ZFAMILY_RAW_KEY))
        } else {
            ("vk-zcloud-1", STANDARD.encode(B2_ZCLOUD_RAW_KEY))
        };
        let reply = crypto::session_encrypt(
            B2_SESSION_KEY,
            &json!({"error_code": 0, "data": {"viewer_key": vk, "enk": enk}}),
        )
        .unwrap();
        return Json(json!({"error_code": 0, "data": reply})).into_response();
    }

    // Viewer key đi bằng header theo fixture PC (`viewer_key_transport`), không qua query.
    let fixture = b2_fixture();
    let transport = &fixture["viewer_key_transport"];
    assert_eq!(transport["query"], false);
    assert!(!q.contains_key("viewer_key"), "{path}: viewer key khong duoc nam trong query");
    let viewer_key = if path.starts_with("/zfamily/") {
        assert_eq!(transport["family_header"], "zfamily-viewer-key");
        family_hdr.unwrap_or_default()
    } else {
        assert_eq!(transport["cloud_header"], "cloud-viewer-key");
        cloud_hdr.unwrap_or_default()
    };
    let expected_enk = if path.starts_with("/zfamily/") {
        STANDARD.encode(B2_ZFAMILY_RAW_KEY)
    } else {
        STANDARD.encode(B2_ZCLOUD_RAW_KEY)
    };
    assert_eq!(viewer_key, if path.starts_with("/zfamily/") { "vk-zfamily-1" } else { "vk-zcloud-1" });
    let req_body = b2_pc_decrypt_params(&expected_enk, &encoded);
    state
        .calls
        .lock()
        .unwrap()
        .push((method, path.clone(), q, req_body));
    let inner = if let Some(code) = *state.business_error.lock().unwrap() {
        json!({"error_code": code, "data": {}})
    } else {
        json!({"ok_path": path})
    };
    let reply = b2_pc_encrypt(&expected_enk, &inner);
    Json(json!({"error_code": 0, "data": reply})).into_response()
}

#[derive(Clone, Default)]
struct B2NativeState {
    calls: Arc<Mutex<Vec<(String, String, Value)>>>,
    hits: Arc<AtomicUsize>,
}

async fn fake_b2_native(State(state): State<B2NativeState>, request: Request) -> Response {
    let method = request.method().to_string();
    let path = request.uri().path().to_owned();
    let url = reqwest::Url::parse(&format!("http://fake.invalid{}", request.uri())).unwrap();
    let q: HashMap<String, String> = url.query_pairs().into_owned().collect();
    let body = crypto::postlogin(&json!({"data": q["params"].clone()}), B2_SESSION_KEY).unwrap();
    state.calls.lock().unwrap().push((method, path, body));
    let n = state.hits.fetch_add(1, Ordering::SeqCst) + 1;
    let reply = crypto::session_encrypt(
        B2_SESSION_KEY,
        &json!({"error_code": 0, "data": {"key": format!("cloud-v{n}")}}),
    )
    .unwrap();
    Json(json!({"error_code": 0, "data": reply})).into_response()
}

fn b2_session(uid: &str, service_map: Value) -> Value {
    json!({
        "zpw_sek": "fake-cookie",
        "zpw_enk": B2_SESSION_KEY,
        "uid": uid,
        "client": "pc",
        "device_id": B2_DEV,
        "service_map": service_map,
    })
}

async fn b2_login(app: &axum::Router) -> String {
    login_ok(app).await
}

#[test]
fn cloud_pc_fixture_covers_six_deviations() {
    let fx = b2_fixture();
    assert_eq!(fx["ticket"], "RALO-TRIEN-KHAI-1-B2");
    let cases = fx["deviations"].as_array().unwrap();
    assert_eq!(cases.len(), 7);
    let ids: Vec<&str> = cases.iter().map(|c| c["id"].as_str().unwrap()).collect();
    assert_eq!(
        ids,
        [
            "viewer_key_zcloud",
            "viewer_key_zfamily",
            "download_urls",
            "verify",
            "reset",
            "upload_url",
            "onboarding_label"
        ]
    );
    for c in cases {
        assert!(c["pc"]["path"].is_string(), "{}: thieu pc.path", c["id"]);
        assert!(c["expected_wire"]["method"].is_string(), "{}: thieu method", c["id"]);
        assert!(c["expected_wire"]["path"].is_string(), "{}: thieu path", c["id"]);
        assert!(c["input"].is_object(), "{}: thieu input", c["id"]);
    }
    // Mã command theo bằng chứng PC (I:79-86).
    assert_eq!(b2_case("viewer_key_zcloud")["pc"]["command"], 12741);
    assert_eq!(b2_case("viewer_key_zfamily")["pc"]["command"], 12759);
    assert_eq!(b2_case("onboarding_label")["pc"]["command"], 12747);
    // Verify PC dùng listNoiseIds (camelCase), download dùng list_noise_ids.
    assert_eq!(
        b2_case("verify")["pc"]["fields"],
        json!(["lastNoiseId", "loadType", "listNoiseIds", "tracking_source"])
    );
    assert_eq!(b2_case("download_urls")["pc"]["fields"], json!(["list_noise_ids"]));
}

#[tokio::test]
async fn cloud_pc_viewer_key_wire_matches_fixture_cold_hot_refresh() {
    let state = B2State::default();
    let fake = FakeZalo::spawn(Router::new().fallback(any(fake_b2_cloud)).with_state(state.clone())).await;
    let root = Fixture::new();
    write_private_atomic(
        &root.0.join("session.json"),
        &serde_json::to_vec(&b2_session(
            "fake-own-b2-vk",
            json!({"zcloud": [format!("http://{}", fake.addr)], "zfamily": [format!("http://{}", fake.addr)]}),
        ))
        .unwrap(),
    )
    .unwrap();
    let app = router_with_endpoints(
        root.config(&[("ZALO_PC_WS", "0")]).unwrap(),
        ZaloEndpoints::loopback(fake.addr),
    );
    let cookie = b2_login(&app).await;

    // Lạnh: get_cloud_info kéo viewer key zcloud đúng fixture.
    let r = send(&app, "POST", "/api/svc/get_cloud_info", &cookie, "{}").await;
    assert_eq!(r.0, 200, "{}", r.2);
    assert_eq!(r.2["data"]["ok_path"], "/zalocloud/cloudinfopcweb/v1/info");
    assert_eq!(state.key_calls.lock().unwrap().len(), 1);
    let c = b2_case("viewer_key_zcloud");
    // Lấy đúng lời gọi viewer key vừa ghi (dù là đường cũ hay mới) rồi
    // đối chiếu với fixture — ĐỎ phải rơi vào assert này, không phải expect.
    // (Đường dữ liệu /zfamily/... không phải đường viewer key.)
    let is_key = |p: &str| p.contains("ViewerKey") || p.contains("get-viewer-key");
    let (method, path, _q, body) = state
        .calls
        .lock()
        .unwrap()
        .iter()
        .rev()
        .find(|(_, p, _, _)| is_key(p) && !p.contains("Family") && !p.contains("zfamily"))
        .cloned()
        .expect("phai goi viewer key zcloud");
    assert_eq!(method, c["expected_wire"]["method"].as_str().unwrap());
    assert_eq!(path, c["expected_wire"]["path"].as_str().unwrap());
    assert_eq!(body, b2_expected_body(&c), "viewer key phai gui params rong");

    // Lạnh family: get_family_profile kéo viewer key family đúng fixture.
    let rf = send(&app, "POST", "/api/svc/get_family_profile", &cookie, "{}").await;
    assert_eq!(rf.0, 200, "{}", rf.2);
    assert_eq!(state.key_calls.lock().unwrap().len(), 2);
    let cf = b2_case("viewer_key_zfamily");
    let (method, path, _q, body) = state
        .calls
        .lock()
        .unwrap()
        .iter()
        .rev()
        .find(|(_, p, _, _)| is_key(p) && (p.contains("Family") || p.contains("zfamily")))
        .cloned()
        .expect("phai goi viewer key family");
    assert_eq!(method, cf["expected_wire"]["method"].as_str().unwrap());
    assert_eq!(path, cf["expected_wire"]["path"].as_str().unwrap());
    assert_eq!(body, b2_expected_body(&cf));

    // Nóng: gọi lại không fetch thêm.
    let r2 = send(&app, "POST", "/api/svc/get_cloud_info", &cookie, "{}").await;
    assert_eq!(r2.0, 200, "{}", r2.2);
    assert_eq!(state.key_calls.lock().unwrap().len(), 2, "cache nong khong duoc fetch lai");

    // forceRefresh: fetch lại.
    let r3 = send(&app, "POST", "/api/svc/get_cloud_info", &cookie, r#"{"forceRefresh":true}"#).await;
    assert_eq!(r3.0, 200, "{}", r3.2);
    assert_eq!(state.key_calls.lock().unwrap().len(), 3, "forceRefresh phai fetch lai");
}

#[tokio::test]
async fn cloud_pc_viewer_key_cache_key_ignores_service_map() {
    // Cùng uid/device, service_map zcloud trỏ hai máy giả khác nhau.
    // Khóa cache phải là uid|device|authDomain (cố định), không phải host
    // trong service map: app2 phải dùng lại khóa đã đệm, không fetch thêm.
    let state1 = B2State::default();
    let fake1 = FakeZalo::spawn(Router::new().fallback(any(fake_b2_cloud)).with_state(state1.clone())).await;
    let root1 = Fixture::new();
    write_private_atomic(
        &root1.0.join("session.json"),
        &serde_json::to_vec(&b2_session(
            "fake-own-b2-host",
            json!({"zcloud": [format!("http://{}", fake1.addr)], "zfamily": [format!("http://{}", fake1.addr)]}),
        ))
        .unwrap(),
    )
    .unwrap();
    let app1 = router_with_endpoints(
        root1.config(&[("ZALO_PC_WS", "0")]).unwrap(),
        ZaloEndpoints::loopback(fake1.addr),
    );
    let cookie1 = b2_login(&app1).await;
    let r1 = send(&app1, "POST", "/api/svc/get_cloud_info", &cookie1, "{}").await;
    assert_eq!(r1.0, 200, "{}", r1.2);
    assert_eq!(state1.key_calls.lock().unwrap().len(), 1);

    let state2 = B2State::default();
    let fake2 = FakeZalo::spawn(Router::new().fallback(any(fake_b2_cloud)).with_state(state2.clone())).await;
    let root2 = Fixture::new();
    write_private_atomic(
        &root2.0.join("session.json"),
        &serde_json::to_vec(&b2_session(
            "fake-own-b2-host",
            json!({"zcloud": [format!("http://{}", fake2.addr)], "zfamily": [format!("http://{}", fake2.addr)]}),
        ))
        .unwrap(),
    )
    .unwrap();
    let app2 = router_with_endpoints(
        root2.config(&[("ZALO_PC_WS", "0")]).unwrap(),
        ZaloEndpoints::loopback(fake2.addr),
    );
    let cookie2 = b2_login(&app2).await;
    let r2 = send(&app2, "POST", "/api/svc/get_cloud_info", &cookie2, "{}").await;
    assert_eq!(r2.0, 200, "{}", r2.2);
    assert_eq!(r2.2["data"]["ok_path"], "/zalocloud/cloudinfopcweb/v1/info");
    assert_eq!(
        state2.key_calls.lock().unwrap().len(),
        0,
        "doi service_map khong duoc lam doi khoa cache: host viewer key la authDomain co dinh"
    );
}

#[tokio::test]
async fn cloud_pc_native_viewer_key_ignores_service_map() {
    // Service map zcloud trỏ host độc: đường native vẫn phải lấy viewer key
    // từ authDomain (không hề tra service map) và trả 200.
    let state = B2NativeState::default();
    let fake = FakeZalo::spawn(Router::new().fallback(any(fake_b2_native)).with_state(state.clone())).await;
    let root = Fixture::new();
    write_private_atomic(
        &root.0.join("session.json"),
        &serde_json::to_vec(&b2_session(
            "fake-own-b2-native",
            json!({"zcloud": ["https://evil.invalid"], "zfamily": ["https://evil.invalid"]}),
        ))
        .unwrap(),
    )
    .unwrap();
    let app = router_with_endpoints(
        root.config(&[("ZALO_PC_WS", "0")]).unwrap(),
        ZaloEndpoints::loopback(fake.addr),
    );
    let cookie = b2_login(&app).await;

    let r1 = send(&app, "POST", "/api/svc/get_cloud_viewer_key", &cookie, "{}").await;
    assert_eq!(r1.0, 200, "{}", r1.2);
    assert_eq!(r1.2["data"]["key"], "cloud-v1");
    assert_eq!(state.hits.load(Ordering::SeqCst), 1);
    let c = b2_case("viewer_key_zcloud");
    let (method, path, body) = state.calls.lock().unwrap().last().cloned().unwrap();
    assert_eq!(method, c["expected_wire"]["method"].as_str().unwrap());
    assert_eq!(path, c["expected_wire"]["path"].as_str().unwrap());
    assert_eq!(body, b2_expected_body(&c), "viewer key native phai gui params rong");

    // Nóng: gọi lại không fetch thêm; force_refresh: fetch lại.
    let r2 = send(&app, "POST", "/api/svc/get_cloud_viewer_key", &cookie, "{}").await;
    assert_eq!(r2.0, 200, "{}", r2.2);
    assert_eq!(state.hits.load(Ordering::SeqCst), 1, "cache nong khong duoc fetch lai");
    let r3 = send(
        &app,
        "POST",
        "/api/svc/get_cloud_viewer_key",
        &cookie,
        r#"{"force_refresh":true}"#,
    )
    .await;
    assert_eq!(r3.0, 200, "{}", r3.2);
    assert_eq!(r3.2["data"]["key"], "cloud-v2");
    assert_eq!(state.hits.load(Ordering::SeqCst), 2, "force_refresh phai fetch lai");
}

#[tokio::test]
async fn cloud_pc_wire_matches_fixture_for_download_verify_reset_upload_onboarding() {
    let state = B2State::default();
    let fake = FakeZalo::spawn(Router::new().fallback(any(fake_b2_cloud)).with_state(state.clone())).await;
    let root = Fixture::new();
    write_private_atomic(
        &root.0.join("session.json"),
        &serde_json::to_vec(&b2_session(
            "fake-own-b2-wire",
            json!({"zcloud": [format!("http://{}", fake.addr)], "zfamily": [format!("http://{}", fake.addr)]}),
        ))
        .unwrap(),
    )
    .unwrap();
    let app = router_with_endpoints(
        root.config(&[("ZALO_PC_WS", "0")]).unwrap(),
        ZaloEndpoints::loopback(fake.addr),
    );
    let cookie = b2_login(&app).await;

    for id in ["download_urls", "verify", "reset", "upload_url", "onboarding_label"] {
        let c = b2_case(id);
        let service = c["service"].as_str().unwrap();
        let res = send(&app, "POST", &format!("/api/svc/{service}"), &cookie, c["input"].to_string()).await;
        assert_eq!(res.0, 200, "{service}: {}", res.2);
        let want_path = c["expected_wire"]["path"].as_str().unwrap();
        let (method, path, q, body) = state
            .calls
            .lock()
            .unwrap()
            .iter()
            .rev()
            .find(|(_, p, _, _)| p == want_path)
            .cloned()
            .unwrap_or_else(|| panic!("{service}: khong thay loi goi toi {want_path}"));
        assert_eq!(method, c["expected_wire"]["method"].as_str().unwrap(), "{service}: sai verb");
        assert_eq!(path, want_path, "{service}: sai path");
        assert_eq!(body, b2_expected_body(&c), "{service}: sai body so voi fixture PC");
        if id == "download_urls" {
            // PC: list_noise_ids đi theo URL query params (GET), không phải body POST.
            assert!(q.contains_key("params"), "download_urls GET phai mang params trong query");
            assert!(!q.contains_key("viewer_key"), "viewer key di bang header cloud-viewer-key");
        }
        if id == "reset" {
            // PC resetZCloud chỉ gửi ?zpw_ver&zpw_type, không có params.
            assert!(!q.contains_key("params"), "reset khong gui params");
        }
    }
}

#[test]
fn cloud_pc_onboarding_label_is_12747() {
    let catalog: Value = serde_json::from_str(include_str!("svc_catalog.json")).unwrap();
    let label = catalog["ack_cloud_onboarding"]["label"].as_str().unwrap();
    assert!(
        label.contains("12747"),
        "nhan onboarding phai ghi command 12747 (submit_onboarding_info), co: {label}"
    );
    assert!(
        !label.contains("12746"),
        "nhan onboarding khong duoc ghi 12746 (do la submit_error_info), co: {label}"
    );
}

#[tokio::test]
async fn cloud_pc_viewer_key_business_error_is_502() {
    let state = B2State::default();
    *state.business_error.lock().unwrap() = Some(40001);
    let fake = FakeZalo::spawn(Router::new().fallback(any(fake_b2_cloud)).with_state(state.clone())).await;
    let root = Fixture::new();
    write_private_atomic(
        &root.0.join("session.json"),
        &serde_json::to_vec(&b2_session(
            "fake-own-b2-errkey",
            json!({"zcloud": [format!("http://{}", fake.addr)], "zfamily": [format!("http://{}", fake.addr)]}),
        ))
        .unwrap(),
    )
    .unwrap();
    let app = router_with_endpoints(
        root.config(&[("ZALO_PC_WS", "0")]).unwrap(),
        ZaloEndpoints::loopback(fake.addr),
    );
    let cookie = b2_login(&app).await;
    // Upstream trả error_code 40001, không có viewer_key: không được bịa khóa.
    let r = send(&app, "POST", "/api/svc/get_cloud_info", &cookie, "{}").await;
    assert_eq!(r.0, 502, "{}", r.2);
}

#[tokio::test]
async fn cloud_pc_data_business_error_surfaces() {
    let state = B2State::default();
    let fake = FakeZalo::spawn(Router::new().fallback(any(fake_b2_cloud)).with_state(state.clone())).await;
    let root = Fixture::new();
    write_private_atomic(
        &root.0.join("session.json"),
        &serde_json::to_vec(&b2_session(
            "fake-own-b2-errdata",
            json!({"zcloud": [format!("http://{}", fake.addr)], "zfamily": [format!("http://{}", fake.addr)]}),
        ))
        .unwrap(),
    )
    .unwrap();
    let app = router_with_endpoints(
        root.config(&[("ZALO_PC_WS", "0")]).unwrap(),
        ZaloEndpoints::loopback(fake.addr),
    );
    let cookie = b2_login(&app).await;
    // Lần 1 OK để đệm viewer key.
    let r1 = send(&app, "POST", "/api/svc/get_cloud_info", &cookie, "{}").await;
    assert_eq!(r1.0, 200, "{}", r1.2);
    // Lần 2: upstream trả error_code 40001 — phải lộ ra cho caller, không nuốt.
    // (Tầng svc ánh xạ inner error_code thành 502 "inner error_code=40001",
    // xem src/zalo/crypto.rs ZaloError::Inner — đó là cách lỗi lộ ra, không
    // phải nuốt thành ok:true.)
    *state.business_error.lock().unwrap() = Some(40001);
    let r2 = send(&app, "POST", "/api/svc/get_cloud_info", &cookie, "{}").await;
    assert_eq!(r2.0, 502, "{}", r2.2);
    assert_eq!(
        r2.2["error"], "inner error_code=40001",
        "loi business phai hien ra, khong duoc nuot"
    );
}

#[tokio::test]
async fn cloud_pc_read_endpoints_decrypt_98ys_iv_prepended_response() {
    let state = B2State::default();
    let fake = FakeZalo::spawn(Router::new().fallback(any(fake_b2_cloud)).with_state(state.clone())).await;
    let root = Fixture::new();
    write_private_atomic(
        &root.0.join("session.json"),
        &serde_json::to_vec(&b2_session(
            "fake-own-b2-98ys-read",
            json!({"zcloud": [format!("http://{}", fake.addr)], "zfamily": [format!("http://{}", fake.addr)]}),
        ))
        .unwrap(),
    )
    .unwrap();
    let app = router_with_endpoints(
        root.config(&[("ZALO_PC_WS", "0")]).unwrap(),
        ZaloEndpoints::loopback(fake.addr),
    );
    let cookie = b2_login(&app).await;

    for (action, expected_path) in [
        ("get_cloud_settings", "/cloudmedia/info/pc/v1/cloud-settings"),
        ("get_cloud_info", "/zalocloud/cloudinfopcweb/v1/info"),
        ("get_usage_my_cloud", "/cloudmedia/info/pc/v1/usage-mycloud"),
    ] {
        let res = send(&app, "POST", &format!("/api/svc/{action}"), &cookie, "{}").await;
        assert_eq!(res.0, 200, "{action}: {}", res.2);
        assert_eq!(res.2["ok"], true, "{action}: {}", res.2);
        assert_eq!(res.2["data"]["ok_path"], expected_path, "{action}");
    }
}
