# Nhật ký thay đổi — Add-on Ralo

## Chưa phát hành (cây mã đi trước 0.2.17)

Tóm theo tiêu đề commit; mã nguồn và nhật ký đầy đủ nằm trong git (`git log 5fdd3d4..`).

- Ba tuỳ chọn mới cho cuộc gọi đến, mặc định giữ hành vi cũ: `incoming_init_backups` (số relay dự phòng init sớm, 0–3, mặc định 3),
  `incoming_no_platform`, `incoming_gcc_off` (348fb8a).
- Cuộc gọi: khoá chống trùng cuộc gọi lưu bền, sống qua khởi động lại (f0cd770, 6e03a54); chặn ép khoá SRTP khi offer `srtpMode=0` (9244430).
- WebSocket lưu con trỏ sau khi nhận và báo nhận trước khi khử trùng, tránh mất hoặc lặp tin sau khi nối lại (37e6e9a).
- Image loader công khai `ghcr.io/tritue2011/zalo-rs-loader` được kiểm pull ẩn danh sau mỗi lần đẩy (1cd32d0).
- Phát hành chỉ chạy sau khi CI (cargo test) xanh; lượt push main thường không còn đẩy `:latest`. Nhánh add-on của entrypoint
  (`options.json`) có lượt kiểm khói riêng. Không đổi hành vi add-on.
- Loader: mất mạng báo đúng «không kết nối được GitHub (mạng)» thay vì «mã 000000».

## 0.2.17

- Chống rò rỉ tài nguyên (cache có trần và hạn dùng, tác vụ/kết nối gắn theo phiên, dọn tiến trình ffmpeg); giảm CPU gọi video (940d331).

## 0.2.16

- macOS đóng gói ffmpeg LGPL kèm VideoToolbox; sửa ảnh «?» do CDN trả `image/jpg` (6733a9e). Add-on không đổi.

## 0.2.15

- macOS: cửa sổ video riêng và thanh điều khiển cuộc gọi kiểu Zalo PC (1bbb130). Add-on không đổi.

## 0.2.14

- Chỉ sửa quy trình dựng macOS (f784030). Add-on không đổi.

## 0.2.13

- Mã 3003 «KICKOUT_BY_WORKER» không còn tự đăng xuất: kiểm phiên rồi nối lại; thêm nhiều dịch vụ ZCloud/sticker/dịch (139eaff).

## 0.2.12

- Ảnh CDN trả 202 được thử lại, SSE tự nối lại, tự lấy trạng thái đã đọc khi khởi động (aa5b7a0).

## 0.2.11

- Khôi phục hạ tầng phát hành bị bản đồng bộ ghi đè lùi (e358ecb).

## 0.2.10

- Tin đã đọc theo điện thoại, đồng bộ chỉ thêm tin mới (tin thu hồi/xoá không mất), webhook HA kèm `tre_giay`/`tu_hang_cho` (9d9d7f2).

## 0.2.9

- Đồng bộ tin từ điện thoại (ZDB4), cảm xúc/emoji/sticker động theo Zalo PC, trả lời tin ảnh (be82da7).

## 0.2.8

- Sửa kiểm thử giao diện làm CI đỏ (88ebe52). Add-on không đổi.

## 0.2.7

- Đồng bộ trạng thái điện thoại, media, URL tệp theo hội thoại; giao diện màu R, icon Ralo, thanh bên mới (e50a94f).

## 0.2.6

- Kho đổi tên zalo-rust → Ralo: loader mặc định tải từ `TriTue2011/Ralo` và đi theo chuyển hướng API (4efee85).

## 0.2.5

- Chỉ sửa kiểm khói CI: đo UID của tiến trình máy chủ thay vì `id -u` của image (57c3295). Add-on không đổi.

## 0.2.4

- Đổi tên hiển thị add-on Zalo Rust → Ralo; slug `zalo_rs` giữ nguyên (202c205).

## 0.2.3

- Icon «Ralo»; kiểm khói CI in nhật ký container khi API không trả lời (c79886f).

## 0.2.2

- Loader thật (`docker/loader.sh`, image `ghcr.io/tritue2011/zalo-rs-loader`): tải nhị phân dựng sẵn `zalo-rs-linux-<arch>.tar.gz`
  từ bản phát hành của kho riêng `TriTue2011/Ralo` bằng `github_token`; token hỏng/hết hạn vẫn chạy bản đã lưu.
- Tab ở thanh bên Home Assistant (Ingress), cổng máy chủ mặc định 8096 — cài song song Zalo Calling không đè nhau.
- Icon mới: chữ «Ralo» (R màu Rust ghép Zalo, chữ «o» là ống nghe).

## 0.1.0

- Khởi tạo add-on Home Assistant cho `zalo-rs` (gateway Zalo viết bằng Rust, hỗ trợ `amd64` và `aarch64`).
- Chuyển sang mô hình kho riêng tư (`private`): dùng ảnh khởi động công khai `ghcr.io/tritue2011/zalo-rs-loader` kết hợp tuỳ chọn `github_token` (`password(20,255)`) để tải bản chạy từ kho riêng ở lần khởi động đầu (token hết hạn vẫn chạy bản đã lưu) và `app_version` (`str?`) để ghim phiên bản.
- Hỗ trợ tự sinh mật khẩu đăng nhập lần đầu (`/data/state/THONG-TIN-DANG-NHAP.txt`), Home Assistant Ingress, watchdog `/api/app/status`, chuyển đổi chế độ giao diện web (`ui: true/false`), WebSocket, webhook và gọi thoại/video 1-1.
