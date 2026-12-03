# Mở Ralo trên macOS khi Gatekeeper cảnh báo

Tệp có hậu tố **`-unsigned`** (ví dụ `ralo-<phiên bản>-macos-universal-unsigned.dmg`) là bản dựng **chưa ký số và chưa công chứng Apple**: workflow không có secret ký nào nên chỉ ký ad-hoc. macOS sẽ báo «không thể xác minh nhà phát triển» hoặc «đã hỏng». Đây là cơ chế Gatekeeper, tệp không hỏng.
Bản đã ký và công chứng thì không có hậu tố này.

## Cách mở (chỉ cần làm một lần)

1. Kéo `Ralo.app` vào `/Applications`, rồi mở nó. Hộp thoại cảnh báo hiện ra, bấm **Xong**.
2. Vào **Cài đặt hệ thống → Quyền riêng tư & Bảo mật**, cuộn xuống mục Bảo mật, bấm **Vẫn mở** cạnh dòng nhắc tới Ralo, rồi xác nhận bằng mật khẩu máy.

Từ macOS 15 (Sequoia), mẹo cũ «chuột phải → Mở» không còn vượt được Gatekeeper; chỉ còn đường qua Cài đặt hệ thống như trên (theo thông báo của Apple).

## Hoặc gỡ cờ cách ly bằng Terminal

```sh
xattr -dr com.apple.quarantine /Applications/Ralo.app
```

## Lưu ý

- Các bước trên **chưa được thử trên máy Mac thật** trong lần soạn tài liệu này; tên mục trong Cài đặt có thể khác giữa các bản macOS.
- Thông báo «Ralo muốn dùng camera/micro» là hộp thoại quyền riêng biệt, luôn hỏi người dùng, không liên quan Gatekeeper.
