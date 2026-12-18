# Ralo Client — Kiến trúc, đối chiếu luồng thiết bị (B1) và hướng dẫn dựng

Tài liệu này mô tả thiết kế ứng dụng máy khách thuần (**Ralo Client**) cho macOS, Windows và Android kết nối tới một máy chủ Ralo từ xa, cùng kết quả đọc mã nguồn (B1) phân tách rạch ròi giữa thiết bị **máy khách** và thiết bị/tự động hóa **máy chủ**.

---

## 1. B1 — Đọc mã nguồn chứng minh luồng thiết bị cuộc gọi thoại/video (máy khách vs máy chủ)

### 1.1. Mic máy khách (thoại đi)

Luồng thu âm từ micro trên máy đang mở giao diện hoạt động hoàn toàn tại phía máy khách qua Web Audio API và đẩy PCM thô lên máy chủ theo từng khung 40 ms:

1. **Khởi tạo & lấy quyền micro:** `startBrowserMic` trong `static/zalo/app.js` (`L15166`, `L15185–15308`) kiểm tra ngữ cảnh bảo mật (`micInsecure()`, tức `window.isSecureContext === false`), gọi `getMedia("mic", ...)` qua `navigator.mediaDevices.getUserMedia` với cấu hình `channelCount: 1`, `echoCancellation: true`, `noiseSuppression: true`, `autoGainControl: true`, rồi tạo `AudioContext`.
2. **AudioWorklet lấy mẫu lại (ưu tiên):** Nạp `static/zalo/mic-worklet.js` (`L2–76`), khởi tạo `AudioWorkletNode(ctx, "ralo-mic-processor")` (`RaloMicProcessor`). Hàm `resampleTo16kInt16` lấy mẫu lại về **16 kHz PCM16** theo khối `MIC_CHUNK = 640` mẫu (40 ms = **1280 byte**/khung).
3. **Fallback `ScriptProcessorNode`:** Khi trình duyệt/WebView không có `AudioWorklet`, `static/zalo/app.js:15283–15299` dùng `ctx.createScriptProcessor(1024, 1, 1)` để hạ tần số lấy mẫu bằng trung bình các mẫu về 16 kHz và cắt khối `640` mẫu.
4. **Truyền lên máy chủ không dồn hàng đợi:** `sendMicChunk` (`static/zalo/app.js:15221–15242`) chỉ giữ **1 yêu cầu đang bay (`inflight`)** và **1 khung mới nhất chờ kế tiếp (`queued`)** để tránh dồn trễ, gửi `POST /api/call/audio/in/<call_id>` với thân nhị phân PCM16.
5. **Xử lý ở backend:**
   - `audio_in` (`src/rest/call_api.rs:294–332`) xác thực phiên, đọc tối đa 64.000 byte và gọi `CallService::send_pcm`.
   - `CallService::send_pcm` (`src/calls/service.rs:3693–3712`) ghép phần dư, chia theo bội số `640` byte và đẩy xuống `MediaTransport::send_pcm`.
   - `UdpMedia::send_pcm` (`src/calls/udp.rs:767–783`) giới hạn hàng đợi ở ~160 ms (bỏ khung mới dư qua `browser_pcm_room` thay vì báo lỗi làm ngắt mic) rồi gửi `audio::PcmFrame` vào kênh `pcm_tx` để mã hóa Opus/SRTP phát sang đầu dây bên kia.

### 1.2. Loa máy khách (thoại đến)

