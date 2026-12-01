# [RALO-TRIEN-KHAI-1-2] Sửa route/verb Cloud sai (High, P1-11)

- **Nhánh:** `muse/muse3-tho-rust/RALO-TRIEN-KHAI-1-2`, nền `nguon/ralo-ralo-tich-hop-b145` đầu `8e62a49d6`
- **Trạng thái:** xong, chờ Kiểm Định soát

## Kết quả

XONG (code + kiểm chứng), chờ Kiểm Định soát. Nhánh `muse/muse3-tho-rust/RALO-TRIEN-KHAI-1-2`,
3 commit trên nền `8e62a49d6` (2 commit code + 1 commit báo cáo này); push bằng
`--receive-pack` sau khi commit báo cáo, đầu nhánh trên kho kiểm trực tiếp rồi báo GM.
Đã báo GM commit đầu qua hotbox.

- (a)–(f) sửa xong theo phiếu; thêm 1 sửa ngoài danh sách (ghi ở mục (g) dưới):
  kiểm tra host đích trước khi lấy viewer key để giữ tính chất chặn SSRF.
- Kiểm chứng: `cargo test --lib rest::` 146 passed / 8 failed (6 fail UDP `WouldBlock`
  trong test call/audio ở tệp không chạm tới + 1 test QR flaky, xem chi tiết dưới);
  `node --test` 411 pass / 46 fail (45 thiếu Chrome, 1 `ReferenceError` JS cũ);
  `python3 tests/contract/kiem_addon_ci.py` PASS; tự soát OCR 0 critical/high/medium.
- Kiểm sống trên tài khoản thử: **chưa kiểm** (không có tài khoản thử cho worker này).

## Ba quyết định trước dòng code đầu tiên

1. **Khuôn mẫu:** test mock có sẵn — bảng đặc tả `(method, path, body)` theo từng action trong
   `src/rest/svc_multistep_tests.rs` và test FakeZalo trong `src/rest/svc_native_tests.rs`
   (`moi_lam_get_cloud_viewer_key_and_cache`, `moi_lam_get_family_viewer_key_and_cache`).
   Mở rộng các test đó theo hành vi mới, không dựng harness mới.
2. **Hợp đồng giao diện:**
   - Viewer key: `GET https://wpa.zalo.me` (authDomain) + `/api/getCloudViewerKey` (12741) /
     `/api/getFamilyViewerKey` (12759), params rỗng `{}` (đối tượng rỗng mã hoá AES vào query
     `params`, vì `Chat::request(false, …)` đã gửi GET). Host cố định, không tra bảng service
     của phiên nữa.
   - Multistep: `zcloud_spec_and_body` trả `(Method, is_family, path, req_body)`; action GET
     gửi `req_body` dưới dạng query `params` đã mã hoá qua `svc_transport::request_with_key`.
     Sửa chỉ đổi verb + tên trường trong `req_body`; khoá nhập của người dùng
     (`listNoiseIds`, `numberOfFiles`) giữ nguyên.
   - Catalog (f): chỉ sửa nhãn, handler không đổi.
3. **Điểm đấu nối:** việc lấy viewer key có ở 2 chỗ — `svc_native.rs::get_viewer_key`
   (action trực tiếp `get_cloud_viewer_key` / `get_family_viewer_key`) và
   `svc_multistep.rs::resolve_viewer_key` (bước 1 của mọi action zcloud); cả hai đều đổi
   (sửa lớp lỗi, không vá một chỗ). Multistep: `zcloud_spec_and_body` → `run_zcloud` →
   `svc_transport::request_with_key`.

## Lệnh kiểm chứng

- `cargo test --lib rest::` (test Rust cho `svc_native` + `svc_multistep`)
- `node --test tests/*.cjs`
- `python3 tests/contract/kiem_addon_ci.py`
- `ocr delegate preview --from 8e62a49d6 --to HEAD` (chỉ dùng `ocr delegate`)
- Kiểm sống: `chưa kiểm` — xem mục "Kiểm sống" dưới đây.

## (a) Viewer key — GET authDomain + /api/getCloudViewerKey (12741) / /api/getFamilyViewerKey (12759), params rỗng

- Cũ: `svc_native.rs:92-112` gọi `get_viewer_key` với host tra từ service `zcloud`/`zfamily`
  (fallback `https://zcloud-api.zalo.me`), path `/api/zcloud/get-viewer-key` /
  `/api/zfamily/get-viewer-key`, body `{"imei": device}`. Cùng lớp lỗi ở
  `svc_multistep.rs:356-360` (`resolve_viewer_key`, bước 1 của mọi action zcloud).
- Mới: host `https://wpa.zalo.me` (authDomain, `Host::Pc("auth")`), path
  `/api/getCloudViewerKey` / `/api/getFamilyViewerKey`, body `{}`. Đã là GET từ trước
  (`Chat::request(false, …)`).
