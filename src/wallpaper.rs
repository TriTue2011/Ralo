//! Hình nền khung chat THEO TỪNG HỘI THOẠI (1-1 và nhóm) và hình nền MẶC ĐỊNH — màu trơn, chuyển màu, mẫu có sẵn, hoặc ảnh tự gán.
//!
//! Mô hình dữ liệu DÙNG CHUNG với Tele (`telegram-gateway-rs/src/wallpaper.rs` có cùng cấu trúc JSON và cùng danh sách mẫu) để hai app hiển thị
//! giống nhau và một mô-đun JS (`wallpaper.js`) dùng cho cả hai. Lưu theo TÀI KHOẢN: `<thư mục tài khoản>/wallpapers.json` + `wallpapers/<băm>.<đuôi>`.
//!
//! ```json
//! {"v":1,"default":null,"chats":{"user|123":{"kind":"color","color":"#e8f0fe"},
//!   "group|456":{"kind":"image","file":"<32 hex>.jpg","dim":25,"blur":0}}}
//! ```
use std::{fs, path::{Path, PathBuf}, time::{Duration, SystemTime}};
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};

/// Mã mẫu có sẵn (khớp bảng trong `static/zalo/wallpaper.js`). Thêm mẫu mới = thêm ở CẢ HAI nơi.
pub const PRESETS: [&str; 46] = [
    "sunrise", "ocean", "forest", "dusk", "peach", "mint", "night", "aurora",     // chuyển màu
    "dots", "grid", "waves", "diagonal", "stars", "bubbles", "paper", "carbon",    // hoạ tiết
    // Bộ sưu tập minh hoạ (wallpaper-art.js): núi, biển, rừng, trăng sao, cồn cát, mưa, bokeh, loang màu, hình học, hoa, lá, Tết…
    "s01", "s02", "s03", "s04", "s05", "s06", "s07", "s08", "s09", "s10", "s11", "s12", "s13", "s14", "s15",
    "s16", "s17", "s18", "s19", "s20", "s21", "s22", "s23", "s24", "s25", "s26", "s27", "s28", "s29", "s30",
];
pub const MAX_IMAGE: usize = 3 * 1024 * 1024;
pub const MAX_SIDE: u32 = 8000;
const MAX_CHATS: usize = 300;
const FILE: &str = "wallpapers.json";
const IMAGES: &str = "wallpapers";
/// GÓI ẢNH NGOÀI (ví dụ 20 ảnh lát `assets/background/bg_*.png` của APK Zalo, nhập bằng scripts/nhap_hinh_nen_apk.py): nằm ngoài kho mã, trong thư mục tài khoản.
const PACK: &str = "wallpaper-pack";
/// BỘ SƯU TẬP HÌNH NỀN TELEGRAM: đồng bộ từ TDLib qua tools/xuat_hinh_nen_tele.py vào `data/wallpaper-tele/` (hoặc `<dir>/wallpaper-tele`).
const TELE: &str = "wallpaper-tele";
pub const MAX_TELE_BYTES: u64 = 5 * 1024 * 1024;
/// Ảnh nền đã tải lên nhưng CHƯA/KHÔNG còn mục nào dùng («mồ côi»: người dùng tải rồi huỷ): chỉ giữ tối đa chừng này ảnh MỚI NHẤT…
const ORPHAN_KEEP: usize = 8;
/// …và chỉ trong chừng này thời gian (ảnh vừa tải lên chờ được gán không bị xóa nhầm).
const ORPHAN_MAX_AGE: Duration = Duration::from_secs(86400);

/// Bộ sưu tập DÙNG CHUNG (gói ảnh APK, hình nền Telegram) do công cụ ngoài ghi vào GỐC dữ liệu
/// (`ZALO_PC_DATA_DIR`), không theo từng tài khoản. Tìm `<thư mục tài khoản>/<tên>` trước (tài khoản
/// có bộ riêng), rồi `<gốc dữ liệu>/<tên>`, rồi `<gốc dữ liệu>/data/<tên>`. KHÔNG dò theo thư mục
/// làm việc của tiến trình: ảnh v0.2.19 đặt `WORKDIR /data` nên `data/wallpaper-tele` tương đối
/// thành `/data/data/…` và mọi ảnh Telegram 404, dù bản cũ (WORKDIR `/`) vẫn chạy.
fn shared_dir(account: &Path, root: &Path, name: &str) -> PathBuf {
    let own = account.join(name);
    [own.clone(), root.join(name), root.join("data").join(name)]
        .into_iter()
        .find(|d| d.is_dir())
        .unwrap_or(own)
}

/// Thư mục hình nền Telegram (xem `shared_dir`).
pub fn tele_dir(account: &Path, root: &Path) -> PathBuf { shared_dir(account, root, TELE) }

/// Tên tệp trong gói ảnh ngoài: chữ/số/_/-, đuôi png/jpg/jpeg/webp (không đường dẫn).
pub fn pack_name_ok(name: &str) -> bool {
    let Some((stem, ext)) = name.rsplit_once('.') else { return false };
    !stem.is_empty() && stem.len() <= 40 && stem.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-') && matches!(ext, "png" | "jpg" | "jpeg" | "webp")
}
pub fn pack_path(account: &Path, root: &Path, name: &str) -> Option<PathBuf> { pack_name_ok(name).then(|| shared_dir(account, root, PACK).join(name)) }
/// Danh sách ảnh trong gói (tệp thường ≤ 1 MB, sắp theo tên, tối đa 200).
pub fn pack_list(account: &Path, root: &Path) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(shared_dir(account, root, PACK)).into_iter().flatten().flatten()
        .filter_map(|e| { let n = e.file_name().to_string_lossy().into_owned(); (pack_name_ok(&n) && e.metadata().ok().is_some_and(|m| m.is_file() && m.len() <= 1_048_576)).then_some(n) }).collect();
    names.sort(); names.truncate(200); names
}

