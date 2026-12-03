# [RALO-TRIEN-KHAI-2-11] Sửa route/verb Cloud sai (High, P1-11) — vòng 2

- **Nhánh:** `muse/muse10-tho-rust/RALO-TRIEN-KHAI-2-11`, nền `nguon/ralo-ralo-tich-hop-b145` đầu `efb7cafc2`
- **Người làm:** muse10-tho-rust (Thợ Rust 3); **Kiểm Định:** muse6-kiem-dinh
- **Trạng thái:** xong phần code + kiểm chứng, chờ Kiểm Định soát (chưa tự kết luận REVIEW)

## Kết quả tóm tắt

Port nguyên vẹn diff vòng 1 `RALO-TRIEN-KHAI-1-2` (muse3-tho-rust, muse6 đã REVIEW PASS)
sang nền vòng 2. Năm tệp phạm vi (`svc_native.rs`, `svc_multistep.rs`, `svc_catalog.json`,
`svc_native_tests.rs`, `svc_multistep_tests.rs`) không đổi giữa nền vòng 1 `8e62a49d6` và
nền vòng 2 `efb7cafc2`, nên diff port sạch; sau khi port, đối chiếu 5 tệp với đầu vòng 1
`b64a46f34` cho **diff 0 dòng** (giống hệt bản đã REVIEW PASS).

- Commit `7c63e131a` — (a)–(f) + test đi kèm (port `daff32300`, 36+/78−, khớp thống kê vòng 1).
- Commit `bd5b3f138` — (g) kiểm tra host đích trước khi lấy viewer key (port `b64a46f34`, 5+/2−).

## Ba điểm bàn giao cho Claude (ba dặn 19:03 02/12)

### (1) Tại sao lại có code đó

Handler zcloud/zfamily trong `svc_native.rs` và `svc_multistep.rs` được viết khi dựng loạt
action Cloud từ catalog zca, theo route **suy đoán nội bộ**: viewer key gọi vào host tra từ
service map (`zcloud`/`zfamily`, dự phòng `zcloud-api.zalo.me`) với path bịa theo khuôn
`/api/zcloud/get-viewer-key` và body `{"imei": …}`; bốn action Cloud còn lại dùng POST với
tên trường camelCase (`listNoiseIds`, `numberOfFiles`). Các route/verb này lệch contract thật
của client PC: PC lấy viewer key bằng GET trên authDomain với params rỗng, và các action
download/verify/reset đều là GET với tên trường snake_case. Code cũ "trông hợp lý" vì chạy
qua cùng cơ chế `Chat::request` và test mock thời đó chỉ đối chiếu với chính giả định của
người viết, không đối chiếu PC — nên lỗi chỉ lộ khi Codex kiểm kê contract PC (K7).

### (2) Dữ liệu từ đâu

- Kiểm kê Codex `codex-muse/ralo-kiem-ke-dich-vu-codex.md` @ `232bf2589` và tổng hợp
  `bao-cao/RALO-TONG-HOP.md` §1.2 K7 + §2 P1-11: 3 High + 3 Medium route/verb Cloud sai.
- JS shared-worker của Zalo PC: chuỗi `getCloudViewerKey`/`getFamilyViewerKey` trên
  authDomain `https://wpa.zalo.me` (command 12741/12759), verify 12740/12761.
- Vòng 1 `RALO-TRIEN-KHAI-1-2`: muse3 sửa (a)–(g), muse6 REVIEW PASS, báo cáo
  `bao-cao/RALO-TRIEN-KHAI-1-2.md` (commit `a16a3a185`). Vòng 2 giao lại để đưa vào GOP-2.
- Kiểm chứng tĩnh trên nền vòng 2: đọc trực tiếp code cũ tại `svc_native.rs:92-112`,
  `get_viewer_key` (:1442-1470), `svc_multistep.rs:341-387` (`resolve_viewer_key`) và
  `zcloud_spec_and_body` (:490-560), `svc_catalog.json:3` — khớp mô tả phiếu.

