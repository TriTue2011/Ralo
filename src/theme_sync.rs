//! Đồng bộ CHIỀU NHẬN chủ đề trò chuyện của Zalo (điện thoại ⇒ app này).
//!
//! Dịch ngược APK Zalo Android (24/11/2026): khi một người đổi chủ đề «cho cả hai bên», app điện thoại GỬI MỘT TIN loại `chat.sync.theme`
//! (mã nội bộ 29) vào hội thoại, nội dung JSON `{id, title, data:{actionBarColor, backgroundUrl}}`. Tin đến qua kênh nhận hiện có nên app này
//! đọc được: tải `backgroundUrl` về (CHỈ từ máy chủ ảnh của Zalo) và đặt làm hình nền của đúng hội thoại đó.
//! Chiều GỬI không làm được bằng phiên Web/PC (điện thoại dùng kênh socket nhị phân riêng) — xem du-an/SO-VIEC-ZALO-TELE-DEM-23-11.md mục H.
use std::{fs, path::Path, time::Duration};
use serde_json::{json, Value};

const FILE: &str = "theme_sync.json";

/// Mặc định BẬT; tắt thì tin chủ đề chỉ hiện dòng thông báo, không đổi hình nền.
pub fn enabled(dir: &Path) -> bool {
    fs::read(dir.join(FILE)).ok().and_then(|b| serde_json::from_slice::<Value>(&b).ok()).and_then(|v| v["enabled"].as_bool()).unwrap_or(true)
}

pub fn set_enabled(dir: &Path, on: bool) -> Result<(), &'static str> {
    crate::storage::write_private_atomic(&dir.join(FILE), &serde_json::to_vec(&json!({"enabled": on})).unwrap()).map_err(|_| "khong_luu_duoc_cai_dat")
}

fn string(v: &Value) -> String { v.as_str().map(str::to_owned).unwrap_or_default() }

/// Giá trị có thể là đối tượng hoặc CHUỖI JSON (Zalo hay bọc nội dung bằng chuỗi): trả về đối tượng.
fn obj(v: &Value) -> Value {
    match v { Value::String(s) => serde_json::from_str(s).unwrap_or(Value::Null), other => other.clone() }
}

/// `{id, title, background_url, action_bar_color}` từ nội dung tin (kể cả gói reset mặc định `id == "0"` kèm `reset: true`); None nếu không có `backgroundUrl` và không phải reset. Chịu cả dạng lồng trong `params`.
pub fn parse(content: &Value) -> Option<Value> {
    let c = obj(content);
    if !c.is_object() { return None; }
    let params = obj(&c["params"]);
    for root in [&c, &params] {
        let data = obj(&root["data"]);
        let url = [string(&data["backgroundUrl"]), string(&root["backgroundUrl"])].into_iter().find(|s| !s.is_empty());
        if let Some(url) = url {
            return Some(json!({"id": string(&root["id"]), "title": string(&root["title"]), "background_url": url,
                "action_bar_color": data["actionBarColor"].as_i64().unwrap_or(0)}));
        }
    }
    // Reset về chủ đề mặc định (`StickyChatThemesView.java:97-99`, `ry3.java:5952-5957`): `id == "0"` và `backgroundUrl == ""`.
    for root in [&c, &params] {
        if string(&root["id"]) == "0" {
            let data = obj(&root["data"]);
            return Some(json!({
                "id": "0",
                "title": string(&root["title"]),
                "background_url": "",
                "action_bar_color": data["actionBarColor"].as_i64().unwrap_or(0),
                "reset": true
            }));
        }
    }
    None
}

