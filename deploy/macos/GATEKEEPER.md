# Hướng dẫn mở Ralo trên macOS khi gặp cảnh báo Gatekeeper

> **Lưu ý phát hành:** Ralo hiện được dựng trên GitHub Actions **không cần tài khoản Apple Developer**, nên bản phát hành mặc định là bản **chưa ký số / chưa công chứng** Apple: tên tệp mang hậu tố `-unsigned` và kèm tệp `GATEKEEPER.md` này. Chỉ khi kho được cấu hình đủ secrets ký số và công chứng Apple thì bản phát hành mới **không** có hậu tố `-unsigned` và **không** kèm tệp này.

## Vì sao macOS Gatekeeper chặn bản dựng?

Bản chưa ký số / chưa công chứng Apple (nhận biết qua hậu tố `-unsigned` trong tên artifact, tệp `.tar.gz`, `.dmg` và sự hiện diện của `GATEKEEPER.md`) chỉ được ký ad-hoc. Khi mở lần đầu, macOS Gatekeeper sẽ hiển thị thông báo kiểu:
- *"Ralo" Not Opened — Apple could not verify "Ralo" is free of malware…* (macOS 15 trở lên), hoặc
- *"Ralo.app cannot be opened because the developer cannot be verified"* (macOS 14 trở về trước), hoặc
- *"Ralo.app is damaged and can't be opened"* (khi tệp được ký ad-hoc và có cờ `com.apple.quarantine` từ trình duyệt).

Đây là **hành vi bình thường của macOS Gatekeeper** đối với ứng dụng chưa công chứng Apple, **không phải tệp bị hỏng**. Bản đã ký Developer ID nhưng chưa công chứng cũng bị chặn y như vậy, nên cũng mang hậu tố `-unsigned`.

## Cách nhận biết bản chưa ký số / chưa công chứng

- Tên artifact / `.tar.gz` / `.dmg` mang hậu tố **`-unsigned`** (ví dụ `ralo-<version>-macos-universal-unsigned.dmg`).
- Bên trong gói `.tar.gz` và `.dmg` có kèm tệp **`GATEKEEPER.md`** này.

## Cách mở ứng dụng (chỉ cần làm 1 lần)

Trước tiên mở tệp `.dmg` và kéo `Ralo.app` vào thư mục `Applications`.

### Cách 1 (macOS 15 Sequoia trở lên): «Vẫn mở» trong Cài đặt hệ thống

Từ macOS 15, Chuột phải → Mở **không còn** vượt qua Gatekeeper. Làm như sau:

1. Mở `Ralo.app` từ `/Applications` một lần. macOS báo không mở được — bấm **Xong** (**Done**), đừng bấm «Chuyển vào Thùng rác».
2. Mở **Cài đặt hệ thống** (**System Settings**) → **Quyền riêng tư & Bảo mật** (**Privacy & Security**).
3. Cuộn xuống mục **Bảo mật** (**Security**): sẽ có dòng *"Ralo" đã bị chặn để bảo vệ máy Mac của bạn*. Bấm **Vẫn mở** (**Open Anyway**).
4. Nhập mật khẩu hoặc dùng Touch ID để xác nhận, rồi bấm **Vẫn mở** (**Open Anyway**) trong hộp thoại hiện ra. Từ các lần sau bạn có thể mở bình thường.

### Cách 2 (macOS 14 Sonoma trở về trước): Mở qua menu ngữ cảnh Finder

1. Trong Finder, tìm `Ralo.app` trong `/Applications`, **Chuột phải** (hoặc giữ phím **Control + bấm**) vào `Ralo.app`.
2. Chọn **Mở** (**Open**).
3. Trong hộp thoại xác nhận hiện ra, bấm **Mở** (**Open**) một lần nữa. Từ các lần sau bạn có thể mở bình thường.

### Cách 3 (mọi phiên bản macOS): Gỡ cờ cách ly (`com.apple.quarantine`) bằng Terminal

Sau khi chép `Ralo.app` vào `/Applications`, mở Terminal và chạy (áp dụng đệ quy cho toàn bộ bundle):

```bash
xattr -dr com.apple.quarantine /Applications/Ralo.app
```

Chỉ gỡ cờ ở riêng thư mục gốc của bundle thì dùng `xattr -d com.apple.quarantine /Applications/Ralo.app`; cách đệ quy ở trên chắc ăn hơn. Nếu giải nén từ `.tar.gz`, làm tương tự với CLI: `xattr -d com.apple.quarantine ./zalo-rs`.

## Kiểm tra chữ ký & trạng thái công chứng trước khi mở

Bạn có thể tự kiểm tra trạng thái chữ ký và Gatekeeper của ứng dụng bằng các lệnh sau:

```bash
# Kiểm tra đánh giá Gatekeeper (bản -unsigned sẽ báo "rejected" — đúng như mong đợi)
spctl --assess -vv /Applications/Ralo.app

# Kiểm tra toàn vẹn chữ ký bên trong bundle (bản ad-hoc vẫn phải đạt)
codesign --verify --deep --strict /Applications/Ralo.app

# Kiểm tra cờ cách ly (quarantine) còn gắn trên bundle hay không
xattr -p com.apple.quarantine /Applications/Ralo.app

# Kiểm tra vé công chứng (staple) gắn trên tệp DMG (chỉ với bản phát hành đã công chứng, không có hậu tố -unsigned)
xcrun stapler validate Ralo.dmg
```
