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
}
