//! Chính sách upload/giới hạn của Ralo — một chỗ duy nhất cho cả hai đường gửi.
//!
//! Phiếu RALO-TRIEN-KHAI-1-B5 (Codex B5). Căn cứ: tài liệu giới hạn
//! `codex-muse/ralo-thong-tin-apk-codex.md` (LIM) và code hiện tại.
//!
//! # Phân biệt nguồn giới hạn (không gộp thành một trần)
//!
//! | Giới hạn | Giá trị Ralo đang áp | Nguồn | Ghi chú |
//! |---|---|---|---|
//! | Thân multipart tối đa (`MAX_BODY`) | 101 MiB | Trần tài nguyên Ralo | `attachment.rs`; đỉnh RAM mỗi lần ≈ 2 × thân (đệm + `payload.to_vec()`), giữ bởi semaphore `BIG_UPLOADS` (1 upload lớn/lúc) + hạn 60 s. Muốn nhận tệp lớn hơn phải thiết kế streaming/tệp tạm trước, không được chỉ nâng số. |
//! | Tệp đính kèm (`MAX_FILE`) | 100 MiB | Trần tài nguyên Ralo | Không phải trần Zalo: APK mặc định 50 MiB, PC cũ 300 MiB / 1 GiB theo quyền (LIM:112-120). |
//! | Ảnh (`MAX_PHOTO`) | 25 MiB | Trần tài nguyên Ralo | Không phải trần Zalo: APK ảnh thường/HD 1/10 MiB sau xử lý, PC HD 5 MiB ngân sách đầu ra / 100 MiB đầu vào (LIM:80-88). |
//! | Avatar | 10 MiB | Trần tài nguyên Ralo | `svc_upload.rs`. |
//! | Chunk sao lưu | 25 MiB | Trần tài nguyên Ralo | `svc_upload.rs`; khác chunk gửi tệp chat. |
//! | Chunk gửi tệp chat (`CHUNK_BYTES`) | 256.000 byte | Tương thích luồng PC cũ | Trùng fallback `sharefile.chunk_size_file` của PC (LIM:143); không phải cỡ chunk chung cho multi-site (3 MiB), crypto, socket Android (32/48 KiB) hay sao lưu (512 KiB). Chỉ dùng cho route asyncfile đã có. |
//! | Số ảnh/album | Không có trần Ralo | Chưa chứng minh | PC mặc định 9, APK mặc định 50 — đều là giới hạn chọn gửi của client, chưa chứng minh trần album phía server (LIM:88,102). Chỉ kiểm quan hệ `total >= 2`, `index < total`. |
//! | JSON REST (`MAX_JSON`) | 64 KiB | Trần tài nguyên Ralo | `rest.rs`; là trần request Ralo, không phải độ dài một tin Zalo. |
//!
//! Các giá trị client/server trong LIM (PC/APK) chỉ là tài liệu tham khảo,
//! không được dùng làm trần Ralo và không được nâng trần Ralo chỉ vì một
//! hằng PC/APK lớn hơn. Giá trị cấu hình từ server (`settings.file`,
//! `sharefile.*`, `features.file_photo_limit`) chưa được lấy theo tài khoản
//! đang chạy nên nguồn của chúng là [`LimitProvenance::ServerConfigured`]
//! và hiện chưa áp dụng ở đâu.
//!
//! # Hai đường gửi dùng chung
//!
//! Trước phiếu này, đường service (`svc_upload::upload_attachment`) chặn đuôi
//! thực thi còn đường `send::sendfile` thì không (LIM:150-159, bảng lệch).
//! Cả hai đường giờ đều gọi [`validate_file_part`] và, với ảnh, thêm
//! [`validate_image_mime`]; mã lỗi giữ nguyên chuỗi cũ để không đổi hành vi
//! với client đang dùng đường service.

/// Nguồn của một giới hạn: trần tài nguyên Ralo, mặc định client, cấu hình
/// server, hay chưa xác định. Mọi giới hạn mới phải ghi rõ nguồn này.
/// (Từ vựng cho bảng trong doc đầu module; chưa có hàm nào nhận nó làm
/// tham số nên đánh dấu cho phép không dùng — không xoá, để lần sau thêm
/// giới hạn có sẵn kiểu nguồn thay vì ghi chú rời.)
#[allow(dead_code)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LimitProvenance {
    /// Trần tài nguyên do chính Ralo đặt và đang áp (RAM, đĩa tạm, thời gian).
    RaloResource,
    /// Mặc định của client PC/APK trong LIM — chỉ tham khảo, không áp làm trần.
    ClientDefault,
    /// Giá trị server trả theo tài khoản/phiên — chưa lấy được nên chưa áp.
    ServerConfigured,
    /// Chưa có căn cứ đo được.
    Unknown,
}

