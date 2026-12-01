# Báo cáo phiếu RALO-TRIEN-KHAI-1-10 — UI báo cáo vi phạm (P1-4)

- Phiếu: `RALO-TRIEN-KHAI-1-10` (phiếu cha `RALO-TRIEN-KHAI-1`).
- Nền: `nguon/ralo-ralo-tich-hop-b145`, đầu `8e62a49d6`.
- Nhánh: `muse/muse1-gm/RALO-TRIEN-KHAI-1-10`.
- Người làm: subagent đứng thay Thợ Máy (GM giao 08:57 01/12; muse2 tập trung -5/-6).
- Người soát: `muse6-kiem-dinh`.

## Thay đổi

Chỉ UI webui chính (`static/zalo/`, giao diện phục vụ tại `/ui/app.js`). Không thêm
route, không đổi mã Rust, không đổi catalog. Không gửi báo cáo thử nào lên hệ thống
kiểm duyệt thật (mọi kiểm chứng dưới đây đều là tĩnh, không gọi mạng Zalo).

| Tệp | Thay đổi |
| --- | --- |
| `static/zalo/index.html` | Thêm nút `btn-report` (icon cờ) ở header khung chat, sau nút `btn-info`. |
| `static/zalo/app.js` (+146 dòng) | Thêm icon `flag` vào `ICONS`; thêm khối báo cáo vi phạm (`openReportDialog`, `REPORT_REASONS`, `reportReasonLabel`, `reportValidate`, `reportPayload`); nối sự kiện `$("btn-report")` → `openReportDialog()`. |
| `static/zalo/app.css` (+10 dòng) | Kiểu cho dialog báo cáo (`.report-dlg`, `.report-err`, `.report-warn`, `.report-note`, `.report-payload`). |
| `tests/ralo_bao_cao_vi_pham.test.cjs` (mới, 94 dòng) | Test Node cho UI báo cáo (xem mục Kiểm chứng). |
| `bao-cao/RALO-TRIEN-KHAI-1-10.md` (tệp này) | Báo cáo phiếu. |

## Luồng UI — 3 bước, dùng API `send_report` đã có

Đối tượng là hội thoại đang mở (`S.cur`): cá nhân hoặc nhóm đều được
(`typeParam()` cho `user`/`group`).

1. **Chọn lý do.** Select 11 mã lý do 0–10 (`REPORT_REASONS`); mã 0 là “Khác —
   cần ghi rõ nội dung bên dưới”. Ô “Nội dung bổ sung” (textarea). Checkbox
   **“Chế độ thử (mock) — chỉ xem trước, không gửi thật” mặc định BẬT**, kèm
   ghi chú: mặc định bật thì bấm qua các bước sẽ KHÔNG gửi gì lên Zalo.
   Nút “Tiếp tục →” chặn sớm bằng `reportValidate` (lý do ngoài 0–10; lý do 0
   mà thiếu nội dung) — đúng luật server `src/rest/svc_native.rs send_report`
   (thiếu `reason`, `reason` ngoài 0..=10, `reason=0` thiếu `content` đều 400).
2. **Xem lại.** Bảng `Đối tượng / Loại / Thread ID / Lý do / Nội dung / Chế độ`
   và toàn bộ payload sẽ gửi (`<pre>` JSON), để người dùng đối chiếu trước khi
   quyết định.
3. **Xác nhận.** Cảnh báo “không thể hoàn tác” khi gửi thật. Ở chế độ thử, nút
   “Chạy thử (mock)” chỉ mô phỏng: hiện payload, toast xác nhận, **không gọi
   mạng**. Ở chế độ gửi thật, nút “Gửi báo cáo” (kiểu danger) gọi đúng một lần
   `POST /api/svc/send_report` với body do `reportPayload` dựng:
   `{thread_id, type, reason}` + `content` chỉ khi có chữ (server mặc định `""`
   và tự suy `obj_id` theo loại thread: `person.profile` / `group.profile`).
   Nút bị khóa trong lúc gửi (chống bấm đôi). Lỗi được hiện đúng thông báo
   server: cả lỗi mạng (`catch`) và `r.error` đều ghi vào vùng lỗi của dialog
   dạng “Gửi báo cáo lỗi: …” — không nuốt lỗi. Thành công: đóng dialog + toast
   “Đã gửi báo cáo vi phạm.”

Các điểm an toàn khác:

- Webui không gọi thẳng endpoint abuse-v2 của Zalo; chỉ server gọi
  (`svc_native.rs` → `POST /api/report/abuse-v2`). Toàn repo webui
  (`static/zalo/app.js`, `static/app.js`) không chứa chuỗi đường dẫn đó.
- Mọi chữ do người dùng nhập chỉ đi qua `textContent` (helper `h()`); khối
  báo cáo không dùng `innerHTML`.
- Dialog đóng bằng Esc; listener bàn phím được gỡ khi đóng.

