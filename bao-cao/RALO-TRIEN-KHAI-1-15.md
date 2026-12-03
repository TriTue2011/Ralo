# [RALO-TRIEN-KHAI-1-15] webui Cloud P2-4a: hiển thị dung lượng + cấu hình Cloud

- **Nhánh:** `muse/muse2-tho-may/RALO-TRIEN-KHAI-1-15`, nền `nguon/ralo-ralo-tich-hop-b145` đầu `8e62a49d6`
- **Trạng thái:** xong (code + kiểm chứng Node), chờ Kiểm Định soát

## Kết quả

XONG (code + kiểm chứng Node), chờ Kiểm Định soát. Tab Cloud mới chỉ đọc: hiển thị dung lượng đã dùng/tổng + thông tin gói + cấu hình Cloud qua đúng 3 svc chỉ đọc của backend Ralo, không chạm viewer key/khóa giải mã, không chạm upload URL/di trú/reset queue, không gọi thẳng route PC cũ. Test mới đỏ-trước-xanh (0/8 → 8/8); toàn bộ test Node 419 pass / 46 fail (46 fail này có sẵn từ trước: 45 thiếu Chrome, 1 ReferenceError JS cũ, không chạm tới).

## Ba quyết định trước dòng code đầu tiên

1. **Khuôn mẫu:** `renderWatch()` (`static/zalo/app.js:8444`) — tab chỉ đọc: lấy pane, đặt sub, dựng card bằng `h()`; và `svcRead()` (`static/zalo/app.js:9406`) — gọi svc chỉ đọc: `POST /api/svc/<action>`, ném lỗi khi `r.error`, trả `r.data ?? r`. Tab Cloud bám cả hai.
2. **Hợp đồng giao diện:**
   - `renderCloud()` — async, không tham số; render vào `#cloud-page`; gọi song song (`Promise.allSettled`) đúng 3 svc chỉ đọc `get_usage_my_cloud`, `get_cloud_info`, `get_cloud_settings` qua `svcRead` (POST `/api/svc/<action>`, body `{}`); mỗi mục render độc lập, lỗi một mục không che mục khác; nút "Tải lại" gọi lại `renderCloud()`.
   - `cloudUsageNumbers(d)` — trích `{used, total}` khi nhận diện được cặp số (used/total, usedBytes/totalBytes, used_size/total_size, usedStorage/totalStorage) ở cấp ngoài hoặc lồng một cấp trong `data`; trả `null` nếu không nhận diện được.
   - `cloudFmtBytes(n)` — định dạng B/KB/MB/GB/TB (fmtSize hiện có chỉ tới MB nên không dùng cho dung lượng Cloud).
   - `cloudSafeEntries(obj, depth)` — chuyển object thành danh sách `[khóa, giá trị]` để hiển thị, BỎ mọi khóa khớp `/viewer[_-]?key|enk|decrypt|password|passwd|token|secret|private[_-]?key|access[_-]?key/i` ở mọi cấp; chỉ hiển thị scalar, object lồng tối đa 1 cấp.
   - Ngoài phạm vi: KHÔNG gọi `get_cloud_viewer_key`/`get_family_viewer_key`, `get_cloud_upload_url`, `migrate_cloud_recent`, `reset_cloud_queue`, `verify_cloud_media`, `get_cloud_download_urls`, `submit_*`; KHÔNG gọi thẳng route PC/Zalo (`/api/zcloud/*`, `/cloudmedia/*`, `/zalocloud/*`); KHÔNG ghi log khóa.
3. **Điểm đấu nối:**
   - `static/zalo/index.html:24` — nút rail `data-tab="cloud"` (icon `cloud_folder`, có sẵn) sau nút Dịch vụ; `index.html:100` — pane `#pane-cloud` (`#cloud-sub`, `#cloud-page`) theo mẫu `#pane-services`.
   - `static/zalo/app.js:526` — thêm `"cloud"` vào `WIDE`; `app.js:571` — `setTab`: `if (tab === "cloud") renderCloud();`.
   - `app.js:8474-8563` — `CLOUD_SVC`, `cloudFmtBytes`, `cloudUsageNumbers`, `cloudSafeEntries`, `cloudUnwrap`, `renderCloud()` (đặt ngay sau `renderWatch()`).
   - `app.js:11091` — xuất `renderCloud, cloudUsageNumbers, cloudFmtBytes, cloudSafeEntries` qua `__ZALO_TEST_HOOK__` để test Node với tới.
   - Gọi: `renderCloud()` → `svcRead` → `api("POST /api/svc/<action>")` → backend Ralo multistep (`src/rest/svc_multistep.rs:491-493`, đã GET tới Zalo trong nền này) → trả `data`.

## Thay đổi

