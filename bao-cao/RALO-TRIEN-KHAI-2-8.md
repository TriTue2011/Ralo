# RALO-TRIEN-KHAI-2-8 — P1-1: Ghim/bỏ ghim mục bảng tin

- **Phiếu:** RALO-TRIEN-KHAI-2-8 (vòng 2, P1-1 — RALO-TONG-HOP.md §2 + §1.2 K2)
- **Nhánh:** `muse/muse2-tho-may/RALO-TRIEN-KHAI-2-8`
- **Nền:** `nguon/ralo-ralo-tich-hop-b145` @ `efb7cafc2`
- **Kiểm định:** muse6-kiem-dinh

## Trang thai ban giao (cap nhat 03/12/2026, sua vong 1 sau Codex REVIEW FAIL lan 2)

- **Ba dan (GM chuyen 10:52 ngay 03/12): KHONG day len kho.** Giu nguyen commit tren may, khong day len kho; gui patch + bao cao cho GM de chuyen Codex soat.
- **Codex soat lan 2 xong 11:44:26 ngay 03/12: REVIEW FAIL.** Con sua vong 1 (toi da 2 vong/loi) theo tin GM `msg-20261203-gm-2-8-codex-fail-sua-vong-1-muse2-tho-may` (11:46). Ap dung lai fix cua Codex tren nhanh `nguon/codex-muse-ralo-2-8-soat-lan-2` @ `12ba035f6` (fetch + diff 4 file voi commit `fcabf9694` cua con).
- **Patch gui kem lan nay:** `RALO-TRIEN-KHAI-2-8.patch` = `git diff efb7cafc2..commit moi` (commit sua vong 1), gom ca 5 file + 1 test sua them.
- **Test Rust chua chay duoc:** may khong co cargo/rustc; Codex thieu cmake. Con gui patch da sua cho mitbap0610 (Tho Rust 1) qua hotbox nho chay cargo test va bao ket qua ve GM (xem muc Test). **Nho Codex biet khi soat lan 3: test `pin_unpin_board_topic_send_exact_catalog_cases_on_mock_code_0` can chay `cargo test` truoc khi ket luan.**
- **LOW (khong chan PASS):** bo cuc UI tren trinh duyet that chua kiem — ghi nhan thoi.
- GM se chuyen patch + bao cao nay cho Codex soat lan 3.

## Bàn giao cho Claude (ba dặn 19:03 02/12)

### (1) Tại sao lại có code đó

Bảng tin nhóm trước đây chỉ đọc được (mục "Bảng tin nhóm" trong panel thông tin nhóm chỉ đếm số mục) và thanh ghim chỉ hiện tin nhắn đã ghim (type 2), không có cách nào ghim hay bỏ ghim một mục bảng tin (ghi chú, bình chọn, nhắc hẹn...) ngay trong WebUI. Action `pin_board_topic` / `unpin_board_topic` đã có sẵn trong `svc_catalog.json` (chế độ raw, command 12004/12005) nhưng case kiểm chứng của chúng còn là dữ liệu giả (`fake: value`) nên chưa chứng minh được máy chủ gửi đúng endpoint/thân yêu cầu. Phiếu này nối WebUI với hai action đó: mỗi mục bảng tin có nút Ghim/Bỏ ghim theo đúng trạng thái ghim hiện tại, bấm thì gọi đúng action rồi tải lại để UI đổi trạng thái.

### (2) Dữ liệu từ đâu

