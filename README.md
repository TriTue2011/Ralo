# Ralo

**Ralo** — gateway Zalo viết bằng Rust chạy nền, cung cấp API HTTP/SSE tương thích tích hợp Home Assistant và giao diện web nhúng.

> **Lưu ý kho riêng tư (private):** Khác với `tele-rust` (kho công khai, kéo ảnh chạy thẳng không cần token), kho **`Ralo` là kho RIÊNG TƯ**. Khi cài đặt qua **Add-on Home Assistant**, add-on dùng ảnh khởi động công khai (`ghcr.io/tritue2011/zalo-rs-loader`, không chứa mã) và bắt buộc có **`github_token`** (chỉ đọc kho riêng `TriTue2011/Ralo`) ở lần chạy đầu để tải bản chạy về `/data`; sau lần đầu, token hết hạn vẫn chạy bình thường bằng bản đã lưu. Xem chi tiết tại [`addon/zalo-rs/DOCS.md`](addon/zalo-rs/DOCS.md).

> **Cảnh báo:** Đây là **dự án không chính thức, không liên kết, không được tài trợ hay xác nhận bởi Zalo / VNG**. Người dùng tự chịu trách nhiệm khi triển khai, cấu hình và vận hành với tài khoản của mình.

## Trạng thái hiện tại

- **Xác thực & bảo mật ứng dụng:** Đăng nhập cookie `HttpOnly` (`POST /api/app/login`, `POST /api/app/logout`, `GET /api/app/status`), xác thực mật khẩu PBKDF2-SHA256 tương thích `$pbkdf2-sha256$...`, giới hạn đăng nhập sai theo IP, khóa PIN riêng tư (`423 privacy_locked`), quản lý proxy (ẩn thông tin xác thực trên API) và thu hồi phiên.
- **Phiên Ralo & đa tài khoản:** Đăng nhập bằng mã QR (`/api/qr/new`, `/api/qr/status`), quản lý nhiều tài khoản trong cùng tiến trình (`/api/accounts`, chọn mặc định, gắn nhãn, chuyển/đăng xuất độc lập từng tài khoản).
- **Tường nhà (Nhật ký điện thoại):** Tab **Tường nhà** trên WebUI (tách biệt với **Thay đổi hồ sơ**) cùng nhóm API `/api/mobile/*` (`status`, `login`, `otp/request`, `otp/verify`, `logout`) và `/api/timeline/*` (`feed`, `post`, `post_photo`, `post/{fid}/react`, `post/{fid}/reactions`, `post/{fid}/comments`, `post/{fid}/comment`, `post/{fid}/delete`, `notifications`, `image`). Khi soạn bài mới, quyền riêng tư mặc định là **Chỉ mình tôi (`only_me`)**; thông báo tương tác mới được đẩy trực tiếp qua sự kiện SSE `mobile_notification`.
  - **Cảnh báo rủi ro:** Đăng nhập kiểu điện thoại có thể đăng xuất Zalo trên điện thoại đang dùng tài khoản này và có rủi ro bị Zalo khoá tài khoản; nên thử trên tài khoản thử/tài khoản phụ trước.
  - **Hỗ trợ ảnh JXL (`/api/timeline/image`):** Thử bản dự phòng `.jpg`/`.webp` trước cho `.jxl`; giải mã JXL thô không có bản dự phòng yêu cầu **macOS 14+** hoặc `FFMPEG_BIN` có `libjxl` (macOS 12–13 thiếu `libjxl` trả HTTP `501` `jxl_can_macos_14_tro_len`).
