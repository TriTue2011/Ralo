# RALO-TRIEN-KHAI-1-B2 — Cloud contract (Codex B2) - chan P2-4

- Phiếu: RALO-TRIEN-KHAI-1-B2, giao cho muse3-tho-rust, soát bởi muse6-kiem-dinh.
- Nhánh: `muse/muse3-tho-rust/RALO-TRIEN-KHAI-1-B2`, nền `nguon/ralo-ralo-tich-hop-b145 @ 8e62a49d6`.
- Nguồn: `codex-muse/muse-gui-ban-day-du-bo-sung.md` §2.4 + §4 dòng B2 + §3.3 P2-4; căn cứ I:79-86 trong `codex-muse/ralo-kiem-ke-dich-vu-codex.md` (ảnh chụp PC 26.11.12).
- Điều kiện mở: phiếu -1-2 (P1-11) đã đóng REVIEW PASS 14:05:57+07 ngày 2026-12-01.
- Trạng thái: xong, chờ Kiểm Định (chưa REVIEW PASS).

## Phạm vi — B2 là lớp hợp đồng + fixture, KHÔNG làm lại -1-2

Phiếu -1-2 (commit `daff32300`, `b64a46f34`, đã REVIEW PASS) đã sửa cả 6 đường code
theo PC. B2 chỉ thêm lớp hợp đồng kiểm chứng được bằng fixture neo vào callsite PC,
để P2-4 (Cloud webui) có nền tin cậy. B2 không sửa lại logic -1-2.

6 lệch tĩnh trong I:79-86 (CHƯA xác nhận là lỗi server — chỉ là lệch so với PC):

| # | Lệch | Mức | PC (fixture) |
|---|------|-----|--------------|
| 1 | Viewer key zcloud/zfamily | High | GET `https://wpa.zalo.me` + `/api/getCloudViewerKey` (12741) / `/api/getFamilyViewerKey` (12759), params rỗng |
| 2 | `get_cloud_download_urls` | High | GET, query `list_noise_ids` (snake_case) |
| 3 | `verify_cloud_media` | High | GET `/cloudmedia/queue/pc/verify`, cmd 12740/12761, `lastNoiseId`/`loadType`/`listNoiseIds`/`tracking_source` |
| 4 | `reset_cloud_queue` | Medium | GET `/cloudmedia/queue/pc/reset` |
| 5 | `get_cloud_upload_url` | Medium | `getUploadUrl` tạo `number_of_files` |
| 6 | Nhãn ack onboarding | Medium | 12747 = `submit_onboarding_info` (`/cloudmedia/onboarding/pc/ack/v1`); 12746 = `submit_error_info` |

## 3 quyết định (trước dòng code đầu)

1. **Mẫu:** `tests/contract/cloud-pc-vectors.json` (fixture PC, nạp bằng `include_str!`
   như `svc-core-vectors.json`) + module test mới `src/rest/svc_cloud_contract_tests.rs`,
   khai báo trong `src/rest/svc_tests.rs` bằng `#[path]`.
2. **Hợp đồng giao diện:** đúng 6 dòng I:79-86 (method/host/path/fields/command/bundle offsets).
3. **Điểm nối:** cherry-pick `daff32300` + `b64a46f34` của -1-2 lên nhánh B2 làm nền
   đã REVIEW PASS (không đổi nội dung, giữ nguyên tác giả/ngày commit gốc);
   KHÔNG cherry-pick commit báo cáo `a16a3a185` của -1-2.

## Việc đã làm

- Fixture `tests/contract/cloud-pc-vectors.json` (3368 byte, 7 wire case cho 6 lệch;
  `"<device>"` là placeholder cho imei).
