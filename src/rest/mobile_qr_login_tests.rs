use serde_json::json;

use super::{
    mobile_test_harness::seed_mobile_account,
    mobile_timeline_tests::sample_mobile_session,
    router,
    tests::{login_ok, send},
};
use crate::{
    mobile::login::{
        QR_LOGIN_MAX_LEN, QR_TOKEN_MAX_LEN, QrLoginError, confirm_pcweb_qr, decode_pcweb_qr,
        is_valid_qr_login_ztoken, is_valid_qr_token,
    },
    storage::write_private_atomic,
    test_support::Fixture,
};

#[test]
fn ztoken_regex_validation_matches_apk_rule() {
    assert!(is_valid_qr_login_ztoken("Z1@a"));
    assert!(is_valid_qr_login_ztoken("Z123456@Abc_def!"));
    assert!(is_valid_qr_login_ztoken("Z99@123@456"));
    assert!(is_valid_qr_login_ztoken(
        "Z0@!#$%&()*+,./:;<=>?@[\\]^_`{|}~\""
    ));

    assert!(!is_valid_qr_login_ztoken(""));
    assert!(!is_valid_qr_login_ztoken("123@abc"));
    assert!(!is_valid_qr_login_ztoken("z123@abc"));
    assert!(!is_valid_qr_login_ztoken("Z@abc"));
    assert!(!is_valid_qr_login_ztoken("Z12a@abc"));
    assert!(!is_valid_qr_login_ztoken("Z123abc"));
    assert!(!is_valid_qr_login_ztoken("Z123@"));
    assert!(!is_valid_qr_login_ztoken("Z123@abc'def"));
    assert!(!is_valid_qr_login_ztoken("Z123@abc-def"));
    assert!(!is_valid_qr_login_ztoken("Z123@abc def"));
    assert!(!is_valid_qr_login_ztoken("Z123@abc\ndef"));
    assert!(!is_valid_qr_login_ztoken("Z123@á"));
    assert!(!is_valid_qr_login_ztoken("Z123@abc\x7f"));
}

#[test]
fn qr_token_and_domain_helpers_validate_bounds() {
    assert!(is_valid_qr_token("tok123"));
    assert!(is_valid_qr_token("Z1@abc"));
    assert!(is_valid_qr_token(&"a".repeat(QR_TOKEN_MAX_LEN)));

    assert!(!is_valid_qr_token(""));
    assert!(!is_valid_qr_token(&"a".repeat(QR_TOKEN_MAX_LEN + 1)));
    assert!(!is_valid_qr_token("a b"));
    assert!(!is_valid_qr_token("a\nb"));
    assert!(!is_valid_qr_token("á"));

    assert_eq!(
        decode_pcweb_qr(""),
        Err(QrLoginError::InvalidArgument("qr_khong_duoc_rong"))
    );
    assert_eq!(
        decode_pcweb_qr("   "),
        Err(QrLoginError::InvalidArgument("qr_khong_duoc_rong"))
    );
    let over_qr = format!("Z1@{}", "a".repeat(QR_LOGIN_MAX_LEN));
    assert_eq!(
        decode_pcweb_qr(&over_qr),
        Err(QrLoginError::InvalidArgument("qr_qua_dai"))
    );
    let padded_over_qr = format!("{}Z1@a", " ".repeat(QR_LOGIN_MAX_LEN));
    assert_eq!(
        decode_pcweb_qr(&padded_over_qr),
        Err(QrLoginError::InvalidArgument("qr_qua_dai"))
    );
    assert_eq!(
        decode_pcweb_qr("not-a-qr"),
        Err(QrLoginError::InvalidArgument("qr_khong_dung_dinh_dang"))
    );
    assert_eq!(
        decode_pcweb_qr("  Z123456@Abc_def!  "),
        Err(QrLoginError::InvalidArgument("qr_khong_dung_dinh_dang"))
    );
    assert_eq!(
        decode_pcweb_qr("Z123456@Abc_def!"),
        Err(QrLoginError::Unsupported("chua_ho_tro_giai_ma_qr_dang_nhap"))
    );

    assert_eq!(
        confirm_pcweb_qr("", true),
        Err(QrLoginError::InvalidArgument("qr_token_khong_duoc_rong"))
    );
    assert_eq!(
        confirm_pcweb_qr("   ", false),
        Err(QrLoginError::InvalidArgument("qr_token_khong_duoc_rong"))
    );
    assert_eq!(
        confirm_pcweb_qr(&"a".repeat(QR_TOKEN_MAX_LEN + 1), true),
        Err(QrLoginError::InvalidArgument("qr_token_qua_dai"))
    );
    let padded_over_token = format!("{}tok", " ".repeat(QR_TOKEN_MAX_LEN));
    assert_eq!(
        confirm_pcweb_qr(&padded_over_token, true),
        Err(QrLoginError::InvalidArgument("qr_token_qua_dai"))
    );
    assert_eq!(
        confirm_pcweb_qr("bad token", true),
        Err(QrLoginError::InvalidArgument("qr_token_khong_hop_le"))
    );
    assert_eq!(
        confirm_pcweb_qr("  tok_123  ", true),
        Err(QrLoginError::InvalidArgument("qr_token_khong_hop_le"))
    );
    assert_eq!(
        confirm_pcweb_qr("tok_123", true),
        Err(QrLoginError::Unsupported(
            "chua_ho_tro_xac_nhan_qr_dang_nhap"
        ))
    );
    assert_eq!(
        confirm_pcweb_qr("tok_123", false),
        Err(QrLoginError::Unsupported(
            "chua_ho_tro_xac_nhan_qr_dang_nhap"
        ))
    );
}