/// Tên tệp ảnh Telegram an toàn (khớp pack_name_ok: chữ/số/_/-, đuôi png/jpg/jpeg/webp, <= 40 ký tự).
pub fn tele_name_ok(name: &str) -> bool { pack_name_ok(name) }
pub fn tele_path(account: &Path, root: &Path, name: &str) -> Option<PathBuf> { tele_name_ok(name).then(|| tele_dir(account, root).join(name)) }

/// Danh sách hình nền Telegram đọc từ `index.json`. Chỉ giữ lại các mục có tệp tồn tại trên đĩa và hợp lệ (≤ 5 MB).
/// Nếu chưa có index.json hoặc tệp hỏng, quét danh sách tệp `tg_*` trên đĩa làm danh sách dự phòng.
pub fn tele_list(account: &Path, root: &Path) -> Vec<Value> {
    let tdir = tele_dir(account, root);
    let index_file = tdir.join("index.json");
    if let Ok(bytes) = fs::read(&index_file) {
        if let Ok(val) = serde_json::from_slice::<Value>(&bytes) {
            let items: Option<&Vec<Value>> = val.as_array().or_else(|| val.get("items").and_then(Value::as_array));
            if let Some(list) = items {
                let mut out = Vec::new();
                for item in list {
                    if let Some(file) = item.get("file").and_then(Value::as_str) {
                        if tele_name_ok(file) {
                            let path = tdir.join(file);
                            if path.metadata().ok().is_some_and(|m| m.is_file() && m.len() <= MAX_TELE_BYTES) {
                                out.push(item.clone());
                            }
                        }
                    }
                    if out.len() >= 200 { break; }
                }
                return out;
            }
        }
    }
    let mut files: Vec<String> = fs::read_dir(&tdir).into_iter().flatten().flatten()
        .filter_map(|e| {
            let n = e.file_name().to_string_lossy().into_owned();
            (tele_name_ok(&n) && n.starts_with("tg_") && e.metadata().ok().is_some_and(|m| m.is_file() && m.len() <= MAX_TELE_BYTES)).then_some(n)
        }).collect();
    files.sort();
    files.truncate(200);
    files.into_iter().map(|f| {
        let stem = f.rsplit_once('.').map(|(s, _)| s).unwrap_or(&f);
        let id = stem.strip_prefix("tg_").unwrap_or(stem);
        json!({"id": id, "name": id, "slug": id, "kind": "wallpaper", "file": f})
    }).collect()
}

fn hex_color(v: &Value) -> Option<String> {
    let s = v.as_str()?;
    let t = s.strip_prefix('#')?;
    (t.len() == 6 && t.bytes().all(|b| b.is_ascii_hexdigit())).then(|| format!("#{}", t.to_ascii_lowercase()))
}

fn in_range(v: &Value, lo: u64, hi: u64) -> Option<u64> { v.as_u64().filter(|n| (lo..=hi).contains(n)) }

/// Tên tệp ảnh hợp lệ: 32 chữ số hex + đuôi jpg|png|webp (băm nội dung ⇒ không thể là đường dẫn).
pub fn image_name_ok(name: &str) -> bool {
    let Some((stem, ext)) = name.split_once('.') else { return false };
    stem.len() == 32 && stem.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) && matches!(ext, "jpg" | "png" | "webp")
}

