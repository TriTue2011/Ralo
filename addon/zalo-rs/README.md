# Zalo RS — Add-on Home Assistant

Add-on chạy gateway **zalo-rs** (viết bằng Rust) để cung cấp API HTTP/SSE và giao diện web nhúng cho tích hợp Home Assistant.

> **Cảnh báo:** Đây là **dự án không chính thức, không liên kết, không được tài trợ hay xác nhận bởi Zalo / VNG**. Người dùng tự chịu trách nhiệm khi triển khai, cấu hình và vận hành với tài khoản của mình.

## Tính năng chính

- Xác thực cookie `HttpOnly`, hỗ trợ mật khẩu băm PBKDF2-SHA256 và mã PIN riêng tư.
- Quản lý phiên Zalo (đăng nhập QR, đa tài khoản trong cùng tiến trình).
- Nhận tin nhắn thời gian thực qua WebSocket và long-poll, lưu SQLite cục bộ, phát SSE và đẩy webhook về Home Assistant.
- Hỗ trợ gửi tin nhắn, tệp, tin thoại (chuyển mã AAC bằng FFmpeg) và gọi thoại/video 1-1 (Opus, SRTP).
- Hỗ trợ cả hai chế độ **có giao diện web** (`ui: true`) và **không giao diện web** (`ui: false`, tương đương `ZALO_PC_UI=0`) trong một ảnh Docker duy nhất thay vì phải tách hai add-on riêng.

## Yêu cầu trước khi khởi chạy

Add-on bắt buộc phải cấu hình `app_user` và ít nhất một trong hai tuỳ chọn `app_password` hoặc `app_password_hash` (ưu tiên dùng hash). Nếu thiếu, dịch vụ sẽ từ chối khởi động để bảo vệ API.

Xem hướng dẫn cài đặt và bảng cấu hình chi tiết trong [DOCS.md](DOCS.md).
