use std::{
    collections::{BTreeMap, VecDeque},
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

use axum::{
    Json, Router,
    body::to_bytes,
    extract::{Request, State},
    http::{Method, StatusCode, header},
    response::{IntoResponse, Response},
};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

use super::{
    attachment,
    media_tests::upload_request,
    mobile_timeline_tests::sample_mobile_session,
    router, router_with_endpoints,
    tests::{login_ok, send},
};
use crate::{
    accounts::SessionMode,
    mobile::{
        biz_catalog::*,
        cloud_sync::{
            build_cloud_download_urls_params, build_empty_report_img_msg_bin,
            build_send_bank_card_params, build_verify_cloud_media_params,
            clear_all_cloud_viewer_cache,
        },
        constants::*,
        crypto::{
            SocketCrypto, decrypt_zcid_params, encrypt_zcid_params, extract_zcid_identity, md5_hex,
            pack_chat_element_frame, unpack_chat_element_frame,
        },
        id_map::{
            CMD_GLOBAL_ID_TO_UID, CMD_UID_TO_GLOBAL_ID, SUBCMD_GLOBAL_ID_TO_UID,
            SUBCMD_UID_TO_GLOBAL_ID, build_global_id_to_uid_params, build_uid_to_global_id_params,
        },
        personal::*,
        profile_friends::*,
        session::{MobileSession, MobileSessionStore, MobileStateFile, SocketServerEntry},
        x25519::x25519_public_key,
    },
    storage::write_private_atomic,
    test_support::{FakeZalo, Fixture},
    zalo::http::ZaloEndpoints,
};

fn seed_mobile_account(root: &Fixture, session: MobileSession) {
    let uid_text = session.uid.to_string();
    let mut modes = serde_json::Map::new();
    modes.insert(uid_text.clone(), json!("mobile"));
    let mut mobile_uids = serde_json::Map::new();
    mobile_uids.insert(uid_text.clone(), json!(session.uid));
    let accounts_json = serde_json::to_vec(&json!({
        "root_uid": uid_text,
        "modes": modes,
        "mobile_uids": mobile_uids,
    }))
    .unwrap();
    write_private_atomic(&root.0.join("accounts.json"), &accounts_json).unwrap();
    MobileSessionStore::new(&root.0)
        .save(&MobileStateFile {
            device: None,
            session: Some(session),
            updated_at_ms: 1_700_000_000_000,
        })
        .unwrap();
}

#[tokio::test]
async fn mobile_extra_capabilities_and_not_applicable_matrix() {
    let root = Fixture::new();
    seed_mobile_account(&root, sample_mobile_session(100));

    let app = router(root.config(&[("ZALO_PC_WS", "0")]).unwrap());
    let cookie = login_ok(&app).await;

    let (code, _, caps) = send(&app, "GET", "/api/account/100/mode", &cookie, "").await;
    assert_eq!(code, 200, "{caps}");
    assert_eq!(caps["uid"], "100");
    assert_eq!(caps["mode"], "mobile");

    let list = caps["capabilities"].as_array().unwrap();

    let enabled_69 = [
        // Cloud, ZFamily, Backup & Sync Media (14)
        "get_cloud_viewer_key",
        "get_family_viewer_key",
        "get_cloud_info",
        "get_cloud_settings",
        "get_usage_my_cloud",
        "get_usage_z_cloud",
        "get_family_usage",
        "submit_cloud_media_ext_info",
        "get_cloud_download_urls",
        "get_family_profile",
        "reset_cloud_queue",
        "verify_cloud_media",
        "get_backup_msg_info",
        "submit_sync_media_actions",
        // OA, Business, Catalog/Product, Auto-Reply & Bank (22)
        "get_o_a_profile",
        "block_o_a",
        "unblock_o_a",
        "get_biz_account",
        "get_catalog_list",
        "create_catalog",
        "update_catalog",
        "delete_catalog",
        "get_product_catalog_list",
        "get_product_detail",
        "create_product_catalog",
        "update_product_catalog",
        "delete_product_catalog",
        "delete_single_product",
        "get_auto_reply_list",
        "create_auto_reply",
        "update_auto_reply",
        "delete_auto_reply",
        "create_bank_account",
        "get_list_bank",
        "send_bank_card",
        "upload_product_photo",
        // Extended Profile, Avatar, Bio, Language & QR (12)
        "fetch_account_info",
        "get_mini_profile",
        "get_profile_extra",
        "get_profile_verification_status",
        "update_profile_bio",
        "update_lang",
        "sync_profiles",
        "delete_avatar",
        "get_avatar_url_profile",
        "get_full_avatar",
        "get_q_r",
        "get_multi_user_q_r_codes",
        // Extended Friends, Contacts, Presence & Recommendations (15)
        "get_alias_list_v2",
        "get_block_friends",
        "get_close_friends",
        "update_close_friend",
        "get_friend_onlines",
        "get_friend_recommendations",
        "remove_friend_recommendation",
        "remove_friend_recommendation_v2",
        "get_friend_request_status",
        "get_last_read_contact_tab",
        "read_contact_tab",
        "get_multi_users_by_phones",
        "get_phonebook_v2",
        "verify_friend",
        "find_user_by_username",
        // Device, Report, Active Status & Upload Attachment (4)
        "get_list_device",
        "send_report",
        "update_active_status",
        "upload_attachment",
        // Global ID Mapping (2)
        "encrypt_gids",
        "decrypt_gids",
    ];
    assert_eq!(enabled_69.len(), 69);
    for action in enabled_69 {
        assert!(
            super::account_mode::supports(SessionMode::Mobile, action),
            "expected supports(Mobile, {action}) == true"
        );
        assert!(
            list.iter()
                .any(|v| v["action"] == action && v["mobile"] == true),
            "expected {action} to have mobile == true in {caps}"
        );
    }

    let sync_flow_8 = [
        "cancel_pull_mobile",
        "delete_mobile_msg_snapshot",
        "download_transfer_sync",
        "get_cross_db_info",
        "get_sync_data",
        "pull_mobile",
        "request_sync_from_phone",
        "upload_backup_chunk",
    ];
    assert_eq!(sync_flow_8.len(), 8);
    for action in sync_flow_8 {
        assert!(
            !super::account_mode::supports(SessionMode::Mobile, action),
            "expected supports(Mobile, {action}) == false"
        );
        let cap = list
            .iter()
            .find(|v| v["action"] == action)
            .unwrap_or_else(|| panic!("missing capability for {action}"));
        assert_eq!(
            cap["mobile"], false,
            "expected {action} to have mobile == false"
        );
        assert_eq!(
            cap["mobile_sync_flow"], true,
            "expected {action} to have mobile_sync_flow == true: {cap}"
        );
        assert_eq!(
            cap["mobile_error"], "thuoc_dong_bo_pc_dt",
            "expected {action} to have mobile_error == thuoc_dong_bo_pc_dt: {cap}"
        );
        assert!(
            cap.get("mobile_not_applicable").is_none(),
            "expected {action} not to have mobile_not_applicable: {cap}"
        );
        assert!(
            cap["mobile_reason"]
                .as_str()
                .is_some_and(|s| !s.trim().is_empty()),
            "expected non-empty mobile_reason for {action}: {cap}"
        );
        let (c, _, body) = send(&app, "POST", &format!("/api/svc/{action}"), &cookie, "{}").await;
        assert_eq!(c, 501, "{action}: {body}");
        assert_eq!(body["error"], "thuoc_dong_bo_pc_dt", "{action}: {body}");
        assert!(
            body["message"]
                .as_str()
                .is_some_and(|s| !s.trim().is_empty()),
            "expected non-empty message for {action}: {body}"
        );
    }

    let not_applicable_18 = [
        "get_cloud_upload_url",
        "migrate_cloud_recent",
        "submit_cloud_verify_action",
        "get_enterprise_profiles",
        "register_trial_biz_account",
        "register_catalog",
        "get_list_bank_account",
        "update_bank_account",
        "delete_bank_account",
        "get_profile_rank",
        "update_profile_mode",
        "push_profile_verification_message",
        "get_noised_ids",
        "get_extra_friend_info",
        "get_friends_active_p_c_web",
        "export_session",
        "get_context",
        "get_cookie",
    ];
    assert_eq!(not_applicable_18.len(), 18);
    for action in not_applicable_18 {
        assert!(
            !super::account_mode::supports(SessionMode::Mobile, action),
            "expected supports(Mobile, {action}) == false"
        );
        let cap = list
            .iter()
            .find(|v| v["action"] == action)
            .unwrap_or_else(|| panic!("missing capability for {action}"));
        assert_eq!(
            cap["mobile"], false,
            "expected {action} to have mobile == false"
        );
        assert_eq!(
            cap["mobile_not_applicable"], true,
            "expected {action} to have mobile_not_applicable == true: {cap}"
        );
        assert!(
            cap["mobile_reason"]
                .as_str()
                .is_some_and(|s| !s.trim().is_empty()),
            "expected non-empty mobile_reason for {action}: {cap}"
        );
        let (c, _, body) = send(&app, "POST", &format!("/api/svc/{action}"), &cookie, "{}").await;
        assert_eq!(c, 501, "{action}: {body}");
        assert_eq!(body["error"], "khong_ap_dung_dien_thoai", "{action}: {body}");
        assert!(
            body["message"]
                .as_str()
                .is_some_and(|s| !s.trim().is_empty()),
            "expected non-empty message for {action}: {body}"
        );
    }

    let chua_lam = ["change_account_avatar", "change_group_avatar"];
    assert_eq!(chua_lam.len(), 2);
    for action in chua_lam {
        assert!(
            !super::account_mode::supports(SessionMode::Mobile, action),
            "expected supports(Mobile, {action}) == false"
        );
        let cap = list
            .iter()
            .find(|v| v["action"] == action)
            .unwrap_or_else(|| panic!("missing capability for {action}"));
        assert_eq!(
            cap["mobile"], false,
            "expected {action} to have mobile == false"
        );
        assert!(
            cap.get("mobile_not_applicable").is_none(),
            "expected {action} not to have mobile_not_applicable: {cap}"
        );
        let (c, _, body) = send(&app, "POST", &format!("/api/svc/{action}"), &cookie, "{}").await;
        assert_eq!(c, 501, "{action}: {body}");
        assert_eq!(body["error"], "chua_ho_tro_dien_thoai", "{action}: {body}");
    }
}

#[derive(Clone)]
struct ExtraHttpCapture {
    zcid: String,
    base_url: Arc<Mutex<String>>,
    auth_calls: Arc<AtomicUsize>,
    cloud_info_calls: Arc<AtomicUsize>,
    calls: Arc<Mutex<Vec<(String, String, BTreeMap<String, String>, Value)>>>,
}

async fn fake_mobile_extra_http(
    State(state): State<ExtraHttpCapture>,
    request: Request,
) -> Response {
    let method = request.method().to_string();
    let path = request.uri().path().to_owned();
    let parsed_url = reqwest::Url::parse(&format!("http://fake.invalid{}", request.uri())).unwrap();
    let query: BTreeMap<String, String> = parsed_url
        .query_pairs()
        .map(|(k, v)| (k.into_owned(), v.into_owned()))
        .collect();
    let base_url = state.base_url.lock().unwrap().clone();

    if path == "/upload-config" {
        let sk_hdr = request
            .headers()
            .get("session_key")
            .and_then(|v| v.to_str().ok())
            .unwrap_or("");
        assert_eq!(sk_hdr, "sk_isolated_secret");
        state
            .calls
            .lock()
            .unwrap()
            .push((method, path, query, Value::Null));
        return Json(json!({
            "error_code": 0,
            "data": {
                "listUrls": [format!("{base_url}/upload-raw")]
            }
        }))
        .into_response();
    }

    if path == "/upload-raw" {
        let sk_hdr = request
            .headers()
            .get("session_key")
            .and_then(|v| v.to_str().ok())
            .unwrap_or("");
        assert_eq!(sk_hdr, "sk_isolated_secret");
        let ctype = request
            .headers()
            .get(header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("");
        assert_eq!(ctype, "raw");
        let body_bytes = to_bytes(request.into_body(), 1024 * 1024).await.unwrap();
        state.calls.lock().unwrap().push((
            method,
            path,
            query,
            json!({ "raw_len": body_bytes.len() }),
        ));
        return Json(json!({
            "error_code": 0,
            "data": {
                "normalUrl": format!("{base_url}/cdn/photo.png"),
                "thumbUrl": format!("{base_url}/cdn/photo_thumb.png"),
            }
        }))
        .into_response();
    }

    if path == "/cdn/bank-list.json" {
        state
            .calls
            .lock()
            .unwrap()
            .push((method, path, query, Value::Null));
        return (
            StatusCode::OK,
            [(header::CONTENT_TYPE, "application/json")],
            r#"[{"bin":"970415","shortName":"VietinBank"}]"#,
        )
            .into_response();
    }

    let cookie_header = request
        .headers()
        .get(header::COOKIE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_owned();
    assert!(
        cookie_header.contains("session_key=sk_isolated_secret"),
        "missing mobile session_key cookie on {path}: {cookie_header}"
    );
    let viewer_key = request
        .headers()
        .get("cloud-viewer-key")
        .and_then(|v| v.to_str().ok())
        .map(str::to_owned);
    let ctype = request
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_owned();

    let extra = if request.method() == Method::POST {
        if ctype.starts_with("multipart/form-data") {
            assert_eq!(ctype, "multipart/form-data; boundary=ZiNgMeMoBiLe");
            assert!(
                cookie_header.contains("sig="),
                "missing sig in Cookie on multipart {path}: {cookie_header}"
            );
            let bytes = to_bytes(request.into_body(), 1024 * 1024).await.unwrap();
            let parts = attachment::parse(&bytes, &ctype).unwrap();
            let mut obj = serde_json::Map::new();
            obj.insert("fields".into(), json!(parts.fields));
            let mut files_json = serde_json::Map::new();
            for (k, part) in parts.files {
                files_json.insert(k, json!(part.data));
            }
            obj.insert("files".into(), Value::Object(files_json));
            Value::Object(obj)
        } else if path == "/cloudmedia/queue/mb/v1/reset" {
            let bytes = to_bytes(request.into_body(), 1024 * 1024).await.unwrap();
            let body_str = String::from_utf8(bytes.to_vec()).unwrap();
            let form_url = reqwest::Url::parse(&format!("http://fake.invalid/?{body_str}")).unwrap();
            let form: BTreeMap<String, String> = form_url
                .query_pairs()
                .map(|(k, v)| (k.into_owned(), v.into_owned()))
                .collect();
            assert!(form.contains_key("sig"), "missing sig on signed form POST {path}");
            json!({
                "form": form,
                "cloud_viewer_key": viewer_key,
            })
        } else {
            let zcid_hdr = request
                .headers()
                .get("zcid")
                .and_then(|v| v.to_str().ok())
                .unwrap_or("");
            assert!(!zcid_hdr.is_empty(), "missing zcid header on POST {path}");
            let bytes = to_bytes(request.into_body(), 1024 * 1024).await.unwrap();
            let body_str = String::from_utf8(bytes.to_vec()).unwrap();
            let form_url = reqwest::Url::parse(&format!("http://fake.invalid/?{body_str}")).unwrap();
            let form: BTreeMap<String, String> = form_url
                .query_pairs()
                .map(|(k, v)| (k.into_owned(), v.into_owned()))
                .collect();
            assert_eq!(form.get("encryptParams").map(String::as_str), Some("1"));
            let enc_data = form.get("data").expect("missing encrypted data form field");
            decrypt_zcid_params(enc_data, &state.zcid).unwrap()
        }
    } else {
        assert!(query.contains_key("sig"), "missing sig on GET {path}");
        if let Some(cvk) = viewer_key.as_ref() {
            json!({ "cloud_viewer_key": cvk })
        } else {
            Value::Null
        }
    };

    state
        .calls
        .lock()
        .unwrap()
        .push((method, path.clone(), query.clone(), extra));

    let payload = match path.as_str() {
        "/cloudmedia/keys/v1/authenticate" => {
            let n = state.auth_calls.fetch_add(1, Ordering::SeqCst) + 1;
            json!({
                "error_code": 0,
                "data": { "cloud_viewer_key": format!("cvk_{n}") }
            })
        }
        "/zalocloud/cloudinfo/v4/info" => {
            let n = state.cloud_info_calls.fetch_add(1, Ordering::SeqCst) + 1;
            let got_key = viewer_key.as_deref().unwrap_or("");
            if n == 1 {
                assert_eq!(got_key, "cvk_1");
                json!({ "error_code": -205, "error_message": "viewer key expired" })
            } else {
                assert_eq!(got_key, "cvk_2");
                json!({ "error_code": 0, "data": { "used_key": got_key, "quota": 1024 } })
            }
        }
        "/cloudmedia/downloadurls/v1" => {
            assert_eq!(viewer_key.as_deref(), Some("cvk_2"));
            json!({
                "error_code": 0,
                "data": { "urls": { "n1": "https://dl.example/1" } }
            })
        }
        "/zfamily/family-profile/v1/family" => {
            assert_eq!(viewer_key.as_deref(), Some("cvk_2"));
            json!({
                "error_code": 0,
                "data": { "familyId": "fam_1" }
            })
        }
        "/cloudmedia/queue/mb/v1/reset" => {
            assert_eq!(viewer_key.as_deref(), Some("cvk_2"));
            json!({
                "error_code": 0,
                "data": { "reset": true }
            })
        }
        "/cloudmedia/queue/mb/verify" => {
            assert_eq!(viewer_key.as_deref(), Some("cvk_2"));
            json!({
                "error_code": 0,
                "data": { "verified": true }
            })
        }
        "/cloudmedia/info/v1/cloud-settings" => {
            assert_eq!(viewer_key.as_deref(), Some("cvk_2"));
            json!({
                "error_code": 0,
                "data": { "autoBackup": true, "wifiOnly": false }
            })
        }
        "/cloudmedia/info/v1/usage-mycloud" => {
            assert_eq!(viewer_key.as_deref(), Some("cvk_2"));
            json!({
                "error_code": 0,
                "data": { "used": 2048, "quota": 10240 }
            })
        }
        "/cloudmedia/info/v2/usage-zcloud" => {
            assert_eq!(viewer_key.as_deref(), Some("cvk_2"));
            json!({
                "error_code": 0,
                "data": {
                    "plan": "family_100g",
                    "quota": 100_000,
                    "usage": 12_345,
                    "service_usage": { "photo": 10_000 },
                    "family": [{ "uid": "100", "usage": 12_345 }]
                }
            })
        }
        "/cloudmedia/queue/mb/submitMediaExtInfo" => {
            assert_eq!(viewer_key.as_deref(), Some("cvk_2"));
            assert!(query.contains_key("sig"), "missing sig in Mode 9 query");
            json!({
                "error_code": 0,
                "data": { "accepted": 1 }
            })
        }
        "/api/settings/getListZaloSettings" => {
            let bank_body = br#"[{"bin":"970415","shortName":"VietinBank"}]"#;
            json!({
                "error_code": 0,
                "data": {
                    "settings": {
                        "features@qr": {
                            "bank_card": {
                                "bank_list": format!("{base_url}/cdn/bank-list.json"),
                                "bank_list_checksum": md5_hex(bank_body),
                            }
                        }
                    }
                }
            })
        }
        "/api/msgbackup/info" => json!({
            "error_code": 0,
            "data": { "lastBackupTime": 1_700_000_000_i64 }
        }),
        "/syncationmedia/v1/api/submitaction" => json!({
            "error_code": 0,
            "data": { "submitted": 1 }
        }),
        "/api/community/abuse/reportv2" => json!({
            "error_code": 0,
            "data": { "reported": true }
        }),
        "/banking/api/zinstant/create-bank-card" => json!({
            "error_code": 0,
            "data": { "cardId": "card_1" }
        }),
        "/api/v1/ext-profile" => json!({
            "error_code": 0,
            "data": { "badges": [{ "id": "b1" }] }
        }),
        "/api/contact/getProfile" => match query.get("id").map(String::as_str) {
            Some("100") => json!({
                "error_code": 0,
                "data": {
                    "dpn": "Mobile Me",
                    "avt": "https://ava.zalo.me/me_240.png",
                    "uname": "me_mob"
                }
            }),
            Some("202") => json!({
                "error_code": 0,
                "data": {
                    "uid": 202,
                    "avt_full": "https://ava.zalo.me/202_full.jpg",
                    "avatar": "https://ava.zalo.me/202_small.jpg"
                }
            }),
            other => {
                return (
                    StatusCode::BAD_REQUEST,
                    Json(json!({ "error_code": -1, "unexpected_id": other })),
                )
                    .into_response();
            }
        },
        "/api/list-v2" => json!({
            "error_code": 0,
            "data": {
                "items": [{ "userId": 202, "alias": "Ban B" }],
                "loadMore": true
            }
        }),
        "/api/friend/getblocklist" => json!({
            "error_code": 0,
            "data": [{ "uid": 201, "dpn": "Blocked A" }]
        }),
        "/api/contact/getCurrentPhonebook" => json!({
            "error_code": 0,
            "data": {
                "contacts": [{ "uid": "303" }],
                "hasMore": false
            }
        }),
        _ => {
            return (
                StatusCode::NOT_FOUND,
                Json(json!({ "error_code": -1, "unexpected_path": path })),
            )
                .into_response();
        }
    };
    Json(payload).into_response()
}

#[tokio::test]
async fn mobile_extra_http_actions_end_to_end() {
    clear_all_cloud_viewer_cache();

    let mut session = sample_mobile_session(100);
    let capture = ExtraHttpCapture {
        zcid: session.zcid.clone(),
        base_url: Arc::new(Mutex::new(String::new())),
        auth_calls: Arc::new(AtomicUsize::new(0)),
        cloud_info_calls: Arc::new(AtomicUsize::new(0)),
        calls: Arc::new(Mutex::new(Vec::new())),
    };
    let fake = FakeZalo::spawn(
        Router::new()
            .fallback(fake_mobile_extra_http)
            .with_state(capture.clone()),
    )
    .await;

    let base = format!("http://{}", fake.addr);
    *capture.base_url.lock().unwrap() = base.clone();

    session.tapi_host = base.clone();
    session.friend_host = base.clone();
    for key in [
        "zcloud",
        "zcloud_family",
        "bkmsg_talk_s",
        "MEDIA_API",
        "zalo_m",
        "qr_wallet",
        "profile_userplatform_api",
        "tapi_m_s",
        "tapi",
        "alias_api_s",
        "friend",
        "register_talk_m_s",
    ] {
        session.service_hosts.insert(key.into(), base.clone());
    }
    session
        .service_hosts
        .insert("upload_config".into(), format!("{base}/upload-config"));
    // Bảng máy chủ coi như vừa đồng bộ: test này kiểm tham số các lệnh dịch vụ; làm mới bảng
    // trước khi tải lên có test riêng (ensure_service_map_ready_refreshes_expired_table_*).
    session.service_map_synced_at_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as i64;

    let root = Fixture::new();
    seed_mobile_account(&root, session);
    let app = router(root.config(&[("ZALO_PC_WS", "0")]).unwrap());
    let cookie = login_ok(&app).await;

    // 1. get_cloud_viewer_key + caching
    let (c, _, r1) = send(&app, "POST", "/api/svc/get_cloud_viewer_key", &cookie, "{}").await;
    assert_eq!(c, 200, "{r1}");
    assert_eq!(r1["data"]["cloud_viewer_key"], "cvk_1");
    assert_eq!(r1["data"]["cached"], false);

    let (c, _, r2) = send(&app, "POST", "/api/svc/get_cloud_viewer_key", &cookie, "{}").await;
    assert_eq!(c, 200, "{r2}");
    assert_eq!(r2["data"]["cloud_viewer_key"], "cvk_1");
    assert_eq!(r2["data"]["cached"], true);
    assert_eq!(capture.auth_calls.load(Ordering::SeqCst), 1);

    // 2. get_cloud_info (-205 auto-refresh retry cvk_1 -> cvk_2)
    let (c, _, r) = send(
        &app,
        "POST",
        "/api/svc/get_cloud_info",
        &cookie,
        r#"{"trigger_source":"manual"}"#,
    )
    .await;
    assert_eq!(c, 200, "{r}");
    assert_eq!(r["data"]["used_key"], "cvk_2");
    assert_eq!(r["data"]["quota"], 1024);
    assert_eq!(capture.auth_calls.load(Ordering::SeqCst), 2);
    assert_eq!(capture.cloud_info_calls.load(Ordering::SeqCst), 2);

    // 3. get_cloud_download_urls
    let (c, _, r) = send(
        &app,
        "POST",
        "/api/svc/get_cloud_download_urls",
        &cookie,
        r#"{"listNoiseIds":["n1","n2"]}"#,
    )
    .await;
    assert_eq!(c, 200, "{r}");
    assert_eq!(r["data"]["urls"]["n1"], "https://dl.example/1");

    // 4. get_family_profile
    let (c, _, r) = send(&app, "POST", "/api/svc/get_family_profile", &cookie, "{}").await;
    assert_eq!(c, 200, "{r}");
    assert_eq!(r["data"]["familyId"], "fam_1");

    // 5. reset_cloud_queue (missing confirm -> 400; confirm: true -> 200)
    let (c_bad, _, _) = send(&app, "POST", "/api/svc/reset_cloud_queue", &cookie, "{}").await;
    assert_eq!(c_bad, 400);

    let (c, _, r) = send(
        &app,
        "POST",
        "/api/svc/reset_cloud_queue",
        &cookie,
        r#"{"confirm":true}"#,
    )
    .await;
    assert_eq!(c, 200, "{r}");
    assert_eq!(r["data"]["reset"], true);

    // 6. verify_cloud_media
    let (c, _, r) = send(
        &app,
        "POST",
        "/api/svc/verify_cloud_media",
        &cookie,
        r#"{"load_type":"1","last_noise_id":"last_9","list_noise_ids":["n1","n2"],"tracking_source":"7"}"#,
    )
    .await;
    assert_eq!(c, 200, "{r}");
    assert_eq!(r["data"]["verified"], true);

    // 7. get_backup_msg_info
    let (c, _, r) = send(&app, "POST", "/api/svc/get_backup_msg_info", &cookie, "{}").await;
    assert_eq!(c, 200, "{r}");
    assert_eq!(r["data"]["lastBackupTime"], 1_700_000_000_i64);
    assert_eq!(r["data"]["has_backup"], true);
    assert_eq!(r["data"]["hasBackup"], true);

    // 8. submit_sync_media_actions
    let (c, _, r) = send(
        &app,
        "POST",
        "/api/svc/submit_sync_media_actions",
        &cookie,
        r#"{"syncList":[{"action":"add","id":"m1"}]}"#,
    )
    .await;
    assert_eq!(c, 200, "{r}");
    assert_eq!(r["data"]["submitted"], 1);

    // 9. send_report (reason=0 without content -> 400; valid -> 200)
    let (c_bad, _, _) = send(
        &app,
        "POST",
        "/api/svc/send_report",
        &cookie,
        r#"{"thread_id":"202","reason":0}"#,
    )
    .await;
    assert_eq!(c_bad, 400);

    let (c, _, r) = send(
        &app,
        "POST",
        "/api/svc/send_report",
        &cookie,
        r#"{"thread_id":"202","type":"user","reason":3,"content":"spam"}"#,
    )
    .await;
    assert_eq!(c, 200, "{r}");
    assert_eq!(r["data"]["reported"], true);

    // 9b. send_report boundary injection rejected with 400
    let (c_inj, _, _) = send(
        &app,
        "POST",
        "/api/svc/send_report",
        &cookie,
        r#"{"thread_id":"202","type":"user","reason":3,"content":"evil\r\n--ZiNgMeMoBiLe\r\n"}"#,
    )
    .await;
    assert_eq!(c_inj, 400);

    // 10. create_bank_account (Mode 2 ZCID encrypted, confirm required)
    let (c_no_confirm, _, _) = send(
        &app,
        "POST",
        "/api/svc/create_bank_account",
        &cookie,
        r#"{"binBank":"970415","numAccBank":"123456789","nameAccBank":"NGUYEN VAN A"}"#,
    )
    .await;
    assert_eq!(c_no_confirm, 400);

    let (c, _, r) = send(
        &app,
        "POST",
        "/api/svc/create_bank_account",
        &cookie,
        r#"{"binBank":"970415","numAccBank":"123456789","nameAccBank":"NGUYEN VAN A","confirm":true}"#,
    )
    .await;
    assert_eq!(c, 200, "{r}");
    assert_eq!(r["data"]["bin"], "970415");
    assert_eq!(r["data"]["num"], "123456789");
    assert_eq!(r["data"]["nameAccBank"], "NGUYEN VAN A");
    assert_eq!(r["data"]["result"]["cardId"], "card_1");

    // 11. fetch_account_info
    let (c, _, r) = send(&app, "POST", "/api/svc/fetch_account_info", &cookie, "{}").await;
    assert_eq!(c, 200, "{r}");
    assert_eq!(r["data"]["profile"]["userId"], "100");
    assert_eq!(r["data"]["profile"]["displayName"], "Mobile Me");

    // 12. get_profile_extra with fields: ["badge"] (Mode 2 ZCID encrypted)
    let (c, _, r) = send(
        &app,
        "POST",
        "/api/svc/get_profile_extra",
        &cookie,
        r#"{"profileId":202,"fields":["badge"]}"#,
    )
    .await;
    assert_eq!(c, 200, "{r}");
    assert_eq!(r["data"]["badges"][0]["id"], "b1");

    // 13. get_full_avatar (avt_full precedence over avatar)
    let (c, _, r) = send(
        &app,
        "POST",
        "/api/svc/get_full_avatar",
        &cookie,
        r#"{"user_id":"202"}"#,
    )
    .await;
    assert_eq!(c, 200, "{r}");
    assert_eq!(r["data"]["full_avatar"], "https://ava.zalo.me/202_full.jpg");
    assert_eq!(r["data"]["avatar"], "https://ava.zalo.me/202_full.jpg");

    // 14. get_alias_list_v2 (loadMore: true -> hasMore: true)
    let (c, _, r) = send(
        &app,
        "POST",
        "/api/svc/get_alias_list_v2",
        &cookie,
        r#"{"page":1}"#,
    )
    .await;
    assert_eq!(c, 200, "{r}");
    assert_eq!(r["data"]["hasMore"], true);
    assert_eq!(r["data"]["loadMore"], true);
    assert_eq!(r["data"]["items"][0]["alias"], "Ban B");

    // 15. get_block_friends
    let (c, _, r) = send(
        &app,
        "POST",
        "/api/svc/get_block_friends",
        &cookie,
        r#"{"page":1,"count":20}"#,
    )
    .await;
    assert_eq!(c, 200, "{r}");
    assert_eq!(r["data"]["profiles"][0]["userId"], "201");

    // 16. get_phonebook_v2
    let (c, _, r) = send(&app, "POST", "/api/svc/get_phonebook_v2", &cookie, "{}").await;
    assert_eq!(c, 200, "{r}");
    assert_eq!(r["data"]["contacts"][0]["uid"], "303");

    // 17. upload_attachment (JSON -> 400; path field -> 400; valid PNG multipart -> 200)
    let (c_json, _, _) = send(&app, "POST", "/api/svc/upload_attachment", &cookie, "{}").await;
    assert_eq!(c_json, 400);

    let mut png = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".to_vec();
    png.extend(640_u32.to_be_bytes());
    png.extend(360_u32.to_be_bytes());

    let (c_path, _) = upload_request(
        &app,
        &cookie,
        "/api/svc/upload_attachment",
        &[("thread_id", "200"), ("path", "/etc/passwd")],
        Some(("pic.png", "image/png", &png)),
    )
    .await;
    assert_eq!(c_path, 400);

    let (c_up, r_up) = upload_request(
        &app,
        &cookie,
        "/api/svc/upload_attachment",
        &[("thread_id", "200"), ("type", "user")],
        Some(("pic.png", "image/png", &png)),
    )
    .await;
    assert_eq!(c_up, 200, "{r_up}");
    assert_eq!(r_up["ok"], true);
    let items = r_up["data"].as_array().unwrap();
    assert_eq!(items.len(), 1);
    assert_eq!(items[0]["fileType"], "image");
    assert_eq!(items[0]["width"], 640);
    assert_eq!(items[0]["height"], 360);
    assert_eq!(items[0]["normalUrl"], format!("{base}/cdn/photo.png"));

    // 18. get_cloud_settings
    let (c, _, r) = send(&app, "POST", "/api/svc/get_cloud_settings", &cookie, "{}").await;
    assert_eq!(c, 200, "{r}");
    assert_eq!(r["data"]["autoBackup"], true);

    // 19. get_usage_my_cloud
    let (c, _, r) = send(&app, "POST", "/api/svc/get_usage_my_cloud", &cookie, "{}").await;
    assert_eq!(c, 200, "{r}");
    assert_eq!(r["data"]["used"], 2048);

    // 20. get_usage_z_cloud
    let (c, _, r) = send(&app, "POST", "/api/svc/get_usage_z_cloud", &cookie, "{}").await;
    assert_eq!(c, 200, "{r}");
    assert_eq!(r["data"]["plan"], "family_100g");

    // 21. get_family_usage
    let (c, _, r) = send(&app, "POST", "/api/svc/get_family_usage", &cookie, "{}").await;
    assert_eq!(c, 200, "{r}");
    assert_eq!(r["data"]["plan"], "family_100g");
    assert_eq!(r["data"]["quota"], 100_000);
    assert_eq!(r["data"]["usage"], 12_345);
    assert_eq!(r["data"]["family"][0]["uid"], "100");

    // 22. submit_cloud_media_ext_info (empty -> 400; valid Mode 9 multipart -> 200)
    let (c_bad, _, _) = send(
        &app,
        "POST",
        "/api/svc/submit_cloud_media_ext_info",
        &cookie,
        r#"{"info":[]}"#,
    )
    .await;
    assert_eq!(c_bad, 400);

    let (c, _, r) = send(
        &app,
        "POST",
        "/api/svc/submit_cloud_media_ext_info",
        &cookie,
        r#"{"info":[{"id":"m1","ext":1}]}"#,
    )
    .await;
    assert_eq!(c, 200, "{r}");
    assert_eq!(r["data"]["accepted"], 1);

    // 23. get_list_bank (Mode 2 /api/settings/getListZaloSettings + plain GET /cdn/bank-list.json + MD5 check)
    let (c, _, r) = send(&app, "POST", "/api/svc/get_list_bank", &cookie, "{}").await;
    assert_eq!(c, 200, "{r}");
    assert_eq!(r["data"]["banks"][0]["bin"], "970415");
    assert_eq!(r["data"]["banks"][0]["shortName"], "VietinBank");
    assert_eq!(
        r["data"]["bank_list_url"],
        format!("{base}/cdn/bank-list.json")
    );

    // 24. upload_product_photo (JSON -> 400; path field -> 400; valid PNG multipart -> 200)
    let (c_p_json, _, _) = send(&app, "POST", "/api/svc/upload_product_photo", &cookie, "{}").await;
    assert_eq!(c_p_json, 400);

    let (c_p_path, _) = upload_request(
        &app,
        &cookie,
        "/api/svc/upload_product_photo",
        &[("path", "/etc/passwd")],
        Some(("prod.png", "image/png", &png)),
    )
    .await;
    assert_eq!(c_p_path, 400);

    let (c_p_up, r_p_up) = upload_request(
        &app,
        &cookie,
        "/api/svc/upload_product_photo",
        &[],
        Some(("prod.png", "image/png", &png)),
    )
    .await;
    assert_eq!(c_p_up, 200, "{r_p_up}");
    assert_eq!(r_p_up["data"]["fileName"], "prod.png");
    assert_eq!(r_p_up["data"]["width"], 640);
    assert_eq!(r_p_up["data"]["height"], 360);
    assert_eq!(r_p_up["data"]["normalUrl"], format!("{base}/cdn/photo.png"));
    assert_eq!(r_p_up["data"]["hdUrl"], format!("{base}/cdn/photo.png"));
    assert_eq!(
        r_p_up["data"]["thumbUrl"],
        format!("{base}/cdn/photo_thumb.png")
    );
    assert_eq!(r_p_up["data"]["org"], format!("{base}/cdn/photo.png"));
    assert_eq!(r_p_up["data"]["hd"], format!("{base}/cdn/photo.png"));
    assert_eq!(
        r_p_up["data"]["thumb"],
        format!("{base}/cdn/photo_thumb.png")
    );

    // Verify exact recorded upstream HTTP calls & wire parameters
    let calls = capture.calls.lock().unwrap();
    let paths: Vec<&str> = calls.iter().map(|(_, p, _, _)| p.as_str()).collect();
    assert_eq!(
        paths,
        vec![
            "/cloudmedia/keys/v1/authenticate",
            "/zalocloud/cloudinfo/v4/info",
            "/cloudmedia/keys/v1/authenticate",
            "/zalocloud/cloudinfo/v4/info",
            "/cloudmedia/downloadurls/v1",
            "/zfamily/family-profile/v1/family",
            "/cloudmedia/queue/mb/v1/reset",
            "/cloudmedia/queue/mb/verify",
            "/api/msgbackup/info",
            "/syncationmedia/v1/api/submitaction",
            "/api/community/abuse/reportv2",
            "/banking/api/zinstant/create-bank-card",
            "/api/contact/getProfile",
            "/api/v1/ext-profile",
            "/api/contact/getProfile",
            "/api/list-v2",
            "/api/friend/getblocklist",
            "/api/contact/getCurrentPhonebook",
            "/upload-config",
            "/upload-raw",
            "/cloudmedia/info/v1/cloud-settings",
            "/cloudmedia/info/v1/usage-mycloud",
            "/cloudmedia/info/v2/usage-zcloud",
            "/cloudmedia/info/v2/usage-zcloud",
            "/cloudmedia/queue/mb/submitMediaExtInfo",
            "/api/settings/getListZaloSettings",
            "/cdn/bank-list.json",
            "/upload-config",
            "/upload-raw",
        ]
    );

    let expected_dl = build_cloud_download_urls_params(&["n1".into(), "n2".into()]);
    assert_eq!(calls[4].2.get("list_noise_ids"), expected_dl.get("list_noise_ids"));
    assert_eq!(calls[5].3["cloud_viewer_key"], "cvk_2");

    let expected_verify = build_verify_cloud_media_params(
        "1",
        Some("last_9"),
        &["n1".into(), "n2".into()],
        "7",
    );
    assert_eq!(
        calls[7].2.get("last_noise_id"),
        expected_verify.get("last_noise_id")
    );
    assert_eq!(
        calls[7].2.get("list_noise_ids"),
        expected_verify.get("list_noise_ids")
    );
    assert_eq!(calls[8].2.get("device_type").map(String::as_str), Some("2"));

    // submit_sync_media_actions multipart payload
    let sync_list_bytes: Vec<u8> =
        serde_json::from_value(calls[9].3["files"]["listAction"].clone()).unwrap();
    let sync_list_val: Value = serde_json::from_slice(&sync_list_bytes).unwrap();
    assert_eq!(sync_list_val, json!([{ "action": "add", "id": "m1" }]));
    assert!(calls[9].3["fields"]["sig"].as_str().is_some_and(|s| !s.is_empty()));

    // send_report multipart payload
    let img_bin: Vec<u8> =
        serde_json::from_value(calls[10].3["files"]["imgMsgBin"].clone()).unwrap();
    assert_eq!(img_bin.as_slice(), &build_empty_report_img_msg_bin());
    assert_eq!(calls[10].3["fields"]["uidto"], "202");
    assert_eq!(calls[10].3["fields"]["objectid"], "person.profile");
    assert_eq!(calls[10].3["fields"]["reason"], "3");
    assert_eq!(calls[10].3["fields"]["content"], "spam");

    // create_bank_account decrypted ZCID params
    assert_eq!(calls[11].3["bin"], "970415");
    assert_eq!(calls[11].3["num"], "123456789");

    // get_profile_extra badge decrypted ZCID params
    let badge_query: Value =
        serde_json::from_str(calls[13].3["query"].as_str().unwrap()).unwrap();
    assert_eq!(badge_query, json!({ "uids": [202], "fields": ["badge"] }));

    // get_phonebook_v2 page=0
    assert_eq!(calls[17].2.get("page").map(String::as_str), Some("0"));
    // submit_cloud_media_ext_info Mode 9 multipart payload
    let ext_info_bytes: Vec<u8> =
        serde_json::from_value(calls[24].3["files"]["data"].clone()).unwrap();
    let ext_info_val: Value = serde_json::from_slice(&ext_info_bytes).unwrap();
    assert_eq!(ext_info_val, json!({ "info": [{ "id": "m1", "ext": 1 }] }));

    // get_list_bank decrypted Mode 2 params
    assert_eq!(calls[25].3["listKeyLv0"], "[\"features@qr\"]");
    assert_eq!(calls[25].3["language"], "vi");
    assert_eq!(calls[25].3["user_language"], "vi");
    assert!(calls[25].3["imei"].as_str().is_some_and(|s| !s.is_empty()));
    assert!(calls[25].3["model"].as_str().is_some_and(|s| !s.is_empty()));
    assert_eq!(calls[25].3["encryptParams"], true);

    // Mỗi lần tải lên hỏi cấu hình MỚI (không dùng lại đích của tệp trước): 2 lần × (1 GET upload-config + 1 POST upload-raw)
    assert_eq!(calls[18].0, "GET");
    assert_eq!(calls[19].0, "POST");
    assert_eq!(calls[27].0, "GET");
    assert_eq!(calls[28].0, "POST");
    assert_eq!(calls[19].3["raw_len"], json!(png.len()));
    assert_eq!(calls[28].3["raw_len"], json!(png.len()));

    drop(calls);

    // 25. get_family_viewer_key (reuses cached cvk_2 from /cloudmedia/keys/v1/authenticate, then force_refresh -> cvk_3)
    let (c, _, r_fvk) = send(&app, "POST", "/api/svc/get_family_viewer_key", &cookie, "{}").await;
    assert_eq!(c, 200, "{r_fvk}");
    assert_eq!(r_fvk["data"]["cloud_viewer_key"], "cvk_2");
    assert_eq!(r_fvk["data"]["viewer_key"], "cvk_2");
    assert_eq!(r_fvk["data"]["family_viewer_key"], "cvk_2");
    assert_eq!(r_fvk["data"]["cached"], true);

    let (c, _, r_fvk2) = send(
        &app,
        "POST",
        "/api/svc/get_family_viewer_key",
        &cookie,
        r#"{"force_refresh":true}"#,
    )
    .await;
    assert_eq!(c, 200, "{r_fvk2}");
    assert_eq!(r_fvk2["data"]["cloud_viewer_key"], "cvk_3");
    assert_eq!(r_fvk2["data"]["viewer_key"], "cvk_3");
    assert_eq!(r_fvk2["data"]["family_viewer_key"], "cvk_3");
    assert_eq!(r_fvk2["data"]["cached"], false);
    assert_eq!(capture.auth_calls.load(Ordering::SeqCst), 3);
}

#[tokio::test]
async fn mobile_extra_backup_msg_info_1001_and_device_type() {
    let seen_device_types: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let seen_srv = Arc::clone(&seen_device_types);
    let fake = FakeZalo::spawn(Router::new().fallback(move |req: Request| {
        let seen_srv = Arc::clone(&seen_srv);
        async move {
            let parsed_url =
                reqwest::Url::parse(&format!("http://fake.invalid{}", req.uri())).unwrap();
            let dev = parsed_url
                .query_pairs()
                .find(|(k, _)| k == "device_type")
                .map(|(_, v)| v.into_owned())
                .unwrap_or_default();
            seen_srv.lock().unwrap().push(dev);
            Json(json!({
                "error_code": 1001,
                "error_message": "Item not found"
            }))
        }
    }))
    .await;

    let mut session = sample_mobile_session(109);
    session
        .service_hosts
        .insert("bkmsg_talk_s".into(), format!("http://{}", fake.addr));

    let root = Fixture::new();
    seed_mobile_account(&root, session);
    let app = router(root.config(&[("ZALO_PC_WS", "0")]).unwrap());
    let cookie = login_ok(&app).await;

    // 1001 from server -> HTTP 200 with has_backup: false and device_type=1 forwarded
    let (c, _, r) = send(
        &app,
        "POST",
        "/api/svc/get_backup_msg_info",
        &cookie,
        r#"{"device_type":1}"#,
    )
    .await;
    assert_eq!(c, 200, "{r}");
    assert_eq!(r["ok"], true);
    assert_eq!(r["data"]["has_backup"], false);
    assert_eq!(r["data"]["hasBackup"], false);
    assert!(r["data"]["backup"].is_null());
    assert_eq!(r["data"]["error_code"], 1001);
    assert!(
        r["data"]["message"]
            .as_str()
            .is_some_and(|s| !s.trim().is_empty()),
        "{r}"
    );
    assert_eq!(*seen_device_types.lock().unwrap(), vec!["1".to_owned()]);

    // Invalid device_type -> 400 without upstream request
    let (c_bad1, _, _) = send(
        &app,
        "POST",
        "/api/svc/get_backup_msg_info",
        &cookie,
        r#"{"device_type":3}"#,
    )
    .await;
    assert_eq!(c_bad1, 400);

    let (c_bad2, _, _) = send(
        &app,
        "POST",
        "/api/svc/get_backup_msg_info",
        &cookie,
        r#"{"deviceType":"abc"}"#,
    )
    .await;
    assert_eq!(c_bad2, 400);
    assert_eq!(seen_device_types.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn mobile_extra_socket_actions_end_to_end() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();

    let mut session = sample_mobile_session(100);
    let zcid_for_device = session.zcid.clone();
    session.key_set_id = Some("ks_test_00000001".into());
    session.key_set_value = Some(STANDARD.encode([0x61_u8; 32]));
    session.socket_servers = vec![SocketServerEntry {
        host_name: "127.0.0.1".into(),
        host_port: addr.port(),
        key: 5,
        pub_key: STANDARD.encode(x25519_public_key([0x42_u8; 32])),
        tag_name: String::new(),
        aes_key: String::new(),
    }];

    let root = Fixture::new();
    seed_mobile_account(&root, session);

    let replies = Arc::new(Mutex::new(VecDeque::from(vec![
        // 1. get_o_a_profile (1911/2 + 1330/0)
        json!({
            "error_code": 0,
            "data": {
                "profile": {
                    "uid": 5001,
                    "dpn": "Zalo OA",
                    "usr": "zalooa",
                    "avt": "https://ava/oa.png",
                    "type": 5,
                    "is_block": 0,
                    "subcribe": 1
                }
            }
        }),
        json!({
            "error_code": 0,
            "data": { "description": "OA Desc", "locations": [{ "addr": "HCM" }] }
        }),
        // 2. block_o_a (526/0)
        json!({ "error_code": 0, "data": {} }),
        // 3. unblock_o_a (527/0)
        json!({ "error_code": 0, "data": {} }),
        // 4. get_biz_account (151/4)
        json!({
            "error_code": 0,
            "data": {
                "profile": {
                    "uid": 6002,
                    "account_type": 2,
                    "business_account": { "biz_name": "Shop X" }
                }
            }
        }),
        // 5. get_catalog_list (2095/0)
        json!({
            "error_code": 0,
            "data": { "items": [{ "id": 11, "catalog_name": "Cat 1" }], "hasMore": false }
        }),
        // 6. create_catalog (2100/0)
        json!({ "error_code": 0, "data": { "id": 12, "catalog_name": "Cat New" } }),
        // 7. update_catalog (2101/0)
        json!({ "error_code": 0, "data": { "ok": true } }),
        // 8. delete_catalog (2102/0)
        json!({ "error_code": 0, "data": { "ok": true } }),
        // 9. get_product_catalog_list (2096/0)
        json!({
            "error_code": 0,
            "data": { "items": [{ "product_id": 101, "product_name": "Prod 1" }], "hasMore": false }
        }),
        // 10. get_product_detail (2095/0 + 2096/0)
        json!({ "error_code": 0, "data": { "items": [{ "id": 11 }], "hasMore": false } }),
        json!({
            "error_code": 0,
            "data": { "items": [{ "product_id": 101, "product_name": "Found Prod" }] }
        }),
        // 11. create_product_catalog (2097/0)
        json!({ "error_code": 0, "data": { "product_id": 102 } }),
        // 12. update_product_catalog (2098/0)
        json!({ "error_code": 0, "data": { "ok": true } }),
        // 13. delete_product_catalog (2099/0)
        json!({ "error_code": 0, "data": { "ok": true } }),
        // 14. delete_single_product (2099/0)
        json!({ "error_code": 0, "data": { "ok": true } }),
        // 15. get_auto_reply_list (2090/0)
        json!({ "error_code": 0, "data": { "items": [{ "id": 77, "content": "Busy" }] } }),
        // 16. create_auto_reply (2091/0 + follow-up 2092/0 when isEnable: false)
        json!({ "error_code": 0, "data": { "item": { "id": 88 } } }),
        json!({ "error_code": 0, "data": { "id": 88, "isEnable": false } }),
        // 17. update_auto_reply (2092/0)
        json!({ "error_code": 0, "data": { "ok": true } }),
        // 18. delete_auto_reply (2093/0)
        json!({ "error_code": 0, "data": { "ok": true } }),
        // 19. get_mini_profile (1630/0)
        json!({ "error_code": 0, "data": [{ "uid": 201, "dpn": "Mini 1" }] }),
        // 20. get_profile_extra (1810/0)
        json!({ "error_code": 0, "data": { "bio": "Extended Bio" } }),
        // 21. get_profile_verification_status (1630/0, TrackingSource 1163)
        json!({
            "error_code": 0,
            "data": [{ "uid": 100, "verify_status": 1, "email_info": { "email": "u@z.vn" } }]
        }),
        // 22. update_profile_bio (1811/0)
        json!({ "error_code": 0, "data": {} }),
        // 23. update_lang (271/0, id=11)
        json!({ "error_code": 0, "data": {} }),
        // 24. sync_profiles (394/1)
        json!({
            "error_code": 0,
            "data": [{ "uid": 201, "dpn": "Sync A" }, { "uid": 202, "dpn": "Sync B" }]
        }),
        // 25. delete_avatar (612/1)
        json!({ "error_code": 0, "data": {} }),
        // 26. get_avatar_url_profile (394/1)
        json!({
            "error_code": 0,
            "data": [
                { "uid": 201, "avt_full": "https://ava/201_full.png", "avatar": "https://ava/201.png" },
                { "uid": 202, "avatar": "https://ava/202.png" }
            ]
        }),
        // 27. get_q_r (900/4)
        json!({
            "error_code": 0,
            "data": { "list": [{ "uid": 201, "url": "https://qr/201" }] }
        }),
        // 28. get_multi_user_q_r_codes (900/4)
        json!({
            "error_code": 0,
            "data": {
                "list": [
                    { "uid": 201, "url": "https://qr/201" },
                    { "uid": 202, "url": "https://qr/202" }
                ]
            }
        }),
        // 29. get_close_friends (390/0)
        json!({ "error_code": 0, "data": { "fids": [201] } }),
        // 30a. update_close_friend action=1 (389/0 -> wire 0_u8)
        json!({ "error_code": 0, "data": {} }),
        // 30b. update_close_friend action=0 (389/0 -> wire 1_u8)
        json!({ "error_code": 0, "data": {} }),
        // 31. get_friend_onlines (142/2)
        json!({ "error_code": 0, "data": { "onlines": [201] } }),
        // 32. get_friend_recommendations (1584/2)
        json!({
            "error_code": 0,
            "data": { "suggestList": { "list": [{ "uid": 305, "dpn": "Goi Y 305" }] } }
        }),
        // 33. remove_friend_recommendation (395/2)
        json!({ "error_code": 0, "data": {} }),
        // 34. remove_friend_recommendation_v2 (395/2)
        json!({ "error_code": 0, "data": {} }),
        // 35. get_friend_request_status (378/1)
        json!({ "error_code": 0, "data": { "status": 1 } }),
        // 36. get_last_read_contact_tab (2190/0)
        json!({ "error_code": 0, "data": { "ts": 1_700_000_000_000_i64 } }),
        // 37. read_contact_tab (2191/0)
        json!({ "error_code": 0, "data": { "ok": true } }),
        // 38a. get_multi_users_by_phones (613/2 ok + 216 null)
        json!({ "error_code": 0, "data": { "profile": { "uid": 501, "dpn": "User 501" } } }),
        json!({ "error_code": 216, "error_message": "not found" }),
        // 38b. get_multi_users_by_phones (613/2 -> 2027 rate limit)
        json!({ "error_code": 2027, "error_message": "search rate limit" }),
        // 39. verify_friend (394/1)
        json!({
            "error_code": 0,
            "data": [
                { "userId": 201, "isValid": 1, "isFr": 1, "dpn": "Friend 201" },
                { "userId": 202, "isValid": 1, "isFr": 0, "dpn": "Not Friend" }
            ]
        }),
        // 40. get_list_device (1980/1)
        json!({
            "error_code": 0,
            "data": {
                "devices": [
                    { "id": "d1", "name": "iPhone", "sk": "SECRET_SK_1" },
                    { "id": "d2", "name": "Web", "sk": "SECRET_SK_2" }
                ]
            }
        }),
        // 41. encrypt_gids (10299/0)
        json!({
            "error_code": 0,
            "data": {
                "data": {
                    "201": "AABBCCDD00112233445566778899AABB",
                    "202": "11223344556677889900AABBCCDDEEFF"
                }
            }
        }),
        // 42. decrypt_gids (10300/0)
        json!({
            "error_code": 0,
            "data": {
                "data": {
                    "AABBCCDD00112233445566778899AABB": "201",
                    "11223344556677889900AABBCCDDEEFF": "202"
                }
            }
        }),
        // 43a. send_bank_card user (2125/2)
        json!({ "error_code": 0, "data": { "msgId": "bc_user_1" } }),
        // 43b. send_bank_card group (2125/2)
        json!({ "error_code": 0, "data": { "msgId": "bc_group_1" } }),
        // 44. find_user_by_username (515/4)
        json!({
            "error_code": 0,
            "data": {
                "uNameSearchRS": [
                    {
                        "uid": 701,
                        "uname": "alice_z",
                        "dpn": "Alice Z",
                        "avt_full": "https://ava/701.png",
                        "stt": "Online"
                    }
                ]
            }
        }),
    ])));

    let recorded: Arc<Mutex<Vec<(i16, i8, Vec<u8>)>>> = Arc::new(Mutex::new(Vec::new()));
    let recorded_meta: Arc<Mutex<Vec<(i16, i8, i8, i32, i8)>>> = Arc::new(Mutex::new(Vec::new()));
    let heartbeats: Arc<Mutex<Vec<(i16, i8, Vec<u8>)>>> = Arc::new(Mutex::new(Vec::new()));
    let replies_srv = Arc::clone(&replies);
    let recorded_srv = Arc::clone(&recorded);
    let recorded_meta_srv = Arc::clone(&recorded_meta);
    let heartbeats_srv = Arc::clone(&heartbeats);

    let peer = tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await.unwrap();
        let mut preamble = Vec::new();
        while !preamble.ends_with(b"\r\n\r\n") {
            preamble.push(socket.read_u8().await.unwrap());
        }
        let size = socket.read_u32_le().await.unwrap() as usize;
        let mut bytes = vec![0_u8; size];
        bytes[..4].copy_from_slice(&(size as u32).to_le_bytes());
        socket.read_exact(&mut bytes[4..]).await.unwrap();
        let (auth, _, _) =
            SocketCrypto::open_authen_frame(&bytes, [0x42_u8; 32], |_| Some([0x61_u8; 32]))
                .unwrap();
        let auth = unpack_chat_element_frame(&auth, SOCKET_KEY_DATA).unwrap();
        let crypto =
            SocketCrypto::new("ks_test_00000001", &STANDARD.encode([0x61_u8; 32])).unwrap();
        let ack = pack_chat_element_frame(
            b"",
            100,
            3,
            3,
            1,
            5,
            auth.seq_id,
            0,
            0,
            0,
            0,
            0,
            CHAT_ELEMENT_VERSION,
            SOCKET_KEY_DATA,
        );
        socket.write_all(b"HTTP/1.1 200 OK\r\n\r\n").await.unwrap();
        socket
            .write_all(&crypto.seal_data_frame(&ack).unwrap())
            .await
            .unwrap();

        loop {
            let Ok(size) = socket.read_u32_le().await else {
                break;
            };
            let size = size as usize;
            let mut bytes = vec![0_u8; size];
            bytes[..4].copy_from_slice(&(size as u32).to_le_bytes());
            if socket.read_exact(&mut bytes[4..]).await.is_err() {
                break;
            }
            let frame = unpack_chat_element_frame(
                &crypto.open_data_frame(&bytes).unwrap(),
                SOCKET_KEY_DATA,
            )
            .unwrap();
            if frame.cmd == 2 {
                heartbeats_srv.lock().unwrap().push((
                    frame.cmd,
                    frame.sub_cmd,
                    frame.decoded_body_data.clone(),
                ));
                continue;
            }
            if matches!(frame.cmd, 121 | 122 | 224) {
                continue;
            }
            let reply_json = replies_srv
                .lock()
                .unwrap()
                .pop_front()
                .expect("unexpected extra socket command");
            recorded_srv
                .lock()
                .unwrap()
                .push((frame.cmd, frame.sub_cmd, frame.decoded_body_data.clone()));
            recorded_meta_srv.lock().unwrap().push((
                frame.cmd,
                frame.sub_cmd,
                frame.msg_type,
                frame.des_id,
                frame.des_type,
            ));
            let body_bytes = serde_json::to_vec(&reply_json).unwrap();
            let resp = pack_chat_element_frame(
                &body_bytes,
                100,
                3,
                3,
                frame.cmd,
                frame.sub_cmd,
                frame.seq_id,
                0,
                0,
                0,
                0,
                0,
                CHAT_ELEMENT_VERSION,
                SOCKET_KEY_DATA,
            );
            socket
                .write_all(&crypto.seal_data_frame(&resp).unwrap())
                .await
                .unwrap();
        }
    });

    let app = router(root.config(&[("ZALO_PC_WS", "0")]).unwrap());
    let cookie = login_ok(&app).await;

    // 1. get_o_a_profile (1911/2 + 1330/0)
    let (c, _, r) = send(
        &app,
        "POST",
        "/api/svc/get_o_a_profile",
        &cookie,
        r#"{"oa_id":5001}"#,
    )
    .await;
    assert_eq!(c, 200, "{r}");
    assert_eq!(r["data"]["oa_id"], 5001);
    assert_eq!(r["data"]["displayName"], "Zalo OA");
    assert_eq!(r["data"]["is_oa"], true);
    assert_eq!(r["data"]["verified"], true);
    assert_eq!(r["data"]["subscribed"], true);
    assert_eq!(r["data"]["description"], "OA Desc");

    // 2. block_o_a (526/0, confirm required)
    let (c_bad, _, _) = send(&app, "POST", "/api/svc/block_o_a", &cookie, r#"{"oaId":5001}"#).await;
    assert_eq!(c_bad, 400);
    let (c, _, r) = send(&app, "POST", "/api/svc/block_o_a", &cookie, r#"{"oaId":5001,"confirm":true}"#).await;
    assert_eq!(c, 200, "{r}");
    assert_eq!(r["data"], json!({ "oa_id": "5001", "blocked": true }));

    // 3. unblock_o_a (527/0, confirm required)
    let (c, _, r) = send(&app, "POST", "/api/svc/unblock_o_a", &cookie, r#"{"oaId":5001,"confirm":true}"#).await;
    assert_eq!(c, 200, "{r}");
    assert_eq!(r["data"], json!({ "oa_id": "5001", "blocked": false }));

    // 4. get_biz_account (151/4)
    let (c, _, r) = send(
        &app,
        "POST",
        "/api/svc/get_biz_account",
        &cookie,
        r#"{"friendId":"6002"}"#,
    )
    .await;
    assert_eq!(c, 200, "{r}");
    assert_eq!(r["data"]["uid"], "6002");
    assert_eq!(r["data"]["is_biz"], true);
    assert_eq!(r["data"]["biz"]["biz_name"], "Shop X");

    // 5. get_catalog_list (2095/0)
    let (c, _, r) = send(
        &app,
        "POST",
        "/api/svc/get_catalog_list",
        &cookie,
        r#"{"limit":10,"lastProductId":5,"version":2}"#,
    )
    .await;
    assert_eq!(c, 200, "{r}");
    assert_eq!(r["data"]["items"][0]["id"], 11);

    // 6. create_catalog (2100/0)
    let (c, _, r) = send(
        &app,
        "POST",
        "/api/svc/create_catalog",
        &cookie,
        r#"{"catalogName":"Cat New","version":2}"#,
    )
    .await;
    assert_eq!(c, 200, "{r}");
    assert_eq!(r["data"]["id"], 12);

    // 7. update_catalog (2101/0)
    let (c, _, r) = send(
        &app,
        "POST",
        "/api/svc/update_catalog",
        &cookie,
        r#"{"catalogId":12,"catalogName":"Cat Updated","version":3}"#,
    )
    .await;
    assert_eq!(c, 200, "{r}");
    assert_eq!(r["data"]["ok"], true);

    // 8. delete_catalog (2102/0, confirm required)
    let (c_bad, _, _) = send(
        &app,
        "POST",
        "/api/svc/delete_catalog",
        &cookie,
        r#"{"catalogId":12,"version":4}"#,
    )
    .await;
    assert_eq!(c_bad, 400);
    let (c, _, r) = send(
        &app,
        "POST",
        "/api/svc/delete_catalog",
        &cookie,
        r#"{"catalogId":12,"version":4,"confirm":true}"#,
    )
    .await;
    assert_eq!(c, 200, "{r}");
    assert_eq!(r["data"]["ok"], true);

    // 9. get_product_catalog_list (2096/0)
    let (c, _, r) = send(
        &app,
        "POST",
        "/api/svc/get_product_catalog_list",
        &cookie,
        r#"{"catalogId":11,"limit":25,"versionCatalog":1}"#,
    )
    .await;
    assert_eq!(c, 200, "{r}");
    assert_eq!(r["data"]["items"][0]["product_id"], 101);

    // 10. get_product_detail (2095/0 + 2096/0)
    let (c, _, r) = send(
        &app,
        "POST",
        "/api/svc/get_product_detail",
        &cookie,
        r#"{"productId":101}"#,
    )
    .await;
    assert_eq!(c, 200, "{r}");
    assert_eq!(r["data"]["product_id"], 101);
    assert_eq!(r["data"]["product_name"], "Found Prod");

    // 11. create_product_catalog (2097/0)
    let (c, _, r) = send(
        &app,
        "POST",
        "/api/svc/create_product_catalog",
        &cookie,
        r#"{"catalogId":11,"productName":"Pho","price":"50000","description":"Hot","productPhotos":["https://img/p.jpg"],"versionCatalog":1,"versionListCatalog":2}"#,
    )
    .await;
    assert_eq!(c, 200, "{r}");
    assert_eq!(r["data"]["product_id"], 102);

    // 12. update_product_catalog (2098/0)
    let (c, _, r) = send(
        &app,
        "POST",
        "/api/svc/update_product_catalog",
        &cookie,
        r#"{"catalogId":11,"productId":102,"productName":"Pho Dac Biet","price":"65000","description":"Extra","versionCatalog":2,"versionListCatalog":3}"#,
    )
    .await;
    assert_eq!(c, 200, "{r}");
    assert_eq!(r["data"]["ok"], true);

    // 13. delete_product_catalog (2099/0, confirm required)
    let (c, _, r) = send(
        &app,
        "POST",
        "/api/svc/delete_product_catalog",
        &cookie,
        r#"{"catalogId":11,"productIds":[101,102],"versionCatalog":2,"versionListCatalog":3,"confirm":true}"#,
    )
    .await;
    assert_eq!(c, 200, "{r}");
    assert_eq!(r["data"]["ok"], true);

    // 14. delete_single_product (2099/0, confirm required)
    let (c, _, r) = send(
        &app,
        "POST",
        "/api/svc/delete_single_product",
        &cookie,
        r#"{"catalogId":11,"productId":103,"versionCatalog":2,"versionListCatalog":3,"confirm":true}"#,
    )
    .await;
    assert_eq!(c, 200, "{r}");
    assert_eq!(r["data"]["ok"], true);

    // 15. get_auto_reply_list (2090/0)
    let (c, _, r) = send(
        &app,
        "POST",
        "/api/svc/get_auto_reply_list",
        &cookie,
        r#"{"version":5}"#,
    )
    .await;
    assert_eq!(c, 200, "{r}");
    assert_eq!(r["data"]["items"][0]["id"], 77);

    // 16. create_auto_reply (2091/0 + follow-up 2092/0 because isEnable: false)
    let (c, _, r) = send(
        &app,
        "POST",
        "/api/svc/create_auto_reply",
        &cookie,
        r#"{"content":"Away","isEnable":false,"startTime":1000,"endTime":2000,"scope":2,"uids":[201,202]}"#,
    )
    .await;
    assert_eq!(c, 200, "{r}");
    assert_eq!(r["data"]["id"], 88);
    assert_eq!(r["data"]["isEnable"], false);

    // 17. update_auto_reply (2092/0)
    let (c, _, r) = send(
        &app,
        "POST",
        "/api/svc/update_auto_reply",
        &cookie,
        r#"{"id":88,"content":"Back","isEnable":true,"startTime":1500,"endTime":2500,"scope":0}"#,
    )
    .await;
    assert_eq!(c, 200, "{r}");
    assert_eq!(r["data"]["ok"], true);

    // 18. delete_auto_reply (2093/0, confirm required)
    let (c, _, r) = send(
        &app,
        "POST",
        "/api/svc/delete_auto_reply",
        &cookie,
        r#"{"id":88,"confirm":true}"#,
    )
    .await;
    assert_eq!(c, 200, "{r}");
    assert_eq!(r["data"]["ok"], true);

    // 19. get_mini_profile (1630/0)
    let (c, _, r) = send(
        &app,
        "POST",
        "/api/svc/get_mini_profile",
        &cookie,
        r#"{"friendIds":[201,202]}"#,
    )
    .await;
    assert_eq!(c, 200, "{r}");
    assert_eq!(r["data"][0]["uid"], 201);

    // 20. get_profile_extra (1810/0)
    let (c, _, r) = send(
        &app,
        "POST",
        "/api/svc/get_profile_extra",
        &cookie,
        r#"{"profileId":202}"#,
    )
    .await;
    assert_eq!(c, 200, "{r}");
    assert_eq!(r["data"]["bio"], "Extended Bio");

    // 21. get_profile_verification_status (1630/0 TrackingSource 1163)
    let (c, _, r) = send(
        &app,
        "POST",
        "/api/svc/get_profile_verification_status",
        &cookie,
        "{}",
    )
    .await;
    assert_eq!(c, 200, "{r}");
    assert_eq!(r["data"]["uid"], "100");
    assert_eq!(r["data"]["verified"], true);
    assert_eq!(r["data"]["status"], "verified");
    assert_eq!(r["data"]["email_info"]["email"], "u@z.vn");

    // 22. update_profile_bio (1811/0)
    let (c, _, r) = send(
        &app,
        "POST",
        "/api/svc/update_profile_bio",
        &cookie,
        r#"{"status":"New bio","isPushFeed":true}"#,
    )
    .await;
    assert_eq!(c, 200, "{r}");
    assert_eq!(
        r["data"],
        json!({ "status": "New bio", "is_push_feed": true })
    );

    // 23. update_lang (271/0 id=11)
    let (c, _, r) = send(
        &app,
        "POST",
        "/api/svc/update_lang",
        &cookie,
        r#"{"language":"EN"}"#,
    )
    .await;
    assert_eq!(c, 200, "{r}");
    assert_eq!(r["data"], json!({ "language": "EN", "code": 1 }));

    // 24. sync_profiles (394/1)
    let (c, _, r) = send(
        &app,
        "POST",
        "/api/svc/sync_profiles",
        &cookie,
        r#"{"user_ids":["201","202"]}"#,
    )
    .await;
    assert_eq!(c, 200, "{r}");
    assert_eq!(r["data"]["synced"], 2);
    assert_eq!(r["data"]["changed"], 2);
    assert_eq!(r["data"]["changed_profiles"]["201"]["displayName"], "Sync A");

    // 25. delete_avatar (missing confirm -> 400; confirm: true -> 612/1)
    let (c_bad, _, _) = send(
        &app,
        "POST",
        "/api/svc/delete_avatar",
        &cookie,
        r#"{"photoId":"999"}"#,
    )
    .await;
    assert_eq!(c_bad, 400);

    let (c, _, r) = send(
        &app,
        "POST",
        "/api/svc/delete_avatar",
        &cookie,
        r#"{"photoId":"999","confirm":true}"#,
    )
    .await;
    assert_eq!(c, 200, "{r}");
    assert_eq!(r["data"]["deleted"], json!(["999"]));

    // 26. get_avatar_url_profile (394/1)
    let (c, _, r) = send(
        &app,
        "POST",
        "/api/svc/get_avatar_url_profile",
        &cookie,
        r#"{"friendIds":[201,202],"avatarSize":"large"}"#,
    )
    .await;
    assert_eq!(c, 200, "{r}");
    assert_eq!(r["data"]["avatars"]["201"], "https://ava/201_full.png");
    assert_eq!(r["data"]["avatars"]["202"], "https://ava/202.png");

    // 27. get_q_r (900/4)
    let (c, _, r) = send(&app, "POST", "/api/svc/get_q_r", &cookie, r#"{"userId":201}"#).await;
    assert_eq!(c, 200, "{r}");
    assert_eq!(r["data"]["201"], "https://qr/201");

    // 28. get_multi_user_q_r_codes (900/4)
    let (c, _, r) = send(
        &app,
        "POST",
        "/api/svc/get_multi_user_q_r_codes",
        &cookie,
        r#"{"userIds":[201,202]}"#,
    )
    .await;
    assert_eq!(c, 200, "{r}");
    assert_eq!(r["data"]["201"], "https://qr/201");
    assert_eq!(r["data"]["202"], "https://qr/202");

    // 29. get_close_friends (390/0)
    let (c, _, r) = send(&app, "POST", "/api/svc/get_close_friends", &cookie, "{}").await;
    assert_eq!(c, 200, "{r}");
    assert_eq!(r["data"]["fids"], json!([201]));

    // 30. update_close_friend (389/0: action=1 -> wire 0_u8, action=0 -> wire 1_u8)
    let (c, _, r) = send(
        &app,
        "POST",
        "/api/svc/update_close_friend",
        &cookie,
        r#"{"fids":[201],"action":1}"#,
    )
    .await;
    assert_eq!(c, 200, "{r}");
    assert_eq!(r["data"]["added"], true);

    let (c, _, r) = send(
        &app,
        "POST",
        "/api/svc/update_close_friend",
        &cookie,
        r#"{"fids":[201],"action":0}"#,
    )
    .await;
    assert_eq!(c, 200, "{r}");
    assert_eq!(r["data"]["added"], false);

    // 31. get_friend_onlines (142/2)
    let (c, _, r) = send(&app, "POST", "/api/svc/get_friend_onlines", &cookie, "{}").await;
    assert_eq!(c, 200, "{r}");
    assert_eq!(r["data"]["onlines"], json!([201]));

    // 32. get_friend_recommendations (1584/2)
    let (c, _, r) = send(
        &app,
        "POST",
        "/api/svc/get_friend_recommendations",
        &cookie,
        "{}",
    )
    .await;
    assert_eq!(c, 200, "{r}");
    assert_eq!(r["data"]["recommItems"][0]["dataInfo"]["userId"], "305");

    // 33. remove_friend_recommendation (395/2, confirm required)
    let (c, _, r) = send(
        &app,
        "POST",
        "/api/svc/remove_friend_recommendation",
        &cookie,
        r#"{"uid":305,"src":7,"confirm":true}"#,
    )
    .await;
    assert_eq!(c, 200, "{r}");

    // 34. remove_friend_recommendation_v2 (395/2, confirm required)
    let (c, _, r) = send(
        &app,
        "POST",
        "/api/svc/remove_friend_recommendation_v2",
        &cookie,
        r#"{"uid":306,"src":9,"type":2,"confirm":true}"#,
    )
    .await;
    assert_eq!(c, 200, "{r}");

    // 35. get_friend_request_status (378/1)
    let (c, _, r) = send(
        &app,
        "POST",
        "/api/svc/get_friend_request_status",
        &cookie,
        r#"{"friendId":401}"#,
    )
    .await;
    assert_eq!(c, 200, "{r}");
    assert_eq!(r["data"]["status"], 1);

    // 36. get_last_read_contact_tab (2190/0)
    let (c, _, r) = send(
        &app,
        "POST",
        "/api/svc/get_last_read_contact_tab",
        &cookie,
        "{}",
    )
    .await;
    assert_eq!(c, 200, "{r}");
    assert_eq!(r["data"]["ts"], 1_700_000_000_000_i64);

    // 37. read_contact_tab (2191/0)
    let (c, _, r) = send(
        &app,
        "POST",
        "/api/svc/read_contact_tab",
        &cookie,
        r#"{"ts":1700000123456}"#,
    )
    .await;
    assert_eq!(c, 200, "{r}");

    // 38. get_multi_users_by_phones (613/2: ok + 216 null + 2027 -> 429)
    let (c, _, r) = send(
        &app,
        "POST",
        "/api/svc/get_multi_users_by_phones",
        &cookie,
        r#"{"phoneNumbers":["0901234567","0909999999"]}"#,
    )
    .await;
    assert_eq!(c, 200, "{r}");
    assert_eq!(r["data"]["users"]["0901234567"]["userId"], "501");
    assert!(r["data"]["users"]["0909999999"].is_null());

    let (c_429, _, r_429) = send(
        &app,
        "POST",
        "/api/svc/get_multi_users_by_phones",
        &cookie,
        r#"{"phoneNumbers":["0900000001"]}"#,
    )
    .await;
    assert_eq!(c_429, 429, "{r_429}");
    assert_eq!(r_429["error"], "tim_kiem_sdt_bi_gioi_han");

    // 39. verify_friend (394/1)
    let (c, _, r) = send(
        &app,
        "POST",
        "/api/svc/verify_friend",
        &cookie,
        r#"{"friendIds":[201,202],"avatar_size":160}"#,
    )
    .await;
    assert_eq!(c, 200, "{r}");
    assert_eq!(r["data"]["total"], 2);
    assert_eq!(r["data"]["valid_ids"], json!(["201"]));

    // 40. get_list_device (1980/1, stripping "sk")
    let (c, _, r) = send(
        &app,
        "POST",
        "/api/svc/get_list_device",
        &cookie,
        r#"{"lang":"vi"}"#,
    )
    .await;
    assert_eq!(c, 200, "{r}");
    assert!(r["data"]["devices"][0].get("sk").is_none());
    assert!(r["data"]["devices"][1].get("sk").is_none());
    assert_eq!(r["data"]["devices"][0]["name"], "iPhone");

    // 41. encrypt_gids (10299/0; invalid -> 400)
    let (c_bad_enc, _, _) = send(
        &app,
        "POST",
        "/api/svc/encrypt_gids",
        &cookie,
        r#"{"uids":["0"]}"#,
    )
    .await;
    assert_eq!(c_bad_enc, 400);

    let (c, _, r) = send(
        &app,
        "POST",
        "/api/svc/encrypt_gids",
        &cookie,
        r#"{"uids":["201_0","202"]}"#,
    )
    .await;
    assert_eq!(c, 200, "{r}");
    assert_eq!(r["data"]["gids"]["201"], "AABBCCDD00112233445566778899AABB");
    assert_eq!(r["data"]["data"]["202"], "11223344556677889900AABBCCDDEEFF");

    // 42. decrypt_gids (10300/0; missing/invalid -> 400)
    let (c_bad_dec, _, _) = send(&app, "POST", "/api/svc/decrypt_gids", &cookie, "{}").await;
    assert_eq!(c_bad_dec, 400);
    let (c_bad_gid, _, _) = send(
        &app,
        "POST",
        "/api/svc/decrypt_gids",
        &cookie,
        r#"{"gids":["invalid_gid"]}"#,
    )
    .await;
    assert_eq!(c_bad_gid, 400);

    let (c, _, r) = send(
        &app,
        "POST",
        "/api/svc/decrypt_gids",
        &cookie,
        r#"{"gids":["aabbccdd00112233445566778899aabb","11223344556677889900AABBCCDDEEFF"]}"#,
    )
    .await;
    assert_eq!(c, 200, "{r}");
    assert_eq!(r["data"]["uids"]["AABBCCDD00112233445566778899AABB"], "201");
    assert_eq!(r["data"]["data"]["11223344556677889900AABBCCDDEEFF"], "202");

    // 41. update_active_status (mode: "keepalive" -> cmd=2/2; active: false -> 501)
    let (c, _, r) = send(
        &app,
        "POST",
        "/api/svc/update_active_status",
        &cookie,
        r#"{"mode":"keepalive"}"#,
    )
    .await;
    assert_eq!(c, 200, "{r}");
    assert_eq!(r["data"]["ok"], true);
    assert_eq!(r["data"]["mode"], "keepalive");
    assert_eq!(r["data"]["active"], true);

    let (c_off, _, r_off) = send(
        &app,
        "POST",
        "/api/svc/update_active_status",
        &cookie,
        r#"{"active":false}"#,
    )
    .await;
    assert_eq!(c_off, 501, "{r_off}");
    assert_eq!(r_off["error"], "khong_ap_dung_dien_thoai");

    // 42. send_bank_card (confirm required -> 400; user des_type=3 -> 200; group des_type=6 -> 200)
    let (c_bad, _, _) = send(
        &app,
        "POST",
        "/api/svc/send_bank_card",
        &cookie,
        r#"{"binBank":"970415","numAccBank":"123456789","threadId":201}"#,
    )
    .await;
    assert_eq!(c_bad, 400);

    let (c, _, r) = send(
        &app,
        "POST",
        "/api/svc/send_bank_card",
        &cookie,
        r#"{"binBank":"970415","numAccBank":"123456789","nameAccBank":"nguyen van a","threadId":201,"cliMsgId":1700000999001,"confirm":true}"#,
    )
    .await;
    assert_eq!(c, 200, "{r}");
    assert_eq!(r["data"]["msgId"], "bc_user_1");

    let (c, _, r) = send(
        &app,
        "POST",
        "/api/svc/send_bank_card",
        &cookie,
        r#"{"payload":{"binBank":"970415","numAccBank":"123456789","nameAccBank":"nguyen van a"},"threadId":901,"type":"group","cliMsgId":1700000999002,"confirm":true}"#,
    )
    .await;
    assert_eq!(c, 200, "{r}");
    assert_eq!(r["data"]["msgId"], "bc_group_1");

    // 43. find_user_by_username (empty -> 400; 515/4 -> normalized uNameSearchRS)
    let (c_bad, _, _) = send(&app, "POST", "/api/svc/find_user_by_username", &cookie, "{}").await;
    assert_eq!(c_bad, 400);

    let (c, _, r) = send(
        &app,
        "POST",
        "/api/svc/find_user_by_username",
        &cookie,
        r#"{"username":"alice_z"}"#,
    )
    .await;
    assert_eq!(c, 200, "{r}");
    assert_eq!(r["data"]["uid"], "701");
    assert_eq!(r["data"]["username"], "alice_z");
    assert_eq!(r["data"]["display_name"], "Alice Z");
    assert_eq!(r["data"]["avatar"], "https://ava/701.png");
    assert_eq!(r["data"]["status"], "Online");
    assert_eq!(r["data"]["results"].as_array().unwrap().len(), 1);

    // Wait briefly for writer task to flush the keepalive heartbeat frame before logout.
    for _ in 0..50 {
        if !heartbeats.lock().unwrap().is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }

    let (logout_code, _, logout_body) = send(&app, "POST", "/api/mobile/logout", &cookie, "{}").await;
    assert_eq!(logout_code, 200, "{logout_body}");
    tokio::time::timeout(Duration::from_secs(5), peer)
        .await
        .unwrap()
        .unwrap();

    assert!(
        replies.lock().unwrap().is_empty(),
        "unconsumed mock replies remain"
    );

    let hb = heartbeats.lock().unwrap();
    assert!(!hb.is_empty(), "expected cmd=2/2 heartbeat frame");
    assert!(
        hb.iter().all(|(cmd, sub, _)| *cmd == 2 && *sub == 2),
        "unexpected heartbeat frame metadata: {hb:?}"
    );

    let (zcid_imei, zcid_model) = extract_zcid_identity(&zcid_for_device);
    let expected: Vec<(i16, i8, Vec<u8>)> = vec![
        (1911, 2, build_oa_profile_params(5001, 0)),
        (1330, 0, build_oa_detail_params(5001)),
        (526, 0, build_block_oa_params(5001)),
        (527, 0, build_unblock_oa_params(5001)),
        (151, 4, build_biz_profile_params(6002)),
        (2095, 0, build_catalog_list_params(2, 5, 10)),
        (2100, 0, build_catalog_create_params(2, "Cat New")),
        (2101, 0, build_catalog_update_params(3, 12, "Cat Updated")),
        (2102, 0, build_catalog_delete_params(4, 12)),
        (2096, 0, build_product_list_params(11, 1, 0, 25)),
        (2095, 0, build_catalog_list_params(0, 0, 50)),
        (2096, 0, build_product_list_params(11, 0, 0, 100)),
        (
            2097,
            0,
            build_product_create_params(
                11,
                1,
                2,
                &build_product_json("Pho", "Hot", "50000", &["https://img/p.jpg".into()]),
            ),
        ),
        (
            2098,
            0,
            build_product_update_params(
                11,
                2,
                3,
                102,
                &build_product_json("Pho Dac Biet", "Extra", "65000", &[]),
                false,
            ),
        ),
        (2099, 0, build_product_delete_params(11, 2, 3, &[101, 102])),
        (2099, 0, build_product_delete_params(11, 2, 3, &[103])),
        (2090, 0, build_auto_reply_list_params(5)),
        (
            2091,
            0,
            build_auto_reply_create_params(
                1000,
                2000,
                "Away",
                2,
                DEFAULT_RECURRENCE_JSON,
                &[201, 202],
            ),
        ),
        (
            2092,
            0,
            build_auto_reply_update_params(
                88,
                false,
                1000,
                2000,
                "Away",
                2,
                DEFAULT_RECURRENCE_JSON,
                &[201, 202],
            ),
        ),
        (
            2092,
            0,
            build_auto_reply_update_params(
                88,
                true,
                1500,
                2500,
                "Back",
                0,
                DEFAULT_RECURRENCE_JSON,
                &[],
            ),
        ),
        (2093, 0, build_auto_reply_delete_params(88)),
        (1630, 0, build_mini_profile_params(&[201, 202], -1)),
        (1810, 0, build_profile_extend_params(202)),
        (1630, 0, build_mini_profile_params(&[100], TRACKING_SOURCE_VERIFICATION)),
        (1811, 0, build_update_profile_bio_params(100, "New bio", true)),
        (271, 0, build_update_app_setting_params(SETTING_ID_LANGUAGE, 1)),
        (394, 1, build_batch_profiles_params(160, &[(201, 0), (202, 0)])),
        (612, 1, build_delete_avatar_params(999)),
        (394, 1, build_batch_profiles_params(240, &[(201, 0), (202, 0)])),
        (900, 4, build_qr_batch_params(&[201])),
        (900, 4, build_qr_batch_params(&[201, 202])),
        (390, 0, Vec::new()),
        (389, 0, build_update_close_friend_params(201, true)),
        (389, 0, build_update_close_friend_params(201, false)),
        (142, 2, build_friend_onlines_params(0, 1)),
        (1584, 2, build_friend_recommends_params(120, 10)),
        (395, 2, build_remove_friend_recommend_params(0, &[(1, 7, 305)])),
        (395, 2, build_remove_friend_recommend_params(0, &[(2, 9, 306)])),
        (378, 1, build_friend_request_status_params(401, 0)),
        (2190, 0, build_last_read_contact_tab_params()),
        (2191, 0, build_read_contact_tab_params(1_700_000_123_456)),
        (613, 2, build_find_user_phone_params("84901234567", "VN")),
        (613, 2, build_find_user_phone_params("84909999999", "VN")),
        (613, 2, build_find_user_phone_params("84900000001", "VN")),
        (394, 1, build_batch_profiles_params(160, &[(201, 0), (202, 0)])),
        (1980, 1, build_list_device_params("vi", &zcid_imei, &zcid_model)),
        (
            CMD_UID_TO_GLOBAL_ID,
            SUBCMD_UID_TO_GLOBAL_ID,
            build_uid_to_global_id_params(CLIENT_TYPE_IOS, CLIENT_VERSION_IOS, &[201, 202]),
        ),
        (
            CMD_GLOBAL_ID_TO_UID,
            SUBCMD_GLOBAL_ID_TO_UID,
            build_global_id_to_uid_params(
                CLIENT_TYPE_IOS,
                CLIENT_VERSION_IOS,
                &[
                    "AABBCCDD00112233445566778899AABB".to_owned(),
                    "11223344556677889900AABBCCDDEEFF".to_owned(),
                ],
            ),
        ),
        (
            2125,
            2,
            build_send_bank_card_params(
                1_700_000_999_001,
                "970415",
                "123456789",
                "NGUYEN VAN A",
                false,
                201,
                2,
            )
            .unwrap(),
        ),
        (
            2125,
            2,
            build_send_bank_card_params(
                1_700_000_999_002,
                "970415",
                "123456789",
                "NGUYEN VAN A",
                true,
                901,
                2,
            )
            .unwrap(),
        ),
        (
            515,
            4,
            build_search_username_params("@alice_z", 240, 1, 50, 2, 88, 1, "").unwrap(),
        ),
    ];

    let got = recorded.lock().unwrap();
    assert_eq!(got.len(), expected.len());
    for (idx, ((g_cmd, g_sub, g_body), (e_cmd, e_sub, e_body))) in
        got.iter().zip(expected.iter()).enumerate()
    {
        assert_eq!(
            (*g_cmd, *g_sub, g_body.as_slice()),
            (*e_cmd, *e_sub, e_body.as_slice()),
            "mismatch at command index {idx}"
        );
    }

    let meta = recorded_meta.lock().unwrap();
    assert_eq!(meta[46].0, CMD_UID_TO_GLOBAL_ID);
    assert_eq!(meta[47].0, CMD_GLOBAL_ID_TO_UID);
    assert_eq!(meta[48], (2125, 2, 2, 201, 3));
    assert_eq!(meta[49], (2125, 2, 2, 901, 6));
    assert_eq!(meta[50].0, 515);
    assert_eq!(meta[50].1, 4);

    // Explicit wire byte inversion check on update_close_friend (indices 32 and 33):
    // action=1 -> wire op byte 0_u8; action=0 -> wire op byte 1_u8.
    assert_eq!(got[32].2[0], 0_u8);
    assert_eq!(got[33].2[0], 1_u8);
}

#[tokio::test]
async fn mobile_extra_routes_make_zero_pc_requests() {
    let calls: Arc<Mutex<Vec<(String, String)>>> = Arc::new(Mutex::new(Vec::new()));
    let calls_srv = Arc::clone(&calls);
    let fake = FakeZalo::spawn(Router::new().fallback(move |req: Request| {
        let calls_srv = Arc::clone(&calls_srv);
        async move {
            calls_srv
                .lock()
                .unwrap()
                .push((req.method().to_string(), req.uri().path().to_owned()));
            Json(json!({ "error_code": 0, "data": {} }))
        }
    }))
    .await;

    // 1. Seeded mobile account: not_applicable, chua_lam, validation errors must make 0 PC calls
    let root = Fixture::new();
    seed_mobile_account(&root, sample_mobile_session(100));
    let app = router_with_endpoints(
        root.config(&[("ZALO_PC_WS", "0")]).unwrap(),
        ZaloEndpoints::loopback(fake.addr),
    );
    let cookie = login_ok(&app).await;

    for action in [
        "get_noised_ids",
        "get_enterprise_profiles",
        "get_cloud_upload_url",
        "get_profile_rank",
        "update_profile_mode",
        "export_session",
        "get_context",
        "get_cookie",
    ] {
        let (c, _, body) = send(&app, "POST", &format!("/api/svc/{action}"), &cookie, "{}").await;
        assert_eq!(c, 501, "{action}: {body}");
        assert_eq!(body["error"], "khong_ap_dung_dien_thoai");
    }

    for action in ["pull_mobile", "get_sync_data"] {
        let (c, _, body) = send(&app, "POST", &format!("/api/svc/{action}"), &cookie, "{}").await;
        assert_eq!(c, 501, "{action}: {body}");
        assert_eq!(body["error"], "thuoc_dong_bo_pc_dt");
    }

    for action in ["change_account_avatar", "change_group_avatar"] {
        let (c, _, body) = send(&app, "POST", &format!("/api/svc/{action}"), &cookie, "{}").await;
        assert_eq!(c, 501, "{action}: {body}");
        assert_eq!(body["error"], "chua_ho_tro_dien_thoai");
    }

    assert_eq!(
        send(&app, "POST", "/api/svc/encrypt_gids", &cookie, "{}").await.0,
        400
    );
    assert_eq!(
        send(&app, "POST", "/api/svc/decrypt_gids", &cookie, "{}").await.0,
        400
    );

    assert_eq!(
        send(&app, "POST", "/api/svc/upload_attachment", &cookie, "{}").await.0,
        400
    );
    assert_eq!(
        send(&app, "POST", "/api/svc/upload_product_photo", &cookie, "{}")
            .await
            .0,
        400
    );
    assert_eq!(
        send(&app, "POST", "/api/svc/delete_avatar", &cookie, r#"{"photoId":"1"}"#)
            .await
            .0,
        400
    );
    assert_eq!(
        send(&app, "POST", "/api/svc/reset_cloud_queue", &cookie, "{}")
            .await
            .0,
        400
    );
    assert_eq!(
        send(&app, "POST", "/api/svc/find_user_by_username", &cookie, "{}")
            .await
            .0,
        400
    );
    assert_eq!(
        send(&app, "POST", "/api/svc/send_bank_card", &cookie, "{}")
            .await
            .0,
        400
    );
    assert_eq!(
        send(
            &app,
            "POST",
            "/api/svc/submit_cloud_media_ext_info",
            &cookie,
            "{}"
        )
        .await
        .0,
        400
    );

    // 2. Missing mobile session -> 401 chua_dang_nhap_mobile, still 0 PC calls
    let root_no_sess = Fixture::new();
    write_private_atomic(
        &root_no_sess.0.join("accounts.json"),
        br#"{"root_uid":"100","modes":{"100":"mobile"},"mobile_uids":{"100":100}}"#,
    )
    .unwrap();
    let app_no_sess = router_with_endpoints(
        root_no_sess.config(&[("ZALO_PC_WS", "0")]).unwrap(),
        ZaloEndpoints::loopback(fake.addr),
    );
    let cookie_no_sess = login_ok(&app_no_sess).await;

    for action in ["get_cloud_info", "get_catalog_list", "upload_attachment"] {
        let (c, _, body) = send(
            &app_no_sess,
            "POST",
            &format!("/api/svc/{action}"),
            &cookie_no_sess,
            "{}",
        )
        .await;
        assert_eq!(c, 401, "{action}: {body}");
        assert_eq!(body["error"], "chua_dang_nhap_mobile", "{action}: {body}");
    }

    assert!(
        calls.lock().unwrap().is_empty(),
        "expected zero PC HTTP requests, got {:?}",
        *calls.lock().unwrap()
    );
}

#[tokio::test]
async fn get_catalog_list_maps_server_112_to_clear_business_error_and_accepts_empty_body() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();

    let mut session = sample_mobile_session(100);
    session.key_set_id = Some("ks_test_00000001".into());
    session.key_set_value = Some(STANDARD.encode([0x61_u8; 32]));
    session.socket_servers = vec![SocketServerEntry {
        host_name: "127.0.0.1".into(),
        host_port: addr.port(),
        key: 5,
        pub_key: STANDARD.encode(x25519_public_key([0x42_u8; 32])),
        tag_name: String::new(),
        aes_key: String::new(),
    }];

    let root = Fixture::new();
    seed_mobile_account(&root, session);

    let replies = Arc::new(Mutex::new(VecDeque::from(vec![
        json!({ "error_code": 112, "error_message": "Unkown exception" }),
        json!({ "error_code": 500, "error_message": "Server fail" }),
    ])));
    let recorded: Arc<Mutex<Vec<(i16, i8, Vec<u8>)>>> = Arc::new(Mutex::new(Vec::new()));
    let replies_srv = Arc::clone(&replies);
    let recorded_srv = Arc::clone(&recorded);

    let peer = tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await.unwrap();
        let mut preamble = Vec::new();
        while !preamble.ends_with(b"\r\n\r\n") {
            preamble.push(socket.read_u8().await.unwrap());
        }
        let size = socket.read_u32_le().await.unwrap() as usize;
        let mut bytes = vec![0_u8; size];
        bytes[..4].copy_from_slice(&(size as u32).to_le_bytes());
        socket.read_exact(&mut bytes[4..]).await.unwrap();
        let (auth, _, _) =
            SocketCrypto::open_authen_frame(&bytes, [0x42_u8; 32], |_| Some([0x61_u8; 32]))
                .unwrap();
        let auth = unpack_chat_element_frame(&auth, SOCKET_KEY_DATA).unwrap();
        let crypto =
            SocketCrypto::new("ks_test_00000001", &STANDARD.encode([0x61_u8; 32])).unwrap();
        let ack = pack_chat_element_frame(
            b"",
            100,
            3,
            3,
            1,
            5,
            auth.seq_id,
            0,
            0,
            0,
            0,
            0,
            CHAT_ELEMENT_VERSION,
            SOCKET_KEY_DATA,
        );
        socket.write_all(b"HTTP/1.1 200 OK\r\n\r\n").await.unwrap();
        socket
            .write_all(&crypto.seal_data_frame(&ack).unwrap())
            .await
            .unwrap();

        loop {
            let Ok(size) = socket.read_u32_le().await else {
                break;
            };
            let size = size as usize;
            let mut bytes = vec![0_u8; size];
            bytes[..4].copy_from_slice(&(size as u32).to_le_bytes());
            if socket.read_exact(&mut bytes[4..]).await.is_err() {
                break;
            }
            let frame = unpack_chat_element_frame(
                &crypto.open_data_frame(&bytes).unwrap(),
                SOCKET_KEY_DATA,
            )
            .unwrap();
            if frame.cmd == 2 || matches!(frame.cmd, 121 | 122 | 224) {
                continue;
            }
            let reply_json = replies_srv
                .lock()
                .unwrap()
                .pop_front()
                .expect("unexpected extra socket command");
            recorded_srv
                .lock()
                .unwrap()
                .push((frame.cmd, frame.sub_cmd, frame.decoded_body_data.clone()));
            let body_bytes = serde_json::to_vec(&reply_json).unwrap();
            let resp = pack_chat_element_frame(
                &body_bytes,
                100,
                3,
                3,
                frame.cmd,
                frame.sub_cmd,
                frame.seq_id,
                0,
                0,
                0,
                0,
                0,
                CHAT_ELEMENT_VERSION,
                SOCKET_KEY_DATA,
            );
            socket
                .write_all(&crypto.seal_data_frame(&resp).unwrap())
                .await
                .unwrap();
        }
    });

    let app = router(root.config(&[("ZALO_PC_WS", "0")]).unwrap());
    let cookie = login_ok(&app).await;

    let (c_112, _, b_112) = send(&app, "POST", "/api/svc/get_catalog_list", &cookie, "{}").await;
    assert_eq!(c_112, 403, "{b_112}");
    assert_eq!(b_112["error"], "tai_khoan_khong_ho_tro_catalog");
    assert_eq!(b_112["code"], 112);
    assert_eq!(b_112["action"], "get_catalog_list");
    let msg = b_112["message"].as_str().unwrap_or("");
    assert!(!msg.trim().is_empty(), "{b_112}");
    assert!(msg.contains("tài khoản Business"), "{b_112}");

    let (c_500, _, b_500) = send(&app, "POST", "/api/svc/get_catalog_list", &cookie, "{}").await;
    assert_eq!(c_500, 502, "{b_500}");

    let (logout_code, _, logout_body) =
        send(&app, "POST", "/api/mobile/logout", &cookie, "{}").await;
    assert_eq!(logout_code, 200, "{logout_body}");
    tokio::time::timeout(Duration::from_secs(5), peer)
        .await
        .unwrap()
        .unwrap();

    assert!(
        replies.lock().unwrap().is_empty(),
        "unconsumed mock replies remain"
    );

    let got = recorded.lock().unwrap();
    assert_eq!(got.len(), 2);
    let expected_params = build_catalog_list_params(0, 0, 20);
    assert_eq!(
        (got[0].0, got[0].1, got[0].2.as_slice()),
        (2095, 0, expected_params.as_slice())
    );
    assert_eq!(
        (got[1].0, got[1].1, got[1].2.as_slice()),
        (2095, 0, expected_params.as_slice())
    );
}

#[tokio::test]
async fn mobile_extra_get_list_bank_apk_payload_and_malformed_errors() {
    #[derive(Clone)]
    struct BankTestState {
        zcid: String,
        base_url: Arc<Mutex<String>>,
        settings_step: Arc<AtomicUsize>,
        cdn_step: Arc<AtomicUsize>,
    }

    const VALID_BANK_BODY: &str = r#"[{"bin":"970436","thumb":"https://cdn.zalo.me/vcb.png","name":"Vietcombank","shortName":"Vietcombank","key":"vcb","bgUrl":"https://cdn.zalo.me/vcb_bg.png"}]"#;

    let session_base = sample_mobile_session(112);
    let state = BankTestState {
        zcid: session_base.zcid.clone(),
        base_url: Arc::new(Mutex::new(String::new())),
        settings_step: Arc::new(AtomicUsize::new(0)),
        cdn_step: Arc::new(AtomicUsize::new(0)),
    };

    let fake = FakeZalo::spawn(
        Router::new()
            .fallback(|State(st): State<BankTestState>, req: Request| async move {
                let path = req.uri().path().to_owned();
                let base_url = st.base_url.lock().unwrap().clone();
                match path.as_str() {
                    "/api/settings/getListZaloSettings" => {
                        let step = st.settings_step.fetch_add(1, Ordering::SeqCst);
                        let inner = match step {
                            0 => json!({
                                "settings": {
                                    "features@qr": {
                                        "bank_card": {
                                            "bank_list": format!("{base_url}/cdn/banks"),
                                            "bank_list_checksum": md5_hex(VALID_BANK_BODY.as_bytes()),
                                        }
                                    }
                                }
                            }),
                            1 => json!({
                                "settings": {
                                    "features@qr": {
                                        "bank_card": {
                                            "bank_list_checksum": "only_checksum",
                                        }
                                    }
                                }
                            }),
                            2 => json!({
                                "settings": {
                                    "features@qr": {
                                        "bank_card": {
                                            "bank_list": format!("{base_url}/cdn/banks"),
                                            "bank_list_checksum": "00000000000000000000000000000000",
                                        }
                                    }
                                }
                            }),
                            3 => json!({
                                "settings": {
                                    "features@qr": {
                                        "bank_card": {
                                            "bank_list": format!("{base_url}/cdn/banks"),
                                            "bank_list_checksum": md5_hex(b"<html>502</html>"),
                                        }
                                    }
                                }
                            }),
                            4 => json!({
                                "settings": {
                                    "features@qr": {
                                        "bank_card": {
                                            "bank_list": format!("{base_url}/cdn/banks"),
                                            "bank_list_checksum": md5_hex(b"123"),
                                        }
                                    }
                                }
                            }),
                            5 => json!({
                                "settings": {
                                    "features@qr": {
                                        "bank_card": {
                                            "bank_list": format!("{base_url}/cdn/banks"),
                                        }
                                    }
                                }
                            }),
                            6 => json!({
                                "settings": {
                                    "features@qr": {
                                        "bank_card": {
                                            "bank_list": format!("{base_url}/cdn/banks"),
                                            "bank_list_checksum": md5_hex(br#"{"error":"unavailable"}"#),
                                        }
                                    }
                                }
                            }),
                            other => panic!("unexpected settings_step {other}"),
                        };
                        let enc_data = encrypt_zcid_params(&inner, &st.zcid).unwrap();
                        Json(json!({
                            "error_code": 0,
                            "data": enc_data,
                        }))
                        .into_response()
                    }
                    "/cdn/banks" => {
                        let step = st.cdn_step.fetch_add(1, Ordering::SeqCst);
                        match step {
                            0 => (
                                StatusCode::OK,
                                [(header::CONTENT_TYPE, "application/json")],
                                VALID_BANK_BODY,
                            )
                                .into_response(),
                            1 => (
                                StatusCode::OK,
                                [(header::CONTENT_TYPE, "application/json")],
                                r#"[{"bin":"970436","shortName":"Vietcombank"}]"#,
                            )
                                .into_response(),
                            2 => (
                                StatusCode::OK,
                                [(header::CONTENT_TYPE, "text/html")],
                                "<html>502</html>",
                            )
                                .into_response(),
                            3 => (
                                StatusCode::OK,
                                [(header::CONTENT_TYPE, "application/json")],
                                "123",
                            )
                                .into_response(),
                            4 => (
                                StatusCode::OK,
                                [(header::CONTENT_TYPE, "application/json")],
                                r#"{"error":"unavailable"}"#,
                            )
                                .into_response(),
                            other => panic!("unexpected cdn_step {other}"),
                        }
                    }
                    _ => (
                        StatusCode::NOT_FOUND,
                        Json(json!({ "error_code": -1, "unexpected_path": path })),
                    )
                        .into_response(),
                }
            })
            .with_state(state.clone()),
    )
    .await;

    let base = format!("http://{}", fake.addr);
    *state.base_url.lock().unwrap() = base.clone();

    let mut session = session_base;
    session
        .service_hosts
        .insert("register_talk_m_s".into(), base.clone());

    let root = Fixture::new();
    seed_mobile_account(&root, session);
    let app = router(root.config(&[("ZALO_PC_WS", "0")]).unwrap());
    let cookie = login_ok(&app).await;

    // Case 1: valid real APK payload with ZCID-encrypted settings + matching MD5
    let (c1, _, r1) = send(&app, "POST", "/api/svc/get_list_bank", &cookie, "{}").await;
    assert_eq!(c1, 200, "{r1}");
    assert_eq!(r1["data"]["banks"][0]["bin"], "970436");
    assert_eq!(r1["data"]["banks"][0]["shortName"], "Vietcombank");

    // Case 2: missing features@qr.bank_card.bank_list -> 502
    let (c2, _, r2) = send(&app, "POST", "/api/svc/get_list_bank", &cookie, "{}").await;
    assert_eq!(c2, 502, "{r2}");
    assert!(
        r2["error"]
            .as_str()
            .is_some_and(|s| s.contains("features@qr.bank_card.bank_list")),
        "{r2}"
    );

    // Case 3: MD5 checksum mismatch on CDN body -> 502
    let (c3, _, r3) = send(&app, "POST", "/api/svc/get_list_bank", &cookie, "{}").await;
    assert_eq!(c3, 502, "{r3}");
    assert!(
        r3["error"].as_str().is_some_and(|s| s.contains("Checksum")),
        "{r3}"
    );

    // Case 4: CDN returns non-JSON HTML and then JSON scalar 123 -> 502
    let (c4_html, _, r4_html) = send(&app, "POST", "/api/svc/get_list_bank", &cookie, "{}").await;
    assert_eq!(c4_html, 502, "{r4_html}");
    assert!(
        r4_html["error"]
            .as_str()
            .is_some_and(|s| s.contains("JSON danh sách ngân hàng")),
        "{r4_html}"
    );

    let (c4_scalar, _, r4_scalar) =
        send(&app, "POST", "/api/svc/get_list_bank", &cookie, "{}").await;
    assert_eq!(c4_scalar, 502, "{r4_scalar}");
    assert!(
        r4_scalar["error"]
            .as_str()
            .is_some_and(|s| s.contains("JSON danh sách ngân hàng")),
        "{r4_scalar}"
    );

    // Case 5: missing features@qr.bank_card.bank_list_checksum -> 502 without CDN call
    let (c5, _, r5) = send(&app, "POST", "/api/svc/get_list_bank", &cookie, "{}").await;
    assert_eq!(c5, 502, "{r5}");
    assert!(
        r5["error"]
            .as_str()
            .is_some_and(|s| s.contains("bank_list_checksum")),
        "{r5}"
    );
    assert_eq!(state.cdn_step.load(Ordering::SeqCst), 4);

    // Case 6: CDN returns JSON object instead of array -> 502
    let (c6, _, r6) = send(&app, "POST", "/api/svc/get_list_bank", &cookie, "{}").await;
    assert_eq!(c6, 502, "{r6}");
    assert!(
        r6["error"]
            .as_str()
            .is_some_and(|s| s.contains("phải là mảng")),
        "{r6}"
    );

    assert_eq!(state.settings_step.load(Ordering::SeqCst), 7);
    assert_eq!(state.cdn_step.load(Ordering::SeqCst), 5);
}

#[tokio::test]
async fn upload_attachment_fetches_fresh_upload_config_every_time() {
    #[derive(Clone)]
    struct UploadConfigState {
        base_url: Arc<Mutex<String>>,
        service_map_hits: Arc<AtomicUsize>,
        config_hits: Arc<AtomicUsize>,
        upload_hits: Arc<AtomicUsize>,
    }

    let state = UploadConfigState {
        base_url: Arc::new(Mutex::new(String::new())),
        service_map_hits: Arc::new(AtomicUsize::new(0)),
        config_hits: Arc::new(AtomicUsize::new(0)),
        upload_hits: Arc::new(AtomicUsize::new(0)),
    };

    let fake = FakeZalo::spawn(
        Router::new()
            .fallback(|State(st): State<UploadConfigState>, req: Request| async move {
                let path = req.uri().path().to_owned();
                let base_url = st.base_url.lock().unwrap().clone();
                match path.as_str() {
                    "/api/settings/getListZaloSettings" | "/service_map_all.bin" => {
                        st.service_map_hits.fetch_add(1, Ordering::SeqCst);
                        Json(json!({
                            "error_code": 0,
                            "data": {
                                "settings": {
                                    "uploadConfig": {
                                        "api_url": format!("{base_url}/upload-config")
                                    }
                                }
                            }
                        }))
                        .into_response()
                    }
                    "/upload-config" => {
                        assert_eq!(req.method().as_str(), "GET");
                        let seq = st.config_hits.fetch_add(1, Ordering::SeqCst) + 1;
                        Json(json!({
                            "error_code": 0,
                            "data": {
                                "listUrls": [format!("{base_url}/upload-raw/{seq}")]
                            }
                        }))
                        .into_response()
                    }
                    p if p.starts_with("/upload-raw/") => {
                        assert_eq!(req.method().as_str(), "POST");
                        st.upload_hits.fetch_add(1, Ordering::SeqCst);
                        let seq = p.trim_start_matches("/upload-raw/");
                        Json(json!({
                            "error_code": 0,
                            "data": {
                                "normalUrl": format!("{base_url}/cdn/file_{seq}.png"),
                                "thumbUrl": format!("{base_url}/cdn/thumb_{seq}.png")
                            }
                        }))
                        .into_response()
                    }
                    _ => (
                        StatusCode::NOT_FOUND,
                        Json(json!({ "error_code": -1, "unexpected_path": path })),
                    )
                        .into_response(),
                }
            })
            .with_state(state.clone()),
    )
    .await;

    let base = format!("http://{}", fake.addr);
    *state.base_url.lock().unwrap() = base.clone();

    let mut session = sample_mobile_session(113);
    let now_ms = (crate::auth::now() * 1000.0) as i64;
    session.service_map_synced_at_ms = 0;
    session
        .service_hosts
        .insert("register_talk_m_s".into(), base.clone());
    assert!(!session.service_hosts.contains_key("upload_config"));
    assert!(!session.service_host_lists.contains_key("upload_config"));
    assert!(session.needs_service_map_sync(now_ms));

    let root = Fixture::new();
    seed_mobile_account(&root, session);
    let app = router(root.config(&[("ZALO_PC_WS", "0")]).unwrap());
    let cookie = login_ok(&app).await;

    let mut png = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".to_vec();
    png.extend(640_u32.to_be_bytes());
    png.extend(360_u32.to_be_bytes());

    let (code1, body1) = upload_request(
        &app,
        &cookie,
        "/api/svc/upload_attachment",
        &[("thread_id", "200"), ("type", "user")],
        Some(("pic1.png", "image/png", &png)),
    )
    .await;

    assert_eq!(code1, 200, "{body1}");
    assert_eq!(body1["ok"], true);
    let items1 = body1["data"].as_array().unwrap();
    assert_eq!(items1.len(), 1);
    assert_eq!(items1[0]["normalUrl"], format!("{base}/cdn/file_1.png"));

    let (code2, body2) = upload_request(
        &app,
        &cookie,
        "/api/svc/upload_attachment",
        &[("thread_id", "200"), ("type", "user")],
        Some(("pic2.png", "image/png", &png)),
    )
    .await;

    assert_eq!(code2, 200, "{body2}");
    assert_eq!(body2["ok"], true);
    let items2 = body2["data"].as_array().unwrap();
    assert_eq!(items2.len(), 1);
    assert_eq!(items2[0]["normalUrl"], format!("{base}/cdn/file_2.png"));
    assert_ne!(items2[0]["normalUrl"], items1[0]["normalUrl"]);

    assert_eq!(state.service_map_hits.load(Ordering::SeqCst), 1);
    assert_eq!(state.config_hits.load(Ordering::SeqCst), 2);
    assert_eq!(state.upload_hits.load(Ordering::SeqCst), 2);
}

#[tokio::test]
async fn upload_attachment_classifies_video_and_preserves_thumb_url() {
    #[derive(Clone)]
    struct VideoUploadState {
        base_url: Arc<Mutex<String>>,
        config_hits: Arc<AtomicUsize>,
        config_queries: Arc<Mutex<Vec<BTreeMap<String, String>>>>,
    }

    let state = VideoUploadState {
        base_url: Arc::new(Mutex::new(String::new())),
        config_hits: Arc::new(AtomicUsize::new(0)),
        config_queries: Arc::new(Mutex::new(Vec::new())),
    };

    let fake = FakeZalo::spawn(
        Router::new()
            .fallback(|State(st): State<VideoUploadState>, req: Request| async move {
                let path = req.uri().path().to_owned();
                let base_url = st.base_url.lock().unwrap().clone();
                match path.as_str() {
                    "/upload-config" => {
                        assert_eq!(req.method().as_str(), "GET");
                        let parsed_url =
                            reqwest::Url::parse(&format!("http://fake.invalid{}", req.uri()))
                                .unwrap();
                        let mut query = BTreeMap::new();
                        for (k, v) in parsed_url.query_pairs() {
                            if matches!(k.as_ref(), "uploadFeature" | "fileName" | "cliFileId") {
                                query.insert(k.into_owned(), v.into_owned());
                            }
                        }
                        st.config_queries.lock().unwrap().push(query);
                        let seq = st.config_hits.fetch_add(1, Ordering::SeqCst) + 1;
                        Json(json!({
                            "error_code": 0,
                            "data": {
                                "listUrls": [format!("{base_url}/upload-raw/{seq}")]
                            }
                        }))
                        .into_response()
                    }
                    p if p.starts_with("/upload-raw/") => {
                        assert_eq!(req.method().as_str(), "POST");
                        match p.trim_start_matches("/upload-raw/") {
                            "1" => Json(json!({
                                "error_code": 0,
                                "data": {
                                    "normalUrl": format!("{base_url}/cdn/clip.mp4"),
                                    "thumbUrl": format!("{base_url}/cdn/clip_thumb.jpg")
                                }
                            }))
                            .into_response(),
                            "2" => Json(json!({
                                "error_code": 0,
                                "data": {
                                    "fileUrl": format!("{base_url}/cdn/doc.pdf")
                                }
                            }))
                            .into_response(),
                            seq => (
                                StatusCode::NOT_FOUND,
                                Json(json!({ "error_code": -1, "unexpected_seq": seq })),
                            )
                                .into_response(),
                        }
                    }
                    _ => (
                        StatusCode::NOT_FOUND,
                        Json(json!({ "error_code": -1, "unexpected_path": path })),
                    )
                        .into_response(),
                }
            })
            .with_state(state.clone()),
    )
    .await;

    let base = format!("http://{}", fake.addr);
    *state.base_url.lock().unwrap() = base.clone();

    let mut session = sample_mobile_session(114);
    let now_ms = (crate::auth::now() * 1000.0) as i64;
    session
        .service_hosts
        .insert("upload_config".into(), format!("{base}/upload-config"));
    session.service_map_synced_at_ms = now_ms;

    let root = Fixture::new();
    seed_mobile_account(&root, session);
    let app = router(root.config(&[("ZALO_PC_WS", "0")]).unwrap());
    let cookie = login_ok(&app).await;

    let (code1, body1) = upload_request(
        &app,
        &cookie,
        "/api/svc/upload_attachment",
        &[("thread_id", "200"), ("type", "user")],
        Some(("clip.mp4", "video/mp4", b"fake-mp4-data")),
    )
    .await;

    assert_eq!(code1, 200, "{body1}");
    assert_eq!(body1["ok"], true);
    let items1 = body1["data"].as_array().unwrap();
    assert_eq!(items1.len(), 1);
    assert_eq!(items1[0]["fileType"], "video");
    assert_eq!(items1[0]["fileUrl"], format!("{base}/cdn/clip.mp4"));
    assert_eq!(items1[0]["thumbUrl"], format!("{base}/cdn/clip_thumb.jpg"));

    let (code2, body2) = upload_request(
        &app,
        &cookie,
        "/api/svc/upload_attachment",
        &[("thread_id", "200"), ("type", "user")],
        Some(("doc.pdf", "application/pdf", b"%PDF-1.4 mock")),
    )
    .await;

    assert_eq!(code2, 200, "{body2}");
    assert_eq!(body2["ok"], true);
    let items2 = body2["data"].as_array().unwrap();
    assert_eq!(items2.len(), 1);
    assert_eq!(items2[0]["fileType"], "others");
    assert_eq!(items2[0]["fileUrl"], format!("{base}/cdn/doc.pdf"));
    assert!(items2[0].get("thumbUrl").is_none());

    let queries = state.config_queries.lock().unwrap();
    assert_eq!(queries.len(), 2);
    assert_eq!(
        queries[0].get("uploadFeature").map(String::as_str),
        Some("2")
    );
    assert_eq!(
        queries[0].get("fileName").map(String::as_str),
        Some("clip.mp4")
    );
    assert_eq!(
        queries[1].get("uploadFeature").map(String::as_str),
        Some("2")
    );
    assert_eq!(
        queries[1].get("fileName").map(String::as_str),
        Some("doc.pdf")
    );
    let cli_id_0 = queries[0].get("cliFileId").map(String::as_str).unwrap_or("");
    let cli_id_1 = queries[1].get("cliFileId").map(String::as_str).unwrap_or("");
    assert!(!cli_id_0.is_empty());
    assert!(!cli_id_1.is_empty());
    assert_ne!(cli_id_0, cli_id_1);
}

#[tokio::test]
async fn upload_attachment_voice_keeps_raw_bytes_without_aac_evidence() {
    #[derive(Clone)]
    struct VoiceUploadState {
        base_url: Arc<Mutex<String>>,
        config_hits: Arc<AtomicUsize>,
        uploads: Arc<Mutex<Vec<Vec<u8>>>>,
    }

    let state = VoiceUploadState {
        base_url: Arc::new(Mutex::new(String::new())),
        config_hits: Arc::new(AtomicUsize::new(0)),
        uploads: Arc::new(Mutex::new(Vec::new())),
    };

    let fake = FakeZalo::spawn(
        Router::new()
            .fallback(|State(st): State<VoiceUploadState>, req: Request| async move {
                let path = req.uri().path().to_owned();
                let base_url = st.base_url.lock().unwrap().clone();
                match path.as_str() {
                    "/upload-config" => {
                        assert_eq!(req.method().as_str(), "GET");
                        let seq = st.config_hits.fetch_add(1, Ordering::SeqCst) + 1;
                        Json(json!({
                            "error_code": 0,
                            "data": {
                                "listUrls": [format!("{base_url}/upload-raw/{seq}")]
                            }
                        }))
                        .into_response()
                    }
                    p if p.starts_with("/upload-raw/") => {
                        assert_eq!(req.method().as_str(), "POST");
                        let raw = to_bytes(req.into_body(), 4 * 1024 * 1024)
                            .await
                            .unwrap()
                            .to_vec();
                        st.uploads.lock().unwrap().push(raw);
                        let seq = p.trim_start_matches("/upload-raw/");
                        Json(json!({
                            "error_code": 0,
                            "data": {
                                "normalUrl": format!("{base_url}/cdn/voice_{seq}.aac")
                            }
                        }))
                        .into_response()
                    }
                    _ => (
                        StatusCode::NOT_FOUND,
                        Json(json!({ "error_code": -1, "unexpected_path": path })),
                    )
                        .into_response(),
                }
            })
            .with_state(state.clone()),
    )
    .await;

    let base = format!("http://{}", fake.addr);
    *state.base_url.lock().unwrap() = base;

    let mut session = sample_mobile_session(115);
    let now_ms = (crate::auth::now() * 1000.0) as i64;
    session
        .service_hosts
        .insert("upload_config".into(), format!("http://{}/upload-config", fake.addr));
    session.service_map_synced_at_ms = now_ms;

    let root = Fixture::new();
    seed_mobile_account(&root, session);
    let app = router(root.config(&[("ZALO_PC_WS", "0")]).unwrap());
    let cookie = login_ok(&app).await;

    let aac_bytes = STANDARD
        .decode(include_str!("../../tests/contract/voice-aac.b64").trim())
        .unwrap();

    // 1. Canonical AAC uploads as-is.
    let (code1, body1) = upload_request(
        &app,
        &cookie,
        "/api/svc/upload_attachment",
        &[("thread_id", "200"), ("type", "user")],
        Some(("clip.aac", "audio/aac", &aac_bytes)),
    )
    .await;
    assert_eq!(code1, 200, "{body1}");
    assert_eq!(body1["data"][0]["fileType"], "voice");
    assert_eq!(body1["data"][0]["fileName"], "clip.aac");
    assert_eq!(body1["data"][0]["totalSize"], aac_bytes.len());
    {
        let uploads = state.uploads.lock().unwrap();
        assert_eq!(uploads.len(), 1);
        assert_eq!(uploads[0], aac_bytes);
    }

    // 2. Non-AAC voice upload (MP3) also keeps raw bytes and original filename without AAC conversion.
    let raw_mp3: &[u8] = b"raw-mp3-payload";
    let (code2, body2) = upload_request(
        &app,
        &cookie,
        "/api/svc/upload_attachment",
        &[("thread_id", "200"), ("type", "user")],
        Some(("sample.mp3", "audio/mpeg", raw_mp3)),
    )
    .await;
    assert_eq!(code2, 200, "{body2}");
    assert_eq!(body2["data"][0]["fileType"], "voice");
    assert_eq!(body2["data"][0]["fileName"], "sample.mp3");
    assert_eq!(body2["data"][0]["totalSize"], raw_mp3.len());
    {
        let uploads = state.uploads.lock().unwrap();
        assert_eq!(uploads.len(), 2);
        assert_eq!(uploads[1], raw_mp3);
    }
}