1. **Khởi tạo phát độ trễ thấp:** `startListen` → `startListenWithSink` (`static/zalo/app.js:15311–15374`) lấy `a.media.audio_token` từ cuộc gọi đang hoạt động và gọi `LowLat.output("/api/call/audio/out/" + tok, { sinkId, ... })`.
2. **Web Audio (`LowLat`) & chọn loa đích:** `static/zalo/lowlat.js:8, 17–97` mở `AudioContext({ latencyHint: "interactive" })`, gắn loa đích bằng `ctx.setSinkId(hooks.sinkId)` nếu có, đọc luồng WAV theo `ReadableStream`, giữ mục tiêu đệm `LEAD = 0.06` s và bỏ khung khi hàng đợi vượt `MAX_QUEUE = 0.35` s.
3. **Fallback `<audio>`:** Khi trình duyệt không đạt `LowLat.supported()`, `static/zalo/app.js:15339–15353` tạo `new Audio()`, gán `src = "/api/call/audio/out/" + tok` và gọi `el.setSinkId(sinkId)` nếu trình duyệt hỗ trợ.
4. **Backend phát luồng WAV:** `GET /api/call/audio/out/{token}` (`src/rest/call_api.rs:256–292`, hàm `audio_out`) đăng ký kênh audio qua `subscribe_audio(&token)`, gửi header WAV 16 kHz mono (`wav_header()` ở `src/calls/audio.rs:227–231`) rồi định kỳ 20 ms rút khung từ `AudioPlayout::next_frame` (`src/calls/audio.rs:143–201`, cùng module xử lý kênh loa tại `src/calls/audio.rs:143–231`).

### 1.3. Camera & luồng video máy khách

1. **Phát camera máy khách đi:**
   - `startBrowserCam` (`static/zalo/app.js:15715–15951`) gọi `getMedia("cam", ...)` qua `navigator.mediaDevices.getUserMedia` (yêu cầu `640×480`, `frameRate` lý tưởng `20`, tối đa `24`).
   - Thông báo cho máy chủ chuyển sang nguồn trình duyệt bằng `POST /api/call/video` với `{ call_id, action: "start", target: "video", camera_url: "browser" }` (`static/zalo/app.js:15751`).
   - Gắn `stream` vào phần tử `<video>`, vẽ lên `<canvas>` (`W = 640`), mã hóa JPEG (`0.65`) và gửi `POST /api/call/video/in/<call_id>` với `Content-Type: image/jpeg` theo chu kỳ `1000 / 20` ms (**20 fps**), chỉ giữ một request đang bay (`busy`).
   - **Backend nhận khung JPEG:** `call_api::video_in` (`src/rest/call_api.rs:334–378`) → `CallService::video_in` (`src/calls/service.rs:3714–3719`) → `BrowserCamFeed::push` (`src/calls/browser_cam.rs:37–54`, kiểm tra SOI/EOI JPEG và giới hạn tốc độ) → `BrowserCamFeed::feed` (`src/calls/browser_cam.rs:74–92`) ghi luồng MJPEG ở 20 fps vào `stdin` (`pipe:0`) của tiến trình `ffmpeg` (`src/calls/source.rs:590–593`).
2. **Nhận video từ đầu dây bên kia về:**
   - `videoView` (`static/zalo/app.js:16942–17093`) ưu tiên kết nối WebSocket `/api/call/video/ws` qua `VideoWs.attach` (`static/zalo/video-ws.js:115–301`), sử dụng `VideoDecoder` (WebCodecs) giải mã H.264 trực tiếp lên `<canvas>`.
   - Nếu WebCodecs/WebSocket không khả dụng, lỗi hoặc quá thời gian chờ giải mã, tự động fallback sang luồng MJPEG `/api/call/video/view` và tiếp tục fallback sang chế độ ảnh tĩnh định kỳ `/api/call/video/snapshot` (`static/zalo/app.js:17025–17091`).

### 1.4. Liệt kê & ghi nhớ thiết bị cục bộ trên máy khách