- Căn cứ: kế hoạch RALO-TONG-HOP §1.2 K7 (Codex) — PC GET `authDomain` + `/api/getCloudViewerKey`
  (12741) / `/api/getFamilyViewerKey` (12759), params rỗng; chuỗi `getCloudViewerKey` có trong
  JS shared-worker của PC.
- Test: đỏ-trước-xanh đã chứng minh — `moi_lam_get_cloud_viewer_key_and_cache` và
  `moi_lam_get_family_viewer_key_and_cache` hỏng trên mã cũ
  (`"/api/zcloud/get-viewer-key"` vs `"/api/getCloudViewerKey"`, 502 vs 200), xanh sau
  khi sửa; `zcloud_and_zfamily_all_14_services_cache_refresh_and_override` hỏng trên mã
  cũ (viewer key trống, `get_cloud_info` 502 `loi_ket_noi_zalo`), xanh sau khi sửa.
  `cargo test --lib rest::`: 146 passed / 8 failed (xem mục "Kiểm chứng").

## (b) get_cloud_download_urls — POST body listNoiseIds → GET query list_noise_ids

- Cũ: `svc_multistep.rs` `Method::Post`, path `/cloudmedia/downloadurls/pc/v1`,
  body `{"listNoiseIds": [...], "imei": …}`.
- Mới: `Method::Get`, trường trong body đổi thành `list_noise_ids` (transport mã hoá đối
  tượng này vào query `params` khi GET, như mọi action GET khác).
- Test: bảng đặc tả `zcloud_and_zfamily_all_14_services_cache_refresh_and_override`:
  `("get_cloud_download_urls", …, "GET", "/cloudmedia/downloadurls/pc/v1",
  {"list_noise_ids": ["n1", "n2"], "imei": dev})` đạt; trường hợp CSV
  `"n3, n4"` → `["n3", "n4"]` đạt.

## (c) verify_cloud_media — POST → GET /cloudmedia/queue/pc/verify

- Cũ: `Method::Post`, path `/cloudmedia/queue/pc/verify`, body lấy từ `options` + chèn `imei`
  nếu thiếu.
- Mới: `Method::Get`, path và body giữ nguyên (các trường PC
  `lastNoiseId/loadType/listNoiseIds/tracking_source` do người gọi truyền trong `options`;
  không phát hiện Ralo gửi sai tên trường ở đây, chỉ sai verb).
- Test: bảng đặc tả: `("verify_cloud_media", …, "GET", "/cloudmedia/queue/pc/verify",
  {"cursor": "c1", "imei": dev})` đạt; mặc định `{}` → `{"imei": dev}` đạt.

## (d) reset_cloud_queue — POST → GET /cloudmedia/queue/pc/reset

- Cũ: `Method::Post`, body `{"imei": …}` (sau khi `confirm: true`).
- Mới: `Method::Get`, path và body giữ nguyên.
- Test: bảng đặc tả: `("reset_cloud_queue", {"confirm": true}, "GET",
  "/cloudmedia/queue/pc/reset", {"imei": dev})` đạt.

## (e) get_cloud_upload_url — numberOfFiles → number_of_files

- Cũ: body `{"numberOfFiles": count, "imei": …}`.
- Mới: body `{"number_of_files": count, "imei": …}`. Khoá nhập vẫn chấp nhận cả
  `numberOfFiles` và `number_of_files` (`parse_upload_file_count`).
- Test: bảng đặc tả: `("get_cloud_upload_url", {"numberOfFiles": 5}, "GET",
  "/zalocloud/migration/v1/getuploadurl", {"number_of_files": 5, "imei": dev})` đạt;
  mặc định `{}` → `{"number_of_files": 1, "imei": dev}` đạt.

## (f) Nhãn catalog ack_cloud_onboarding — command 12746 → 12747

- Cũ: `src/rest/svc_catalog.json:3` ghi `(command 12746)`.
- Mới: `(command 12747)` (`submit_onboarding_info`; 12746 là `submit_error_info`).
  Chỉ sửa nhãn — handler đã gọi đúng path `/cloudmedia/onboarding/pc/ack/v1`.
- Test: không có test nào assert nội dung nhãn; kiểm bằng grep — `12746` không còn
  trong code (chỉ còn nhắc lại ở báo cáo này như giá trị cũ), `12747` có ở đúng nhãn;
  bộ test node vẫn 411 pass (gồm test đọc catalog).

## Kiểm sống

Chưa kiểm — không có tài khoản thử nào cho worker này (tài khoản thử do người vận hành giữ;
quy tắc nhà: không dùng tài khoản thật để thử, không đưa bí mật vào code/log/commit).
Phiếu yêu cầu kiểm sống GET viewer key + downloadurls trên tài khoản thử trước khi kết luận
sửa xong: Kiểm Định / người vận hành có tài khoản thử cần chạy kiểm này. Server Zalo có thể
chấp nhận cả hai dạng như D1/D3 đã chứng minh, nên kiểm sống mới phân định được mức High.

## (g) Ngoài danh sách phiếu: kiểm tra host đích trước khi lấy viewer key

