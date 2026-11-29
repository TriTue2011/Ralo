# NOTICE

## Không chính thức
Dự án này **không** liên kết, không được Zalo hay VNG xác nhận. Sử dụng có thể vi phạm điều khoản dịch vụ của Zalo; rủi ro thuộc người dùng.

## Nguồn tham khảo
Phần giao thức và cách tổ chức một số mô-đun được học từ dự án **ctdozlite**
(https://github.com/ctdoteam1110/ctdozlite, commit tham khảo `cde5c7c2e03c07429fe399e4963ca04243ec39e4`),
bản quyền (c) 2026 ctdoteam1110 / thanhdo1110, giấy phép **MIT OR Apache-2.0**.
Mã trong kho này được viết lại độc lập cho dịch vụ chạy nền (không có giao diện đồ họa); tại thời điểm phát hành,
không có tệp nguồn nào trong `src/` được sao chép nguyên văn từ ctdozlite. Nếu về sau một đoạn mã được lấy lại từ ctdozlite,
phải ghi tại đây tên tệp gốc, commit nguồn, sửa đổi, và kèm thông báo bản quyền MIT của tác giả gốc.

Phần giao thức đăng nhập QR Zalo Web (`id.zalo.me`) trong `src/zalo/qr_login/web.rs` được tham khảo từ dự án **zca-js** v2.1.2,
bản quyền (c) 2024 - 2025 RFS-ADRENO, truong9c2208, JustKemForFun, giấy phép **MIT**.
Mã được viết lại độc lập bằng Rust và không sao chép nguyên văn tệp JS vào kho.

## Không phát tán lại
- Mã JavaScript tải từ máy chủ Zalo và blob WebAssembly của ứng dụng Zalo PC (`libzproto_wasm_bg.*.wasm`) **không** nằm trong kho này
  và không được phép đóng gói lại; giấy phép của ctdozlite chỉ áp dụng cho mã Rust của dự án đó.
- Không chứa dữ liệu, khoá hay phiên đăng nhập của người dùng nào.
