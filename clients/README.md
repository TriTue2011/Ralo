# Ralo Clients (macOS / Windows / Android)

Thư mục này chứa các ứng dụng khách (client) đa nền tảng cho máy chủ Ralo.

## Tổng quan các nền tảng

| Nền tảng | Vị trí / Cách dựng | Công nghệ | Lưu cấu hình & Cookie |
| :--- | :--- | :--- | :--- |
| **macOS** | Gói gốc trong kho (`--features macos-app`, workflow `.github/workflows/macos.yml`) | `tao` + `wry` (WKWebView) + `muda` + `tray-icon` | `~/Library/Application Support/` |
| **Windows** | `clients/windows/` (`ralo-client-win`) | `tao` + `wry` (WebView2) + `muda` | `%APPDATA%\Ralo\client.json` & `%LOCALAPPDATA%\Ralo\WebView2` |
| **Android** | `clients/android/` (`io.github.tritue2011.ralo`) | Android WebView + `CallKeepAliveService` | `SharedPreferences` (`ralo_client_prefs`) & `CookieManager` |

## Sử dụng chung (Windows & Android)

1. Mở ứng dụng lần đầu và nhập địa chỉ máy chủ Ralo (ví dụ `https://ralo.example.com`).
2. Dùng nút/menu **Đổi máy chủ** bất cứ lúc nào để chuyển sang máy chủ khác.
3. Đăng nhập được lưu bền vững trong hồ sơ WebView2 (Windows) hoặc `CookieManager` (Android).
4. Liên kết ngoài được mở bằng trình duyệt mặc định của hệ thống; các trang ngoài origin máy chủ không được cấp quyền micro/camera.

## Giới hạn & Lưu ý bảo mật

- **Gọi thoại/video (`getUserMedia`) trên `http://`**: Cả WebView2 (Windows) và Android WebView/Chromium đều chặn `getUserMedia` (micro/camera) trên địa chỉ `http://` không phải `localhost`. Ngoài ra `http://` trong mạng LAN không được mã hóa. Hãy cấu hình `https://` cho máy chủ Ralo nếu cần gọi thoại/video.
- **Chứng chỉ SSL/TLS**:
  - Windows (WebView2) và Android không tự động bỏ qua lỗi SSL tự ký không tin cậy.
  - Trên Android, người dùng có thể cài chứng chỉ CA nội bộ vào kho chứng chỉ người dùng trong *Cài đặt hệ thống* (đã hỗ trợ qua `network_security_config.xml`), hoặc dùng chứng chỉ công khai hợp lệ (Let's Encrypt).
- **Chữ ký số & Keystore**: Không lưu keystore, mật khẩu hay token phiên trong kho mã nguồn. Xem hướng dẫn tạo keystore cục bộ trong `clients/android/README.md`.

## Đóng gói & Chép bản dựng sang `/opt/claude-c2a/ban-dung-client/`

Sau khi dựng xong bản phát hành trên từng nền tảng, chép tệp cài đặt/nhị phân kèm mã kiểm tra SHA-256 sang thư mục phát hành `/opt/claude-c2a/ban-dung-client/`:

```bash
mkdir -p /opt/claude-c2a/ban-dung-client

# Windows (sau khi dựng release)
cp clients/windows/target/release/ralo-client-win.exe /opt/claude-c2a/ban-dung-client/ralo-client-win-0.2.52.exe

# Android (sau khi dựng & ký release APK)
cp clients/android/app/build/outputs/apk/release/app-release.apk /opt/claude-c2a/ban-dung-client/ralo-client-android-0.2.52.apk

# Tạo tệp .sha256 tương ứng cho mọi bản dựng trong thư mục phát hành
(
  cd /opt/claude-c2a/ban-dung-client
  sha256sum ralo-client-win-0.2.52.exe > ralo-client-win-0.2.52.exe.sha256
  sha256sum ralo-client-android-0.2.52.apk > ralo-client-android-0.2.52.apk.sha256
)
```

(Với macOS, chép `.dmg` hoặc `.app.zip` xuất từ workflow macOS vào cùng thư mục và tạo `.sha256` tương tự.)