- Module test `src/rest/svc_cloud_contract_tests.rs` (533 dòng, 8 test). Máy giả chỉ
  GHI lại lời gọi (method/path/query/body đã giải mã) rồi test đối chiếu với fixture;
  máy giả không tự assert giá trị PC.
  - (1) fixture phủ đủ 6 lệch, command ID 12741/12759/12747 đúng.
  - (2) viewer key zcloud/zfamily: lạnh 1 lần fetch, nóng 0, forceRefresh +1; GET +
        đúng path PC + body rỗng.
  - (3) khóa cache viewer key không phụ thuộc service_map: 2 app cùng uid/device,
        host service_map khác nhau → app 2 không fetch thêm (host khóa cache là
        authDomain cố định).
  - (4) native viewer key bất chấp service_map zcloud → `https://evil.invalid`:
        vẫn 200 (kiểm tra host đích SSRF trước khi fetch).
  - (5) download/verify/reset/upload/onboarding đúng wire fixture (GET, query
        `list_noise_ids`, camelCase `listNoiseIds` ở verify, `number_of_files`).
  - (6) nhãn catalog onboarding là 12747.
  - (7) viewer key lỗi business (upstream `error_code` 40001, không trả key) → 502.
  - (8) lỗi business ở lời gọi dữ liệu lộ ra dạng 502 `inner error_code=40001`
        (ánh xạ có sẵn ở `src/zalo/crypto.rs:29`, không nuốt thành ok:true).
- Máy giả chấp nhận cả đường viewer key cũ (`/api/zcloud/get-viewer-key`) lẫn mới,
  để test ĐỎ rơi đúng vào assert fixture, không phải vì máy giả panic.

## Commit

| Commit | Nội dung |
|--------|----------|
| `6fab53f04` | Test contract ĐỎ — fixture PC + kiểm hợp đồng Cloud (I:79-86) |
| `bbafa564e` | Máy giả chấp nhận cả đường viewer key cũ (ĐỎ sạch) |
| `a25042448` | Sửa kỳ vọng lỗi business theo hành vi thật (502 `inner error_code=...`) |
| `c1bc36f54` | Cherry-pick -1-2: sửa route/verb Cloud theo PC (K7) (`daff32300`) |
| `4501427bf` | Cherry-pick -1-2: kiểm tra host đích trước khi lấy viewer key (`b64a46f34`) |
| (báo cáo) | Báo cáo này |

## Kiểm chứng (số liệu thật)

- **ĐỎ trước xanh** (`cargo test --lib cloud_pc`, nền `8e62a49d6`): 3 passed / 5 failed.
  5 lỗi rơi đúng assert fixture: path `/api/zcloud/get-viewer-key` thay vì
  `/api/getCloudViewerKey`; download_urls POST thay vì GET; cache key đổi theo
  service_map (1 lần fetch thừa); native 502 `url_zalo_bi_chan` với `evil.invalid`;
  nhãn onboarding 12746 thay vì 12747. 3 test qua ngay trên nền là test tự kiểm
  fixture + 2 test bảo vệ lỗi business (hành vi lỗi đã có sẵn ở nền).
- **XANH sau cherry-pick** (`cargo test --lib cloud_pc -- --test-threads=4`):
  **8 passed / 0 failed** (19.23s).
- **`cargo test --lib rest::`**: **155 passed / 7 failed** (756.14s). 7 fail đúng
  7 lỗi đã biết, đã xác minh có sẵn ở nền `8e62a49d6` trong báo cáo -1-3: 6 call/audio
  UDP/loopback (`call_tests`: media_status, real_udp_snapshot_audio,
  real_video_snapshot_mjpeg, speaker_url_ssrf; `p0_b1_tests`: b5_5_audio_in_unheld,
  p0_7_gain_audio) + 1 QR flaky (`account_qr_tests::add_secondary_account_qr_receives_ws_601_transfer_after_login_and_syncs_messages`
  — chạy riêng thì **pass**, 16.76s). Không test `svc_*` nào fail (43 dòng svc trong log
  đều ok). Thay đổi của phiếu không chạm code call/audio/QR.