/// Khoá hội thoại: `default` hoặc `user|<mã>` / `group|<mã>` (mã chỉ gồm chữ, số, `_`, `-`, tối đa 64).
pub fn key_ok(key: &str) -> bool {
    if key == "default" { return true; }
    let Some((kind, id)) = key.split_once('|') else { return false };
    matches!(kind, "user" | "group") && !id.is_empty() && id.len() <= 64 && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

/// Kiểm và CHUẨN HOÁ một hình nền; trường lạ bị loại, giá trị sai bị từ chối.
/// Biểu tượng của nền emoji: 1–8 ký tự KHÔNG phải ASCII (emoji, kể cả chuỗi ghép ZWJ). Khớp `emojiOk` ở static/zalo/wallpaper.js.
pub fn emoji_ok(s: &str) -> bool { let n = s.chars().count(); s.len() <= 32 && (1..=8).contains(&n) && s.chars().all(|c| !c.is_ascii()) }

/// Mã chủ đề Zalo hợp lệ: khác `"0"`, 1–64 ký tự chữ/số/`_`/`-`.
pub fn zalo_theme_id_ok(id: &str) -> bool {
    !id.is_empty() && id != "0" && id.len() <= 64 && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

fn zalo_url_ok(u: &str) -> bool {
    !u.is_empty()
        && u.len() <= 1024
        && !u.bytes().any(|b| b.is_ascii_control() || b == b'"' || b == b'\'' || b == b' ')
        && crate::theme_sync::url_ok(u)
}

pub fn entry_checked(v: &Value) -> Result<Value, &'static str> {
    let kind = v["kind"].as_str().ok_or("hinh_nen_thieu_kind")?;
    match kind {
        "color" => Ok(json!({"kind":"color","color":hex_color(&v["color"]).ok_or("mau_khong_hop_le")?})),
        "gradient" => Ok(json!({"kind":"gradient","from":hex_color(&v["from"]).ok_or("mau_khong_hop_le")?,
            "to":hex_color(&v["to"]).ok_or("mau_khong_hop_le")?,"angle":if v["angle"].is_null(){160}else{in_range(&v["angle"],0,360).ok_or("goc_khong_hop_le")?}})),
        "tile" => {      // ảnh lát từ gói ngoài (APK Zalo) hoặc ảnh bộ sưu tập Telegram: chỉ nhận tên tệp hợp lệ
            let file = v["file"].as_str().filter(|f| pack_name_ok(f)).ok_or("tep_goi_hinh_nen_khong_hop_le")?;
            Ok(json!({"kind":"tile","file":file}))
        }
        "tele" => {      // ảnh từ bộ sưu tập Telegram
            let file = v["file"].as_str().filter(|f| tele_name_ok(f)).ok_or("tep_anh_tele_khong_hop_le")?;
            Ok(json!({"kind":"tele","file":file}))
        }
        "emoji" => Ok(json!({"kind":"emoji","emoji":v["emoji"].as_str().filter(|s| emoji_ok(s)).ok_or("bieu_tuong_khong_hop_le")?,
            "color":hex_color(&v["color"]).ok_or("mau_khong_hop_le")?})),
        "preset" => {
            let id = v["id"].as_str().filter(|id| PRESETS.contains(id)).ok_or("mau_co_san_khong_hop_le")?;
            Ok(json!({"kind":"preset","id":id}))
        }
        "image" => {
            let file = v["file"].as_str().filter(|f| image_name_ok(f)).ok_or("tep_anh_khong_hop_le")?;
            Ok(json!({"kind":"image","file":file,
                "dim":if v["dim"].is_null(){0}else{in_range(&v["dim"],0,80).ok_or("do_toi_khong_hop_le")?},
                "blur":if v["blur"].is_null(){0}else{in_range(&v["blur"],0,20).ok_or("do_mo_khong_hop_le")?}}))
        }
        "zalo" => {
            let id = v["id"]
                .as_str()
                .map(str::trim)
                .filter(|s| zalo_theme_id_ok(s))
                .ok_or("ma_chu_de_khong_hop_le")?;
            let bg_url = v
                .get("background_url")
                .or_else(|| v.get("url"))
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|u| zalo_url_ok(u))
                .ok_or("dia_chi_anh_chu_de_khong_duoc_phep")?;
            let thumb_url = match v
                .get("thumb_url")
                .or_else(|| v.get("thumb"))
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                Some(u) if zalo_url_ok(u) => u,
                Some(_) => return Err("dia_chi_anh_chu_de_khong_duoc_phep"),
                None => bg_url,
            };
            let title: String = v
                .get("title")
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim()
                .chars()
                .take(128)
                .collect();
            let action_bar_color = if v.get("action_bar_color").is_none_or(Value::is_null) {
                0x4000_0000_u32 as i32
            } else {
                v["action_bar_color"]
                    .as_i64()
                    .and_then(|x| i32::try_from(x).ok())
                    .ok_or("mau_thanh_tieu_de_khong_hop_le")?
            };
            Ok(json!({
                "kind": "zalo",
                "id": id,
                "title": title,
                "background_url": bg_url,
                "thumb_url": thumb_url,
                "action_bar_color": action_bar_color
            }))
        }
        _ => Err("hinh_nen_kind_la"),
    }
}

fn empty() -> Value { json!({"v":1,"default":null,"chats":{}}) }

/// Đọc cài đặt; tệp thiếu/hỏng/có mục sai ⇒ bỏ MỤC SAI (không làm hỏng cả bộ).
pub fn load(dir: &Path) -> Value {
    let raw: Value = fs::read(dir.join(FILE)).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_else(empty);
    let mut out = empty();
    if let Some(d) = raw.get("default").filter(|d| !d.is_null()).and_then(|d| entry_checked(d).ok()) { out["default"] = d; }
    if let Some(chats) = raw.get("chats").and_then(Value::as_object) {
        let mut ok = Map::new();
        for (k, e) in chats { if key_ok(k) && k != "default" { if let Ok(e) = entry_checked(e) { ok.insert(k.clone(), e); } } if ok.len() >= MAX_CHATS { break; } }
        out["chats"] = Value::Object(ok);
    }
    out
}

fn referenced(settings: &Value) -> Vec<String> {
    let mut files = Vec::new();
    let mut note = |e: &Value| if e["kind"] == "image" { if let Some(f) = e["file"].as_str() { files.push(f.to_owned()); } };
    note(&settings["default"]);
    for e in settings["chats"].as_object().into_iter().flatten().map(|(_, e)| e) { note(e); }
    files
}

/// Đặt (`Some`) hoặc xoá (`None`) hình nền của một khoá. Ảnh không còn mục nào dùng thì bị xoá khỏi đĩa. Trả cài đặt mới.
/// `root` là gốc dữ liệu để kiểm ảnh trong bộ sưu tập dùng chung (gói/Telegram, xem `shared_dir`).
pub fn set(dir: &Path, root: &Path, key: &str, entry: Option<&Value>) -> Result<Value, &'static str> {
    if !key_ok(key) { return Err("khoa_hoi_thoai_khong_hop_le"); }
    let mut settings = load(dir);
    let before = referenced(&settings);
    match entry {
        Some(e) => {
            let e = entry_checked(e)?;
            if e["kind"] == "image" && !image_path(dir, e["file"].as_str().unwrap()).is_some_and(|p| p.is_file()) { return Err("anh_nen_chua_duoc_tai_len"); }
            if e["kind"] == "tile" && !pack_path(dir, root, e["file"].as_str().unwrap()).is_some_and(|p| p.is_file())
                && !tele_path(dir, root, e["file"].as_str().unwrap()).is_some_and(|p| p.is_file()) { return Err("anh_goi_chua_duoc_nhap"); }
            if e["kind"] == "tele" && !tele_path(dir, root, e["file"].as_str().unwrap()).is_some_and(|p| p.is_file()) { return Err("anh_tele_chua_duoc_xuat"); }
            // kind == "zalo": không cần tệp trên đĩa (URL đã được kiểm tra ở entry_checked).
            if key == "default" { settings["default"] = e; }
            else {
                if settings["chats"].as_object().is_some_and(|c| c.len() >= MAX_CHATS && !c.contains_key(key)) { return Err("qua_nhieu_hoi_thoai_co_hinh_nen"); }
                settings["chats"][key] = e;
            }
        }
        None => if key == "default" { settings["default"] = Value::Null; } else if let Some(c) = settings["chats"].as_object_mut() { c.remove(key); },
    }
    crate::storage::write_private_atomic(&dir.join(FILE), &serde_json::to_vec(&settings).unwrap()).map_err(|_| "khong_luu_duoc_hinh_nen")?;
    let after = referenced(&settings);
    for gone in before.iter().filter(|f| !after.contains(f)) { if let Some(p) = image_path(dir, gone) { let _ = fs::remove_file(p); } }
    Ok(settings)
}