- **Nhận tin & lưu trữ:** Kết nối WebSocket và hai kênh long-poll song song, lưu lịch sử tin nhắn cục bộ bằng SQLite, phát sự kiện thời gian thực qua SSE (`/api/events`) và gửi webhook HTTP cho tin nhắn, sự kiện nhóm, biểu cảm và cuộc gọi.
- **Gửi tin, danh bạ & dịch vụ:** Gửi tin chữ, liên kết, ảnh, tệp, tin thoại (chuyển mã AAC qua FFmpeg), tra cứu danh bạ/hồ sơ và các action qua `/api/svc/<action>`.
- **Cuộc gọi thoại & video 1-1:** Báo hiệu cuộc gọi đi/đến, truyền thông qua UDP relay/P2P với SRTP, Opus và H.264/HEVC, luồng audio `out`/`tap`/`in`, luồng video `view`/`snapshot` và cấu hình thiết bị. Video phát đi mặc định `1280×720@24 fps, 900 kbps` (GOP 3 giây, chèn keyframe theo PLI, thang thích ứng `720p24 → 540p24 → 360p24 → 360p15`, bitrate tối đa `2000 kbps`; cấu hình mặc định cũ `{640,360,15,300}` tự nâng cấp khi nạp).
- **Giao diện web nhúng:** Tài nguyên tĩnh được nhúng trực tiếp vào nhị phân (tắt được qua `ZALO_PC_UI=0`).
- **Lưu ý kiểm chứng:** Bộ kiểm thử tự động sử dụng máy chủ giả lập và dữ liệu tổng hợp; các kịch bản gọi thật, đa thiết bị và tương thích tài khoản cần tự kiểm chứng trên tài khoản thử riêng.

## Yêu cầu dựng

- Rust 1.90+ (edition 2024) và Cargo, hoặc Docker dùng [`docker/m4b-builder.Dockerfile`](docker/m4b-builder.Dockerfile).
- Công cụ hệ thống khi dựng trực tiếp: `cmake`, `make`, `pkg-config`, `g++`, `zlib1g-dev`, và `ffmpeg` (bắt buộc cho chuyển mã tin thoại và giải mã/mã hóa video).

## Dựng và kiểm tra

### 1. Dựng trực tiếp bằng Cargo

```bash
cargo build --release
FFMPEG_REQUIRED=1 cargo test --release
cargo check --release --all-targets
```

### 2. Dùng script `./build.sh`

`./build.sh [build|test|check]` mặc định chạy **cục bộ** (tự chọn `cargo` nếu có sẵn, hoặc Docker nếu chưa cài Rust trên máy; không gọi SSH). Có thể điều khiển qua các biến môi trường:

| Biến | Mặc định | Ý nghĩa |
| --- | --- | --- |
| `ZRS_BUILD_HOST` | rỗng | Host SSH nếu dựng từ xa (để trống để chạy cục bộ) |
| `ZRS_BUILD_DIR` | `/tmp/zalo-rs-build` | Thư mục làm việc trên máy dựng từ xa khi đặt `ZRS_BUILD_HOST` |
| `ZRS_BUILD_IMAGE` | `zrs-m4b-builder:1.90-opus` | Tên ảnh Docker dùng khi dựng trong container |
| `ZRS_BUILD_CPUS` | `3` | Giới hạn số CPU cấp cho container dựng |
| `ZRS_BUILD_LOCK` | `/tmp/zrs-build.lock` | Tệp khóa `flock` khi dựng từ xa |
| `ZRS_CARGO_REGISTRY_VOL` | `zrs-cargo-registry` | Docker volume lưu cache Cargo registry |
| `ZRS_BUILD_DOCKER` | rỗng | Cục bộ: `1` ép dùng Docker, `0` ép dùng `cargo` trực tiếp |

## Chạy dịch vụ

Khởi chạy máy chủ HTTP bằng `zalo-rs serve`. Cần cung cấp `ZALO_PC_APP_USER` và một trong hai biến `ZALO_PC_APP_PASSWORD` hoặc `ZALO_PC_APP_PASSWORD_HASH` (ưu tiên hash; nếu thiếu hoặc sai định dạng, tiến trình sẽ từ chối khởi động).

