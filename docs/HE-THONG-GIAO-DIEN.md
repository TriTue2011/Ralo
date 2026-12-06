# Hệ thống giao diện Ralo

Tài liệu quy chuẩn ngôn ngữ thiết kế, biến CSS, hệ thống đo lường và quy tắc tương thích macOS WebKit Safari 15 cho giao diện Ralo WebUI.

## 1. Ngôn ngữ thiết kế & Ánh xạ biến CSS

Chủ đề mặc định mở rộng thêm phong cách **Workspace** (slate đậm + nhấn chàm/nhấn chọn, phân tầng bề mặt rõ nét, thanh bên viên nổi, Cài đặt 2 cột có nhóm mục, thẻ bo lớn viền mảnh), ánh xạ trực tiếp lên bộ biến CSS hiện có của Ralo:

| Nhóm | Biến CSS | Vai trò |
|---|---|---|
| Bề mặt & viền | `--bg`, `--surface`, `--surface-2`, `--hover`, `--line` | Nền tổng thể → bề mặt thẻ/khung → vùng phụ/ô nhập → trạng thái di chuột → viền mảnh phân tách |
| Chữ | `--text`, `--muted` | Văn bản chính và nhãn/chú thích phụ |
| Màu nhấn | `--accent`, `--accent-ink`, `--accent-fg`, `--accent-soft` | Màu nhấn gốc, chữ trên nền nhấn đặc, chữ/biểu tượng nhấn đạt tương phản trên bề mặt, nền nhấn dịu |
| Thanh bên & đầu | `--rail-bg`, `--rail-pill-bg`, `--rail-pill-ink`, `--hdr-a`, `--hdr-b` | Nền thanh điều hướng trái, viên nổi mục đang chọn và màu chữ trên viên, cặp màu dải đầu trang |
| Hội thoại | `--bubble-in`, `--bubble-out` | Nền bong bóng tin nhắn đến và tin nhắn gửi đi |
| Trạng thái | `--ok`, `--warn`, `--bad` | Trạng thái thành công, cảnh báo và lỗi |

## 2. Bo góc, Đổ bóng & Khoảng cách

- **Bo góc:**
  - `--r-card: 1rem` (thẻ nội dung lớn)
  - `--r-ctl: 0.625rem` (nút, ô nhập, điều khiển)
  - `--r-dlg: 1rem` (hộp thoại, bảng nổi)
  - `--r: 0.75rem`, `--r-sm: 0.5rem`, `--r-lg: 1rem` (khối chung)
  - Viên nổi (pill, badge, mục chọn thanh bên): `999px`
- **Đổ bóng phân tầng:**
  - `--elev-1`: tầng thấp (thẻ, nút nổi nhẹ)
  - `--elev-2`: tầng trung (bảng nổi, menu thả xuống)
  - `--elev-3`: tầng cao (hộp thoại, modal)
- **Khoảng cách nhịp 4 px:** chuẩn hóa theo bội số `0.25rem` (4 px) từ `0.25rem`, `0.5rem`, `0.75rem`, `1rem`, `1.25rem` đến `1.5rem` (24 px).

## 3. Cỡ chữ & Phân cấp

- **Họ phông:** `--font` cho giao diện/nội dung; `--mono` cho mã, thông số kỹ thuật và giá trị đơn cách.
- **Thang phân cấp:**
  - Nhãn nhóm mục (Cài đặt, thanh bên): `0.6875rem`, `text-transform: uppercase`, `letter-spacing: 0.06em`
  - Phụ chú / mô tả phụ: `0.7812rem`
  - Nội dung thân: `0.875rem`
  - Tiêu đề thẻ: `0.9688rem`
  - Tiêu đề mục / phần: `1.125rem`

## 4. Chuyển động & Giảm chuyển động

- **Thời lượng & đường cong:** `--dur-fast: 0.15s`, `--dur-base: 0.2s`, `--dur-slow: 0.25s`, `--ease-out`.
- **Biên độ hiệu ứng:** chuyển cảnh `fade`, `slide`, `scale` giữ trong khoảng `0.15s–0.25s`.
- **Giảm chuyển động:** luôn tôn trọng `@media (prefers-reduced-motion: reduce)` để tắt `animation` và `transition` trên `*:not(.sticker-sprite), *::before, *::after`, đồng thời **giữ nguyên** `.sticker-sprite` để nhãn dán động vẫn chạy đúng.

## 5. Quy tắc macOS WebKit Safari 15 & Tiếp cận (WCAG AA)

1. **Không `color-mix()` trần:** tuyệt đối không viết `color-mix(...)` ngoài `@supports (color: color-mix(in srgb, red 50%, blue))`. Mọi biến màu trong CSS phải có giá trị hex dự phòng ngay phía trước; phần tính động trong JS dùng phép trộn hex trực tiếp.
2. **Hiệu ứng kính mờ:** mọi khai báo `backdrop-filter` bắt buộc đi kèm tiền tố `-webkit-backdrop-filter` ở ngay trước đó.
3. **Cô lập `:focus-visible`:** không gộp `:focus-visible` chung danh sách selector với các pseudo-class khác (như `:focus` hay `:hover`), tránh WebKit cũ bỏ qua toàn bộ khối luật khi không nhận diện được một selector trong danh sách.
4. **Độ tương phản WCAG AA ≥ 4.5:1:** toàn bộ cặp chữ/nền (`--text`/`--bg`, `--text`/`--surface`, `--text`/`--bubble-in`, `--bubble-out-ink`/`--bubble-out`, `--accent-ink`/`--accent`, `--muted`/`--surface`, chữ mention trên bong bóng) phải đạt tỷ lệ tương phản tối thiểu `4.5:1` trên cả bảng màu tĩnh lẫn khi ghép động với 7 màu nhấn.
