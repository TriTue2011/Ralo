# Quy tắc tài nguyên (RAM, CPU, kết nối, luồng) cho zalo-rs

Áp dụng cho cổng giao tiếp Zalo Rust (`zalo-rs`) viết bằng Rust (Tokio / Actix-web / Ingress / Calls).
Tuân thủ chuẩn quy tắc tài nguyên hệ thống, bảo vệ container và máy chủ khỏi rò rỉ bộ nhớ, zombie process, và kiệt quệ mạng.

---

### 1. Hàng đợi, bộ nhớ đệm, kênh truyền luôn có trần
- Không sử dụng kênh vô hạn (`tokio::sync::mpsc::unbounded_channel`) trong các luồng nhận dữ liệu hoặc sản xuất sự kiện mà bên nhận có thể chậm hơn bên gửi.
  *Ví dụ:* Kênh nhận biên nhận tin nhắn `receipts` trong `src/ingress.rs` và `src/receive.rs` sử dụng kênh có trần `mpsc::channel(512)`. Khi kênh đầy, gọi `try_send(...)` và bỏ qua biên nhận quá tải thay vì tích tụ vô hạn trong RAM.
- Bộ nhớ đệm danh bạ, tin nhắn, và danh sách phiên phải có trần số phần tử tối đa và giải phóng mục cũ theo LRU hoặc hạn dùng.

---

### 2. Không chặn vòng lặp Tokio (Async Event Loop)
- Không thực hiện tính toán mật mã nặng, giải nén dữ liệu lớn hoặc I/O đồng bộ (`std::fs`, `std::thread::sleep`) trực tiếp trên luồng worker Tokio.
- Chuyển các tác vụ I/O đĩa hoặc tính toán nặng sang luồng riêng qua `tokio::task::spawn_blocking`.

---

### 3. Việc nặng có trần chạy cùng lúc & Đóng gói an toàn
- Container Docker và Add-on bắt buộc cấu hình trần tài nguyên nghiêm ngặt trong `docker-compose.yml` và `addon/zalo-rs/config.yaml`:
  - `mem_limit: 512m` và `memswap_limit: 512m` (bằng nhau, tuyệt đối không cho tràn sang swap).
  - `cpus: "1.5"`.
  - `pids_limit: 256` (ngăn cạn kiệt PID bảng tiến trình).
  - `init: true` (bắt buộc: tini làm PID 1 để dọn dẹp sạch sẽ tiến trình con và ffmpeg mồ côi).
  - `security_opt: [no-new-privileges:true]`.
  - `logging`: driver `json-file` xoay vòng tối đa `max-size: "10m"`, `max-file: "3"`.

---

### 4. Mở nhanh, đóng nhanh & Quản lý tiến trình con
- Mọi HTTP Client ra ngoài (`reqwest::Client`) bắt buộc phải cấu hình cả `connect_timeout` (10s) và `timeout` (60s) (tại `src/zalo/http.rs`), ngăn chặn kết nối treo vĩnh viễn khi mạng Zalo hoặc proxy bị đứt.
- Mọi tiến trình con được sinh ra qua `tokio::process::Command` (như ffmpeg xử lý âm thanh cuộc gọi) bắt buộc phải bật `.kill_on_drop(true)` để tự động tiêu diệt tiến trình con khi đối tượng wrapper bị hủy.
- Tệp âm thanh tạm thời (`live/*.pcm`, `*.wav`) phải được dọn dẹp ngay khi cuộc gọi kết thúc hoặc gặp lỗi.

---

### 5. Lỗi lặp nghỉ tăng dần; tác vụ nền huỷ được
- Các vòng lặp kết nối lại (WebSocket/Relay) phải có khoảng nghỉ tăng dần theo cấp số nhân (exponential backoff) và có trần tối đa.
- Mọi tác vụ nền (`tokio::spawn`) phải lưu giữ `JoinHandle` hoặc kiểm tra cờ hủy (`AtomicBool::load(Ordering::Acquire)` như trong `apply_policy` và `prune` tại `src/receive.rs`). Khi phiên kết thúc hoặc hệ thống tắt, gọi `.abort()` để chấm dứt tác vụ.

---

### 6. Nhật ký ghi có chọn lọc, bảo mật thông tin
- Nhật ký lỗi lặp lại chỉ ghi một lần hoặc có rate-limit; không in log theo từng gói tin mạng.
- Tuyệt đối không ghi mật khẩu tài khoản, mã băm mật khẩu, token phiên hoặc khóa bí mật Zalo vào nhật ký hệ thống.
