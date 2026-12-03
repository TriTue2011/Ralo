# Đối chiếu toàn diện Python ↔ Rust (23/11/2026) — số đo thật, không phải cảm giác

Quy ước: ĐÃ KHỚP (đo được) · ĐÃ SỬA (phiên này, có test) · CÒN LỆCH (chưa làm) · CẦN CHỦ MÁY.

## 1. Mã nguồn
| Mảng | Kết quả đo | Trạng thái |
|---|---|---|
| Đường REST /api/* | Python 64, Rust phủ đủ | ĐÃ KHỚP |
| Service (tên) | 89/90 op có trong Rust | ĐÃ KHỚP (thiếu keepAlive dạng action) |
| Service (cấp trường) | 77/90 op có ca golden từ Python (180 ca, test oracle); 13 chưa: delete/undo/forward/quote/add_reaction/mark_seen, parse_link, get_stickers, đổi avatar ×2, ghim ẩn ×2 | CÒN LỆCH |
| Service để «manual» (409, không chạy) | 81 mục, 6 là của Python: get_stickers, parse_link, change_*_avatar, *_hidden_convers_pin | CÒN LỆCH (2 mục PIN cần chủ máy) |
| Service chưa xác minh (tự dựng từ zca-js) | 236/326 | CÒN LỆCH (không có chuẩn Python để so) |
| extendData cuộc gọi | khớp từng trường với `native_extend_data` | ĐÃ KHỚP |
| keepAlive phiên (300 s, hết phiên khi 600/401/403 ×2) | Rust KHÔNG có | ĐÃ SỬA |
| Tự gửi «đã nhận» (deliveredv2, gộp 150 ms) | Rust KHÔNG có | ĐÃ SỬA |
| Chuyển relay dự phòng (`_maybe_follow_phone`) | Rust khóa trễ, không đòi relay phụ đã Join | ĐÃ SỬA |
| Kiểm token cuộc gọi (`is_token_string`) | Rust đòi thêm giải mã base64 chặt | ĐÃ SỬA |
| Lý do `media_start_failed` | Rust không nói điều kiện nào | ĐÃ SỬA (lý do riêng từng điều kiện) |
| Biến môi trường | Python-only: AUTO_DELIVERED (đã làm), CALLTRACE_FULL_S/EVERY, PLATFORM | CÒN LỆCH (3 biến chẩn đoán) |

## 2. WebUI
HTML/CSS giống hệt Python (app.html, style.css, login.html, call.*); `zalo/app.js` Rust = Python + sửa (tên/ảnh, sống lại, lowlat, webcam, thiết bị, lưu trữ, giao diện, kéo cột).
Thiếu so với Tele (đo bằng nhãn): tìm trong hội thoại, ghim hội thoại, sửa hồ sơ, phím tắt định dạng, báo đang soạn, thông báo trình duyệt, xem trước khi xóa bộ nhớ đệm, 5 chủ đề còn lại, lưu giao diện theo trình duyệt khác (ĐÃ SỬA: lưu máy chủ).

## 3. Docker / add-on / ảnh GitHub
| Mục | Python | Rust (trước) | Trạng thái |
|---|---|---|---|
| Không đặt tài khoản | tự sinh + THONG-TIN-DANG-NHAP.txt | không khởi động | ĐÃ SỬA |
| Quyền thư mục dữ liệu | root → chown → hạ quyền | user 10001 cố định (ổ gắn root ghi không được; options.json có thể không đọc được) | ĐÃ SỬA (setpriv) |
| Ingress khi là add-on | tự bật | không | ĐÃ SỬA |
| watchdog add-on | có | không | ĐÃ SỬA (/api/app/status) |
| docker-compose (giới hạn RAM/CPU, init, Watchtower) | có | không | ĐÃ SỬA |
| Hai ảnh ui / noui, hai add-on | có | một ảnh, tuỳ chọn `ui` | CÒN LỆCH (chức năng đủ, khác cách đóng gói) |
| Ảnh đa kiến trúc, smoke test trong CI | có | có (image.yml) | ĐÃ KHỚP |
| Actions chạy được | — | hết hạn mức thanh toán | CẦN CHỦ MÁY |

## 4. HA custom / blueprint (tích hợp Zalo Call)
| Mục | Trạng thái |
|---|---|
| Nhiều tài khoản: Rust phơi `?account=<uid>` + /api/accounts | ĐÃ KHỚP phía máy chủ |
| Custom `zalo_call` 2026.11.16.1: không có khái niệm tài khoản | ĐANG LÀM (một mục cấu hình = một tài khoản; api.py đã nhận `account`) |
| Blueprint theo tài khoản | CHƯA |