/// Cỡ một chunk khi gửi tệp chat qua asyncfile (byte).
///
/// Trùng fallback luồng PC cũ (`sharefile.chunk_size_file`, LIM:143).
/// Không dùng số này cho multi-site, crypto, socket Android hay sao lưu.
pub const CHUNK_BYTES: usize = 256_000;

/// Đuôi tệp thực thi bị chặn ở cả hai đường gửi (danh sách của Ralo).
///
/// Khác danh sách PC mặc định (`exe, cmd, bat, com, lnk, vbs` + thêm từ
/// server, LIM:124): Ralo thiếu `lnk`, thêm `msi, scr, pif, cpl`.
/// Không tự bỏ bớt hay thêm theo danh sách PC khi chưa có căn cứ server.
pub const BLOCKED_EXEC_EXTS: &[&str] = &[
    "exe", "bat", "cmd", "msi", "scr", "com", "vbs", "pif", "cpl",
];

/// MIME khai báo được chấp nhận cho ảnh (sau khi bỏ tham số `;...`).
/// `""` và `application/octet-stream` được chấp nhận vì client có thể
/// không khai MIME; ảnh thật vẫn phải qua kiểm tra magic bytes ở nơi gọi.
const IMAGE_MIME_ALLOWLIST: &[&str] = &[
    "",
    "application/octet-stream",
    "image/jpeg",
    "image/jpg",
    "image/png",
    "image/webp",
];

/// Đuôi (chữ thường ASCII) sau dấu `.` cuối của tên tệp (đã bỏ `.`/khoảng trắng ở cuối tên); `""` nếu không có.
/// Dùng `to_ascii_lowercase` như đường service trước đây (không đổi độ dài
/// chuỗi như `to_lowercase` với ký tự Unicode).
pub fn extension_of(filename: &str) -> String {
    // Windows bỏ dấu chấm và khoảng trắng cuối khi lưu tên tệp (`a.exe.` thành `a.exe`):
    // lấy đuôi sau khi chuẩn hoá như vậy, nếu không đuôi thực thi trốn được khỏi danh sách chặn.
    filename
        .trim_end_matches(|c: char| c == '.' || c.is_whitespace())
        .rsplit_once('.')
        .map(|(_, s)| s.to_ascii_lowercase())
        .unwrap_or_default()
}

/// Đuôi có nằm trong danh sách thực thi bị chặn không (so đúng đuôi đã
/// thường hoá; `"a.txt.exe"` vẫn bị chặn vì đuôi cuối là `exe`).
pub fn is_blocked_exec_ext(ext: &str) -> bool {
    BLOCKED_EXEC_EXTS.contains(&ext)
}

fn mime_has_control_chars(mime: &str) -> bool {
    mime.bytes().any(|b| b < 0x20 || b == 0x7f)
}

/// MIME khai báo của một part tệp (không phải ảnh): chặn đuôi thực thi và
/// MIME chứa ký tự điều khiển. Không kiểm tra magic bytes ở đây.
pub fn validate_file_part(filename: &str, mime: &str) -> Result<(), &'static str> {
    if is_blocked_exec_ext(&extension_of(filename)) {
        return Err("dinh_dang_tep_bi_chan");
    }
    if mime_has_control_chars(mime) {
        return Err("mime_khong_hop_le");
    }
    Ok(())
}

/// MIME khai báo của một part ảnh: ký tự điều khiển hoặc MIME ngoài danh
/// sách cho phép đều bị chặn. Nơi gọi vẫn phải kiểm magic bytes + trần
/// `MAX_PHOTO`, vì MIME khai báo không chứng minh nội dung là ảnh thật.
pub fn validate_image_mime(mime: &str) -> Result<(), &'static str> {
    if mime_has_control_chars(mime) {
        return Err("mime_anh_khong_hop_le");
    }
    let declared = mime
        .split(';')
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    if !IMAGE_MIME_ALLOWLIST.contains(&declared.as_str()) {
        return Err("mime_anh_khong_hop_le");
    }
    Ok(())
}

