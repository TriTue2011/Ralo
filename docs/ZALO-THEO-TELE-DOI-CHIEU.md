# Zalo Rust ↔ Tele Rust: bảng đối chiếu «tốt như Tele» (23/11/2026)

Chủ máy: «làm tương đương Zalo Python và tốt như Tele — giao diện, lưu trữ, cài đặt, hiển thị, code». Mốc: Tele = `telegram-gateway-rs` (web/app.html, src/storage*.rs).
Trạng thái: ĐÃ (có, đã kiểm) · MỘT PHẦN · THIẾU.

| Mảng | Tele có | Zalo hiện có | Trạng thái | Việc |
|---|---|---|---|---|
| Tin tươi khi mở lại màn hình | SSE + hồi phục | SSE + `resumeRefresh` (Z1) | ĐÃ | theo dõi nhật ký `[ws]`/`[tin]` sau triển khai |
| Tiếng cuộc gọi trễ thấp | Web Audio, LEAD 0,06 s | `lowlat.js` (Z2a) | ĐÃ | — |
| Mic máy → cuộc gọi | khung 40 ms, một yêu cầu bay | Z2a | ĐÃ | — |
| Webcam máy → cuộc gọi | BrowserCam MJPEG | `video/in` + nút (Z2c) | ĐÃ (chờ dựng b9) | thử với USB cam thật |
| HTTPS tự ký cùng cổng | peek 0x16 | `tls_serve.rs` (Z2b) | ĐÃ (chờ b9) | — |
| Bản ghi cuộc gọi / tin hệ thống | — | B8 | ĐÃ (chờ b9) | — |
| Lưu trữ: 2 kiểu **cục bộ / xem trực tuyến** | `storage_settings.rs` mode local\|stream, `stream_ttl_s` | chỉ `retention.json` (4 hạn ngày) | THIẾU | **Z3a** |
| Giữ theo loại hội thoại (riêng tư/nhóm/kênh) | `keep.{private,groups,channels}` | một hạn chung | THIẾU | Z3b |
| Ngoại lệ theo hội thoại | `exceptions` | không | THIẾU | Z3b |
| Tải tự động theo loại media + ngưỡng | `auto_download` | `auto_download` theo file_inbox, không UI | MỘT PHẦN | Z3c |
| Trần bộ nhớ đệm + dọn (janitor) | `max_cache_bytes`, `/api/storage/janitor` | prune 6 giờ | MỘT PHẦN | Z3b |
| Màn «Dữ liệu và lưu trữ» (dung lượng, xoá đệm có xác nhận) | có | `setData` (đủ ý Python) | MỘT PHẦN | Z3d |
| Cài đặt: Hồ sơ, Giao diện, Cuộc gọi, Tài khoản | có | account/… theo Zalo PC | ĐÃ (kiểu Zalo PC) | rà từng mục |
| Cài đặt: Thông báo, Quyền riêng tư, Thư mục, Thiết bị | «Sắp có» (chủ máy tạm dừng) | có một phần (privacy/PIN, thiết bị cuộc gọi) | — | không làm trước Tele |
| Chọn thiết bị mic/cam/loa (enumerateDevices) | `call-device-picker` | chưa | THIẾU | Z2d (BRIEF-zalo-thiet-bi-may.md) |
| Hình nhận mượt | rotate + MIN_SAMPLE_GAP | Zalo giải mã ~5 fps | MỘT PHẦN | Z2e |
| Nhật ký chẩn đoán kết nối | `logging.rs` | `[ws]`/`[tin]` (mới) | ĐÃ | — |
| Chất lượng mã | Chrome test + đột biến | cargo 263 test; Chrome 3; đột biến thủ công | MỘT PHẦN | thêm đột biến cho Z3 |

Thứ tự: Z3a (hai kiểu lưu trữ) → Z3b/c/d → Z2d/Z2e → triển khai `zalo-rust-test`. macOS sau cùng.