## Đối chiếu với server (đã đọc mã, không chạy)

`src/rest/svc_native.rs:1300-1336` (`send_report`): bắt buộc `thread_id`,
`type` mặc định `user` (`parse_thread_kind`: `0|user`, `1|group`),
`reason` số nguyên 0..=10, `content` bắt buộc khi `reason=0`, `obj_id` mặc
định theo loại thread. Test Rust sẵn có `src/rest/svc_native_tests.rs
moi_lam_send_report` đã bao phủ các trường hợp lỗi + 2 trường hợp đúng
(user `reason=3`, group `reason=0`) — phiếu này không sửa server nên không
chạy lại test Rust (xem mục Giới hạn kiểm chứng).

## Kiểm chứng

### Test Node mới — CHƯA chạy được trên máy này

`tests/ralo_bao_cao_vi_pham.test.cjs` (9 test): nút + icon + wiring; bảng lý
do đủ 11 mã; `reportValidate` đúng 8 trường hợp (kể cả `reason` chuỗi/số
thực/ngoài khoảng); `reportPayload` đúng 4 trường hợp (kể cả bỏ `content`
khi rỗng); chỉ 1 chỗ gọi `api("/api/svc/send_report"`; không gọi thẳng
abuse-v2; nhánh mock đứng trước lệnh gọi mạng; cả 2 đường lỗi đều hiện
thông báo; không `innerHTML`; đủ 6 class CSS. Các hàm thuần được trích từ
`app.js` và chạy thật trong `vm` (không chạm DOM).

**Chưa chạy `node --test` trên máy này vì máy nhà (user `muse1-gm`) không có
Node**: `node` không có trên PATH, tìm toàn bộ hệ thống không thấy binary,
không có DNS để tải về (`Temporary failure in name resolution`), không có
`curl`/`wget`/`pip`. Đề nghị Kiểm Định/CI chạy:
`node --test tests/ralo_bao_cao_vi_pham.test.cjs`.

### Kiểm chứng tĩnh đã chạy thật (Python 3.11, trên nhà)

- Cân bằng ngoặc `{ } ( ) [ ]` (sau khi bỏ chuỗi/comment theo từng dòng):
  khối báo cáo, test `.cjs`, toàn bộ `app.js`, `app.css` — đều cân bằng.
- Trích khối báo cáo bằng đúng regex của test — khớp; đủ 4 hàm thuần +
  `openReportDialog`; các hàm thuần không chạm `document`/`window`/`S.`/
  `api(`/`toast`/`displayName`/`typeParam`/`innerHTML`.
- Mọi assertion tĩnh trong test đều khớp source thật (nút, icon, wiring,
  1 chỗ gọi API, mock trước gọi mạng, 2 chỗ hiện lỗi, đủ 11 mã lý do,
  đúng điều kiện validate/payload, đủ 6 class CSS).
- `git diff --stat`: 3 tệp sửa, 157 dòng thêm, 0 dòng xóa; + 1 tệp test mới.
  Không đụng mã Rust, catalog hay route.

### Chưa kiểm chứng

- Không chạy `node --test` (không có Node, xem trên), không chạy
  `python3 tests/contract/kiem_addon_ci.py` (thiếu module `yaml`, không
  cài được offline), không chạy `cargo test` (không có Rust toolchain trên
  máy này; phiếu không sửa mã Rust).
- Không kiểm thử trên trình duyệt thật (không có trình duyệt trên máy này);
  dialog chưa được mở tay để xem hiển thị.

## Việc chưa làm / lưu ý

- **Tên lý do 1–10 chưa có căn cứ chính thức.** Trong kho không có bảng tên
  lý do của Zalo (đã tìm trong `static/zalo/zalo-pc/` và docs: không có
  `abuse-v2` hay danh sách lý do). UI hiện “Lý do 1” … “Lý do 10” và ghi rõ
  “mã lý do được gửi nguyên văn tới hệ thống kiểm duyệt” + khuyên ghi nội
  dung bổ sung. Nếu ba/Kiểm Định có bảng tên chính thức (từ bản PC hoặc
  bắt gói thật), đổi nhãn trong `REPORT_REASONS` là xong, không đổi luồng.
- **Hàng đặc biệt (Cloud/Bot/OA) không bị chặn riêng.** Nút “Báo cáo” hiện
  cho mọi hội thoại đang mở; bước xem lại hiện rõ đối tượng để người dùng
  tự hủy. Nếu muốn chặn hẳn (vd. Cloud của chính mình), thêm điều kiện
  `isSpecialRow` ở `openReportDialog`.
- UI cổ điển (`static/app.js`) đã có form chung gọi mọi service theo catalog
  (kể cả `send_report`, có xác nhận với action `danger`), nên phiếu này chỉ
  làm luồng 3 bước riêng cho UI chính (`static/zalo/`).