- **Liệt kê thiết bị:** `listDevices` (`static/zalo/app.js:15501–15515`) gọi `navigator.mediaDevices.enumerateDevices()` để tách `audioinput` (`mic`), `videoinput` (`cam`) và `audiooutput` (`spk`).
- **Lưu lựa chọn theo trình duyệt/WebView:** Lưu `deviceId` vào `localStorage` qua `DEV_KEY` (`zalo-dev-mic`, `zalo-dev-cam`, `zalo-dev-spk`) và nhãn thiết bị vào `DEV_LABEL_KEY` (`zalo-dev-mic-label`, `zalo-dev-cam-label`, `zalo-dev-spk-label`) tại `static/zalo/app.js:15378–15380`.
- **Kiểm tra hỗ trợ chọn loa đầu ra:** `supportsSpeakerSinkSelect` (`static/zalo/app.js:17134–17141`) kiểm tra `setSinkId` trên `AudioContext.prototype` (khi bật `LowLat`) hoặc `HTMLMediaElement.prototype` / `Audio.prototype`.

### 1.5. Các điểm thuộc MÁY CHỦ cần ẩn/chặn trên Ralo Client

Khi chạy với tư cách **Ralo Client** (kết nối từ máy cá nhân vào máy chủ Ralo từ xa), mọi thiết bị phần cứng gắn trên máy chủ, cấu hình tự động hóa nhà thông minh, trợ lý tự trả lời và các thao tác quản trị máy chủ phải được ẩn khỏi giao diện và không kích hoạt nhầm:

| Nhóm cần ẩn/chặn | Thành phần mã nguồn / Route liên quan | Lý do trên Ralo Client |
| --- | --- | --- |
| **Tự kích hoạt mic/loa/camera phía máy chủ** | `CallService::auto_media_devices` (`src/calls/service.rs:3339–3387`), `start_home_camera_if_configured` (`src/calls/service.rs:2765–2804`), `auto_video_on_request` (`src/calls/service.rs:1450–1469`), `call_options` (`src/rest/call_api.rs:1049–1061`), `defaults()` (`src/calls/devices.rs:5–10`) | Tránh việc nhận/gọi cuộc gọi trên máy khách lại tự mở mic/loa/camera gắn trên máy chủ hoặc tự gửi luồng media máy chủ. |
| **Nguồn RTSP / HTTP / RTMP / tệp máy chủ & cài đặt thiết bị máy chủ** | `Source::parse` & `Input::prepare` (`src/calls/source.rs:40–75, 582–647`), `GET/POST /api/settings/devices` (`src/rest/call_api.rs:1121–1148`) | Nguồn mạng/tệp này chạy bằng `ffmpeg` trên máy chủ, không phải thiết bị cục bộ của người dùng Ralo Client. |
| **Tích hợp Home Assistant & TTS trên máy chủ** | `GET/POST /api/settings/ha_devices` (`src/rest/call_api.rs:1149–1164`), `GET/POST /api/webhooks*` (`src/rest/receive.rs:1108–1122`, `POST /api/webhooks/test`), `POST /api/call/say` (`src/rest/call_api.rs:1063–1119`), `src/ha_ingress.rs` | Chỉ phục vụ tự động hóa Home Assistant và phát âm thanh TTS từ máy chủ. |
| **Tự động hóa / AI & tự trả lời** | `GET/POST/PUT/DELETE /api/ai/*` (`src/rest.rs:363–378`, `src/rest/ai_api.rs`, `src/rest/ai_autoreply_api.rs`) và nhóm `*_auto_reply` trên `/api/svc/*` (`get_auto_reply_list`, `create_auto_reply`, `update_auto_reply`, `delete_auto_reply` trong `src/rest/svc_mobile_extra.rs`) | Ralo Client đóng vai trò máy khách liên lạc cá nhân thuần, không cấu hình bot/AI tự trả lời. |
| **Thăm dò thiết bị phần cứng của máy chủ macOS** | `GET /api/desktop/devices` (`src/rest/desktop_api.rs:232–240`) | Trả về thiết bị âm thanh/hình ảnh của máy chạy tiến trình máy chủ macOS (`system_profiler`), không phải của máy khách từ xa. |
| **Chuyển chế độ Web/PC/Điện thoại của phiên máy chủ** | `GET/POST /api/account/{uid}/mode` (`src/rest.rs:225`, `src/rest/account_mode.rs`), `POST /api/accounts/mobile`, `POST /api/accounts/mobile/login` (`src/rest.rs:226–227`) | Thay đổi chế độ phiên trên máy chủ là thao tác quản trị hệ thống, dễ làm mất phiên hiện hữu nếu bấm nhầm từ máy khách. |