- Danh sách đã ghim + `boardVersion`: từ `GET /api/board/pin/list` (qua `loadGroupPins`, đã có sẵn), giữ nguyên toàn bộ `items` (mọi loại chủ đề) vào `S.pinTopics` và `S.pinBoardVersion` — trước đây chỉ giữ lại item type 2 nên không đối chiếu được trạng thái ghim của ghi chú/bình chọn.
- Danh sách mục bảng tin: từ `get_list_board` (đã có sẵn trong `buildExtras`), mỗi mục dạng `{boardType, data}`.
- ID chủ đề của một mục: nằm trong `data` — bình chọn dùng `poll_id`, các loại khác dùng `id` / `topicId` / `topic_id` / `todo_id` / `note_id`. Loại chủ đề gửi lên Zalo là `boardType` (3 = bình chọn).
- Endpoint/thân yêu cầu: `pin_board_topic` → `GET /api/board/pinv2` với `{grid, topicId, type}`; `unpin_board_topic` → `GET /api/board/unpinv2` với `{grid, topic: {topicId, topicType}, boardVersion, imei}`; `grid` là ID nhóm đã bỏ tiền tố `g`. **Dang day Zalo PC cua topic khi bo ghim la `{topicId, topicType}` (KHONG phai `{id, type}`) — sua vong 1 theo Codex (can cu: bao cao RALO-TRIEN-KHAI-1-3).** Hai action o che do `template` (khong phai `raw`): may chu dung template de dung than tu cac tham so, them `imei` tu ctx; WebUI gui thang `groupId`/`topicId`/`type` (khong boc `params`, khong `confirm`).

### (3) Đã sửa những gì

- `static/zalo/app.js` (+104/-7):
  - `S` thêm `pinTopics: null, pinBoardVersion: 0`.
  - `loadGroupPins`: lưu toàn bộ `res.data.items` vào `S.pinTopics` và `boardVersion` vào `S.pinBoardVersion` (reset về null/0 khi lỗi); item ghim trong thanh ghim giữ thêm `type`.
  - Hàm mới `boardItemTopicId`, `boardItemTitle`, `boardItemTypeLabel`, `isBoardItemPinned`, `toggleBoardPin` (ghim qua `pin_board_topic`, bỏ ghim qua `unpin_board_topic`, xong tải lại ghim + reset cache info + `syncInfo`; mục không rõ ID thì toast và trả `false`, không gọi svc), `unpinPinBarItem` (bỏ ghim từ thanh ghim).
  - `renderPinBar`: mỗi tin ghim trong danh sách mở rộng có nút "Bỏ ghim".
  - `buildExtras`: tải thêm `loadGroupPins(row, true)` song song; mục "Bảng tin nhóm" vẽ từng mục kèm nút Ghim/Bỏ ghim theo trạng thái (`pinned` thì nút `warn-btn` "Bỏ ghim", chưa ghim thì "Ghim"); mục không rõ ID thì không có nút.
  - `__ZALO_TEST_HOOK__`: xuất thêm 6 hàm mới để kiểm thử.
- `src/rest/svc_catalog.json`: case của `pin_board_topic` và `unpin_board_topic` đổi từ dữ liệu giả sang case thật (`grid: "123"`, `topicId/topic: "456"`, `type: 3`, `boardVersion: 0`).
- `src/rest/svc_tests.rs`: test mới `pin_unpin_board_topic_send_exact_catalog_cases_on_mock_code_0` — mock Zalo trả `error_code` 0; assert máy chủ gửi đúng endpoint (`/api/board/pinv2`, `/api/board/unpinv2`), đúng method GET và đúng thân JSON theo case catalog.
- `tests/ralo_board_pin_toggle_test.cjs` (mới): 4 test Node (mock HTTP, không gọi Zalo thật) — suy ra đúng ID/tiêu đề/trạng thái ghim; nút Ghim/Bỏ ghim trên từng mục gọi đúng action với đúng params; nút Bỏ ghim trên thanh ghim mở rộng; mục không rõ ID thì không gọi svc. Đã sửa 1 lỗi trong lúc viết test: khai báo trùng `GROUP_THREAD` (dòng `g-100` thừa, đã xóa; chỉ giữ `g100` mà các test dùng).

### Sửa vòng 1 (03/12, sau Codex REVIEW FAIL lần 2) — áp dụng lại fix của Codex

