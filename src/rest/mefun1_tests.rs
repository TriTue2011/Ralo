use std::{
    net::SocketAddr,
    path::PathBuf,
};

use axum::{
    Router,
    body::{Body, to_bytes},
    extract::ConnectInfo,
    http::{HeaderMap, Request as HttpRequest, header},
};
use serde_json::{Value, json};
use tower::ServiceExt;

use crate::{
    accounts::Accounts,
    storage::write_private_atomic,
    store::Store,
    test_support::Fixture,
    zalo::session::SessionStore,
};

use super::{
    router,
    tests::{login_ok, send},
};

async fn send_raw(
    app: &Router,
    method: &str,
    path: &str,
    cookie: &str,
    body: impl Into<Body>,
) -> (u16, HeaderMap, Vec<u8>) {
    let mut request = HttpRequest::builder()
        .method(method)
        .uri(path)
        .header(header::COOKIE, cookie)
        .body(body.into())
        .unwrap();
    request
        .extensions_mut()
        .insert(ConnectInfo("127.0.0.1:1234".parse::<SocketAddr>().unwrap()));
    let response = app.clone().oneshot(request).await.unwrap();
    let code = response.status().as_u16();
    let headers = response.headers().clone();
    let raw = to_bytes(response.into_body(), usize::MAX).await.unwrap();
    (code, headers, raw.to_vec())
}

fn seed_two_accounts(root: &Fixture) -> PathBuf {
    write_private_atomic(
        &root.0.join("session.json"),
        br##"{"uid":"one","zpw_sek":"fake-cookie-one","client":"pc"}"##,
    )
    .unwrap();
    let accounts = Accounts::open(&root.0, None);
    let two_dir = accounts.prepare_additional("two").unwrap();
    write_private_atomic(
        &two_dir.join("session.json"),
        br##"{"uid":"two","zpw_sek":"fake-cookie-two","client":"web"}"##,
    )
    .unwrap();
    two_dir
}