#[tokio::test]
async fn qr_login_endpoints_require_app_auth() {
    let root = Fixture::new();
    let app = router(root.config(&[]).unwrap());

    for (path, payload) in [
        ("/api/mobile/qr_login/decode", r#"{"qr":"Z123456@Abc_def!"}"#),
        (
            "/api/mobile/qr_login/confirm",
            r#"{"qr_token":"tok_123","dong_y":true}"#,
        ),
    ] {
        let (code, _, body) = send(&app, "POST", path, "", payload).await;
        assert_eq!(
            (code, body),
            (401, json!({"error": "chua_dang_nhap_app"})),
            "{path}"
        );
    }
}

#[tokio::test]
async fn qr_login_endpoints_reject_pc_and_web_modes() {
    for mode in ["pc", "web"] {
        let root = Fixture::new();
        let accounts_json = serde_json::to_vec(&json!({
            "root_uid": "one",
            "modes": { "one": mode },
        }))
        .unwrap();
        write_private_atomic(&root.0.join("accounts.json"), &accounts_json).unwrap();

        let app = router(root.config(&[]).unwrap());
        let cookie = login_ok(&app).await;

        let (decode_code, _, decode_body) = send(
            &app,
            "POST",
            "/api/mobile/qr_login/decode",
            &cookie,
            r#"{"qr":"Z123456@Abc_def!"}"#,
        )
        .await;
        assert_eq!(decode_code, 400, "{mode}: {decode_body}");
        assert_eq!(decode_body["ok"], false, "{mode}: {decode_body}");
        assert_eq!(
            decode_body["error"], "chi_ho_tro_phien_dien_thoai",
            "{mode}: {decode_body}"
        );

        let (confirm_code, _, confirm_body) = send(
            &app,
            "POST",
            "/api/mobile/qr_login/confirm",
            &cookie,
            r#"{"qr_token":"tok_123","dong_y":true}"#,
        )
        .await;
        assert_eq!(confirm_code, 400, "{mode}: {confirm_body}");
        assert_eq!(confirm_body["ok"], false, "{mode}: {confirm_body}");
        assert_eq!(
            confirm_body["error"], "chi_ho_tro_phien_dien_thoai",
            "{mode}: {confirm_body}"
        );
    }
}

#[tokio::test]
async fn qr_login_endpoints_validate_inputs_on_mobile_mode() {
    let root = Fixture::new();
    seed_mobile_account(&root, sample_mobile_session(1001));
    let app = router(root.config(&[]).unwrap());
    let cookie = login_ok(&app).await;

    let over_qr = serde_json::to_string(&json!({
        "qr": format!("Z1@{}", "a".repeat(QR_LOGIN_MAX_LEN))
    }))
    .unwrap();
    let padded_over_qr = serde_json::to_string(&json!({
        "qr": format!("{}Z1@a", " ".repeat(QR_LOGIN_MAX_LEN))
    }))
    .unwrap();
    for (payload, expected_err) in [
        ("{}".to_owned(), "qr_khong_duoc_rong"),
        (r#"{"qr":""}"#.to_owned(), "qr_khong_duoc_rong"),
        (r#"{"qr":123}"#.to_owned(), "qr_phai_la_chuoi"),
        (over_qr, "qr_qua_dai"),
        (padded_over_qr, "qr_qua_dai"),
        (
            r#"{"qr":"invalid-qr"}"#.to_owned(),
            "qr_khong_dung_dinh_dang",
        ),
        (
            r#"{"qr":"  Z123456@Abc_def!  "}"#.to_owned(),
            "qr_khong_dung_dinh_dang",
        ),
    ] {
        let (code, _, body) =
            send(&app, "POST", "/api/mobile/qr_login/decode", &cookie, payload).await;
        assert_eq!(code, 400, "{expected_err}: {body}");
        assert_eq!(body["ok"], false, "{expected_err}: {body}");
        assert_eq!(body["error"], expected_err, "{body}");
    }

    let over_token = serde_json::to_string(&json!({
        "qr_token": "a".repeat(QR_TOKEN_MAX_LEN + 1),
        "dong_y": true
    }))
    .unwrap();
    let padded_over_token = serde_json::to_string(&json!({
        "qr_token": format!("{}tok", " ".repeat(QR_TOKEN_MAX_LEN)),
        "dong_y": true
    }))
    .unwrap();
    for (payload, expected_err) in [
        (r#"{"dong_y":true}"#.to_owned(), "qr_token_khong_duoc_rong"),
        (
            r#"{"qr_token":"","dong_y":true}"#.to_owned(),
            "qr_token_khong_duoc_rong",
        ),
        (
            r#"{"qr_token":123,"dong_y":true}"#.to_owned(),
            "qr_token_phai_la_chuoi",
        ),
        (r#"{"qr_token":"tok_123"}"#.to_owned(), "dong_y_phai_la_bool"),
        (
            r#"{"qr_token":"tok_123","dong_y":"true"}"#.to_owned(),
            "dong_y_phai_la_bool",
        ),
        (over_token, "qr_token_qua_dai"),
        (padded_over_token, "qr_token_qua_dai"),
        (
            r#"{"qr_token":"tok with space","dong_y":false}"#.to_owned(),
            "qr_token_khong_hop_le",
        ),
        (
            r#"{"qr_token":"  tok_123  ","dong_y":true}"#.to_owned(),
            "qr_token_khong_hop_le",
        ),
    ] {
        let (code, _, body) = send(
            &app,
            "POST",
            "/api/mobile/qr_login/confirm",
            &cookie,
            payload,
        )
        .await;
        assert_eq!(code, 400, "{expected_err}: {body}");
        assert_eq!(body["ok"], false, "{expected_err}: {body}");
        assert_eq!(body["error"], expected_err, "{body}");
    }
}

#[tokio::test]
async fn qr_login_endpoints_require_live_mobile_session() {
    // Tài khoản Mobile nhưng chưa có mobile_session.json
    let root_no_sess = Fixture::new();
    write_private_atomic(
        &root_no_sess.0.join("accounts.json"),
        br#"{"root_uid":"100","modes":{"100":"mobile"},"mobile_uids":{"100":100}}"#,
    )
    .unwrap();
    let app_no_sess = router(root_no_sess.config(&[]).unwrap());
    let cookie_no_sess = login_ok(&app_no_sess).await;

    let (c1, _, b1) = send(
        &app_no_sess,
        "POST",
        "/api/mobile/qr_login/decode",
        &cookie_no_sess,
        r#"{"qr":"Z123456@Abc_def!"}"#,
    )
    .await;
    assert_eq!(c1, 400, "{b1}");
    assert_eq!(b1["ok"], false);
    assert_eq!(b1["error"], "phien_dien_thoai_chua_san_sang");

    let (c2, _, b2) = send(
        &app_no_sess,
        "POST",
        "/api/mobile/qr_login/confirm",
        &cookie_no_sess,
        r#"{"qr_token":"tok_123","dong_y":true}"#,
    )
    .await;
    assert_eq!(c2, 400, "{b2}");
    assert_eq!(b2["ok"], false);
    assert_eq!(b2["error"], "phien_dien_thoai_chua_san_sang");

    // Tài khoản Mobile nhưng phiên đã hết hạn
    let root_expired = Fixture::new();
    let mut expired = sample_mobile_session(1002);
    expired.mark_expired(102, "het_han");
    seed_mobile_account(&root_expired, expired);
    let app_expired = router(root_expired.config(&[]).unwrap());
    let cookie_expired = login_ok(&app_expired).await;

    let (c3, _, b3) = send(
        &app_expired,
        "POST",
        "/api/mobile/qr_login/decode",
        &cookie_expired,
        r#"{"qr":"Z123456@Abc_def!"}"#,
    )
    .await;
    assert_eq!(c3, 400, "{b3}");
    assert_eq!(b3["ok"], false);
    assert_eq!(b3["error"], "phien_dien_thoai_chua_san_sang");

    let (c4, _, b4) = send(
        &app_expired,
        "POST",
        "/api/mobile/qr_login/confirm",
        &cookie_expired,
        r#"{"qr_token":"tok_123","dong_y":false}"#,
    )
    .await;
    assert_eq!(c4, 400, "{b4}");
    assert_eq!(b4["ok"], false);
    assert_eq!(b4["error"], "phien_dien_thoai_chua_san_sang");
}

#[tokio::test]
async fn qr_login_endpoints_return_501_when_mobile_session_is_ready() {
    let root = Fixture::new();
    seed_mobile_account(&root, sample_mobile_session(1001));
    let app = router(root.config(&[]).unwrap());
    let cookie = login_ok(&app).await;

    let (decode_code, _, decode_body) = send(
        &app,
        "POST",
        "/api/mobile/qr_login/decode",
        &cookie,
        r#"{"qr":"Z123456@Abc_def!"}"#,
    )
    .await;
    assert_eq!(decode_code, 501, "{decode_body}");
    assert_eq!(decode_body["ok"], false);
    assert_eq!(decode_body["error"], "chua_ho_tro_giai_ma_qr_dang_nhap");
    assert!(!decode_body["message"].as_str().unwrap_or("").is_empty());

    for dong_y in [true, false] {
        let payload = serde_json::to_string(&json!({
            "qr_token": "tok_123",
            "dong_y": dong_y,
        }))
        .unwrap();
        let (confirm_code, _, confirm_body) = send(
            &app,
            "POST",
            "/api/mobile/qr_login/confirm",
            &cookie,
            payload,
        )
        .await;
        assert_eq!(confirm_code, 501, "{confirm_body}");
        assert_eq!(confirm_body["ok"], false);
        assert_eq!(
            confirm_body["error"],
            "chua_ho_tro_xac_nhan_qr_dang_nhap"
        );
        assert!(!confirm_body["message"].as_str().unwrap_or("").is_empty());
    }
}