| Biến môi trường | Mặc định | Mô tả |
| --- | --- | --- |
| `ZALO_PC_APP_USER` | bắt buộc | Tên đăng nhập lớp ứng dụng |
| `ZALO_PC_APP_PASSWORD` | bắt buộc nếu thiếu hash | Mật khẩu khởi tạo (băm và lưu riêng vào thư mục dữ liệu) |
| `ZALO_PC_APP_PASSWORD_HASH` | rỗng | Chuỗi hash `$pbkdf2-sha256$iterations$salt_b64$hash_b64` |
| `ZALO_PC_HOST` | `127.0.0.1` | Địa chỉ lắng nghe HTTP |
| `ZALO_PC_PORT` | `8080` | Cổng HTTP |
| `ZALO_PC_HTTPS` | bật | HTTP và HTTPS tự ký trên cùng cổng; đặt `0` để chỉ phục vụ HTTP |
| `ZALO_PC_HTTPS_REDIRECT` | bật khi HTTPS bật | Điều hướng HTML trực tiếp qua HTTP từ LAN nhận `308` sang HTTPS cùng host, cổng, đường dẫn và query; đặt `0` để tắt chuyển hướng |
| `ZALO_PC_TLS_NAMES` | rỗng | Tên máy/IP thêm vào chứng chỉ tự ký khi sinh lần đầu, cách nhau bằng dấu phẩy |
| `ZALO_PC_UDP_PORT` | `0` | Cổng UDP media (`0` = ephemeral) |
| `ZALO_PC_INCOMING_INIT_BACKUPS` | `3` | Số backup relay tối đa được init sớm cho cuộc gọi đến (chính + tối đa 3; `0` = chỉ init relay chính) |
| `ZALO_PC_INCOMING_NO_PLATFORM` | tắt | Thử nghiệm A/B: đặt `1` để bỏ khóa `platform` khỏi thân trả lời 11303; mặc định giữ `platform:2` |
| `ZALO_PC_INCOMING_GCC_OFF` | tắt | Thử nghiệm A/B: đặt `1` để gửi `gccMode=0`, `gccAudio=0`, `gccSVLR=0` |
| `ZALO_PC_DATA_DIR` | `./data` | Thư mục lưu phiên, cơ sở dữ liệu và cấu hình |
| `ZALO_PC_VERSION` | phiên bản crate | Nhãn phiên bản trả về ở `/api/status` |
| `ZALO_PC_APP_SESSION_HOURS` | `8` | Thời hạn phiên ứng dụng (giờ) |
| `ZALO_PC_APP_LOGIN_MAX_FAILS` | `5` | Số lần sai tối đa theo IP trong 900 giây |
| `ZALO_PC_APP_COOKIE_SECURE` | tắt | Đặt `1` để ép cookie `Secure` khi dùng reverse proxy HTTPS; kết nối TLS trực tiếp tự gắn `Secure` cho cookie phiên |
| `ZALO_PC_APP_PIN` / `ZALO_PC_APP_PIN_HASH` | rỗng (tắt) | PIN riêng tư bảo vệ API khi khóa |
| `ZALO_PC_UI` | bật | Đặt `0` để tắt giao diện web nhúng |
| `FFMPEG_BIN` | `ffmpeg` | Đường dẫn tệp thực thi FFmpeg do quản trị chỉ định |

Lưu trữ nội bộ tạo thư mục dữ liệu với quyền `0700`, các tệp bí mật/phiên với quyền `0600` theo cơ chế ghi thay thế nguyên tử; cookie phiên ứng dụng sinh ngẫu nhiên 32 byte và chỉ lưu bản băm SHA-256 trên đĩa.

## Chạy bằng Docker / Docker Compose

Container có sẵn `ffmpeg`, `libopus` và `entrypoint` tự động `chown 10001:10001 /data` rồi hạ quyền xuống người dùng không đặc quyền `zalo` (`10001:10001`). Nếu bỏ trống cả `ZALO_PC_APP_PASSWORD` và `ZALO_PC_APP_PASSWORD_HASH`, container tự sinh mật khẩu ngẫu nhiên ở lần khởi chạy đầu tiên, in một lần vào log và lưu tại `/data/THONG-TIN-DANG-NHAP.txt`.

HTTPS và chuyển hướng trình duyệt đều bật mặc định, kể cả Docker: mở `http://<máy>:<cổng>/` hoặc `/login` từ LAN sẽ nhận `308` sang `https://` trên **cùng host và cổng**, giữ nguyên đường dẫn và query. Lần đầu trình duyệt sẽ yêu cầu bạn tin cậy chứng chỉ tự ký; chứng chỉ được lưu trong `<data>/tls` và dùng lại. Để tên máy/IP có trong chứng chỉ, đặt `ZALO_PC_TLS_NAMES=ralo.lan,192.168.1.20` **trước lần sinh chứng chỉ đầu tiên**; đổi biến này không tự thay chứng chỉ đã lưu. Nếu đã có chứng chỉ, hãy sao lưu rồi chủ động cấp lại chứng chỉ theo quy trình vận hành của bạn.

