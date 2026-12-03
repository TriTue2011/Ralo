# RALO-TRIEN-KHAI-1-16 — webui Cloud P2-4b: duyệt/tìm/phân loại/tải hàng loạt media Cloud

- **Phiếu:** RALO-TRIEN-KHAI-1-16 (webui Cloud P2-4b, chỉ đọc)
- **Nhánh:** `muse/muse2-tho-may/RALO-TRIEN-KHAI-1-16`
- **Nền:** đầu -15 `4a6bbdfba` + gộp nhánh -2 `a16a3a185` (merge commit `da6d89fe7`, theo quyết định GM ngày 02/12) — có sẵn tab Cloud của -15 và sửa route/verb P1-11 của -2.

## Thay đổi

Tab Cloud (`static/zalo/index.html` không đổi — pane `#pane-cloud` đã có từ -15) thêm thẻ **"Kho media Cloud"** trong `static/zalo/app.js` (+167/-1) với 3 form chỉ đọc:

1. **Duyệt kho media** — gọi `get_conversation_media` (ZCA, backend GET `/api/mediastore/list`): nhập threadId / groupId (tuỳ chọn), loại media (media/file/link, mặc định media), giới hạn (mặc định 20). Hiện danh sách media đã phân loại theo loại + dung lượng (dùng `cloudFmtBytes`).
2. **Lấy link tải hàng loạt** — gọi `get_cloud_download_urls` (GET `/cloudmedia/downloadurls/pc/v1` theo P1-11): nhập danh sách noiseId (CSV hoặc JSON array), gửi `listNoiseIds` dạng mảng. Hiện danh sách link tải.
3. **Kiểm tra media** — gọi `verify_cloud_media` (GET `/cloudmedia/queue/pc/verify` theo P1-11): nhập `options` dạng JSON (vd `{"lastNoiseId":"n0","loadType":1}`). Hiện trạng thái từng mục.

Cả 3 form đều gọi qua `POST /api/svc/<action>` (backend Ralo), không gọi thẳng route PC cũ (`/api/zcloud`, `/cloudmedia/`, `/zalocloud/`), không gọi viewer key / khóa giải mã / upload URL / di trú / reset queue. Mỗi form có ô kết quả riêng, lỗi một form không che form khác. Hiển thị chỉ dùng các trường đã lọc (tên, loại, dung lượng, trạng thái, link) — không bao giờ hiển thị/ghi log viewer key hay khóa giải mã (test 4 chứng minh ngay cả khi dữ liệu trả về có chứa).

Helper mới (export qua `__ZALO_TEST_HOOK__`): `cloudMediaList` (trích mảng mục từ nhiều dạng trả về), `cloudParseNoiseIds` (CSV hoặc JSON array), `cloudMediaUrls` (trích link từ object hoặc chuỗi).

## Test

- Test mới `tests/ralo_cloud_media_test.cjs` (8 test): đỏ-trước-xanh **0/8 → 8/8 pass**.
  - Test 1: thẻ Kho media Cloud đủ 3 form + đủ 6 ô nhập; hook đủ 6 hàm.
  - Test 2: tìm media chỉ gọi đúng 1 svc `get_conversation_media`, body `{threadId, mediaType, limit}`, không gọi route PC hay svc nhạy cảm.
  - Test 3: kết quả duyệt hiện danh sách đã phân loại theo loại + dung lượng.
  - Test 4: không hiển thị/ghi log viewer key hay khóa giải mã.
  - Test 5: lấy link tải gửi `listNoiseIds` dạng mảng; ô trống không gọi svc.
  - Test 6: kiểm tra media gửi `options`; JSON sai báo rõ, không gọi svc.
  - Test 7: lỗi một form không che form khác.
  - Test 8: helper trích mảng/parse noiseId/trích link.
- Toàn bộ `node --test tests/*.cjs`: **473 test, 427 pass, 46 fail** — 46 fail đều có sẵn từ trước (45× `spawn google-chrome ENOENT` — máy không có Chrome; 1× `ReferenceError: syncMacVideoWindow is not defined` trong file cũ không chạm tới). Không có test hỏng mới. Test tab Cloud của -15 vẫn 8/8.
- `git diff --check`: đạt.
- Đối chiếu svc GET (mock, tĩnh vì máy không có cargo): `get_cloud_download_urls` (GET `/cloudmedia/downloadurls/pc/v1`, body `{listNoiseIds, imei}`) và `verify_cloud_media` (GET `/cloudmedia/queue/pc/verify`, body `{options..., imei}`) khớp spec `src/rest/svc_multistep.rs` ↔ bảng test `src/rest/svc_multistep_tests.rs`; `get_conversation_media` (GET `/api/mediastore/list`, body `{media_type, group_id, thread_id, limit, last_id, last_fetch_id, imei}`) khớp `src/rest/svc_tests.rs` và catalog `src/rest/svc_catalog.json`.

## Mục chưa kiểm + lý do

- **cargo test** (svc GET mock + Rust): chưa kiểm — máy không có cargo/rustc, ba chưa duyệt cài bộ công cụ. Đã đối chiếu tĩnh spec ↔ bảng test như trên.
- **Kiểm sống trên tài khoản thử**: chưa kiểm — không có tài khoản thử cho worker (giống phiếu -2). Không thử lệnh GHI nào trên tài khoản Zalo thật.
- **Tự soát OCR**: chưa kiểm — `ocr` chưa cài. Đã tự đọc lại toàn bộ diff: không file debug/tạm, không đường dẫn tuyệt đối, không secret, chỉ sửa file trong phạm vi phiếu.

## Rủi ro còn mở

- Dạng trả về của Zalo cho `get_conversation_media` chưa có đặc tả đầy đủ trong kho (chỉ có catalog + test Rust cho request, không có mẫu response): `cloudMediaList` nhận nhiều dạng (`data.items` / `items` / `data.list` / `data` là mảng) và hiển thị phòng thủ; nếu Zalo trả tên trường khác (vd tên file ở trường khác), tab vẫn hiện danh sách nhưng có thể thiếu tên/dung lượng — cần kiểm sống để xác nhận tên trường thật.
- Tên trường `size` / `url` của từng mục media cũng chưa có đặc tả response; đã xử lý phòng thủ (thiếu thì bỏ qua, không lỗi).