/// Chỉ tải ảnh từ máy chủ ảnh của Zalo qua HTTPS (không cổng lạ, không tên đăng nhập trong URL): người gửi tin không được bắt máy chủ này tải địa chỉ tuỳ ý.
pub fn url_ok(url: &str) -> bool {
    let Ok(u) = reqwest::Url::parse(url) else { return false; };
    if u.scheme() != "https" || !u.username().is_empty() || u.password().is_some() || u.port().is_some() { return false; }
    let Some(host) = u.host_str() else { return false; };
    let host = host.to_ascii_lowercase();
    ["zadn.vn", "zdn.vn", "zalo.me", "zaloapp.com", "zalocdn.com"].iter().any(|d| host == *d || host.ends_with(&format!(".{d}")))
}

/// Lưu ảnh (JPEG/PNG/WebP thật ≤ 3 MB) và đặt làm hình nền của hội thoại `kind|thread`. Trả tên tệp ảnh.
pub fn apply_bytes(dir: &Path, kind: &str, thread: &str, data: &[u8]) -> Result<String, &'static str> {
    let key = format!("{kind}|{thread}");
    if !crate::wallpaper::key_ok(&key) { return Err("khoa_hoi_thoai_khong_hop_le"); }
    let name = crate::wallpaper::save_image(dir, data)?;
    // Chỉ đặt kind=image (ảnh riêng của tài khoản) nên không cần gốc dữ liệu cho bộ sưu tập dùng chung.
    crate::wallpaper::set(dir, dir, &key, Some(&json!({"kind": "image", "file": name, "dim": 0, "blur": 0})))?;
    Ok(name)
}

/// MỘT client dùng chung cho mọi lần tải ảnh chủ đề (tạo mới mỗi lần = thêm pool kết nối/luồng DNS/fd không được giải phóng sớm).
fn client() -> Result<&'static reqwest::Client, &'static str> {
    static CLIENT: std::sync::OnceLock<reqwest::Client> = std::sync::OnceLock::new();
    if let Some(client) = CLIENT.get() { return Ok(client); }
    let built = reqwest::Client::builder().connect_timeout(Duration::from_secs(10)).timeout(Duration::from_secs(15))
        .redirect(reqwest::redirect::Policy::custom(|attempt| if attempt.previous().len() > 2 || !url_ok(attempt.url().as_str()) { attempt.stop() } else { attempt.follow() }))
        .build().map_err(|_| "khong_tao_duoc_may_khach")?;
    Ok(CLIENT.get_or_init(|| built))
}

pub async fn fetch_image(url: &str) -> Result<Vec<u8>, &'static str> {
    let client = client()?;
    let mut response = client.get(url).send().await.map_err(|_| "khong_tai_duoc_anh_chu_de")?;
    if !response.status().is_success() { return Err("may_chu_anh_tu_choi"); }
    if response.content_length().is_some_and(|n| n as usize > crate::wallpaper::MAX_IMAGE) { return Err("anh_qua_lon_toi_da_3mb"); }
    let mut data = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|_| "khong_tai_duoc_anh_chu_de")? {
        data.extend_from_slice(&chunk);
        if data.len() > crate::wallpaper::MAX_IMAGE { return Err("anh_qua_lon_toi_da_3mb"); }
    }
    Ok(data)
}