- **Node** (`node --test tests/*.cjs`): **457 tests / 411 pass / 46 fail** — khớp đúng
  số nền (46 fail = 45 thiếu Chrome + 1 lỗi JS cũ). B2 không thêm test Node nên số
  test bằng nền, không hồi quy.
- **Contract** (`python3 tests/contract/kiem_addon_ci.py`): `ADDON_CI_CHECK_OK=1`,
  VERSION=0.2.17, WORKFLOWS=6. Exit 0.
- **`cargo check --all-targets`**: exit 0. 12 warning đều có sẵn ở nền (deprecated
  `fetch_update`, unused import…), không warning nào từ file mới.
- **`ocr delegate preview --from 8e62a49d6 --to HEAD`**: 8 file / 4 reviewable
  (+577/−80). `ocr delegate rule` cho 4 file reviewable (JSON spelling + Rust review
  principles), tự soát theo rule: **0 critical / 0 high / 0 medium**. File test
  (`svc_cloud_contract_tests.rs`, `svc_*_tests.rs`, `svc_tests.rs`) bị loại theo
  `default_path` nên không nằm trong phạm vi review.
- **`git diff --check`**: sạch.

## Lưu ý kỹ thuật (để Kiểm Định soát)

- Trong test, `ZaloEndpoints::loopback` map mọi host về loopback nên host đích KHÔNG
  quan sát được trực tiếp ở máy giả; host được kiểm gián tiếp bằng (a) hành vi khóa
  cache (test 3) và (b) service-map độc lập + chặn SSRF (test 4).
- `imei` trong body viewer key cũ là quy ước transport của Ralo, không phải bằng
  chứng PC; fixture ghi rõ placeholder `"<device>"`.
- Verify dùng camelCase `listNoiseIds`, download dùng snake_case `list_noise_ids` —
  đúng y PC, không phải lỗi đánh máy.
- GET mang `params` đã mã hóa trong query; POST mang trong form body.
- Viewer key/enk không bao giờ vào log/UI (test không log key; code sản phẩm không
  log key — đã soát ở -1-2).

## CHƯA KIỂM — kiểm live trên tài khoản TEST

Con **không có tài khoản thử, không dùng tài khoản thật**, nên phần "kiểm live trên
tài khoản TEST" trong phiếu **chưa làm được**. Cần GM cung cấp tài khoản/nhóm thử
hoặc chạy kiểm giúp. Quy trình kiểm live (để GM/Kiểm Định chạy):

1. Đăng nhập tài khoản TEST trên WebUI, mở Cloud (zcloud) và Family (zfamily).
2. Lạnh: xóa cache viewer key (khởi động lại), mở Cloud lần đầu → mạng phải thấy
   đúng 1 GET `https://wpa.zalo.me/api/getCloudViewerKey` với params rỗng; nóng:
   mở lại → 0 lần fetch thêm.
3. Tải file Cloud: URL tải về phải dùng được (không hết hạn ngay), file lớn tải đủ,
   hủy tải giữa chừng không kẹt queue.
4. Verify/reset queue: sau khi hủy tải, reset queue rồi tải lại phải chạy.
5. Upload: tải lên 1 file → server trả upload URL đúng, file lên được.
6. Onboarding: tài khoản chưa onboarding → xác nhận hoàn tất phải gọi command 12747
   (`submit_onboarding_info`), không phải 12746.
7. Kiểm tra log/UI không chứa viewer key/enk ở bất kỳ bước nào.
8. Đổi tài khoản/thiết bị khác → viewer key phải khác (đúng theo account/device).

## Kết quả

Hợp đồng Cloud + fixture PC + 8 test contract (8/8 xanh). Nền sửa là 2 commit -1-2
đã REVIEW PASS. Còn chờ: REVIEW của Kiểm Định + kiểm live trên tài khoản TEST
(xem mục trên).
