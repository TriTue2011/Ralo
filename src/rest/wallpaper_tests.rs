use axum::{body::Body, http::{header, Request as HttpRequest}, extract::ConnectInfo};
use serde_json::{json, Value};
use std::net::SocketAddr;
use tower::ServiceExt;
use super::{router_with_endpoints, tests::{login_ok, send}};
use crate::{test_support::{FakeZalo, Fixture}, zalo::{http::ZaloEndpoints, session::{Session, SessionStore}}};

fn jpeg() -> Vec<u8> {
    let mut b = vec![0xFF, 0xD8, 0xFF, 0xC0, 0, 17, 8, 1, 224, 2, 128, 3, 1, 0x22, 0, 2, 0x11, 1, 3, 0x11, 1]; b.extend_from_slice(&[0xFF, 0xD9]); b
}

async fn raw(app: &axum::Router, method: &str, uri: &str, cookie: &str, ctype: &str, body: Vec<u8>) -> axum::response::Response {
    let mut req = HttpRequest::builder().method(method).uri(uri).header(header::COOKIE, cookie).header(header::CONTENT_TYPE, ctype).body(Body::from(body)).unwrap();
    req.extensions_mut().insert(ConnectInfo("127.0.0.1:1234".parse::<SocketAddr>().unwrap()));
    app.clone().oneshot(req).await.unwrap()
}

fn multipart(data: &[u8]) -> (String, Vec<u8>) {
    let boundary = "wpbound123";
    let mut body = format!("--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"bg.jpg\"\r\nContent-Type: image/jpeg\r\n\r\n").into_bytes();
    body.extend_from_slice(data); body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
    (format!("multipart/form-data; boundary={boundary}"), body)
}

/// Toàn bộ vòng đời qua REST: tải ảnh lên → gán cho một hội thoại → đọc lại → ảnh phục vụ đúng kiểu/an toàn → đổi sang màu thì ảnh bị dọn → chưa đăng nhập bị chặn.
#[tokio::test]
async fn wallpaper_api_upload_assign_serve_clear_and_auth() {
    let fake = FakeZalo::spawn(axum::Router::new()).await;
    let root = Fixture::new();
    let session: Session = serde_json::from_value(json!({"zpw_sek":"fake-cookie","zpw_enk":base64::Engine::encode(&base64::engine::general_purpose::STANDARD, [b'x'; 32]),"uid":"fake-own","client":"pc","device_id":"synthetic-device"})).unwrap();
    SessionStore::new(&root.0).save(&session).unwrap();
    let app = router_with_endpoints(root.config(&[("ZALO_PC_WS", "0")]).unwrap(), ZaloEndpoints::loopback(fake.addr));
    let cookie = login_ok(&app).await;

    assert_eq!(send(&app, "GET", "/api/settings/wallpapers", "", "").await.0, 401, "chưa đăng nhập app");
    let first = send(&app, "GET", "/api/settings/wallpapers", &cookie, "").await.2;
    assert_eq!(first["settings"]["chats"], json!({}));
    assert_eq!(first["presets"].as_array().unwrap().len(), 46);

    let (ctype, body) = multipart(&jpeg());
    let up = raw(&app, "POST", "/api/settings/wallpapers/upload", &cookie, &ctype, body).await;
    assert_eq!(up.status(), 200);
    let name = serde_json::from_slice::<Value>(&axum::body::to_bytes(up.into_body(), 4096).await.unwrap()).unwrap()["file"].as_str().unwrap().to_owned();

    // Không phải ảnh ⇒ 400; thiếu trường file ⇒ 400.
    let (ctype, body) = multipart(b"just some text, not an image at all");
    assert_eq!(raw(&app, "POST", "/api/settings/wallpapers/upload", &cookie, &ctype, body).await.status(), 400);

    let set = send(&app, "POST", "/api/settings/wallpapers", &cookie, json!({"chat":"group|42","wallpaper":{"kind":"image","file":name,"dim":30,"blur":4}}).to_string()).await;
    assert_eq!(set.0, 200);
    assert_eq!(set.2["settings"]["chats"]["group|42"], json!({"kind":"image","file":name,"dim":30,"blur":4}));
    assert_eq!(send(&app, "POST", "/api/settings/wallpapers", &cookie, json!({"chat":"user|7","wallpaper":{"kind":"color","color":"#ABCDEF"}}).to_string()).await.2["settings"]["chats"]["user|7"]["color"], "#abcdef");
    assert_eq!(send(&app, "POST", "/api/settings/wallpapers", &cookie, json!({"chat":"default","wallpaper":{"kind":"preset","id":"aurora"}}).to_string()).await.0, 200);
    for bad in [json!({"chat":"../x","wallpaper":null}), json!({"chat":"user|1","wallpaper":{"kind":"image","file":format!("{}.jpg","c".repeat(32))}}), json!({"chat":"user|1","wallpaper":{"kind":"color","color":"red"}}), json!({"wallpaper":null})] {
        assert_eq!(send(&app, "POST", "/api/settings/wallpapers", &cookie, bad.to_string()).await.0, 400, "{bad}");
    }

    let img = raw(&app, "GET", &format!("/api/settings/wallpapers/image/{name}"), &cookie, "", vec![]).await;
    assert_eq!(img.status(), 200);
    assert_eq!(img.headers()[header::CONTENT_TYPE], "image/jpeg");
    assert_eq!(img.headers()["x-content-type-options"], "nosniff");
    assert!(img.headers()[header::CACHE_CONTROL].to_str().unwrap().contains("immutable"));
    assert_eq!(raw(&app, "GET", "/api/settings/wallpapers/image/..%2F..%2Fsession.json", &cookie, "", vec![]).await.status(), 404, "đường dẫn thoát thư mục bị chặn");
    assert_eq!(raw(&app, "GET", &format!("/api/settings/wallpapers/image/{}.jpg", "d".repeat(32)), &cookie, "", vec![]).await.status(), 404);
    assert_eq!(raw(&app, "GET", &format!("/api/settings/wallpapers/image/{name}"), "", "", vec![]).await.status(), 401, "ảnh nền cũng cần đăng nhập");

    // Đổi hội thoại đó sang màu ⇒ ảnh không còn ai dùng ⇒ bị xoá khỏi đĩa.
    send(&app, "POST", "/api/settings/wallpapers", &cookie, json!({"chat":"group|42","wallpaper":{"kind":"color","color":"#000000"}}).to_string()).await;
    assert_eq!(raw(&app, "GET", &format!("/api/settings/wallpapers/image/{name}"), &cookie, "", vec![]).await.status(), 404);
    send(&app, "POST", "/api/settings/wallpapers", &cookie, json!({"chat":"user|7","wallpaper":null}).to_string()).await;
    assert!(send(&app, "GET", "/api/settings/wallpapers", &cookie, "").await.2["settings"]["chats"].get("user|7").is_none());
}