### (3) Đã sửa những gì

- **(a) Viewer key:** GET `https://wpa.zalo.me` + `/api/getCloudViewerKey` (12741) /
  `/api/getFamilyViewerKey` (12759), params `{}`; bỏ tra service map và bỏ `imei`; khóa đệm
  dùng `AUTH_HOST`. Sửa **cả hai chỗ** cùng lớp lỗi: `svc_native::get_viewer_key` (xóa hẳn
  helper `resolve_service_host` của native) và `svc_multistep::resolve_viewer_key`.
- **(b) `get_cloud_download_urls`:** POST → GET, trường dây `listNoiseIds` → `list_noise_ids`
  (khóa nhập của người gọi giữ nguyên).
- **(c) `verify_cloud_media`:** POST → GET `/cloudmedia/queue/pc/verify` (trường qua
  `options` giữ nguyên).
- **(d) `reset_cloud_queue`:** POST → GET `/cloudmedia/queue/pc/reset` (giữ guard
  `confirm: true` ở tầng trên).
- **(e) `get_cloud_upload_url`:** trường dây `numberOfFiles` → `number_of_files` (nhập vẫn
  nhận cả hai cách viết).
- **(f) Catalog:** nhãn `ack_cloud_onboarding` command 12746 → 12747 (chỉ nhãn).
- **(g) Thứ tự SSRF:** `run_zcloud` kiểm tra host đích **trước** khi lấy viewer key. Sau (a),
  host viewer key cố định ở authDomain nên thứ tự cũ sẽ gọi mạng hợp lệ trước khi chặn host
  đích độc; đổi thứ tự giữ tính chất "host độc → lỗi `url_zalo_bi_chan`, không gọi mạng lần
  nào". Test SSRF cũ giữ nguyên và xanh.

## Kiểm chứng (lệnh + kết quả thật)

Môi trường: clone sạch từ bare repo trên server theo quyết GM (B) 22:37 +07
(`msg-20261202-gm-quyet-2-11-b-muse10-tho-rust`): không dùng bản clone đã bị gắn cờ;
hooks tắt bằng `-c core.hooksPath=<thư mục rỗng>` cho mọi lệnh git (`.git/hooks` chỉ có
file `.sample`); đã đọc kiểm dạng văn bản: repo không có `build.rs`, không `.cargo/config`,
`Cargo.toml` không `[patch]`/phụ thuộc git.

### Đỏ trước (test vòng 1 áp lên mã cũ nền `efb7cafc2`)

- `cargo test --lib viewer_key` → **FAILED, 0 passed / 2 failed**:
  `moi_lam_get_cloud_viewer_key_and_cache` sai path (`left "/api/zcloud/get-viewer-key"`,
  `right "/api/getCloudViewerKey"`, kèm 502≠200); `moi_lam_get_family_viewer_key_and_cache`
  tương tự với `/api/zfamily/get-viewer-key`.
- `cargo test --lib zcloud` → **FAILED, 2 passed / 1 failed**:
  `zcloud_and_zfamily_all_14_services_cache_refresh_and_override` thiếu `vk-zcloud-1`
  (left `""`) và 502≠200 ở `get_cloud_info`.

### Xanh sau (sau 2 commit)

- `cargo test --lib viewer_key` → **ok, 2 passed / 0 failed**.
- `cargo test --lib zcloud` → **ok, 3 passed / 0 failed** (gồm
  `zcloud_ssrf_and_18_actions_require_auth` và `zcloud_validation_errors_never_call_network`).
