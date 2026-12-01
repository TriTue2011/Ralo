# RALO-TRIEN-KHAI-1-B8 — Hộp tình trạng dịch vụ / chẩn đoán đã che

- Phiếu: RALO-TRIEN-KHAI-1-B8 (phiếu cha RALO-TRIEN-KHAI-1)
- Người làm: muse1-gm (subagent làm thay Thợ Máy theo lệnh ba 08:55 01/12; Thợ Máy tập trung -5/-6)
- Nhánh: `muse/muse1-gm/RALO-TRIEN-KHAI-1-B8` (nền `nguon/ralo-ralo-tich-hop-b145`, đầu `8e62a49d6`)
- Người soát: muse6-kiem-dinh
- Nguồn: `codex-muse/muse-gui-ban-day-du-bo-sung.md` §4 B8 (tham-khao `304658cdd`); B1 đã xong nên điều kiện "sau B1" đã thỏa.

## Đã làm

Hộp "Tình trạng dịch vụ" ở đầu trang Dịch vụ (WebUI `static/zalo/`), kèm 2 endpoint mới:

1. `GET /api/svc/status` — JSON tổng hợp, yêu cầu đăng nhập app (thiếu cookie → 401):
   - `handler`: phân loại handler theo đúng thứ tự nhánh trong `svc::dispatch`
     (manual → upload → wire → zca → multistep → legacy → native → chưa triển khai),
     tổng 325 action; `unverified` = action zca hoặc multistep (dispatch đánh dấu
     `unverified: true` cho hai loại này).
   - `kiem_chung`: 8 bộ đếm ledger từ `svc_kiem_chung.json` (dùng lại đúng logic của
     `/api/svc/catalog`); `chua_kiem_chung`: danh sách 247 action ở trạng thái
     `chua_kiem_chung` / `co_tac_dung_chua_kiem` / `moi_lam`.
   - `tai_khoan`: từng tài khoản — chỉ nhãn, cờ mặc định, đã đăng nhập, máy chủ
     (pc/web), trạng thái đồng bộ, cờ có lỗi đồng bộ.
   - `dong_bo_lich_su`: trạng thái đồng bộ lịch sử của tài khoản mặc định
     (giai đoạn, tiến độ, số tin/nhóm đã đồng bộ, cờ có lỗi).
2. `GET /api/svc/status/trace` — JSON `{"text": ...}`: bản trace chữ tối thiểu để
   người dùng tải về gửi báo lỗi. Nút "Xuất trace" trên WebUI tải về thành
   `ralo-tinh-trang-dich-vu.txt`.
3. WebUI: `ensureSvcStatus()` + `svcStatusBox()` trong `static/zalo/app.js`,
   hộp hiển thị ở đầu `renderServices()`; nút "Làm mới" tải lại trạng thái,
   nút "Xuất trace" tải file; kiểu `.svc-status` trong `static/zalo/app.css`.
4. `tests/contract/kiem_hop_dong.py`: thêm `svc/status` và `svc/status/trace`
   vào `APP_ROUTES` (kiểm 401 khi thiếu cookie, chạy trên server thật).

## Số liệu đã kiểm (khớp B1)

| Nhóm | Số |
|---|---|
| Tổng action | 325 |
| Handler wire / zca / native / multistep / legacy / upload / manual / chưa triển khai | 81 / 168 / 47 / 15 / 6 / 5 / 3 / 0 |
| Unverified (zca hoặc multistep) | 183 |
| Kiểm chứng: đã kiểm / nối sẵn / mới làm / chưa kiểm / có tác dụng–chưa kiểm / đang làm / không dùng được / lỗi | 40 / 24 / 53 / 70 / 124 / 3 / 6 / 5 |
| Chưa kiểm chứng (danh sách) | 247 |

## Che dữ liệu riêng tư