/// Áp chủ đề của một tin `chat.sync.theme`. Ok(true) = đã đổi hoặc xoá hình nền; Ok(false) = đang tắt đồng bộ chủ đề.
pub async fn apply(dir: &Path, kind: &str, thread: &str, info: &Value) -> Result<bool, &'static str> {
    if !enabled(dir) { return Ok(false); }
    let is_reset = info["reset"].as_bool() == Some(true)
        || (info["id"].as_str() == Some("0") && info["background_url"].as_str().unwrap_or("").is_empty());
    if is_reset {
        let key = format!("{kind}|{thread}");
        if !crate::wallpaper::key_ok(&key) { return Err("khoa_hoi_thoai_khong_hop_le"); }
        let dir = dir.to_path_buf();
        tokio::task::spawn_blocking(move || crate::wallpaper::set(&dir, &dir, &key, None))
            .await
            .map_err(|_| "loi_luu_hinh_nen")??;
        return Ok(true);
    }
    let url = info["background_url"].as_str().unwrap_or("");
    if !url_ok(url) { return Err("dia_chi_anh_chu_de_khong_duoc_phep"); }
    let data = fetch_image(url).await?;
    let (dir, kind, thread) = (dir.to_path_buf(), kind.to_owned(), thread.to_owned());
    tokio::task::spawn_blocking(move || apply_bytes(&dir, &kind, &thread, &data)).await.map_err(|_| "loi_luu_hinh_nen")??;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::Fixture;

    /// Client HTTP tải ảnh chủ đề được dùng lại (cùng một thể hiện), không tạo mới mỗi lần gọi.
    #[tokio::test]
    async fn fetch_client_is_shared_between_calls() {
        let first = client().unwrap();
        let second = client().unwrap();
        assert!(std::ptr::eq(first, second));
    }

    fn png_1x1() -> Vec<u8> {
        base64_decode("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg==")
    }
    fn base64_decode(s: &str) -> Vec<u8> {
        use base64::Engine;
        base64::engine::general_purpose::STANDARD.decode(s).unwrap()
    }

    /// Cùng một mô hình {id,title,data:{actionBarColor,backgroundUrl}} đọc được ở mọi dạng bọc mà Zalo có thể dùng.
    #[test]
    fn parse_reads_the_theme_content_in_every_wrapping() {
        let flat = json!({"id": "t1", "title": "Hoa mai", "data": {"actionBarColor": -16776961, "backgroundUrl": "https://res-zalo.zadn.vn/a.jpg"}});
        let want = json!({"id": "t1", "title": "Hoa mai", "background_url": "https://res-zalo.zadn.vn/a.jpg", "action_bar_color": -16776961});
        assert_eq!(parse(&flat), Some(want.clone()));
        assert_eq!(parse(&Value::String(flat.to_string())), Some(want.clone()), "nội dung là CHUỖI JSON");
        assert_eq!(parse(&json!({"params": flat.to_string()})), Some(want.clone()), "lồng trong params (chuỗi)");
        assert_eq!(parse(&json!({"params": flat})), Some(want), "lồng trong params (đối tượng)");
        assert_eq!(parse(&json!({"id": "t2", "backgroundUrl": "https://x.zadn.vn/b.png"})).unwrap()["background_url"], "https://x.zadn.vn/b.png", "phẳng, không có data");
        for none in [json!({}), json!({"data": {}}), Value::Null, json!("không phải json"), json!({"data": {"backgroundUrl": ""}})] { assert_eq!(parse(&none), None, "{none}"); }
    }

    /// Người gửi tin không được bắt máy chủ này tải địa chỉ tuỳ ý (SSRF): chỉ HTTPS tới máy chủ ảnh của Zalo.
    #[test]
    fn url_ok_allows_only_https_zalo_image_hosts() {
        for ok in ["https://res-zalo.zadn.vn/a.jpg", "https://zinst-stc.zadn.vn/static/x/y.png", "https://bg.avatar.talk.zdn.vn/a", "https://zalo.me/x.jpg", "https://res.zalocdn.com/a.jpg", "https://zalocdn.com/b.png"] { assert!(url_ok(ok), "{ok}"); }
        for bad in ["http://res-zalo.zadn.vn/a.jpg", "https://evil.com/a.jpg", "https://zadn.vn.evil.com/a.jpg", "https://zalocdn.com.evil.com/a.jpg", "https://evilzadn.vn/a.jpg", "https://user:pw@res-zalo.zadn.vn/a.jpg",
            "https://res-zalo.zadn.vn:8443/a.jpg", "https://127.0.0.1/a.jpg", "https://localhost/a.jpg", "file:///etc/passwd", "ftp://res-zalo.zadn.vn/a", "", "không phải url"] { assert!(!url_ok(bad), "{bad}"); }
    }

    #[test]
    fn apply_bytes_sets_the_conversation_wallpaper_and_rejects_bad_input() {
        let root = Fixture::new();
        let name = apply_bytes(&root.0, "user", "fake-peer", &png_1x1()).unwrap();
        let settings = crate::wallpaper::load(&root.0);
        assert_eq!(settings["chats"]["user|fake-peer"], json!({"kind": "image", "file": name, "dim": 0, "blur": 0}));
        assert!(crate::wallpaper::image_path(&root.0, &name).unwrap().is_file());
        assert_eq!(apply_bytes(&root.0, "user", "fake-peer", b"khong phai anh"), Err("khong_phai_anh_jpeg_png_webp"));
        assert_eq!(apply_bytes(&root.0, "user", "a b", &png_1x1()), Err("khoa_hoi_thoai_khong_hop_le"));
        assert_eq!(apply_bytes(&root.0, "channel", "x", &png_1x1()), Err("khoa_hoi_thoai_khong_hop_le"));
    }

    #[tokio::test]
    async fn apply_respects_the_switch_and_refuses_foreign_hosts_before_any_network() {
        let root = Fixture::new();
        let info = json!({"background_url": "https://evil.example/a.jpg"});
        assert_eq!(apply(&root.0, "user", "fake-peer", &info).await, Err("dia_chi_anh_chu_de_khong_duoc_phep"), "địa chỉ lạ bị từ chối, không có kết nối mạng nào");
        set_enabled(&root.0, false).unwrap();
        assert!(!enabled(&root.0));
        assert_eq!(apply(&root.0, "user", "fake-peer", &info).await, Ok(false), "đã tắt thì không làm gì (kể cả không kiểm địa chỉ)");
        set_enabled(&root.0, true).unwrap();
        assert!(enabled(&root.0));
        assert!(crate::wallpaper::load(&root.0)["chats"].as_object().unwrap().is_empty(), "không có hình nền nào bị đặt");
    }

    #[test]
    fn parse_reads_reset_to_default_theme() {
        let flat = json!({"id": "0", "title": "Mặc định", "data": {"actionBarColor": -16750337_i64, "backgroundUrl": ""}});
        let want = json!({"id": "0", "title": "Mặc định", "background_url": "", "action_bar_color": -16750337_i64, "reset": true});
        assert_eq!(parse(&flat), Some(want.clone()));
        assert_eq!(parse(&Value::String(flat.to_string())), Some(want.clone()));
        assert_eq!(parse(&json!({"params": flat.to_string()})), Some(want.clone()));
        assert_eq!(parse(&json!({"params": flat})), Some(want));
        assert_eq!(parse(&json!({"data": {"backgroundUrl": ""}})), None);
        let with_url = json!({"id": "0", "title": "Custom", "data": {"actionBarColor": 0, "backgroundUrl": "https://res.zalocdn.com/a.jpg"}});
        let parsed_url = parse(&with_url).unwrap();
        assert_eq!(parsed_url["background_url"], "https://res.zalocdn.com/a.jpg");
        assert!(parsed_url.get("reset").is_none());
    }

    #[tokio::test]
    async fn apply_reset_clears_existing_chat_wallpaper() {
        let root = Fixture::new();
        let name = apply_bytes(&root.0, "user", "fake-peer", &png_1x1()).unwrap();
        assert!(crate::wallpaper::load(&root.0)["chats"].get("user|fake-peer").is_some());
        assert!(crate::wallpaper::image_path(&root.0, &name).unwrap().is_file());

        let reset_info = parse(&json!({"id": "0", "title": "", "data": {"actionBarColor": -16750337_i64, "backgroundUrl": ""}})).unwrap();
        assert_eq!(apply(&root.0, "user", "fake-peer", &reset_info).await, Ok(true));
        assert!(crate::wallpaper::load(&root.0)["chats"].get("user|fake-peer").is_none());
        assert!(!crate::wallpaper::image_path(&root.0, &name).unwrap().exists());
        assert_eq!(apply(&root.0, "user", "a b", &reset_info).await, Err("khoa_hoi_thoai_khong_hop_le"));
    }
}