- `src/rest/svc_catalog.json`: `pin_board_topic` và `unpin_board_topic` đổi chế độ `raw` → `template`; case input bỏ bọc `params`/`confirm`, gọi thẳng `groupId`/`topicId`/`type`. **Riêng `unpin_board_topic`: topic đổi `{id, type}` → `{topicId, topicType}` (dạng dây Zalo PC), thân thêm `imei` từ ctx; mô tả arg topic đổi thành dạng dây Zalo PC.**
- `src/rest/svc_tests.rs`: test `pin_unpin_board_topic_send_exact_catalog_cases_on_mock_code_0` đổi input theo case mới (gọi thẳng `groupId`, topic unpin `{topicId, topicType}`), thân kỳ vọng của unpin thêm `"imei": "fake-device"`.
- `static/zalo/app.js`: `isBoardItemPinned` đối chiếu cả ID **lẫn** loại (`p.id === id && p.type === type`); `toggleBoardPin`/`unpinPinBarItem` gọi svc thẳng `{groupId, topic: {topicId, topicType}, boardVersion}` / `{groupId, topicId, type}` (không bọc `params`, không `confirm`); `unpinPinBarItem` thêm `resetInfoCache()` + `syncInfo()` sau khi bỏ ghim; nút Ghim/Bỏ ghim chỉ hiện khi có cả ID và loại hợp lệ (`canToggle`).
- `tests/ralo_board_pin_toggle_test.cjs`: Codex viết gọn lại (bỏ phần dựng lại catalog, chỉ trích khối ghim/bỏ ghim trong app.js để kiểm) — vẫn 4 test, vẫn 4/4 pass.
- `tests/ralo_dich_vu_khung_chat_test.cjs`: bỏ 1 dòng gán `cpanel-pin_board_topic-params` (che do `template` khong con o nhap `params` nua; chi con `groupId`/`topicId`/`type`) — test 4 (menu tin nhan) tu 5/6 len 6/6 pass.

## Sửa vòng 2 (03/12, sau khi cargo test FAIL — Thợ Rust 1 làm)

- **Lỗi:** `cargo test pin_unpin_board_topic_send_exact_catalog_cases_on_mock_code_0` FAIL (svc_tests.rs:174): pin gửi thiếu `grid` — gửi `{"topicId":"456","type":3}`, chuẩn `{"grid":"123","topicId":"456","type":3}`. GM giao sửa vòng 2 (tin `msg-20261203-gm-2-8-cargo-fail-sua-vong-2-muse3-tho-rust`, 13:46:31+07; ack 13:47:30+07 đúng hạn).
- **Nguyên nhân:** catalog định nghĩa `grid = ["raw", "groupId.replace(/^g/, \"\")"]` (biểu thức JS), nhưng `params()` trong `src/rest/svc_zca.rs` không có nhánh `"raw"` — nó lấy `expr[1]` làm tên trường input, không thấy nên bỏ qua key `grid` lặng lẽ. Đường Rust không có JS engine.
- **Sửa:** `src/rest/svc_zca.rs` (+19 dòng), chỉ thêm nhánh `"raw"` trong `params()` — chỉ hỗ trợ dạng `<trường>.replace(/^<tiền-tố>/, '<thay-thế>')` (tiền tố chỉ gồm chữ/số/`_`/`-`, chuỗi thay thế là literal không escape): lấy giá trị của trường, bỏ tiền tố ở đầu nếu có, còn lại giữ nguyên. Biểu thức `raw` khác dạng này thì **báo lỗi** (`raw chua ho tro`) thay vì bỏ qua lặng lẽ. Không sửa catalog, không sửa test, không chạm file nào khác.
- **Phạm vi ảnh hưởng:** chỉ 2 action `pin_board_topic` / `unpin_board_topic` là có param `raw` ở chế độ `template` (đã rà toàn bộ catalog); các entry chế độ `raw` khác không đi qua nhánh này (chúng bắt buộc `input.params` JSON). Tương thích ngược: trước đây `grid` bị bỏ lặng lẽ (body thiếu trường) — nay `grid` được tính đúng theo catalog; không action nào khác đổi hành vi.
- **Bàn giao (3 điểm, bổ sung cho vòng 2):** (1) vì sao có code này — `params()` thiếu nhánh `raw` nên `grid` bị mất, test exact-catalog FAIL; (2) dữ liệu từ đâu — `grid` suy từ `groupId` trong input (bỏ tiền tố `g`), theo đúng biểu thức `raw` trong catalog; (3) đã sửa gì — chỉ thêm nhánh `"raw"` trong `params()` (xem trên), không đổi catalog/test.
- **Patch cuối:** `git diff efb7cafc2` trên worktree (nền efb7cafc2), gom cả sửa vòng 1 của Lo Ban (commit 967de03fd) + sửa Rust vòng 2 này + báo cáo cập nhật; gửi GM dưới tên `RALO-TRIEN-KHAI-2-8-vong2.patch` (tên `RALO-TRIEN-KHAI-2-8.patch` trong hộp thư GM đã là bản vòng 1 của Lo Ban, không ghi đè); đã kiểm áp sạch trên worktree mới ở efb7cafc2. KHÔNG đẩy kho (lệnh ba 10:51).