---

## 2. Thiết kế Ralo Client

### 2.1. Định danh ứng dụng & cờ nhận diện

- **Tên hiển thị:** `Ralo`
- **Gói Android / Apple Bundle ID:** `io.github.tritue2011.ralo`
- **Ba lớp cờ nhận diện Ralo Client:**
  1. **Header `User-Agent`:** chứa token `RaloClient/<phiên-bản>` (ví dụ `RaloClient/0.2.52`).
  2. **API trạng thái ứng dụng:** `GET /api/app/status` trả thêm trường `"client": true` khi phiên kết nối được nhận diện là Ralo Client.
  3. **DOM giao diện:** gắn thuộc tính `data-ralo-client="1"` trên phần tử `<html>` để CSS/JS ẩn các bảng thiết bị máy chủ, Home Assistant, AI/tự động hóa, chế độ phiên và chỉ giữ lại luồng mic/loa/camera cục bộ của máy khách.

### 2.2. Lưu trữ cấu hình & dữ liệu WebView theo nền tảng

| Nền tảng | Vị trí cấu hình máy khách | Lưu trữ phiên / WebView |
| --- | --- | --- |
| **macOS** (`RaloClient`) | `$RALO_CLIENT_DATA_DIR/client.json` hoặc mặc định `~/Library/Application Support/Ralo/client.json` | Dữ liệu WebKit/cookie cục bộ theo ứng dụng |
| **Windows** | `%APPDATA%\Ralo\client.json` | Hồ sơ WebView2 tại `%LOCALAPPDATA%\Ralo\WebView2` |
| **Android** | `SharedPreferences` riêng của ứng dụng | Cookie phiên WebView quản lý qua `CookieManager` |

### 2.3. Đăng nhập, phiên cookie & yêu cầu TLS

- **Xác thực phiên:** Sử dụng luồng đăng nhập tiêu chuẩn `POST /api/app/login` để nhận cookie phiên `HttpOnly`.
- **Kết nối `https://domain` (khuyến nghị):**
  - Mã hóa đầu cuối trên đường truyền Internet/LAN.
  - **Bắt buộc** để ngữ cảnh bảo mật (`window.isSecureContext`) hợp lệ, giúp `navigator.mediaDevices.getUserMedia` (mic & camera máy khách) hoạt động ổn định trong WebView trên mọi nền tảng.
- **Kết nối `http://ip:cổng` trong mạng LAN:**
  - Chỉ dùng để thử nghiệm/truy cập nội bộ khi chưa có TLS.
  - Ứng dụng phải hiển thị **cảnh báo kết nối không mã hóa** và lưu ý rõ việc trình duyệt/WebView có thể **chặn `getUserMedia` (mic/camera)** trên origin `http://` không phải `localhost`/`127.0.0.1`.

### 2.4. Tách biệt với ứng dụng máy chủ macOS hiện có

- Nhị phân `zalo-rs-macos` (`src/bin/macos_app.rs`, bật bằng feature `macos-app`) mặc định khởi chạy cả máy chủ HTTP axum nhúng và cửa sổ `WKWebView` trên cùng tiến trình.
- Khi kích hoạt chế độ máy khách bằng tham số `--client` hoặc biến môi trường `RALO_CLIENT=1`, ứng dụng bỏ qua máy chủ nhúng cục bộ và mở trực tiếp cửa sổ kết nối tới URL máy chủ Ralo đã cấu hình trong `client.json`.

---

## 3. Hướng dẫn dựng & chạy (macOS, Windows, Android)

