# Hướng dẫn cấu hình Add-on Zalo RS

## 1. Thêm kho add-on vào Home Assistant

1. Mở **Cài đặt → Tiện ích bổ sung (Add-ons) → Cửa hàng tiện ích bổ sung**.
2. Chọn biểu tượng ba chấm góc trên bên phải → **Kho lưu trữ (Repositories)**.
3. Thêm URL kho lưu trữ: `https://github.com/TriTue2011/zalo-rs`.
4. Tìm **Zalo RS**, nhấn **Cài đặt (Install)** và cấu hình các tuỳ chọn bắt buộc trước khi khởi động.

> **Lưu ý khi kho chuyển sang chế độ riêng tư (private):** Home Assistant Supervisor cần quyền kéo ảnh từ GitHub Container Registry (`ghcr.io/tritue2011/zalo-rs`). Hãy tạo GitHub Personal Access Token (classic) chỉ có quyền `read:packages`, sau đó đăng nhập registry trên Home Assistant (ví dụ qua CLI `ha docker registries add ghcr.io --username <github-user> --password <pat>` hoặc `docker login ghcr.io`) trước khi cài đặt hoặc cập nhật add-on.

## 2. Bảng tuỳ chọn cấu hình (`options`)

Mỗi tuỳ chọn trong `config.yaml` được ánh xạ sang biến môi trường `ZALO_PC_*` tương ứng khi khởi động:

| Tuỳ chọn (`config.yaml`) | Biến môi trường | Mặc định | Mô tả |
| --- | --- | --- | --- |
| `app_user` | `ZALO_PC_APP_USER` | `""` (bắt buộc) | Tên đăng nhập lớp ứng dụng. |
| `app_password` | `ZALO_PC_APP_PASSWORD` | `""` | Mật khẩu khởi tạo (được băm PBKDF2 và lưu riêng vào thư mục dữ liệu). Bắt buộc nếu thiếu `app_password_hash`. |
| `app_password_hash` | `ZALO_PC_APP_PASSWORD_HASH` | `""` | Chuỗi hash `$pbkdf2-sha256$iterations$salt_b64$hash_b64`. Nếu đặt biến này, hệ thống ưu tiên hơn `app_password` và tắt đổi mật khẩu từ giao diện web. |
| `ui` | `ZALO_PC_UI` | `true` (`1`) | Bật/tắt giao diện web nhúng (`false` sẽ đặt `ZALO_PC_UI=0`). |
| `udp_port` | `ZALO_PC_UDP_PORT` | `0` | Cổng UDP cho media cuộc gọi (`0` = tự cấp phát cổng tạm). |
| `session_hours` | `ZALO_PC_APP_SESSION_HOURS` | `8` | Thời hạn phiên đăng nhập web/API tính bằng giờ. |
| `login_max_fails` | `ZALO_PC_APP_LOGIN_MAX_FAILS` | `5` | Số lần đăng nhập sai tối đa theo IP trong cửa sổ 900 giây. |
| `cookie_secure` | `ZALO_PC_APP_COOKIE_SECURE` | `false` (`0`) | Bật cờ `Secure` cho cookie phiên khi chạy sau reverse proxy HTTPS. |
| `app_pin` | `ZALO_PC_APP_PIN` | `""` | Mã PIN riêng tư (4–32 ký tự); để trống để tắt. |
| `app_pin_hash` | `ZALO_PC_APP_PIN_HASH` | `""` | Chuỗi hash PBKDF2-SHA256 cho mã PIN riêng tư (ưu tiên hơn `app_pin`). |
| `app_pin_minutes` | `ZALO_PC_APP_PIN_MINUTES` | `10` | Thời gian tự khoá PIN lại khi không sử dụng (phút). |
| `webhook_url` | `ZALO_PC_WEBHOOK_URL` | `""` | URL HTTP/HTTPS mặc định nhận webhook sự kiện (khi chưa lưu cấu hình riêng). |
| `ws_enabled` | `ZALO_PC_WS` | `true` (`1`) | Bật kênh WebSocket bổ sung cho đồng bộ và điều khiển. |
| `ws_ping_seconds` | `ZALO_PC_WS_PING_SECONDS` | `30` | Chu kỳ gửi ping giữ kết nối WebSocket (5–3600 giây). |
| `computer_name` | `ZALO_PC_COMPUTER_NAME` | `""` | Tên thiết bị hiển thị trong phiên đăng nhập Zalo (tối đa 40 ký tự). |
| `save_photos` | `ZALO_PC_SAVE_PHOTOS` | `false` (`0`) | Tự động tải và lưu ảnh nhận được (mặc định chỉ tự tải tệp đính kèm). |
| `p2p` | `ZALO_PC_P2P` | `"auto"` | Chế độ P2P media (`auto` = mặc định hệ thống, `1` = bật, `0` = tắt). |
| `p2p_hosts` | `ZALO_PC_P2P_HOSTS` | `""` | Danh sách địa chỉ IPv4 ứng viên P2P cách nhau bởi dấu phẩy. |