- Vấn đề phát hiện khi chạy test: sau (a), host viewer key cố định ở authDomain nên
  cuộc gọi viewer key hợp lệ đi trước khi chặn host đích độc — test SSRF
  `zcloud_ssrf_and_18_actions_require_auth` hỏng (fake server nhận cuộc gọi mạng không
  mong đợi; lỗi trả về `loi_ket_noi_zalo` thay vì `url_zalo_bi_chan`).
- Sửa: trong `run_zcloud` (`svc_multistep.rs`), giải quyết/kiểm tra host đích
  (`resolve_service_host`) TRƯỚC khi gọi `resolve_viewer_key`. Host đích độc
  (service map trỏ `evil.invalid`) lỗi `url_zalo_bi_chan` mà không gọi mạng lần nào.
- Đây là sửa cùng lớp lỗi với (a) (thứ tự kiểm tra sau khi đổi host viewer key), không
  phải tính năng mới. Test SSRF cũ giữ nguyên, xanh trở lại; bảng đặc tả vẫn xanh.
- Lưu ý: trước (a), việc lấy viewer key đi qua service map nên host độc bị chặn ngay ở
  bước lấy key; sau (a), host viewer key cố định nên phải chặn ở bước host đích — thứ
  tự mới khôi phục đúng tính chất này.

## Kiểm chứng

- `cargo test --lib viewer_key`: 2 passed. `cargo test --lib
  zcloud_and_zfamily_all_14_services_cache_refresh_and_override`: 1 passed.
  `cargo test --lib zcloud_ssrf_and_18_actions_require_auth`: 1 passed (sau sửa (g)).
- `cargo test --lib rest::`: **146 passed / 8 failed** (1063 giây). 8 fail gồm:
  6 fail `Os { code: 11, kind: WouldBlock }` ở test call/audio/video
  (`call_tests.rs`, `p0_b1_tests.rs`) — socket UDP không có dữ liệu, sandbox máy con
  chặn UDP (cùng lớp với 42 fail đã ghi ở phiếu -1-1); các tệp test này không gọi hàm
  nào tôi sửa (grep `get_viewer_key|resolve_viewer_key|zcloud_spec_and_body|
  getCloudViewerKey|list_noise_ids` = 0). 1 test QR
  (`add_secondary_account_qr_receives_ws_601_transfer_after_login_and_syncs_messages`)
  fail ở lần chạy đủ bộ nhưng **pass khi chạy riêng** — flaky do tải song song.
  1 fail còn lại là chính test SSRF nói trên, đã sửa xong bằng (g) và chạy lại xanh.
- `node --test tests/*.cjs`: **411 pass / 46 fail** (457 test). 45 fail thiếu
  `google-chrome` (không có Chrome trên máy con); 1 fail `ReferenceError:
  syncMacVideoWindow is not defined` (JS cũ trong `call.js`, đã có ở baseline -1-1).
  Phiếu không chạm tệp JS nào.
- `python3 tests/contract/kiem_addon_ci.py`: **PASS**
  (`ADDON_CI_CHECK_OK=1; VERSION=0.2.17; WORKFLOWS=6`, exit 0).
- `cargo check --all-targets`: PASS, 12 warning đều có sẵn (deprecated `fetch_update`,
  `tls_dir`/`SYNC_DISPOSE_ERROR` không dùng); không có warning mới ở tệp tôi sửa.
  Lưu ý: 2 lỗi clippy có sẵn ở `svc_native.rs:254,257` (đã ghi ở phiếu -1-13) ngoài
  phạm vi, không sửa.
- `git diff --check`: sạch.

## Tự soát OCR

- `ocr delegate preview --from 8e62a49d6 --to HEAD`: tổng 5 tệp, reviewable 3
  (`src/rest/svc_catalog.json`, `src/rest/svc_multistep.rs`, `src/rest/svc_native.rs`;
  41 insertions, 80 deletions), excluded 2 (`svc_multistep_tests.rs`,
  `svc_native_tests.rs`, default_path) — đã đọc tay đủ 5/5 tệp.
- Tự soát theo bộ rule: **0 critical / 0 high / 0 medium**. Không có bí mật, không có
  đường dẫn máy tuyệt đối, không đổi hành vi ngoài phạm vi (a)–(g).

## Rủi ro còn mở

- Kiểm sống trên tài khoản thử **chưa kiểm** (xem mục "Kiểm sống"): mức High của (a)/(b)
  là dự đoán từ contract tĩnh; server Zalo có thể chấp nhận cả hai dạng như D1/D3.
  Kiểm Định / người vận hành có tài khoản thử cần chạy GET viewer key + downloadurls
  trước khi kết luận sửa xong hoàn toàn.
- Hành vi đổi: host viewer key không còn tra service map — môi trường tự host Zalo
  tương thích (nếu có) dùng service map `zcloud` riêng sẽ không còn được dùng cho
  viewer key; đây đúng là hành vi PC theo K7.