/// MIME chuẩn theo magic bytes đã nhận diện (`jpg`/`png`/`webp`).
/// Đuôi lạ trả `application/octet-stream`; nơi gọi chỉ truyền đuôi đã qua
/// kiểm tra magic bytes nên nhánh này không xảy ra với ảnh hợp lệ.
pub fn canonical_image_mime(magic_ext: &str) -> &'static str {
    match magic_ext {
        "jpg" => "image/jpeg",
        "png" => "image/png",
        "webp" => "image/webp",
        _ => "application/octet-stream",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rest::attachment::{MAX_FILE, MAX_PHOTO};

    #[test]
    fn tran_tai_nguyen_ralo_khong_doi_theo_hang_pc_apk() {
        // Trần Ralo giữ nguyên; không nâng chỉ vì PC/APK có hằng lớn hơn.
        assert_eq!(MAX_FILE, 100 * 1024 * 1024);
        assert_eq!(MAX_PHOTO, 25 * 1024 * 1024);
        assert_eq!(CHUNK_BYTES, 256_000);
    }

    #[test]
    fn duoi_thuc_thi_bi_chan_khong_phan_biet_hoa_thuong() {
        for name in ["a.exe", "a.EXE", "a.Exe", "a.txt.exe", "a.msi", "a.bat", "a.cmd",
            "a.scr", "a.com", "a.vbs", "a.pif", "a.cpl"]
        {
            assert_eq!(
                validate_file_part(name, "application/octet-stream"),
                Err("dinh_dang_tep_bi_chan"),
                "{name} phai bi chan"
            );
        }
    }

    #[test]
    fn duoi_lnk_khong_nam_trong_danh_sach_ralo() {
        // Lệch đã biết với PC (LIM:124): Ralo chưa chặn `lnk`. Ghi rõ bằng
        // test để lần sau đổi danh sách phải là quyết định có ý thức, không
        // phải sao chép lặng lẽ hằng PC.
        assert_eq!(
            validate_file_part("a.lnk", "application/octet-stream"),
            Ok(())
        );
        assert_eq!(validate_file_part("a.txt", "text/plain"), Ok(()));
        assert_eq!(validate_file_part("a", "application/octet-stream"), Ok(()));
    }

    #[test]
    fn mime_chua_ky_tu_dieu_khien_bi_chan_ca_hai_duong() {
        assert_eq!(
            validate_file_part("a.txt", "text/plain\nX-Injected: 1"),
            Err("mime_khong_hop_le")
        );
        assert_eq!(
            validate_image_mime("image/jpeg\nX-Injected: 1"),
            Err("mime_anh_khong_hop_le")
        );
    }

    #[test]
    fn mime_anh_chi_nhan_danh_sach_cho_phep() {
        for mime in [
            "image/jpeg",
            "image/jpg",
            "image/png",
            "image/webp",
            "image/jpeg; charset=utf-8",
            "",
            "application/octet-stream",
        ] {
            assert_eq!(validate_image_mime(mime), Ok(()), "{mime} phai duoc nhan");
        }
        for mime in ["image/gif", "image/jxl", "video/mp4", "text/html"] {
            assert_eq!(
                validate_image_mime(mime),
                Err("mime_anh_khong_hop_le"),
                "{mime} phai bi chan"
            );
        }
    }

    #[test]
    fn nguon_gioi_han_phan_biet_tai_nguyen_ralo_va_mac_dinh_client() {
        // Từ vựng nguồn cho mọi giới hạn mới: trần Ralo, mặc định client,
        // cấu hình server và chưa xác định là bốn nguồn khác nhau.
        assert_ne!(LimitProvenance::RaloResource, LimitProvenance::ClientDefault);
        assert_ne!(LimitProvenance::ServerConfigured, LimitProvenance::Unknown);
    }

    #[test]
    fn mime_chuan_theo_magic_bytes() {
        assert_eq!(canonical_image_mime("jpg"), "image/jpeg");
        assert_eq!(canonical_image_mime("png"), "image/png");
        assert_eq!(canonical_image_mime("webp"), "image/webp");
    }

    /// Windows bỏ dấu chấm và khoảng trắng cuối khi lưu tên tệp: `a.exe.` thành `a.exe`. Đuôi phải lấy sau khi chuẩn hoá như vậy.
    #[test]
    fn trailing_dots_and_spaces_do_not_hide_an_executable_extension() {
        for name in ["a.exe.", "a.exe..", "a.exe. .", "a.EXE ", "a.bat. ", "a.txt.exe."] {
            assert_eq!(validate_file_part(name, ""), Err("dinh_dang_tep_bi_chan"), "{name:?}");
        }
        assert_eq!(extension_of("a.exe."), "exe");
        assert_eq!(extension_of("anh.png."), "png");
        for name in ["a.txt.", "readme", "a.", "...", ""] {
            assert_eq!(validate_file_part(name, ""), Ok(()), "{name:?}");
        }
        assert_eq!(extension_of("a."), "");
    }
}