Chỉ GET có `Accept: text/html` được xét chuyển hướng; API `/api/*` (kể cả xem/tải tệp), webhook, SSE/WebSocket, fetch/XHR, yêu cầu có `X-Ingress-Path` và nguồn loopback `127.0.0.1`/`::1` vẫn giữ HTTP. Sau khi trang mở qua HTTPS, các liên kết tệp tương đối của WebUI cũng dùng HTTPS. URL API HTTP được gọi trực tiếp vẫn là HTTP. App macOS tải từ `http://127.0.0.1` tiếp tục hoạt động như cũ. Cookie phiên trả qua TLS tự gắn `Secure`; sau khi chuyển sang HTTPS có thể cần đăng nhập lại một lần. Home Assistant vẫn có thể gọi API HTTP. Đặt `ZALO_PC_HTTPS_REDIRECT=0` trong `.env` để tắt riêng chuyển hướng; `ZALO_PC_HTTPS=0` tắt cả HTTPS lẫn chuyển hướng. Reverse proxy kết thúc TLS cần gửi `X-Ingress-Path` khi dùng HA ingress, hoặc tắt chuyển hướng tại backend để tránh vòng chuyển hướng.

> Vì kho `Ralo` là **riêng tư**, trước khi kéo ảnh `ghcr.io/tritue2011/zalo-rs:latest` cần đăng nhập GHCR bằng token có quyền `read:packages` (`docker login ghcr.io`), hoặc tự dựng ảnh cục bộ bằng `docker build -t ghcr.io/tritue2011/zalo-rs:latest .`.

### 1. Chạy bằng `docker run`

```bash
docker run -d \
  --name zalo-rs \
  --restart unless-stopped \
  --init \
  -p 127.0.0.1:8080:8080 \
  -v zalo-rs-data:/data \
  -e ZALO_PC_HOST=0.0.0.0 \
  -e ZALO_PC_PORT=8080 \
  -e ZALO_PC_APP_USER=admin \
  -e ZALO_PC_APP_PASSWORD_HASH='<hash-pbkdf2-sha256>' \
  -e ZALO_PC_WEBHOOK_URL='' \
  -e ZALO_PC_CALL_CLIENT=auto \
  -e ZALO_PC_UI=1 \
  ghcr.io/tritue2011/zalo-rs:latest
```

### 2. Chạy bằng `docker-compose.yml`

Kho đã có sẵn tệp [`docker-compose.yml`](docker-compose.yml) ở thư mục gốc. Cấu hình `docker-compose.yml` cụ thể:

```yaml
services:
  zalo-rs:
    image: ghcr.io/tritue2011/zalo-rs:latest
    container_name: zalo-rs
    ports:
      # Chỉ mở loopback; đổi thành "8080:8080" nếu Home Assistant ở máy khác trong mạng LAN.
      - "127.0.0.1:8080:8080"
    volumes:
      - zalo-rs-data:/data
    environment:
      ZALO_PC_APP_USER: "${ZALO_PC_APP_USER:-admin}"
      ZALO_PC_APP_PASSWORD: "${ZALO_PC_APP_PASSWORD:-}"
      # ZALO_PC_APP_PASSWORD_HASH: "${ZALO_PC_APP_PASSWORD_HASH:-}"
      ZALO_PC_WEBHOOK_URL: "${ZALO_PC_WEBHOOK_URL:-}"
      ZALO_PC_HOST: "0.0.0.0"
      ZALO_PC_PORT: "8080"
      ZALO_PC_HTTPS: "${ZALO_PC_HTTPS:-1}"
      ZALO_PC_HTTPS_REDIRECT: "${ZALO_PC_HTTPS_REDIRECT:-1}"
      ZALO_PC_TLS_NAMES: "${ZALO_PC_TLS_NAMES:-}"
      ZALO_PC_CALL_CLIENT: "auto"
      ZALO_PC_UI: "1"
    restart: unless-stopped
    init: true
    mem_limit: 512m
    memswap_limit: 512m
    cpus: "1.5"
    pids_limit: 256

volumes:
  zalo-rs-data:
```