/// Kiểm thử toàn bộ API bộ sưu tập Telegram: chưa đăng nhập thì 401, liệt kê index.json, phục vụ ảnh an toàn (nosniff, cache, chặn traversal), gán vào hội thoại.
#[tokio::test]
async fn telegram_wallpaper_api_list_serve_and_sanitize() {
    let fake = FakeZalo::spawn(axum::Router::new()).await;
    let root = Fixture::new();
    let session: Session = serde_json::from_value(json!({"zpw_sek":"fake-cookie","zpw_enk":base64::Engine::encode(&base64::engine::general_purpose::STANDARD, [b'x'; 32]),"uid":"fake-own","client":"pc","device_id":"synthetic-device"})).unwrap();
    SessionStore::new(&root.0).save(&session).unwrap();
    let app = router_with_endpoints(root.config(&[("ZALO_PC_WS", "0")]).unwrap(), ZaloEndpoints::loopback(fake.addr));
    let cookie = login_ok(&app).await;

    // Chưa đăng nhập bị 401
    assert_eq!(send(&app, "GET", "/api/settings/wallpapers/tele", "", "").await.0, 401);

    // Khi thư mục rỗng -> 200, items rỗng
    let empty_res = send(&app, "GET", "/api/settings/wallpapers/tele", &cookie, "").await;
    assert_eq!(empty_res.0, 200);
    assert_eq!(empty_res.2["items"], json!([]));

    // Tạo thư mục wallpaper-tele và tệp ảnh + index.json
    let tele_dir = root.0.join("wallpaper-tele");
    std::fs::create_dir_all(&tele_dir).unwrap();
    std::fs::write(tele_dir.join("tg_42.jpg"), jpeg()).unwrap();
    std::fs::write(tele_dir.join("index.json"), serde_json::to_vec(&json!([
        {"id": "42", "name": "Núi tuyết", "slug": "nui-tuyet", "kind": "wallpaper", "file": "tg_42.jpg"}
    ])).unwrap()).unwrap();

    // Liệt kê trả về ảnh đã có
    let list_res = send(&app, "GET", "/api/settings/wallpapers/tele", &cookie, "").await;
    assert_eq!(list_res.0, 200);
    assert_eq!(list_res.2["items"][0]["file"], "tg_42.jpg");

    // Phục vụ ảnh
    let img = raw(&app, "GET", "/api/settings/wallpapers/tele/tg_42.jpg", &cookie, "", vec![]).await;
    assert_eq!(img.status(), 200);
    assert_eq!(img.headers()[header::CONTENT_TYPE], "image/jpeg");
    assert_eq!(img.headers()["x-content-type-options"], "nosniff");
    assert!(img.headers()[header::CACHE_CONTROL].to_str().unwrap().contains("max-age=86400"));

    // Chưa đăng nhập lấy ảnh bị 401
    assert_eq!(raw(&app, "GET", "/api/settings/wallpapers/tele/tg_42.jpg", "", "", vec![]).await.status(), 401);

    // Đường dẫn lạ bị 404
    assert_eq!(raw(&app, "GET", "/api/settings/wallpapers/tele/..%2F..%2Fsession.json", &cookie, "", vec![]).await.status(), 404);
    assert_eq!(raw(&app, "GET", "/api/settings/wallpapers/tele/tg_missing.jpg", &cookie, "", vec![]).await.status(), 404);

    // Áp hình nền Telegram vào hội thoại
    let set_tele = send(&app, "POST", "/api/settings/wallpapers", &cookie, json!({"chat":"group|42","wallpaper":{"kind":"tile","file":"tg_42.jpg"}}).to_string()).await;
    assert_eq!(set_tele.0, 200);
    assert_eq!(set_tele.2["settings"]["chats"]["group|42"]["file"], "tg_42.jpg");

    // Gửi both:true ở chế độ PC/Web phải bị từ chối rõ ràng và không tự ý ghi đè cục bộ.
    let reject_both = send(
        &app,
        "POST",
        "/api/settings/wallpapers",
        &cookie,
        json!({"chat":"group|42","wallpaper":{"kind":"color","color":"#123456"},"both":true}).to_string(),
    )
    .await;
    assert_eq!(reject_both.0, 400);
    assert_eq!(reject_both.2["error"], "doi_hinh_nen_hai_ben_chi_ho_tro_dien_thoai");
    assert_eq!(
        send(&app, "GET", "/api/settings/wallpapers", &cookie, "").await.2["settings"]["chats"]["group|42"]["file"],
        "tg_42.jpg"
    );
}