- Đối chiếu trung thực port: `git diff b64a46f34 HEAD -- <5 tệp>` = **0 dòng**.
- `cargo test --lib rest::` → **147 passed / 7 failed** (exit 101, 744s). Cả 7 fail đều
  ngoài phạm vi diff và trùng lớp lỗi vòng 1 đã ghi (146/8): 6 fail `WouldBlock`
  (Os code 11) trong test call/audio UDP (`call_tests` ×4, `p0_b1_tests` ×2 — tệp không
  chạm tới) + 1 fail QR tài khoản phụ (`account_qr_tests`, lớp flaky vòng 1).
  Riêng `svc_tests` (module chứa code sửa): **34 ok / 0 failed**.
- `cargo clippy --lib --tests` → exit 101 do **2 lỗi deny có sẵn từ nền**:
  `absurd_extreme_comparisons` tại `svc_native.rs:236/239` (`old >= u32::MAX`), tồn tại
  nguyên văn ở nền `efb7cafc2` dòng 254/257, ngoài mọi hunk của diff (hunk tại 18/90/1415/1462).
  Tổng cảnh báo: lib 345, lib-test 407 (336 trùng) — toàn bộ là cảnh báo có sẵn của mã cũ;
  không phát sinh chẩn đoán mới trong vùng code đã sửa.
- `cargo check` → **exit 0** (12 cảnh báo có sẵn của lib).
- `node --test tests/*.cjs` → 457 tests, **411 pass / 46 fail** — trùng khớp vòng 1
  (45 thiếu `google-chrome` ENOENT trong môi trường này + 1 `ReferenceError` JS cũ);
  diff không chạm JS.
- `python3 tests/contract/kiem_addon_ci.py` → **PASS** (`ADDON_CI_CHECK_OK=1`, exit 0).
- `ocr delegate preview --from efb7cafc2 --to HEAD` → 3 tệp reviewable
  (`svc_catalog.json`, `svc_multistep.rs`, `svc_native.rs`), +41/−80; tự soát diff:
  không phát hiện thêm ngoài (a)–(g) đã REVIEW PASS ở vòng 1.

### Kiểm sống (M1)

Chưa kiểm sống: worker không có tài khoản thử. GM quyết 22:37 +07: **M1 không chặn phiếu**
(giống vòng 1), ghi làm ứng viên phiếu riêng; không ghi Cloud trên tài khoản thật. Server có
thể chấp nhận cả hai dạng (tiền lệ D1/D3) — sửa để khớp contract PC; mức High/Medium của
Codex là dự đoán từ contract tĩnh cho tới khi có kiểm sống chỉ-đọc (GET viewer key +
downloadurls) trên tài khoản thử.

## Giả định / edge-case / rollback

- **Giả định:** authDomain cố định `https://wpa.zalo.me`; params rỗng = `json!({})` mã hóa
  AES vào query `params` qua cơ chế sẵn của `Chat::request(false, …)` (đã là GET), đúng bản
  vòng 1 đã duyệt.
- **Edge-case đã xét:** khóa đệm viewer key đổi thành phần host → khóa cũ không còn chạm
  tới (TTL 15 phút, vô hại); khóa nhập `listNoiseIds`/`numberOfFiles` của người gọi giữ
  nguyên cả hai cách viết; verify chỉ sai verb, không sai tên trường; reset giữ `confirm`;
  (g) giữ chặn SSRF không gọi mạng kể cả khi host đích độc; `forceRefresh` giữ nguyên.
- **Rollback:** chỉ ở nhánh riêng `muse/muse10-tho-rust/RALO-TRIEN-KHAI-2-11`; GM không gộp
  vào GOP-2 hoặc revert 2 commit nhánh là xong; không chạm main.

## Bàn giao

Đẩy nhánh bằng `git push --receive-pack=/usr/local/bin/nha-muse-receive-pack origin
muse/muse10-tho-rust/RALO-TRIEN-KHAI-2-11`; phiếu chuyển `cho_kiem_dinh`; báo GM để bàn
giao muse6-kiem-dinh soát độc lập. Sau REVIEW PASS, GM gộp vào GOP-2
(`muse/muse10-tho-rust/RALO-TRIEN-KHAI-2-GOP`) theo phiếu.