## 3. Chế độ không giao diện web (`ui: false`)

Khi đặt `ui: false`, `entrypoint` truyền `ZALO_PC_UI=0` vào `zalo-rs`. Toàn bộ tài nguyên WebUI bị vô hiệu hoá, `/api/*` vẫn hoạt động đầy đủ cho tích hợp Home Assistant và các lệnh tự động hoá.

## 4. Chạy bằng Docker độc lập (không qua Home Assistant)

Container chạy dưới người dùng không đặc quyền UID/GID `10001` (`zalo`). Nếu gắn thư mục máy chủ (bind mount) vào `/data`, cần cấp quyền sở hữu trước cho `10001:10001`.

Ví dụ `docker run`:

```bash
mkdir -p ./zalo-rs-data
chown 10001:10001 ./zalo-rs-data
docker run -d \
  --name zalo-rs \
  --restart unless-stopped \
  -p 127.0.0.1:8080:8080 \
  -v "$(pwd)/zalo-rs-data:/data" \
  -e ZALO_PC_APP_USER=admin \
  -e ZALO_PC_APP_PASSWORD_HASH='<hash-pbkdf2-sha256>' \
  ghcr.io/tritue2011/zalo-rs:latest
```

Ví dụ `docker-compose.yml`:

```yaml
services:
  zalo-rs:
    image: ghcr.io/tritue2011/zalo-rs:latest
    restart: unless-stopped
    ports:
      - "127.0.0.1:8080:8080"
    volumes:
      - zalo_rs_data:/data
    environment:
      ZALO_PC_APP_USER: admin
      ZALO_PC_APP_PASSWORD_HASH: "<hash-pbkdf2-sha256>"
      ZALO_PC_UI: "1"

volumes:
  zalo_rs_data:
```

## 5. Lưu ý bảo mật

- **Ưu tiên `app_password_hash` và `app_pin_hash`** thay cho mật khẩu/PIN dạng chữ thường để không lưu bí mật thô trong cấu hình biến môi trường.
- **Bật `cookie_secure: true`** nếu đưa giao diện hoặc API qua reverse proxy HTTPS (ví dụ Nginx, Caddy, Cloudflare Tunnel). Không mở trực tiếp cổng `8080` ra Internet mà không có lớp HTTPS và kiểm soát truy cập.
- **Quyền dữ liệu `/data` (UID `10001`):** Khi chạy cùng Home Assistant Supervisor, `entrypoint` tự chuyển `ZALO_PC_DATA_DIR` sang `/data/state` để tiến trình chỉ tạo quyền `0700` trên thư mục trạng thái con, giữ nguyên quyền đọc `/data/options.json`. Khi tự gắn thư mục trên máy chủ Docker ngoài HA, hãy chạy `chown 10001:10001` trên thư mục dữ liệu trước khi khởi chạy container.
- **Không chia sẻ token hay tệp phiên:** Thư mục dữ liệu lưu khóa phiên và cơ sở dữ liệu tin nhắn; hãy sao lưu an toàn và không đưa vào hệ thống quản lý mã nguồn.