#[tokio::test]
async fn zalo_theme_wallpaper_rest_endpoints_validate_and_gate_auth() {
    let fake = FakeZalo::spawn(axum::Router::new()).await;
    let root = Fixture::new();
    let session: Session = serde_json::from_value(json!({"zpw_sek":"fake-cookie","zpw_enk":base64::Engine::encode(&base64::engine::general_purpose::STANDARD, [b'x'; 32]),"uid":"fake-own","client":"pc","device_id":"synthetic-device"})).unwrap();
    SessionStore::new(&root.0).save(&session).unwrap();
    let app = router_with_endpoints(root.config(&[("ZALO_PC_WS", "0")]).unwrap(), ZaloEndpoints::loopback(fake.addr));
    let cookie = login_ok(&app).await;

    // Chưa đăng nhập -> 401
    assert_eq!(send(&app, "GET", "/api/settings/wallpapers/zalo", "", "").await.0, 401);
    assert_eq!(
        send(&app, "GET", "/api/settings/wallpapers/zalo/image?url=https%3A%2F%2Fres-zalo.zadn.vn%2Fbg.jpg", "", "").await.0,
        401
    );

    // Ở chế độ PC/Web -> trả 200 supported=false
    let list_pc = send(&app, "GET", "/api/settings/wallpapers/zalo", &cookie, "").await;
    assert_eq!(list_pc.0, 200);
    assert_eq!(
        list_pc.2,
        json!({
            "ok": true,
            "supported": false,
            "items": [],
            "cached": false,
            "reason": "chi_ho_tro_dien_thoai"
        })
    );

    // Proxy ảnh: thiếu url -> 400; URL ngoài Zalo hoặc http:// -> 403
    assert_eq!(send(&app, "GET", "/api/settings/wallpapers/zalo/image", &cookie, "").await.0, 400);
    let bad_host = send(&app, "GET", "/api/settings/wallpapers/zalo/image?url=https%3A%2F%2Fevil.example%2Fbg.jpg", &cookie, "").await;
    assert_eq!(bad_host.0, 403);
    assert_eq!(bad_host.2["error"], "dia_chi_anh_chu_de_khong_duoc_phep");
    let bad_scheme = send(&app, "GET", "/api/settings/wallpapers/zalo/image?url=http%3A%2F%2Fres-zalo.zadn.vn%2Fbg.jpg", &cookie, "").await;
    assert_eq!(bad_scheme.0, 403);
    assert_eq!(bad_scheme.2["error"], "dia_chi_anh_chu_de_khong_duoc_phep");

    // Lưu / đọc lại kind == "zalo" từ đầu vào cũ `url` chuẩn hoá sang `background_url` + `thumb_url`
    let legacy_input = json!({
        "kind": "zalo",
        "id": "theme_99",
        "url": "https://res-zalo.zadn.vn/theme/bg.jpg",
        "title": "Hoa mai",
        "action_bar_color": 0x4000_0000_i64
    });
    let expected_legacy = json!({
        "kind": "zalo",
        "id": "theme_99",
        "title": "Hoa mai",
        "background_url": "https://res-zalo.zadn.vn/theme/bg.jpg",
        "thumb_url": "https://res-zalo.zadn.vn/theme/bg.jpg",
        "action_bar_color": 0x4000_0000_i64
    });
    let saved_legacy = send(
        &app,
        "POST",
        "/api/settings/wallpapers",
        &cookie,
        json!({"chat": "user|77", "wallpaper": legacy_input}).to_string(),
    )
    .await;
    assert_eq!(saved_legacy.0, 200);
    assert_eq!(saved_legacy.2["settings"]["chats"]["user|77"], expected_legacy);

    // Lưu / đọc lại kind == "zalo" theo lược đồ chuẩn `background_url` + `thumb_url`
    let canonical_entry = json!({
        "kind": "zalo",
        "id": "theme_100",
        "title": "Biển xanh",
        "background_url": "https://res.zalocdn.com/bg_100.jpg",
        "thumb_url": "https://res.zalocdn.com/thumb_100.jpg",
        "action_bar_color": -16_750_337_i64
    });
    let saved_canonical = send(
        &app,
        "POST",
        "/api/settings/wallpapers",
        &cookie,
        json!({"chat": "group|88", "wallpaper": canonical_entry}).to_string(),
    )
    .await;
    assert_eq!(saved_canonical.0, 200);
    assert_eq!(saved_canonical.2["settings"]["chats"]["group|88"], canonical_entry);

    let loaded = send(&app, "GET", "/api/settings/wallpapers", &cookie, "").await;
    assert_eq!(loaded.0, 200);
    assert_eq!(loaded.2["settings"]["chats"]["user|77"], expected_legacy);
    assert_eq!(loaded.2["settings"]["chats"]["group|88"], canonical_entry);

    // Từ chối 400 khi id="0" hoặc URL ngoài Zalo
    let bad_id = send(
        &app,
        "POST",
        "/api/settings/wallpapers",
        &cookie,
        json!({"chat": "user|77", "wallpaper": {"kind": "zalo", "id": "0", "url": "https://res-zalo.zadn.vn/a.jpg"}}).to_string(),
    )
    .await;
    assert_eq!(bad_id.0, 400);
    assert_eq!(bad_id.2["error"], "ma_chu_de_khong_hop_le");

    let bad_url = send(
        &app,
        "POST",
        "/api/settings/wallpapers",
        &cookie,
        json!({"chat": "user|77", "wallpaper": {"kind": "zalo", "id": "t1", "background_url": "https://evil.example/bg.jpg"}}).to_string(),
    )
    .await;
    assert_eq!(bad_url.0, 400);
    assert_eq!(bad_url.2["error"], "dia_chi_anh_chu_de_khong_duoc_phep");
}