> **Trạng thái kiểm chứng hiện tại (bắt buộc lưu ý):**
> - **CHƯA dựng thử trên Mac** (môi trường hiện tại không phải macOS).
> - **CHƯA dựng được `.exe` / `.apk` trong hộp cát Linux** do thiếu toolchain đích (Windows MSVC/WebView2 SDK và Android SDK/Gradle + truy cập mạng tải phụ thuộc).
> - **CHƯA kiểm trên thiết bị thật** (macOS, Windows, điện thoại Android).

### 3.1. macOS (`--client` / `RALO_CLIENT=1`)

Thực hiện trên máy macOS có Rust 1.90+ (`edition = "2024"`) và Xcode Command Line Tools:

```bash
# Biên dịch bản chạy nhị phân macOS (feature macos-app trong Cargo.toml)
cargo build --release --features macos-app --bin zalo-rs-macos

# Chạy ở chế độ Ralo Client (một trong hai cách)
./target/release/zalo-rs-macos --client
# hoặc
RALO_CLIENT=1 ./target/release/zalo-rs-macos
```

- Tùy chọn đổi thư mục lưu cấu hình máy khách:

```bash
RALO_CLIENT=1 RALO_CLIENT_DATA_DIR="$HOME/Library/Application Support/Ralo" ./target/release/zalo-rs-macos
```

- Khi chưa cấu hình máy chủ, ứng dụng đọc/ghi cấu hình vào `$RALO_CLIENT_DATA_DIR/client.json` (mặc định `~/Library/Application Support/Ralo/client.json`).
- **Tình trạng:** **CHƯA dựng thử trên Mac** và **CHƯA kiểm trên thiết bị thật**.

### 3.2. Windows (`.exe` + WebView2)

Thực hiện trên máy Windows 10/11 có Visual Studio Build Tools (MSVC), WebView2 Runtime/SDK và Rust toolchain (hoặc trình dựng tương ứng trong thư mục `clients/` khi tích hợp đầy đủ):

- **Thư mục mã nguồn máy khách:** `clients/` (dành cho lớp vỏ desktop Windows WebView2 và Android).
- **Cấu hình & dữ liệu khi chạy:**
  - Tệp cấu hình máy chủ/tùy chọn: `%APPDATA%\Ralo\client.json`
  - Hồ sơ trình duyệt nhúng WebView2: `%LOCALAPPDATA%\Ralo\WebView2`
- **Yêu cầu khi chạy gọi thoại/video:** Cần cấp quyền Micro/Camera cho ứng dụng trong Windows Privacy Settings và kết nối máy chủ qua `https://domain` để `getUserMedia` hoạt động ổn định.
- **Tình trạng:** **CHƯA dựng được `.exe` trong hộp cát Linux thiếu toolchain** và **CHƯA kiểm trên thiết bị thật**.

### 3.3. Android (`.apk`)

Thực hiện trên máy có Android SDK, JDK và Gradle (hoặc Android Studio), dựng từ dự án Android trong `clients/`:

- **Định danh gói (`applicationId`):** `io.github.tritue2011.ralo`
- **Quyền runtime cần có trên thiết bị:** `INTERNET`, `RECORD_AUDIO` (micro), `CAMERA` (camera), `MODIFY_AUDIO_SETTINGS` (định tuyến âm thanh).
- **Lưu trữ khi chạy:**
  - URL máy chủ & tùy chọn máy khách trong `SharedPreferences` riêng của ứng dụng.
  - Phiên đăng nhập (`/api/app/login`) lưu bằng `CookieManager` của Android WebView.
- **Yêu cầu khi chạy gọi thoại/video:** Dùng `https://domain` với chứng chỉ tin cậy trên Android; WebView trên Android từ chối `getUserMedia` nếu mở bằng `http://ip:cổng` qua mạng LAN.
- **Tình trạng:** **CHƯA dựng được `.apk` trong hộp cát Linux thiếu toolchain** và **CHƯA kiểm trên thiết bị thật**.
