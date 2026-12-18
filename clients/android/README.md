# Ralo Client cho Android

Ứng dụng Android (Java, `minSdk 26`, `targetSdk 35`) bọc WebView kết nối tới máy chủ Ralo, hỗ trợ cookie đăng nhập bền vững, cấp quyền micro/camera theo đúng origin máy chủ và giữ cuộc gọi chạy nền qua Foreground Service (`CallKeepAliveService`).

## Cấu hình máy chủ & Lưu ý bảo mật

- Lần đầu mở ứng dụng, màn hình cấu hình cho phép nhập địa chỉ máy chủ (`https://...` hoặc `http://...`). Có thể đổi bất cứ lúc nào bằng nút **Đổi máy chủ**.
- **HTTPS vs HTTP LAN**:
  - `http://` chỉ nên dùng trong mạng LAN tin cậy (không được mã hóa), và Android WebView/Chromium chặn `getUserMedia` (micro/camera) trên `http://` không phải `localhost`.
  - Dùng `https://` với chứng chỉ hợp lệ (hoặc chứng chỉ CA tự ký đã cài vào kho CA người dùng trong Cài đặt Android — đã bật trong `res/xml/network_security_config.xml`) để gọi thoại/video.
  - Ứng dụng **không** tự động bỏ qua lỗi SSL (`onReceivedSslError` luôn gọi `handler.cancel()` và hiển thị hướng dẫn).

## Tạo keystore ký bản phát hành (Release)

Không commit file `.keystore`/`.jks` hoặc `keystore.properties` lên Git! Tạo keystore cục bộ bằng `keytool`:

```bash
keytool -genkeypair -v \
  -keystore release.keystore \
  -alias ralo-release \
  -keyalg RSA \
  -keysize 2048 \
  -validity 10000
```

Tạo tệp `clients/android/keystore.properties` (đã nằm trong `.gitignore`):

```properties
storeFile=release.keystore
storePassword=MAT_KHAU_STORE
keyAlias=ralo-release
keyPassword=MAT_KHAU_KEY
```

Nếu không có `keystore.properties`, tác vụ `assembleRelease` sẽ tự fallback về khóa debug để tiện thử nghiệm cục bộ.

## Biên dịch APK bằng Gradle

Yêu cầu JDK 17+ và Android SDK (API 35, Build Tools 35.x):

```bash
cd clients/android

# Bản debug
gradle assembleDebug

# Bản release (ký bằng keystore.properties nếu có)
gradle assembleRelease
```

Hoặc nếu đã tạo Gradle wrapper (`gradle wrapper`):

```bash
./gradlew assembleDebug
./gradlew assembleRelease
```

Đầu ra APK:
- `clients/android/app/build/outputs/apk/debug/app-debug.apk`
- `clients/android/app/build/outputs/apk/release/app-release.apk`

## Kiểm tra APK sau khi dựng

Xác thực chữ ký APK bằng `apksigner`:

```bash
apksigner verify --verbose --print-certs clients/android/app/build/outputs/apk/release/app-release.apk
```

Kiểm tra manifest, `package`, `versionCode`, `versionName`, quyền và SDK bằng `aapt` (hoặc `aapt2`):

```bash
aapt dump badging clients/android/app/build/outputs/apk/release/app-release.apk
```