#[tokio::test]
async fn zalo_wallpaper_catalog_auth_pc_fallback_mobile_cache_and_preset_send() {
    use super::mobile_test_harness::{
        FakeSocketReply, seed_mobile_account, session_with_fake_socket_and_http,
        spawn_fake_mobile_http, spawn_fake_mobile_socket,
    };

    // 1. PC/Web mode: 401 unauthenticated, 200 supported=false when authenticated
    let fake_pc = FakeZalo::spawn(axum::Router::new()).await;
    let root_pc = Fixture::new();
    let session_pc: Session = serde_json::from_value(json!({
        "zpw_sek": "fake-cookie",
        "zpw_enk": base64::Engine::encode(&base64::engine::general_purpose::STANDARD, [b'x'; 32]),
        "uid": "fake-own",
        "client": "pc",
        "device_id": "synthetic-device"
    }))
    .unwrap();
    SessionStore::new(&root_pc.0).save(&session_pc).unwrap();
    let app_pc = router_with_endpoints(
        root_pc.config(&[("ZALO_PC_WS", "0")]).unwrap(),
        ZaloEndpoints::loopback(fake_pc.addr),
    );
    assert_eq!(send(&app_pc, "GET", "/api/settings/wallpapers/zalo", "", "").await.0, 401);
    let cookie_pc = login_ok(&app_pc).await;
    let pc_res = send(&app_pc, "GET", "/api/settings/wallpapers/zalo", &cookie_pc, "").await;
    assert_eq!(pc_res.0, 200);
    assert_eq!(pc_res.2["supported"], false);
    assert_eq!(pc_res.2["items"], json!([]));
    assert_eq!(pc_res.2["cached"], false);
    assert_eq!(pc_res.2["reason"], "chi_ho_tro_dien_thoai");

    // 2. Mobile mode: catalog fetch, cache hit, refresh=1, direct preset send (0 HTTP uploads), invalid URL 400
    let catalog_payload = json!({
        "error_code": 0,
        "data": {
            "isLoadMore": 0,
            "expiredDuration": 1800,
            "listThemes": [{
                "id": "622",
                "title": "general",
                "data": {
                    "backgroundUrl": "https://res.zalocdn.com/bg_622.jpg",
                    "thumUrl": "https://res.zalocdn.com/thumb_622.jpg",
                    "actionBarColor": -16_750_337_i64
                }
            }]
        }
    });
    let replies = vec![
        FakeSocketReply::Json(catalog_payload.clone()),
        FakeSocketReply::Json(catalog_payload),
        FakeSocketReply::send_ack(),
    ];
    let (sock_port, fake_sock) = spawn_fake_mobile_socket(888_101, replies).await;
    let session_probe = session_with_fake_socket_and_http(888_101, sock_port, None, &[]);
    let (fake_http, http_calls) = spawn_fake_mobile_http(&session_probe.zcid, |path, _, _| {
        (
            axum::http::StatusCode::INTERNAL_SERVER_ERROR,
            json!({"error_code": 500, "unexpected": path}),
        )
    })
    .await;
    let base_http = format!("http://{}", fake_http.addr);
    let session = session_with_fake_socket_and_http(888_101, sock_port, Some(&base_http), &[]);
    let root = Fixture::new();
    seed_mobile_account(&root, session);
    let fake_mob = FakeZalo::spawn(axum::Router::new()).await;
    let app = router_with_endpoints(
        root.config(&[("ZALO_PC_WS", "0")]).unwrap(),
        ZaloEndpoints::loopback(fake_mob.addr),
    );
    let cookie = login_ok(&app).await;

    // 2a. First GET -> socket cmd=1565, sub_cmd=0, 12-byte [1, 30, 0]
    let first = send(&app, "GET", "/api/settings/wallpapers/zalo", &cookie, "").await;
    assert_eq!(first.0, 200, "{}", first.2);
    assert_eq!(first.2["ok"], true);
    assert_eq!(first.2["supported"], true);
    assert_eq!(first.2["cached"], false);
    assert_eq!(first.2["expired_secs"], 1800);
    assert_eq!(first.2["items"].as_array().unwrap().len(), 1);
    assert_eq!(first.2["items"][0]["id"], "622");
    assert_eq!(first.2["items"][0]["title"], "general");
    assert_eq!(first.2["items"][0]["background_url"], "https://res.zalocdn.com/bg_622.jpg");
    assert_eq!(first.2["items"][0]["thumb_url"], "https://res.zalocdn.com/thumb_622.jpg");
    assert_eq!(first.2["items"][0]["action_bar_color"], -16_750_337_i64);
    {
        let rec = fake_sock.recorded.lock().unwrap();
        assert_eq!(rec.len(), 1);
        assert_eq!((rec[0].cmd, rec[0].sub_cmd), (1565, 0));
        assert_eq!(rec[0].body.len(), 12);
        assert_eq!(i32::from_le_bytes(rec[0].body[0..4].try_into().unwrap()), 1);
        assert_eq!(i32::from_le_bytes(rec[0].body[4..8].try_into().unwrap()), 30);
        assert_eq!(i32::from_le_bytes(rec[0].body[8..12].try_into().unwrap()), 0);
    }

    // 2b. Second GET -> cached: true, socket call count unchanged
    let second = send(&app, "GET", "/api/settings/wallpapers/zalo", &cookie, "").await;
    assert_eq!(second.0, 200);
    assert_eq!(second.2["cached"], true);
    assert_eq!(second.2["items"][0]["id"], "622");
    assert_eq!(fake_sock.recorded.lock().unwrap().len(), 1);

    // 2c. GET ?refresh=1 -> cached: false, 2nd cmd=1565 frame sent
    let refreshed = send(&app, "GET", "/api/settings/wallpapers/zalo?refresh=1", &cookie, "").await;
    assert_eq!(refreshed.0, 200);
    assert_eq!(refreshed.2["cached"], false);
    {
        let rec = fake_sock.recorded.lock().unwrap();
        assert_eq!(rec.len(), 2);
        assert_eq!((rec[1].cmd, rec[1].sub_cmd), (1565, 0));
    }

    // 2d. POST /api/settings/wallpapers with both:true and kind:"zalo" -> direct cmd=207, sub_cmd=54, 0 HTTP uploads
    let save_res = send(
        &app,
        "POST",
        "/api/settings/wallpapers",
        &cookie,
        json!({
            "chat": "group|9001",
            "both": true,
            "wallpaper": {
                "kind": "zalo",
                "id": "622",
                "title": "general",
                "background_url": "https://res.zalocdn.com/bg_622.jpg",
                "thumb_url": "https://res.zalocdn.com/thumb_622.jpg",
                "action_bar_color": -16_750_337_i64
            }
        })
        .to_string(),
    )
    .await;
    assert_eq!(save_res.0, 200, "{}", save_res.2);
    assert_eq!(save_res.2["synced"], true);
    assert_eq!(save_res.2["background_url"], "https://res.zalocdn.com/bg_622.jpg");
    assert_eq!(save_res.2["settings"]["chats"]["group|9001"]["kind"], "zalo");
    assert_eq!(save_res.2["settings"]["chats"]["group|9001"]["id"], "622");

    let saved = send(&app, "GET", "/api/settings/wallpapers", &cookie, "").await;
    assert_eq!(saved.0, 200);
    assert_eq!(saved.2["settings"]["chats"]["group|9001"]["id"], "622");
    assert!(http_calls.lock().unwrap().is_empty(), "preset send must not call HTTP upload");

    {
        let rec = fake_sock.recorded.lock().unwrap();
        assert_eq!(rec.len(), 3);
        let f = &rec[2];
        assert_eq!((f.cmd, f.sub_cmd, f.destination, f.destination_type), (207, 54, 9001, 4));
        assert_eq!(&f.body[..2], &54_i16.to_le_bytes());
        let prop_count = f.body[2];
        let mut pos = 3_usize;
        for _ in 0..prop_count {
            assert_eq!(f.body[pos], 5);
            let ref_len = i32::from_le_bytes(f.body[pos + 5..pos + 9].try_into().unwrap()) as usize;
            pos += 9 + ref_len;
        }
        for _ in 0..6 {
            assert_eq!(&f.body[pos..pos + 2], &0_i16.to_le_bytes());
            pos += 2;
        }
        let param_len = i16::from_le_bytes(f.body[pos..pos + 2].try_into().unwrap()) as usize;
        pos += 2;
        let params: Value = serde_json::from_slice(&f.body[pos..pos + param_len]).unwrap();
        assert_eq!(params["id"], "622");
        assert_eq!(params["title"], "general");
        assert_eq!(params["data"]["backgroundUrl"], "https://res.zalocdn.com/bg_622.jpg");
        assert_eq!(params["data"]["actionBarColor"], -16_750_337_i64);
    }

    // 2e. Invalid kind:"zalo" URL -> 400
    let bad = send(
        &app,
        "POST",
        "/api/settings/wallpapers",
        &cookie,
        json!({
            "chat": "group|9001",
            "both": true,
            "wallpaper": {
                "kind": "zalo",
                "id": "622",
                "title": "bad",
                "background_url": "https://evil.com/a.jpg"
            }
        })
        .to_string(),
    )
    .await;
    assert_eq!(bad.0, 400);

    fake_sock.peer.abort();
}
