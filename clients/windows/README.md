# Ralo Client cho Windows (`ralo-client-win`)

Ứng dụng desktop nhẹ chạy WebView2 (`tao` + `wry` + `muda`), kết nối tới máy chủ Ralo do người dùng nhập.

## Yêu cầu khi chạy trên Windows

- Windows 10/11 (x64).
- **Microsoft Edge WebView2 Runtime**:
  - Windows 11 đã cài sẵn.
  - Windows 10 thường đã có qua Windows Update; nếu thiếu, tải **Evergreen Standalone Installer** từ Microsoft.
- **Lưu ý gọi thoại/video (`getUserMedia`)**: WebView2 chặn truy cập micro/camera trên địa chỉ `http://` không phải `localhost`. Nên dùng `https://` cho máy chủ Ralo nếu cần gọi thoại/video.
- Hồ sơ trình duyệt (cookie, phiên đăng nhập) lưu tại `%LOCALAPPDATA%\Ralo\WebView2`; địa chỉ máy chủ lưu tại `%APPDATA%\Ralo\client.json`.

## Cách biên dịch (build)

### 1. Biên dịch trực tiếp trên Windows (MSVC — khuyến nghị)

Yêu cầu Rust >= 1.90 và Visual Studio Build Tools (Desktop development with C++):

```powershell
cd clients\windows
cargo test
cargo build --release
```

Nhị phân đầu ra: `clients\windows\target\release\ralo-client-win.exe`.

> Gợi ý: nếu muốn nhúng icon `assets\app.ico` vào file `.exe`, có thể dùng `winresource` trong `build.rs` ở môi trường build phát hành; icon cửa sổ đã được nhúng sẵn từ `assets\app-icon.png`.

### 2. Cross-compile từ Linux/macOS bằng `cargo-xwin` (MSVC ABI)

```bash
rustup target add x86_64-pc-windows-msvc
cargo install cargo-xwin
cd clients/windows
cargo xwin build --release --target x86_64-pc-windows-msvc
```

Nhị phân đầu ra: `clients/windows/target/x86_64-pc-windows-msvc/release/ralo-client-win.exe`.

### 3. Cross-compile từ Linux bằng `x86_64-pc-windows-gnu`

```bash
# Ubuntu/Debian: cài mingw-w64
sudo apt-get install -y mingw-w64
rustup target add x86_64-pc-windows-gnu
cd clients/windows
cargo build --release --target x86_64-pc-windows-gnu
```

Nhị phân đầu ra: `clients/windows/target/x86_64-pc-windows-gnu/release/ralo-client-win.exe`.

### 4. Chạy unit test phần logic thuần trên Linux/macOS

```bash
cd clients/windows
cargo test
```