/// Lưu ảnh tải lên (JPEG/PNG/WebP thật, ≤ 3 MB, mỗi cạnh ≤ 8000 px); đặt tên theo băm nội dung nên tải lại cùng ảnh không tạo bản trùng.
pub fn save_image(dir: &Path, data: &[u8]) -> Result<String, &'static str> {
    if data.is_empty() { return Err("anh_rong"); }
    if data.len() > MAX_IMAGE { return Err("anh_qua_lon_toi_da_3mb"); }
    let ext = match crate::zalo::image_size::format(data) { Some("jpg") => "jpg", Some("png") => "png", Some("webp") => "webp", _ => return Err("khong_phai_anh_jpeg_png_webp") };
    let (w, h) = crate::zalo::image_size::image_size(data);
    if w == 0 || h == 0 { return Err("khong_doc_duoc_kich_thuoc_anh"); }
    if w > MAX_SIDE || h > MAX_SIDE { return Err("anh_qua_lon_canh_toi_da_8000px"); }
    let name = format!("{}.{ext}", &format!("{:x}", Sha256::digest(data))[..32]);
    let folder = dir.join(IMAGES);
    { use std::os::unix::fs::DirBuilderExt; fs::DirBuilder::new().recursive(true).mode(0o700).create(&folder).map_err(|_| "khong_tao_duoc_thu_muc_hinh_nen")?; }
    crate::storage::write_private_atomic(&folder.join(&name), data).map_err(|_| "khong_luu_duoc_anh")?;
    prune_orphans(dir);
    Ok(name)
}

/// Dọn ảnh nền không còn mục nào tham chiếu (xem `ORPHAN_KEEP`/`ORPHAN_MAX_AGE`) và tệp tạm sót trong thư mục ảnh. Gọi sau mỗi lần tải lên.
fn prune_orphans(dir: &Path) -> usize { prune_orphans_at(dir, SystemTime::now()) }

fn prune_orphans_at(dir: &Path, now: SystemTime) -> usize {
    let folder = dir.join(IMAGES);
    let used = referenced(&load(dir));
    let mut orphans: Vec<(PathBuf, SystemTime)> = fs::read_dir(&folder).into_iter().flatten().flatten()
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            if !image_name_ok(&name) || used.contains(&name) { return None; }
            let meta = e.metadata().ok()?;
            meta.is_file().then(|| (e.path(), meta.modified().unwrap_or(now)))
        }).collect();
    orphans.sort_by(|a, b| b.1.cmp(&a.1));
    let mut removed = 0usize;
    for (index, (path, modified)) in orphans.into_iter().enumerate() {
        let too_old = now.duration_since(modified).unwrap_or_default() > ORPHAN_MAX_AGE;
        if (index >= ORPHAN_KEEP || too_old) && fs::remove_file(&path).is_ok() { removed += 1; }
    }
    let _ = crate::storage::remove_stale_tmp(&folder, crate::storage::STALE_TMP);
    removed
}

pub fn image_path(dir: &Path, name: &str) -> Option<PathBuf> { image_name_ok(name).then(|| dir.join(IMAGES).join(name)) }