Khởi chạy và cập nhật:

```bash
docker compose up -d
docker compose logs -f zalo-rs
```

## Add-on Home Assistant (kho riêng tư + token GitHub)

> **Quan trọng:** Kho `Ralo` là **kho RIÊNG TƯ (private)** — khác với `tele-rust` (công khai, không cần token). Để cài đặt và chạy add-on trên Home Assistant, bạn **bắt buộc phải có token GitHub chỉ đọc (`github_token`)** ở lần khởi chạy đầu tiên.

- **Cơ chế hoạt động (giống `zalo_calling`):** Add-on khai báo ảnh khởi động công khai `ghcr.io/tritue2011/zalo-rs-loader` (không chứa mã nguồn/nhị phân riêng). Ở lần khởi động đầu, loader dùng `github_token` (`password(20,255)`, quyền `Contents: Read-only` vào kho `TriTue2011/Ralo`) để tải bản chạy về lưu trong `/data` (có thể ghim phiên bản qua `app_version`, để trống = bản theo add-on, `latest` = bản mới nhất).
- **Khi token hết hạn:** Sau lần tải đầu tiên, nếu token hết hạn hoặc bị thu hồi, add-on **vẫn khởi động và chạy bình thường** bằng bản đã lưu trên đĩa; chỉ khi cần cập nhật lên phiên bản mới mới cần cấp lại token còn hạn.
- **Hướng dẫn chi tiết:** Xem cách tạo token Fine-grained PAT, cách thêm kho add-on và bảng ánh xạ toàn bộ tuỳ chọn cấu hình trong [`addon/zalo-rs/DOCS.md`](addon/zalo-rs/DOCS.md) và [`addon/zalo-rs/README.md`](addon/zalo-rs/README.md).

## Kiểm thử hợp đồng

Kiểm hợp đồng HTTP (dùng thư viện chuẩn Python, chạy với tài khoản thử và máy chủ giả lập hoặc môi trường cô lập):

```bash
python3 tests/contract/kiem_hop_dong.py http://127.0.0.1:8080 TEST_USER TEST_PASSWORD
```

Các kịch bản hộp đen `tests/contract/thu_*.sh` mặc định chạy Docker cục bộ trên mã đã dựng và có thể cấu hình qua biến môi trường:

| Biến | Mặc định | Ý nghĩa |
| --- | --- | --- |
| `ZRS_TEST_HOST` | kế thừa `ZRS_BUILD_HOST` | Host SSH chạy container kiểm thử (rỗng = cục bộ) |
| `ZRS_TEST_DIR` | gốc repo (cục bộ) / `/tmp/zalo-rs-build` (từ xa) | Thư mục chứa nhị phân và mã nguồn |
| `ZRS_TEST_IMAGE` | `zrs-m4b-builder:1.90-opus` | Ảnh Docker dùng cho phép thử |
| `ZRS_TEST_PORT` | `8099` | Cổng HTTP thử nghiệm trên loopback |
| `ZRS_TEST_URL` | `http://127.0.0.1:$ZRS_TEST_PORT` | URL cơ sở truyền cho script kiểm hợp đồng |
| `ZRS_TEST_UDP_PORT` | `14200` / `14201` | Cổng UDP thử nghiệm cho `thu_m4b.sh` và `thu_m5.sh` |

## Ralo Client

Ứng dụng máy khách thuần kết nối tới máy chủ Ralo từ xa cho macOS, Windows và Android (chỉ dùng mic, loa và camera cục bộ của máy khách). Xem thiết kế, đối chiếu luồng media và hướng dẫn dựng tại [`docs/RALO-CLIENT.md`](docs/RALO-CLIENT.md) và mã nguồn tại [`clients/`](clients/).

## Tài liệu

- [Hợp đồng HTTP và biến môi trường](docs/HOP-DONG.md)
- [Bản đồ giao thức](docs/BAN-DO-GIAO-THUC.md)
- [Ralo Client (thiết kế và hướng dẫn dựng)](docs/RALO-CLIENT.md)