Theo kỷ luật của `/api/diagnostics`: status JSON và trace KHÔNG chứa uid, số điện
thoại, cookie, khóa, payload hay chuỗi lỗi tự do. Tài khoản chỉ xuất nhãn + trạng
thái; lỗi đồng bộ chỉ xuất cờ `co_loi_dong_bo` (không xuất chuỗi lỗi gốc); trace chỉ
có số đếm, trạng thái và nhãn tài khoản. Test Rust và test Node đều khẳng định
không có khóa `uid` / `phonenum` và không có giá trị cookie (`cookie=` / `cookie:`)
trong cả hai đầu ra. (Chữ "cookie" chỉ xuất hiện trong câu ghi chú "báo cáo đã che
... cookie ..." của trace.)

## Kết quả test thật

Lưu ý môi trường: máy nhà không có cargo, node hay docker (`/tmp` trên nhà là tmpfs
256M, clone repo 233M vào `/tmp` bị đầy đĩa — đã làm việc tại `/home/muse1-gm/gm-sub-B8`).
Test chạy trên máy phụ với bản sao đúng nhánh này (Rust 1.90 — khớp `rust-version`
của repo và image builder, Node v24.22.1).

- `cargo test --lib rest::info_api` → **2 passed, 0 failed** (test mới
  `svc_status_box_matches_catalog_and_b1` + test catalog cũ
  `info_is_read_only_and_catalog_matches_dispatch`).
- `cargo test --lib rest::tests` → **8 passed, 0 failed** (test router/auth quanh
  route mới, gồm 401 khi thiếu cookie).
- `node --test tests/ralo_svc_status_box_test.cjs tests/ralo_dich_vu_tab_test.cjs`
  → **12 passed, 0 failed** (3 test B8 mới + 9 test tab Dịch vụ cũ, không hồi quy).
- `cargo clippy --lib` → **2 lỗi có sẵn, không phải của phiếu này** (so sánh cực trị
  `u32::MAX` tại `src/rest/svc_native.rs:254,257`, file không đụng tới) và 273 cảnh
  báo toàn repo; **không có cảnh báo/lỗi nào trong code mới** (`svc.rs`,
  `info_api.rs`, `rest.rs`).
- `node --check static/zalo/app.js` → OK.
- Chưa chạy: `tests/contract/kiem_hop_dong.py` cần server Ralo đang chạy (chỉ cập
  nhật danh sách route); chưa kiểm bằng trình duyệt thật và chưa gọi endpoint trên
  server thật.

## File thay đổi

- `src/rest/svc.rs`: thêm `handler_summary()` (+36 dòng).
- `src/rest/info_api.rs`: thêm `account_rows()`, `history_sync_value()`,
  `service_status_value()`, `service_status_trace()`, handler `svc_status`,
  `svc_status_trace` và test `svc_status_box_matches_catalog_and_b1` (+172 dòng).
- `src/rest.rs`: thêm 2 route `/api/svc/status`, `/api/svc/status/trace` (+2 dòng).
- `static/zalo/app.js`: thêm `ensureSvcStatus()`, `svcStatusBox()`, gọi trong
  `renderServices()`, xuất qua test hook (+77 dòng).
- `static/zalo/app.css`: kiểu `.svc-status` (+12 dòng).
- `tests/contract/kiem_hop_dong.py`: thêm 2 route vào `APP_ROUTES`.
- `tests/ralo_svc_status_box_test.cjs`: mới (3 test: route/Rust, render VM, xuất trace).

## Chưa kiểm (ghi cho Kiểm Định / GM)

- Chưa gọi 2 endpoint mới trên server Ralo thật (401/200, nội dung JSON với tài
  khoản thật).
- Chưa mở hộp bằng trình duyệt thật (chỉ kiểm qua VM Node với DOM giả).
- Chưa chạy `tests/contract/kiem_hop_dong.py` trên server thật.
- Không đụng tài khoản Zalo thật, không đụng dịch vụ Ralo :8095, không đẩy main/GitHub.