- `static/zalo/index.html` (+2 dòng): nút rail Cloud (`:24`), pane `#pane-cloud` (`:100`).
- `static/zalo/app.js` (+94/−2 dòng): `WIDE` (`:526`), `setTab` (`:571`), mục Cloud mới (`:8474-8563`), hook export (`:11091`).
- `tests/ralo_cloud_tab_test.cjs` (mới, 606 dòng, 8 test): harness vm theo mẫu `tests/ralo_dich_vu_tab_test.cjs` (rút gọn cho tab Cloud) + 8 test (HTML, đấu nối, chỉ gọi 3 svc, hiển thị dung lượng/cấu hình, không hiện/log khóa, lỗi một mục không che mục khác, nút Tải lại, helper).

## Lệnh kiểm chứng

- `node --test tests/ralo_cloud_tab_test.cjs` — đỏ-trước-xanh: trên mã cũ 0/8 (lỗi `hooks.renderCloud is not a function` / `hooks.cloudUsageNumbers is not a function`); sau khi sửa 8/8 pass.
- `node --test tests/*.cjs` — 465 test, 419 pass, 46 fail. 46 fail gồm 45 `spawn google-chrome ENOENT` (máy này không có Chrome) và 1 `ReferenceError: syncMacVideoWindow is not defined` ở `tests/zalo_dong_bo_trang_thai_test.cjs:241` (lỗi JS cũ có sẵn, tệp không chạm tới). Không có test hỏng mới: 419 pass = 411 pass nền + 8 test mới.
- Test svc GET (mock đối chiếu): có sẵn trong nền — bảng đặc tả 14 dịch vụ ở `src/rest/svc_multistep_tests.rs:518-520` đối chiếu verb/path/body với PC qua FakeZalo. Đối chiếu tĩnh spec ↔ bảng cho đúng 3 dịch vụ của phiếu, khớp hoàn toàn:
  - `get_cloud_info` → GET `/zalocloud/cloudinfopcweb/v1/info`, body `{"imei": dev}`
  - `get_cloud_settings` → GET `/cloudmedia/info/pc/v1/cloud-settings`, body `{"imei": dev}`
  - `get_usage_my_cloud` → GET `/cloudmedia/info/pc/v1/usage-mycloud`, body `{"imei": dev}`
  (spec ở `src/rest/svc_multistep.rs:491-493`; 3 dịch vụ này phiếu -2 không đổi verb/path nên khớp cả trước và sau -2).
- `git diff --check` — đạt, không lỗi khoảng trắng.

## Tự soát OCR

Chưa kiểm — `ocr` chưa cài trên máy này (`which ocr` không có gì, `~/.cargo` không tồn tại); ba chưa duyệt cài công cụ soát (cargo/rust-anything/OCR). Code đã tự đọc lại toàn bộ diff một lượt (xem mục "Thay đổi"): không debug, không tệp tạm, không đường dẫn tuyệt đối máy, không khóa/token; chỉ chạm đúng 3 tệp trong phạm vi phiếu.

## Chưa kiểm + lý do

- `cargo test` (test svc GET mock + toàn bộ Rust): chưa kiểm — máy này không có `cargo`/`rustc` (không cài thêm vì ba chưa duyệt cài công cụ). Đã đối chiếu tĩnh spec ↔ bảng test như trên; phiếu -2 (chạy trên máy Thợ Rust) cho thấy bảng này đạt cho 3 dịch vụ sau khi sửa -2 (3 dịch vụ này -2 không đổi).
- Kiểm sống trên tài khoản thử: chưa kiểm — không có tài khoản thử cho worker này (giống phiếu -2). Không thử lệnh GHI trên tài khoản Zalo thật.
- Tự soát OCR: chưa kiểm — xem mục trên.

## Rủi ro còn mở

- Dạng trả về của Zalo cho 3 endpoint không có đặc tả trong kho (không tìm thấy tên trường trong `src/`, `static/zalo/zalo-pc/`, `tests/`, `docs/`, kế hoạch RALO-TONG-HOP): `renderCloud` nhận diện cặp used/total theo danh sách khóa đã biết và luôn hiện bảng key-value phòng thủ (đã lọc khóa nhạy cảm). Nếu Zalo trả tên trường khác, tab vẫn hiện đầy đủ dữ liệu dạng bảng nhưng không có thanh tiến trình "Đã dùng / tổng". Cần kiểm sống trên tài khoản thử để khẳng định tên trường thật.
- Nền `8e62a49d6` chưa có sửa P1-11 của phiếu -2 (download_urls/verify/reset vẫn POST, upload_url vẫn `numberOfFiles`); tab Cloud không gọi các svc đó nên không bị ảnh hưởng, nhưng khi gộp cần gộp cùng -2 để backend dùng đúng route đã sửa.