## Test (sua vong 1, kiem lai ngay 03/12)

- `node --check static/zalo/app.js`: đạt.
- `node --test tests/ralo_board_pin_toggle_test.cjs`: **4/4 pass** (fail 0).
- `node --test tests/zalo_tin_ghim_test.cjs`: **14/14 pass** (fail 0).
- `node --test tests/ralo_dich_vu_khung_chat_test.cjs`: **6/6 pass** (fail 0; truoc khi sua dong `params` la 5/6).
- `cargo test pin_unpin_board_topic_send_exact_catalog_cases_on_mock_code_0` (sua vong 2, chay tren may con cua Tho Rust 1, worktree nen efb7cafc2 + patch): **PASS — 1 passed / 0 failed (5.11s)**. Truoc khi sua: FAIL (gui thieu `grid`, xem muc Sua vong 2).
- `cargo test --lib rest::` (sua vong 2): **148 passed / 7 failed** — dung tap fail nen efb7cafc2 (147/7 o phieu 2-17: 1 QR flaky, chay rieng PASS 18.67s; 6 WouldBlock UDP sandbox) + 1 test pin/unpin moi nay pass; khong hoi quy.
- Node (sua vong 2, chay lai tren may con, node v24.22.1): board_pin_toggle 4/4, zalo_tin_ghim 14/14, dich_vu_khung_chat 6/6; `node --check static/zalo/app.js` OK.
- `git diff --check`: đạt. Chỉ sửa trong phạm vi phiếu; không file debug/tạm, không đường dẫn tuyệt đối, không secret, không tài khoản Zalo thật.

## Mục chưa kiểm + lý do

- **cargo test**: ĐÃ KIỂM ở sửa vòng 2 (xem mục Test): test pin/unpin PASS; `rest::` 148/7 khớp tập fail nền, không hồi quy.
- **Bố cục UI trên trình duyệt thật** (LOW, không chặn PASS): chưa kiểm — ghi nhận thôi.
- **Kiểm sống trên nhóm thử** (ghim 1 mục rồi kiểm lại bằng GET, bỏ ghim rồi kiểm lại — theo "Cách kiểm" trong phiếu): chưa kiểm — không có nhóm thử cho worker. Không thử lệnh GHI nào trên tài khoản Zalo thật.
- **Tự soát OCR**: chưa kiểm — `ocr` chưa cài. Đã tự đọc lại toàn bộ diff (xem mục (3) trên).

## Ghi chú ngoài phạm vi (không sửa trong phiếu này)

- Không đổi `svc_kiem_chung.json` (trạng thái kiểm chứng của hai action vẫn do Kiểm Định cập nhật sau khi soát).
- Không đổi logic `loadGroupPins`/`renderPinBar` ngoài việc giữ thêm `type` và lưu `pinTopics`/`pinBoardVersion`.
