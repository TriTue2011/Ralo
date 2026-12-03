# Hướng dẫn mở Ralo trên macOS khi gặp cảnh báo Gatekeeper

> **Lưu ý phát hành:** Các bản phát hành chính thức đã được ký số Apple Developer và công chứng (notarized) đầy đủ sẽ **không** có hậu tố `-unsigned` trong tên tệp và **không** kèm tệp `GATEKEEPER.md` này.

## Vì sao macOS Gatekeeper chặn bản dựng?

Khi bạn tải một bản dựng phát triển hoặc bản dựng chưa ký số / chưa công chứng Apple (nhận biết qua hậu tố `-unsigned` trong tên artifact, tệp `.tar.gz`, `.dmg` và sự hiện diện của `GATEKEEPER.md`), macOS Gatekeeper sẽ hiển thị thông báo kiểu:
- *"Ralo.app cannot be opened because the developer cannot be verified"* hoặc
- *"Ralo.app is damaged and can't be opened"* (khi tệp được ký ad-hoc và có cờ `com.apple.quarantine` từ trình duyệt).

Đây là **hành vi bình thường của macOS Gatekeeper** đối với ứng dụng chưa công chứng Apple, **không phải tệp bị hỏng**.

## Cách nhận biết bản chưa ký số / chưa công chứng

- Tên artifact / `.tar.gz` / `.dmg` mang hậu tố **`-unsigned`** (ví dụ `ralo-<version>-macos-universal-unsigned.dmg`).
- Bên trong gói `.tar.gz` và `.dmg` có kèm tệp **`GATEKEEPER.md`** này.

## Cách mở ứng dụng (chỉ cần làm 1 lần)

### Cách 1 (khuyên dùng): Mở qua menu ngữ cảnh Finder

1. Kéo `Ralo.app` vào thư mục `/Applications`.
2. Trong Finder, tìm `Ralo.app` trong `/Applications`, **Chuột phải** (hoặc giữ phím **Control + bấm**) vào `Ralo.app`.
3. Chọn **Mở** (**Open**).
4. Trong hộp thoại xác nhận hiện ra, bấm **Mở** (**Open**) một lần nữa. Từ các lần sau bạn có thể mở bình thường.

### Cách 2: Gỡ cờ cách ly (`com.apple.quarantine`) bằng Terminal

Sau khi chép `Ralo.app` vào `/Applications`, mở Terminal và chạy:

```bash
xattr -d com.apple.quarantine /Applications/Ralo.app
```

(Nếu cần áp dụng đệ quy cho toàn bộ bundle: `xattr -dr com.apple.quarantine /Applications/Ralo.app`.)

## Kiểm tra chữ ký & trạng thái công chứng trước khi mở

Bạn có thể tự kiểm tra trạng thái chữ ký và Gatekeeper của ứng dụng bằng các lệnh sau:

```bash
# Kiểm tra đánh giá Gatekeeper
spctl --assess -vv /Applications/Ralo.app

# Kiểm tra toàn vẹn chữ ký bên trong bundle
codesign --verify --deep --strict /Applications/Ralo.app

# Kiểm tra cờ cách ly (quarantine) còn gắn trên bundle hay không
xattr -p com.apple.quarantine /Applications/Ralo.app

# Kiểm tra vé công chứng (staple) gắn trên tệp DMG (nếu là bản phát hành đã công chứng)
xcrun stapler validate Ralo.dmg
```