pub fn mime(name: &str) -> &'static str { match name.rsplit('.').next() { Some("png") => "image/png", Some("webp") => "image/webp", _ => "image/jpeg" } }

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::Fixture;

    fn jpeg(w: u16, h: u16) -> Vec<u8> {       // JPEG tối thiểu có SOF0 để đọc kích thước
        let mut b = vec![0xFF, 0xD8, 0xFF, 0xC0, 0, 17, 8, (h >> 8) as u8, h as u8, (w >> 8) as u8, w as u8, 3, 1, 0x22, 0, 2, 0x11, 1, 3, 0x11, 1];
        b.extend_from_slice(&[0xFF, 0xD9]); b
    }

    /// Nền emoji: cùng bảng ca với trình duyệt (tests/contract/wallpaper-emoji-cases.json) — Rust và JS phải chấp nhận/từ chối GIỐNG HỆT nhau.
    #[test]
    fn emoji_wallpaper_validation_matches_browser_table() {
        let cases: Value = serde_json::from_str(include_str!("../tests/contract/wallpaper-emoji-cases.json")).unwrap();
        for ok in cases["valid"].as_array().unwrap() {
            let e = ok.as_str().unwrap();
            assert!(emoji_ok(e), "{e:?} phải hợp lệ");
            assert_eq!(entry_checked(&json!({"kind":"emoji","emoji":e,"color":"#E8F0FE"})).unwrap(), json!({"kind":"emoji","emoji":e,"color":"#e8f0fe"}), "màu về chữ thường");
        }
        for bad in cases["invalid"].as_array().unwrap() {
            let e = bad.as_str().unwrap();
            assert!(!emoji_ok(e), "{e:?} phải bị từ chối");
            assert_eq!(entry_checked(&json!({"kind":"emoji","emoji":e,"color":"#e8f0fe"})), Err("bieu_tuong_khong_hop_le"));
        }
        assert_eq!(entry_checked(&json!({"kind":"emoji","emoji":"🐥","color":"red"})), Err("mau_khong_hop_le"));
        assert_eq!(entry_checked(&json!({"kind":"emoji","color":"#e8f0fe"})), Err("bieu_tuong_khong_hop_le"));
    }

    #[test]
    fn entries_are_normalized_and_bad_values_rejected() {
        assert_eq!(entry_checked(&json!({"kind":"color","color":"#AABBCC","x":1})).unwrap(), json!({"kind":"color","color":"#aabbcc"}));
        assert_eq!(entry_checked(&json!({"kind":"gradient","from":"#000000","to":"#ffffff"})).unwrap()["angle"], 160, "góc mặc định 160°");
        assert_eq!(entry_checked(&json!({"kind":"preset","id":"waves"})).unwrap(), json!({"kind":"preset","id":"waves"}));
        let name = format!("{}.png", "a".repeat(32));
        assert_eq!(entry_checked(&json!({"kind":"image","file":name,"dim":30})).unwrap(), json!({"kind":"image","file":name,"dim":30,"blur":0}));
        for bad in [json!({"kind":"color","color":"red"}), json!({"kind":"color","color":"#12345"}), json!({"kind":"gradient","from":"#000000","to":"#fff"}),
            json!({"kind":"gradient","from":"#000000","to":"#ffffff","angle":361}), json!({"kind":"preset","id":"khong-co"}), json!({"kind":"image","file":"../etc/passwd"}),
            json!({"kind":"image","file":"x.jpg"}), json!({"kind":"image","file":format!("{}.gif","a".repeat(32))}), json!({"kind":"image","file":name,"dim":81}),
            json!({"kind":"image","file":name,"blur":21}), json!({"kind":"video"}), json!({}), json!("color")] {
            assert!(entry_checked(&bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn keys_are_validated() {
        for ok in ["default", "user|123", "group|g-1_A"] { assert!(key_ok(ok), "{ok}"); }
        for bad in ["", "user|", "channel|1", "user|a b", "user|../x", "user|1|2", &format!("user|{}", "9".repeat(65)), "Default"] { assert!(!key_ok(bad), "{bad}"); }
    }

    #[test]
    fn set_clear_persist_and_unreferenced_images_are_removed() {
        let root = Fixture::new();
        let dir = root.0.as_path();
        let name = save_image(dir, &jpeg(640, 480)).unwrap();
        assert!(image_name_ok(&name) && name.ends_with(".jpg"));
        assert_eq!(save_image(dir, &jpeg(640, 480)).unwrap(), name, "cùng nội dung ⇒ cùng tên (không tạo bản trùng)");
        assert_eq!(set(dir, dir, "user|1", Some(&json!({"kind":"image","file":name,"dim":20}))).unwrap()["chats"]["user|1"]["dim"], 20);
        set(dir, dir, "group|2", Some(&json!({"kind":"image","file":name}))).unwrap();
        assert_eq!(load(dir)["chats"].as_object().unwrap().len(), 2, "lưu bền");
        set(dir, dir, "user|1", None).unwrap();
        assert!(image_path(dir, &name).unwrap().is_file(), "còn mục khác dùng ảnh ⇒ giữ");
        set(dir, dir, "group|2", Some(&json!({"kind":"color","color":"#112233"}))).unwrap();
        assert!(!image_path(dir, &name).unwrap().exists(), "không còn mục nào dùng ⇒ xoá ảnh khỏi đĩa");
        set(dir, dir, "default", Some(&json!({"kind":"preset","id":"night"}))).unwrap();
        assert_eq!(load(dir)["default"]["id"], "night");
        set(dir, dir, "default", None).unwrap();
        assert!(load(dir)["default"].is_null());
    }

    #[test]
    fn image_must_be_uploaded_first_and_is_validated() {
        let root = Fixture::new();
        let dir = root.0.as_path();
        let ghost = format!("{}.jpg", "b".repeat(32));
        assert_eq!(set(dir, dir, "user|1", Some(&json!({"kind":"image","file":ghost}))), Err("anh_nen_chua_duoc_tai_len"));
        assert_eq!(save_image(dir, b""), Err("anh_rong"));
        assert_eq!(save_image(dir, b"GIF89a-not-allowed"), Err("khong_phai_anh_jpeg_png_webp"));
        assert_eq!(save_image(dir, &vec![0xFF; MAX_IMAGE + 1]), Err("anh_qua_lon_toi_da_3mb"));
        assert_eq!(save_image(dir, &jpeg(9000, 100)), Err("anh_qua_lon_canh_toi_da_8000px"));
        assert!(set(dir, dir, "../x", Some(&json!({"kind":"color","color":"#000000"}))).is_err());
        assert!(image_path(dir, "../../etc/passwd").is_none());
    }

    #[test]
    fn corrupt_file_drops_bad_entries_but_keeps_good_ones() {
        let root = Fixture::new();
        let dir = root.0.as_path();
        fs::write(dir.join(FILE), br##"{"v":1,"default":{"kind":"nope"},"chats":{"user|1":{"kind":"color","color":"#010203"},"user|bad key":{"kind":"color","color":"#010203"},"group|2":{"kind":"color","color":"zzz"}}}"##).unwrap();
        let s = load(dir);
        assert!(s["default"].is_null());
        assert_eq!(s["chats"].as_object().unwrap().keys().collect::<Vec<_>>(), vec!["user|1"]);
        fs::write(dir.join(FILE), b"not json").unwrap();
        assert_eq!(load(dir), empty());
    }

    /// Gói ảnh ngoài: tên tệp an toàn, liệt kê đúng, «tile» chỉ đặt được khi tệp có trong gói; ảnh lạ/quá lớn không vào danh sách.
    #[test]
    fn external_pack_lists_safe_files_and_tile_requires_the_file() {
        let root = Fixture::new();
        for ok in ["bg_01.png", "bg-02.JPG".to_lowercase().as_str(), "a.webp", "x_y-z.jpeg"] { assert!(pack_name_ok(ok), "{ok}"); }
        for bad in ["", ".png", "a", "a.gif", "../a.png", "a/b.png", "a b.png", "a.png.exe", "á.png", &format!("{}.png", "x".repeat(41))] { assert!(!pack_name_ok(bad), "{bad}"); }
        assert!(pack_list(&root.0, &root.0).is_empty(), "chưa nhập ⇒ rỗng");
        let tile = json!({"kind": "tile", "file": "bg_01.png"});
        assert_eq!(set(&root.0, &root.0, "user|fake-peer", Some(&tile)), Err("anh_goi_chua_duoc_nhap"), "chưa có tệp trong gói thì không đặt được");
        let folder = root.0.join(PACK); fs::create_dir_all(&folder).unwrap();
        fs::write(folder.join("bg_01.png"), [1u8; 100]).unwrap(); fs::write(folder.join("bg_02.png"), [1u8; 100]).unwrap();
        fs::write(folder.join("ghi_chu.txt"), b"x").unwrap(); fs::write(folder.join("big.png"), vec![0u8; 1_048_577]).unwrap();
        assert_eq!(pack_list(&root.0, &root.0), vec!["bg_01.png".to_owned(), "bg_02.png".to_owned()], "chỉ ảnh hợp lệ ≤ 1 MB, sắp theo tên");
        let settings = set(&root.0, &root.0, "user|fake-peer", Some(&tile)).unwrap();
        assert_eq!(settings["chats"]["user|fake-peer"], tile);
        assert_eq!(entry_checked(&json!({"kind": "tile", "file": "../bg_01.png"})), Err("tep_goi_hinh_nen_khong_hop_le"));
        assert_eq!(entry_checked(&json!({"kind": "tile"})), Err("tep_goi_hinh_nen_khong_hop_le"));
        assert!(pack_path(&root.0, &root.0, "../etc.png").is_none());
    }

    /// Ảnh mồ côi (đã tải lên nhưng không mục nào dùng): chỉ giữ ORPHAN_KEEP ảnh mới nhất và ≤ 1 ngày; ảnh ĐANG DÙNG và tệp lạ không bị đụng.
    #[test]
    fn orphan_images_are_capped_aged_out_and_referenced_ones_survive() {
        let root = Fixture::new();
        let dir = root.0.as_path();
        let folder = dir.join(IMAGES);
        fs::create_dir_all(&folder).unwrap();
        let now = SystemTime::now();
        for i in 0..12u64 {
            let path = folder.join(format!("{i:032x}.jpg"));
            fs::write(&path, b"x").unwrap();
            fs::File::options().write(true).open(&path).unwrap().set_modified(now - Duration::from_secs(100 - i)).unwrap();
        }
        fs::write(folder.join("ghi-chu.txt"), b"x").unwrap();
        let used = format!("{:032x}.jpg", 0u64);        // tệp CŨ NHẤT nhưng đang được dùng
        set(dir, dir, "user|1", Some(&json!({"kind":"image","file":used}))).unwrap();
        assert_eq!(prune_orphans_at(dir, now), 3, "11 ảnh mồ côi, giữ 8 mới nhất ⇒ xóa 3");
        let left: Vec<String> = fs::read_dir(&folder).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
        assert_eq!(left.iter().filter(|n| image_name_ok(n)).count(), 1 + ORPHAN_KEEP);
        assert!(left.contains(&used) && left.iter().any(|n| n == "ghi-chu.txt"));
        assert!(left.contains(&format!("{:032x}.jpg", 11u64)), "ảnh mồ côi mới nhất còn lại");
        assert!(!left.contains(&format!("{:032x}.jpg", 1u64)), "ảnh mồ côi cũ nhất bị xóa");
        assert_eq!(prune_orphans_at(dir, now + Duration::from_secs(2 * 86400)), ORPHAN_KEEP, "quá 1 ngày ⇒ mồ côi đi hết");
        assert!(folder.join(&used).is_file(), "ảnh đang dùng luôn còn");
    }

    #[test]
    fn mime_follows_extension() { assert_eq!((mime("a.png"), mime("a.webp"), mime("a.jpg")), ("image/png", "image/webp", "image/jpeg")); }

    /// Bộ sưu tập hình nền Telegram: đọc index.json, kiểm tra tệp an toàn, loại tệp > 5 MB, gán hình nền thành công.
    #[test]
    fn tele_wallpapers_list_read_index_and_validate_files() {
        let root = Fixture::new();
        assert!(tele_list(&root.0, &root.0).is_empty(), "chưa có thư mục ⇒ rỗng");
        let folder = root.0.join(TELE); fs::create_dir_all(&folder).unwrap();
        fs::write(folder.join("tg_1.jpg"), [1u8; 100]).unwrap();
        fs::write(folder.join("tg_2.png"), [1u8; 100]).unwrap();
        fs::write(folder.join("tg_huge.jpg"), vec![0u8; (MAX_TELE_BYTES + 1) as usize]).unwrap();
        fs::write(folder.join("index.json"), serde_json::to_vec(&json!([
            {"id": "1", "name": "Núi", "slug": "nui", "kind": "wallpaper", "file": "tg_1.jpg"},
            {"id": "2", "name": "Biển", "slug": "bien", "kind": "pattern", "file": "tg_2.png"},
            {"id": "3", "name": "Quá lớn", "slug": "qua-lon", "kind": "wallpaper", "file": "tg_huge.jpg"},
            {"id": "4", "name": "Không có tệp", "slug": "khong-co", "kind": "wallpaper", "file": "tg_missing.jpg"},
            {"id": "5", "name": "Đường dẫn lạ", "slug": "la", "kind": "wallpaper", "file": "../bad.jpg"}
        ])).unwrap()).unwrap();

        let list = tele_list(&root.0, &root.0);
        assert_eq!(list.len(), 2, "chỉ giữ lại 2 tệp hợp lệ và tồn tại trên đĩa");
        assert_eq!(list[0]["file"], "tg_1.jpg");
        assert_eq!(list[1]["file"], "tg_2.png");

        assert!(tele_path(&root.0, &root.0, "tg_1.jpg").is_some());
        assert!(tele_path(&root.0, &root.0, "../etc.jpg").is_none());

        // Đặt hình nền kind tele hoặc kind tile cho ảnh tg_1.jpg thành công
        let s1 = set(&root.0, &root.0, "user|peer-1", Some(&json!({"kind": "tele", "file": "tg_1.jpg"}))).unwrap();
        assert_eq!(s1["chats"]["user|peer-1"]["file"], "tg_1.jpg");
        let s2 = set(&root.0, &root.0, "group|g-1", Some(&json!({"kind": "tile", "file": "tg_1.jpg"}))).unwrap();
        assert_eq!(s2["chats"]["group|g-1"]["file"], "tg_1.jpg");

        // Tệp tele chưa xuất thì từ chối
        assert_eq!(set(&root.0, &root.0, "user|peer-1", Some(&json!({"kind": "tele", "file": "tg_none.jpg"}))), Err("anh_tele_chua_duoc_xuat"));
    }

    /// Lỗi thật v0.2.19 (ha200): bộ sưu tập Telegram/gói ảnh nằm ở GỐC dữ liệu (`/data/wallpaper-tele`),
    /// còn kho tài khoản là `/data/accounts/<uid>`. Phải tìm thấy theo gốc dữ liệu — không theo CWD —
    /// cho cả danh sách, đường ảnh lẫn kiểm khi gán; bộ riêng của tài khoản (nếu có) được ưu tiên.
    #[test]
    fn shared_collections_resolve_from_data_root_not_account_dir_or_cwd() {
        let root = Fixture::new();
        let account = root.0.join("accounts").join("fake-uid");
        fs::create_dir_all(&account).unwrap();
        let tele = root.0.join(TELE); fs::create_dir_all(&tele).unwrap();
        fs::write(tele.join("tg_7.jpg"), [1u8; 100]).unwrap();
        let pack = root.0.join(PACK); fs::create_dir_all(&pack).unwrap();
        fs::write(pack.join("bg_01.png"), [1u8; 100]).unwrap();

        assert_eq!(tele_list(&account, &root.0)[0]["file"], "tg_7.jpg");
        assert_eq!(tele_path(&account, &root.0, "tg_7.jpg"), Some(tele.join("tg_7.jpg")));
        assert_eq!(pack_list(&account, &root.0), vec!["bg_01.png".to_owned()]);
        assert_eq!(pack_path(&account, &root.0, "bg_01.png"), Some(pack.join("bg_01.png")));
        assert!(set(&account, &root.0, "user|peer-7", Some(&json!({"kind": "tele", "file": "tg_7.jpg"}))).is_ok());
        assert!(set(&account, &root.0, "user|peer-8", Some(&json!({"kind": "tile", "file": "bg_01.png"}))).is_ok());
        // Chỉ thư mục tài khoản (cách gọi cũ) thì KHÔNG thấy — đúng triệu chứng 404 trên máy thật.
        assert!(tele_list(&account, &account).is_empty());

        // Tài khoản có bộ riêng ⇒ dùng bộ riêng.
        let own = account.join(TELE); fs::create_dir_all(&own).unwrap();
        fs::write(own.join("tg_8.jpg"), [1u8; 100]).unwrap();
        assert_eq!(tele_path(&account, &root.0, "tg_8.jpg"), Some(own.join("tg_8.jpg")));
    }

    #[test]
    fn zalo_theme_entries_are_validated_and_persisted_without_disk_file() {
        let root = Fixture::new();
        let dir = root.0.as_path();

        let valid_legacy = json!({
            "kind": "zalo",
            "id": " theme_123-abc ",
            "url": " https://res-zalo.zadn.vn/theme/bg.jpg ",
            "title": "  Hoa đào  ",
            "action_bar_color": 0x4000_0000_i64
        });
        let expected_legacy = json!({
            "kind": "zalo",
            "id": "theme_123-abc",
            "title": "Hoa đào",
            "background_url": "https://res-zalo.zadn.vn/theme/bg.jpg",
            "thumb_url": "https://res-zalo.zadn.vn/theme/bg.jpg",
            "action_bar_color": 0x4000_0000_i64
        });
        assert_eq!(entry_checked(&valid_legacy).unwrap(), expected_legacy);

        let minimal_legacy = json!({
            "kind": "zalo",
            "id": "t_1",
            "url": "https://zinst-stc.zadn.vn/bg.png",
            "thumb": " https://zinst-stc.zadn.vn/thumb.png ",
            "title": "   ",
            "action_bar_color": null
        });
        assert_eq!(
            entry_checked(&minimal_legacy).unwrap(),
            json!({
                "kind": "zalo",
                "id": "t_1",
                "title": "",
                "background_url": "https://zinst-stc.zadn.vn/bg.png",
                "thumb_url": "https://zinst-stc.zadn.vn/thumb.png",
                "action_bar_color": 0x4000_0000_i64
            })
        );

        let saved = set(dir, dir, "user|42", Some(&valid_legacy)).unwrap();
        assert_eq!(saved["chats"]["user|42"], expected_legacy);
        assert_eq!(load(dir)["chats"]["user|42"], expected_legacy);

        assert_eq!(
            entry_checked(&json!({"kind": "zalo", "id": "0", "url": "https://res-zalo.zadn.vn/a.jpg"})),
            Err("ma_chu_de_khong_hop_le")
        );
        assert_eq!(
            entry_checked(&json!({"kind": "zalo", "id": "../x", "url": "https://res-zalo.zadn.vn/a.jpg"})),
            Err("ma_chu_de_khong_hop_le")
        );
        for bad_url in [
            "https://evil.example/bg.jpg",
            "http://res-zalo.zadn.vn/bg.jpg",
            "https://res-zalo.zadn.vn/a b.jpg",
            "https://res-zalo.zadn.vn/a\"b.jpg",
            "https://res-zalo.zadn.vn/a'b.jpg",
            "https://res-zalo.zadn.vn/a\nb.jpg",
        ] {
            assert_eq!(
                entry_checked(&json!({"kind": "zalo", "id": "t1", "url": bad_url})),
                Err("dia_chi_anh_chu_de_khong_duoc_phep"),
                "{bad_url}"
            );
        }
        assert_eq!(
            entry_checked(&json!({"kind": "zalo", "id": "t1", "url": "https://res-zalo.zadn.vn/bg.jpg", "action_bar_color": "red"})),
            Err("mau_thanh_tieu_de_khong_hop_le")
        );
    }

    #[test]
    fn zalo_entries_are_validated_normalized_persisted_and_prune_orphan_images() {
        let long_title = "a".repeat(150);
        let normalized = entry_checked(&json!({
            "kind": "zalo",
            "id": " 622 ",
            "title": format!("  {long_title}  "),
            "background_url": " https://res.zalocdn.com/bg_622.jpg ",
            "extra": "ignored"
        }))
        .unwrap();
        assert_eq!(
            normalized,
            json!({
                "kind": "zalo",
                "id": "622",
                "title": "a".repeat(128),
                "background_url": "https://res.zalocdn.com/bg_622.jpg",
                "thumb_url": "https://res.zalocdn.com/bg_622.jpg",
                "action_bar_color": 0x4000_0000_i64,
            })
        );

        let with_thumb_and_color = entry_checked(&json!({
            "kind": "zalo",
            "id": "theme_1-A",
            "title": "Tết",
            "background_url": "https://res-zalo.zadn.vn/bg.jpg",
            "thumb_url": "https://res-zalo.zadn.vn/thumb.jpg",
            "action_bar_color": -16_750_337_i64,
        }))
        .unwrap();
        assert_eq!(with_thumb_and_color["thumb_url"], "https://res-zalo.zadn.vn/thumb.jpg");
        assert_eq!(with_thumb_and_color["action_bar_color"], -16_750_337_i64);

        assert_eq!(
            entry_checked(&json!({"kind": "zalo", "id": "0", "background_url": "https://res.zalocdn.com/a.jpg"})),
            Err("ma_chu_de_khong_hop_le")
        );
        assert_eq!(
            entry_checked(&json!({"kind": "zalo", "id": "bad id", "background_url": "https://res.zalocdn.com/a.jpg"})),
            Err("ma_chu_de_khong_hop_le")
        );
        assert_eq!(
            entry_checked(&json!({"kind": "zalo", "id": "622", "background_url": "http://res.zalocdn.com/a.jpg"})),
            Err("dia_chi_anh_chu_de_khong_duoc_phep")
        );
        assert_eq!(
            entry_checked(&json!({"kind": "zalo", "id": "622", "background_url": "https://evil.com/a.jpg"})),
            Err("dia_chi_anh_chu_de_khong_duoc_phep")
        );
        assert_eq!(
            entry_checked(&json!({"kind": "zalo", "id": "622", "background_url": "https://res.zalocdn.com/a.jpg", "thumb_url": "https://evil.com/t.jpg"})),
            Err("dia_chi_anh_chu_de_khong_duoc_phep")
        );
        assert_eq!(
            entry_checked(&json!({"kind": "zalo", "id": "622", "background_url": "https://res.zalocdn.com/a.jpg", "action_bar_color": i64::from(i32::MAX) + 1})),
            Err("mau_thanh_tieu_de_khong_hop_le")
        );

        let root = Fixture::new();
        let dir = root.0.as_path();
        let img = save_image(dir, &jpeg(320, 240)).unwrap();
        set(dir, dir, "group|99", Some(&json!({"kind": "image", "file": img}))).unwrap();
        assert!(image_path(dir, &img).unwrap().is_file());
        set(dir, dir, "group|99", Some(&with_thumb_and_color)).unwrap();
        assert!(!image_path(dir, &img).unwrap().exists(), "đổi từ image sang zalo phải dọn ảnh cũ");
        assert_eq!(load(dir)["chats"]["group|99"], with_thumb_and_color);
    }
}