#[tokio::test]
async fn accounts_list_reports_per_account_unread_and_profile() {
    let root = Fixture::new();
    let two_dir = seed_two_accounts(&root);

    {
        let session_one = SessionStore::new(&root.0).load();
        let mut accounts = Accounts::open(&root.0, session_one.as_ref());
        accounts
            .set_profile("one", "Tài Khoản Một", "https://example.invalid/one.png")
            .unwrap();
        accounts
            .set_profile("two", "Tài Khoản Hai", "javascript:alert(1)")
            .unwrap();
        assert_eq!(
            accounts.profile("one"),
            ("Tài Khoản Một", "https://example.invalid/one.png")
        );
        assert_eq!(accounts.profile("two"), ("Tài Khoản Hai", ""));
    }

    {
        let store_one = Store::open(&root.0, "one").unwrap();
        store_one
            .record(
                "user",
                "peer-a",
                &json!({
                    "id": "m-one-1",
                    "sender_id": "peer-a",
                    "sender_name": "Peer A",
                    "text": "tin 1",
                    "time": 1_700_000_001.0_f64,
                    "kind": "text",
                    "is_self": false,
                    "raw": {"msgId": "m-one-1", "msgType": "webchat"}
                }),
            )
            .unwrap();
        store_one
            .record(
                "user",
                "peer-a",
                &json!({
                    "id": "m-one-2",
                    "sender_id": "peer-a",
                    "sender_name": "Peer A",
                    "text": "tin 2",
                    "time": 1_700_000_002.0_f64,
                    "kind": "text",
                    "is_self": false,
                    "raw": {"msgId": "m-one-2", "msgType": "webchat"}
                }),
            )
            .unwrap();

        let store_two = Store::open(&two_dir, "two").unwrap();
        store_two
            .record(
                "user",
                "peer-b",
                &json!({
                    "id": "m-two-1",
                    "sender_id": "peer-b",
                    "sender_name": "Peer B",
                    "text": "tin two",
                    "time": 1_700_000_003.0_f64,
                    "kind": "text",
                    "is_self": false,
                    "raw": {"msgId": "m-two-1", "msgType": "webchat"}
                }),
            )
            .unwrap();
    }

    let app = router(root.config(&[("ZALO_PC_WS", "0")]).unwrap());
    let cookie = login_ok(&app).await;

    let (code, _, body) = send(&app, "GET", "/api/accounts", &cookie, "").await;
    assert_eq!(code, 200_u16);
    assert_eq!(body["default"], "one");
    let rows = body["accounts"].as_array().unwrap();
    let one = rows.iter().find(|a| a["uid"] == "one").unwrap();
    let two = rows.iter().find(|a| a["uid"] == "two").unwrap();
    assert_eq!(one["unread"], 2_u64);
    assert_eq!(one["display_name"], "Tài Khoản Một");
    assert_eq!(one["avatar"], "https://example.invalid/one.png");
    assert_eq!(two["unread"], 1_u64);
    assert_eq!(two["display_name"], "Tài Khoản Hai");
    assert!(two.get("avatar").is_none());

    let (code, _, hist) = send(&app, "GET", "/api/thread/peer-a/history?account=one", &cookie, "").await;
    assert_eq!(code, 200_u16);
    assert_eq!(hist["returned"], 2_usize);

    let (code, _, after) = send(&app, "GET", "/api/accounts", &cookie, "").await;
    assert_eq!(code, 200_u16);
    let rows_after = after["accounts"].as_array().unwrap();
    let one_after = rows_after.iter().find(|a| a["uid"] == "one").unwrap();
    let two_after = rows_after.iter().find(|a| a["uid"] == "two").unwrap();
    assert_eq!(one_after["unread"], 0_u64);
    assert_eq!(two_after["unread"], 1_u64);

    send(&app, "POST", "/api/zalo/logout", &cookie, "{}").await;
    send(&app, "POST", "/api/zalo/logout", &cookie, r##"{"account":"two"}"##).await;
}

#[tokio::test]
async fn notifications_auth_idor_and_real_sources() {
    let root = Fixture::new();
    let two_dir = seed_two_accounts(&root);

    {
        let store_one = Store::open(&root.0, "one").unwrap();
        store_one
            .record(
                "group",
                "grp-one",
                &json!({
                    "id": "notif-m-1",
                    "sender_id": "peer-x",
                    "sender_name": "Peer X",
                    "text": "@one xem giup",
                    "mentions": [{"uid": "one"}],
                    "time": 1_700_000_010.0_f64,
                    "kind": "text",
                    "is_self": false,
                    "raw": {"msgId": "notif-m-1", "msgType": "webchat"}
                }),
            )
            .unwrap();
        store_one
            .record(
                "user",
                "peer-c",
                &json!({
                    "id": "notif-c-1",
                    "sender_id": "peer-c",
                    "sender_name": "Peer C",
                    "text": "Cuộc gọi nhỡ",
                    "call_record": {"missed": true, "call_id": "991"},
                    "time": 1_700_000_020.0_f64,
                    "kind": "call",
                    "is_self": false,
                    "raw": {"msgId": "notif-c-1", "msgType": "chat.call"}
                }),
            )
            .unwrap();

        let store_two = Store::open(&two_dir, "two").unwrap();
        store_two
            .record(
                "group",
                "grp-two",
                &json!({
                    "id": "notif-m-2",
                    "sender_id": "peer-y",
                    "sender_name": "Peer Y",
                    "text": "secret-for-two",
                    "mentions": [{"uid": "two"}],
                    "time": 1_700_000_030.0_f64,
                    "kind": "text",
                    "is_self": false,
                    "raw": {"msgId": "notif-m-2", "msgType": "webchat"}
                }),
            )
            .unwrap();
    }

    let app = router(
        root.config(&[("ZALO_PC_WS", "0"), ("ZALO_PC_APP_PIN", "1234")])
            .unwrap(),
    );

    let (code, _, body) = send(&app, "GET", "/api/notifications", "", "").await;
    assert_eq!((code, body), (401_u16, json!({"error": "chua_dang_nhap_app"})));
    let (code, _, body) = send(&app, "POST", "/api/notifications/read", "", r##"{"all":true}"##).await;
    assert_eq!((code, body), (401_u16, json!({"error": "chua_dang_nhap_app"})));

    let cookie = login_ok(&app).await;

    let (code, _, body) = send(&app, "GET", "/api/notifications", &cookie, "").await;
    assert_eq!((code, body), (423_u16, json!({"error": "privacy_locked"})));

    let (code, _, body) = send(&app, "POST", "/api/privacy/unlock", &cookie, r##"{"pin":"1234"}"##).await;
    assert_eq!(code, 200_u16);
    assert_eq!(body["unlocked"], true);

    let (code, _, body) = send(&app, "GET", "/api/notifications?account=unknown", &cookie, "").await;
    assert_eq!((code, body), (404_u16, json!({"error": "khong_ro_tai_khoan"})));

    let (code, _, body) = send(
        &app,
        "POST",
        "/api/notifications/read?account=one",
        &cookie,
        r##"{"account":"two","all":true}"##,
    )
    .await;
    assert_eq!((code, body), (400_u16, json!({"error": "account_khong_khop"})));

    let (code, _, one_list) = send(&app, "GET", "/api/notifications?account=one", &cookie, "").await;
    assert_eq!(code, 200_u16);
    assert_eq!(one_list["unread"], 2_u64);
    assert_eq!(
        one_list["counts"],
        json!({
            "all": 2_u64,
            "unread": 2_u64,
            "mention": 1_u64,
            "missed_call": 1_u64,
            "friend_request": 0_u64,
            "sync_error": 0_u64
        })
    );
    let items = one_list["items"].as_array().unwrap();
    assert_eq!(items.len(), 2_usize);
    assert!(items.iter().any(|it| it["kind"] == "mention"));
    assert!(items.iter().any(|it| it["kind"] == "missed_call"));
    assert!(!one_list.to_string().contains("secret-for-two"));

    let (code, _, marked) = send(
        &app,
        "POST",
        "/api/notifications/read?account=one",
        &cookie,
        r##"{"all":true}"##,
    )
    .await;
    assert_eq!(code, 200_u16);
    assert_eq!(marked["ok"], true);
    assert_eq!(marked["marked"], 2_usize);
    assert_eq!(marked["unread"], 0_u64);

    let (code, _, one_after) = send(&app, "GET", "/api/notifications?account=one", &cookie, "").await;
    assert_eq!(code, 200_u16);
    assert_eq!(one_after["unread"], 0_u64);
    assert_eq!(one_after["counts"]["unread"], 0_u64);
    assert_eq!(one_after["counts"]["all"], 2_u64);

    let (code, _, two_list) = send(&app, "GET", "/api/notifications?account=two", &cookie, "").await;
    assert_eq!(code, 200_u16);
    assert_eq!(two_list["unread"], 1_u64);
    assert_eq!(
        two_list["counts"],
        json!({
            "all": 1_u64,
            "unread": 1_u64,
            "mention": 1_u64,
            "missed_call": 0_u64,
            "friend_request": 0_u64,
            "sync_error": 0_u64
        })
    );
    assert_eq!(two_list["items"].as_array().unwrap().len(), 1_usize);
    assert_eq!(two_list["items"][0]["body"], "secret-for-two");

    send(&app, "POST", "/api/zalo/logout", &cookie, "{}").await;
    send(&app, "POST", "/api/zalo/logout", &cookie, r##"{"account":"two"}"##).await;
}

#[tokio::test]
async fn export_thread_formats_date_range_xss_and_idor() {
    let root = Fixture::new();
    let two_dir = seed_two_accounts(&root);

    {
        let store_one = Store::open(&root.0, "one").unwrap();
        store_one
            .record(
                "user",
                "shared-peer",
                &json!({
                    "id": "e1",
                    "sender_id": "one",
                    "sender_name": "Người Một",
                    "text": "Tin ngày một",
                    "time": 1_700_000_000.0_f64,
                    "kind": "text",
                    "is_self": true,
                    "raw": {"msgId": "e1", "msgType": "webchat"}
                }),
            )
            .unwrap();
        store_one
            .record(
                "user",
                "shared-peer",
                &json!({
                    "id": "e2",
                    "sender_id": "shared-peer",
                    "sender_name": "Bạn Chung",
                    "text": r##"<script>alert(1)</script>" onmouseover="x""##,
                    "file_url": "https://example.com/doc.pdf",
                    "file_name": "doc.pdf",
                    "time": 1_700_000_010.0_f64,
                    "kind": "file",
                    "is_self": false,
                    "raw": {"msgId": "e2", "msgType": "share.file"}
                }),
            )
            .unwrap();
        store_one
            .record(
                "user",
                "shared-peer",
                &json!({
                    "id": "e2b",
                    "sender_id": "shared-peer",
                    "sender_name": "Bạn Chung",
                    "text": "Liên kết độc",
                    "file_url": "javascript:alert(1)",
                    "time": 1_700_000_020.0_f64,
                    "kind": "text",
                    "is_self": false,
                    "raw": {
                        "msgId": "e2b",
                        "msgType": "webchat",
                        "content": {"href": "javascript:alert(1)"}
                    }
                }),
            )
            .unwrap();
        store_one
            .record(
                "user",
                "shared-peer",
                &json!({
                    "id": "e3",
                    "sender_id": "shared-peer",
                    "sender_name": "Bạn Chung",
                    "text": "Tin ngày hai",
                    "time": 1_700_200_000.0_f64,
                    "kind": "text",
                    "is_self": false,
                    "raw": {"msgId": "e3", "msgType": "webchat"}
                }),
            )
            .unwrap();

        let store_two = Store::open(&two_dir, "two").unwrap();
        store_two
            .record(
                "user",
                "shared-peer",
                &json!({
                    "id": "two-1",
                    "sender_id": "shared-peer",
                    "sender_name": "Bạn Hai",
                    "text": "private-two-only",
                    "time": 1_700_000_005.0_f64,
                    "kind": "text",
                    "is_self": false,
                    "raw": {"msgId": "two-1", "msgType": "webchat"}
                }),
            )
            .unwrap();
    }

    let app = router(root.config(&[("ZALO_PC_WS", "0")]).unwrap());

    let (code, _, body) = send(&app, "GET", "/api/thread/shared-peer/export", "", "").await;
    assert_eq!((code, body), (401_u16, json!({"error": "chua_dang_nhap_app"})));

    let cookie = login_ok(&app).await;

    let (code, _, body) = send(
        &app,
        "GET",
        "/api/thread/shared-peer/export?account=unknown",
        &cookie,
        "",
    )
    .await;
    assert_eq!((code, body), (404_u16, json!({"error": "khong_ro_tai_khoan"})));

    for (query_str, err_code) in [
        ("account=one&format=exe", "format_khong_hop_le"),
        ("account=one&type=invalid", "type phai la user|group"),
        ("account=one&from=not-a-date", "thoi_gian_khong_hop_le"),
    ] {
        let path = format!("/api/thread/shared-peer/export?{query_str}");
        let (code, _, body) = send(&app, "GET", &path, &cookie, "").await;
        assert_eq!((code, body), (400_u16, json!({"error": err_code})), "{path}");
    }

    let (code, headers, html_bytes) = send_raw(
        &app,
        "GET",
        "/api/thread/shared-peer/export?account=one&type=user&format=html&tz_offset_min=420",
        &cookie,
        "",
    )
    .await;
    assert_eq!(code, 200_u16);
    assert!(
        headers[header::CONTENT_TYPE]
            .to_str()
            .unwrap()
            .contains("text/html")
    );
    assert!(
        headers[header::CONTENT_SECURITY_POLICY]
            .to_str()
            .unwrap()
            .contains("default-src 'none'")
    );
    assert_eq!(headers[header::X_CONTENT_TYPE_OPTIONS], "nosniff");
    assert!(
        headers[header::CONTENT_DISPOSITION]
            .to_str()
            .unwrap()
            .starts_with("attachment")
    );
    let html = String::from_utf8(html_bytes).unwrap();
    assert!(html.contains("&lt;script&gt;alert(1)&lt;/script&gt;"));
    assert!(!html.contains("<script>alert(1)"));
    assert!(!html.contains("href=\"javascript:"));
    assert!(html.contains("https://example.com/doc.pdf"));
    assert!(!html.contains("private-two-only"));

    let (code, headers, json_bytes) = send_raw(
        &app,
        "GET",
        "/api/thread/shared-peer/export?account=one&type=user&format=json&from=2023-11-15&to=2023-11-15&tz_offset_min=420",
        &cookie,
        "",
    )
    .await;
    assert_eq!(code, 200_u16);
    assert!(
        headers[header::CONTENT_TYPE]
            .to_str()
            .unwrap()
            .contains("application/json")
    );
    let exported: Value = serde_json::from_slice(&json_bytes).unwrap();
    assert_eq!(exported["account_uid"], "one");
    assert_eq!(exported["count"], 3_usize);
    let msgs = exported["messages"].as_array().unwrap();
    assert_eq!(msgs.len(), 3_usize);
    assert_eq!(msgs[0]["text"], "Tin ngày một");
    assert_eq!(msgs[1]["attachment_url"], "https://example.com/doc.pdf");
    assert!(msgs[2]["attachment_url"].is_null());
    assert!(
        msgs.iter()
            .all(|m| m["text"] != "Tin ngày hai" && m["text"] != "private-two-only")
    );

    let (code, headers, txt_bytes) = send_raw(
        &app,
        "GET",
        "/api/thread/shared-peer/export?account=one&type=user&format=txt&tz_offset_min=420",
        &cookie,
        "",
    )
    .await;
    assert_eq!(code, 200_u16);
    assert!(
        headers[header::CONTENT_TYPE]
            .to_str()
            .unwrap()
            .contains("text/plain")
    );
    let txt = String::from_utf8(txt_bytes).unwrap();
    assert!(txt.contains("[15/11/2023 05:13:20] Người Một:"));
    assert!(txt.contains("Bạn Chung:"));
    assert!(txt.contains("https://example.com/doc.pdf"));
    assert!(!txt.contains("private-two-only"));

    send(&app, "POST", "/api/zalo/logout", &cookie, "{}").await;
    send(&app, "POST", "/api/zalo/logout", &cookie, r##"{"account":"two"}"##).await;
}

#[tokio::test]
async fn backup_auth_pin_vacuum_into_rotation_idor_and_traversal() {
    let root = Fixture::new();
    let _two_dir = seed_two_accounts(&root);

    {
        let store_one = Store::open(&root.0, "one").unwrap();
        store_one
            .record(
                "user",
                "peer-bak",
                &json!({
                    "id": "bak-m1",
                    "sender_id": "peer-bak",
                    "sender_name": "Peer Bak",
                    "text": "tin sao luu",
                    "time": 1_700_000_100.0_f64,
                    "kind": "text",
                    "is_self": false,
                    "raw": {"msgId": "bak-m1", "msgType": "webchat"}
                }),
            )
            .unwrap();
    }

    let config = root
        .config(&[("ZALO_PC_WS", "0"), ("ZALO_PC_APP_PIN", "1234")])
        .unwrap();
    let fingerprint = crate::auth::digest(&config.password.encoded);
    let guest_sessions = json!({
        "fp": &fingerprint[..16_usize],
        "sessions": {
            crate::auth::digest("fake-guest-token"): ["guest", crate::auth::now() + 3600.0_f64]
        }
    });
    write_private_atomic(
        &root.0.join("app_sessions.json"),
        &serde_json::to_vec(&guest_sessions).unwrap(),
    )
    .unwrap();

    let app = router(config);

    for (method, path, body) in [
        ("GET", "/api/backup", ""),
        ("POST", "/api/backup", "{}"),
        ("POST", "/api/backup/run", "{}"),
        ("GET", "/api/backup/download/ralo-backup-2026-01-01-000000.db", ""),
    ] {
        let (code, _, resp) = send(&app, method, path, "", body).await;
        assert_eq!(
            (code, resp),
            (401_u16, json!({"error": "chua_dang_nhap_app"})),
            "{method} {path}"
        );
    }

    let (code, _, resp) = send(
        &app,
        "GET",
        "/api/backup",
        "zalo_pc_app=fake-guest-token",
        "",
    )
    .await;
    assert_eq!((code, resp), (401_u16, json!({"error": "chua_dang_nhap_app"})));

    let cookie = login_ok(&app).await;

    for (method, path, body) in [
        ("GET", "/api/backup", ""),
        ("POST", "/api/backup", "{}"),
        ("POST", "/api/backup/run", "{}"),
        ("GET", "/api/backup/download/ralo-backup-2026-01-01-000000.db", ""),
    ] {
        let (code, _, resp) = send(&app, method, path, &cookie, body).await;
        assert_eq!(
            (code, resp),
            (423_u16, json!({"error": "privacy_locked"})),
            "{method} {path}"
        );
    }

    let (code, _, unlock_body) =
        send(&app, "POST", "/api/privacy/unlock", &cookie, r##"{"pin":"1234"}"##).await;
    assert_eq!(code, 200_u16);
    assert_eq!(unlock_body["unlocked"], true);

    let (code, _, body) = send(&app, "GET", "/api/backup?account=unknown", &cookie, "").await;
    assert_eq!((code, body), (404_u16, json!({"error": "khong_ro_tai_khoan"})));

    let (code, _, body) = send(
        &app,
        "POST",
        "/api/backup?account=one",
        &cookie,
        r##"{"account":"two"}"##,
    )
    .await;
    assert_eq!((code, body), (400_u16, json!({"error": "account_khong_khop"})));

    for bad_cfg in [
        r##"{"time":"25:00"}"##,
        r##"{"keep":0}"##,
        r##"{"keep":31}"##,
    ] {
        let (code, _, _) = send(&app, "POST", "/api/backup?account=one", &cookie, bad_cfg).await;
        assert_eq!(code, 400_u16, "{bad_cfg}");
    }

    let (code, _, cfg_resp) = send(
        &app,
        "POST",
        "/api/backup?account=one",
        &cookie,
        r##"{"enabled":true,"time":"03:00","keep":2,"tz_offset_min":420}"##,
    )
    .await;
    assert_eq!(code, 200_u16);
    assert_eq!(cfg_resp["ok"], true);
    assert_eq!(cfg_resp["config"]["keep"], 2_u64);
    assert_eq!(cfg_resp["config"]["time"], "03:00");
    assert_eq!(cfg_resp["config"]["tz_offset_min"], 420_i32);

    let (code, _, run1) = send(&app, "POST", "/api/backup/run?account=one", &cookie, "{}").await;
    assert_eq!(code, 200_u16);
    assert_eq!(run1["ok"], true);
    let name1 = run1["backup"]["name"].as_str().unwrap().to_owned();
    let disk_path1 = root.0.join("backups").join(&name1);
    assert!(disk_path1.is_file());
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            std::fs::metadata(&disk_path1).unwrap().permissions().mode() & 0o777_u32,
            0o600_u32
        );
    }

    let (code, headers, dl_bytes) = send_raw(
        &app,
        "GET",
        &format!("/api/backup/download/{name1}?account=one"),
        &cookie,
        "",
    )
    .await;
    assert_eq!(code, 200_u16);
    assert_eq!(headers[header::CONTENT_TYPE], "application/vnd.sqlite3");
    assert_eq!(headers[header::X_CONTENT_TYPE_OPTIONS], "nosniff");

    let verify_db = root.0.join("verify-downloaded-backup.db");
    std::fs::write(&verify_db, &dl_bytes).unwrap();
    {
        let conn = rusqlite::Connection::open(&verify_db).unwrap();
        let content: String = conn
            .query_row(
                "SELECT content FROM messages WHERE msg_id = 'bak-m1'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(content, "tin sao luu");
    }

    let (code, _, run2) = send(&app, "POST", "/api/backup/run?account=one", &cookie, "{}").await;
    assert_eq!(code, 200_u16);
    assert_eq!(run2["pruned"], 0_usize);
    let (code, _, run3) = send(&app, "POST", "/api/backup/run?account=one", &cookie, "{}").await;
    assert_eq!(code, 200_u16);
    assert_eq!(run3["pruned"], 1_usize);

    let (code, _, listed) = send(&app, "GET", "/api/backup?account=one", &cookie, "").await;
    assert_eq!(code, 200_u16);
    assert_eq!(listed["backups"].as_array().unwrap().len(), 2_usize);

    let (code, _, two_run) = send(&app, "POST", "/api/backup/run?account=two", &cookie, "{}").await;
    assert_eq!(code, 200_u16);
    let two_name = two_run["backup"]["name"].as_str().unwrap().to_owned();

    let (code, _, idor_resp) = send(
        &app,
        "GET",
        &format!("/api/backup/download/{two_name}?account=one"),
        &cookie,
        "",
    )
    .await;
    assert_eq!((code, idor_resp), (404_u16, json!({"error": "khong_thay_ban_sao_luu"})));

    for bad_name in ["..%2Fsession.json", "bad.db"] {
        let (code, _, bad_bytes) = send_raw(
            &app,
            "GET",
            &format!("/api/backup/download/{bad_name}?account=one"),
            &cookie,
            "",
        )
        .await;
        assert_eq!(code, 400_u16, "{bad_name}");
        assert!(!bad_bytes.windows(15_usize).any(|w| w == b"fake-cookie-one"));
    }

    let (code, _, slash_bytes) = send_raw(
        &app,
        "GET",
        "/api/backup/download/../session.json?account=one",
        &cookie,
        "",
    )
    .await;
    assert!(matches!(code, 400_u16 | 404_u16));
    assert!(!slash_bytes.windows(15_usize).any(|w| w == b"fake-cookie-one"));

    #[cfg(unix)]
    {
        let link_name = "ralo-backup-2026-12-01-010203.db";
        std::os::unix::fs::symlink(
            root.0.join("session.json"),
            root.0.join("backups").join(link_name),
        )
        .unwrap();
        let (code, _, link_bytes) = send_raw(
            &app,
            "GET",
            &format!("/api/backup/download/{link_name}?account=one"),
            &cookie,
            "",
        )
        .await;
        assert!(matches!(code, 400_u16 | 404_u16));
        assert!(!link_bytes.windows(15_usize).any(|w| w == b"fake-cookie-one"));
    }

    send(&app, "POST", "/api/zalo/logout", &cookie, "{}").await;
    send(&app, "POST", "/api/zalo/logout", &cookie, r##"{"account":"two"}"##).await;
}
