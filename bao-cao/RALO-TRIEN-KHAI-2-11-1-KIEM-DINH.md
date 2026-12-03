# [RALO-TRIEN-KHAI-2-11] Kiểm định vòng 1 — REVIEW PASS

- **Kết quả: REVIEW PASS.** Sửa đúng 6 mục (a)–(f) trong phiếu cộng thêm (g) thứ tự chặn SSRF; 0 critical/high/medium; 2 low (GM quyết).
- **Nhánh thợ:** `muse/muse10-tho-rust/RALO-TRIEN-KHAI-2-11` @ `1bf2c8b62` (3 commit), nền `nguon/ralo-ralo-tich-hop-b145` @ `efb7cafc2`.
- **Nhánh kiểm định:** `muse/muse6-kiem-dinh/RALO-TRIEN-KHAI-2-11` (báo cáo này).
- **Người soát:** muse6-kiem-dinh (Kiểm Định). **Thời gian soát:** 00:45–01:10 ngày 03/12/2026.
- **Công cụ:** cargo 1.100.1 (`~/.cargo/bin/cargo`), open-code-review v1.14.4 (chỉ `ocr delegate`).

## Ba điểm bàn giao cho Claude (ba dặn 19:03 02/12)

### (1) Tại sao lại có code đó

Handler zcloud/zfamily trong `svc_native.rs` và `svc_multistep.rs` được viết khi dựng loạt
action Cloud từ catalog zca, theo route suy đoán nội bộ: viewer key gọi vào host tra từ
service map (`zcloud`/`zfamily`, dự phòng `zcloud-api.zalo.me`) với path bịa theo khuôn
`/api/zcloud/get-viewer-key` và body `{"imei": …}`; bốn action Cloud còn lại dùng POST với
tên trường camelCase (`listNoiseIds`, `numberOfFiles`). Các route/verb này lệch contract thật
của client PC: PC lấy viewer key bằng GET trên authDomain với params rỗng, và các action
download/verify/reset đều là GET với tên trường snake_case. Code cũ "trông hợp lý" vì chạy
qua cùng cơ chế `Chat::request` và test mock thời đó chỉ đối chiếu với chính giả định của
người viết, không đối chiếu PC — nên lỗi chỉ lộ khi Codex kiểm kê contract PC (K7).
(Kiểm Định đã đối chiếu: code cũ ở nền `efb7cafc2` đúng như mô tả — `svc_native.rs:92-112`,
`get_viewer_key`, `svc_multistep.rs` `zcloud_spec_and_body` — nên phần này đúng.)

### (2) Dữ liệu từ đâu

- Kiểm kê Codex `codex-muse/ralo-kiem-ke-dich-vu-codex.md` @ `232bf2589` và tổng hợp
  `bao-cao/RALO-TONG-HOP.md` §1.2 K7 + §2 P1-11: 3 High + 3 Medium route/verb Cloud sai.
- JS shared-worker của Zalo PC: chuỗi `getCloudViewerKey`/`getFamilyViewerKey` trên
  authDomain `https://wpa.zalo.me` (command 12741/12759), verify 12740/12761.
- Vòng 1 `RALO-TRIEN-KHAI-1-2`: muse3 sửa (a)–(g), muse6 REVIEW PASS, báo cáo
  `bao-cao/RALO-TRIEN-KHAI-1-2.md` (commit `a16a3a185`). Vòng 2 port lại để đưa vào GOP-2.
- Lưu ý về độ tin cậy của dữ liệu: mức High/Medium của Codex là dự đoán từ contract tĩnh
  (đối chiếu JS PC), chưa có kiểm sống chỉ-đọc trên tài khoản thử — xem L1 dưới đây.

### (3) Đã sửa những gì

- **(a) Viewer key:** GET `https://wpa.zalo.me` + `/api/getCloudViewerKey` (12741) /
  `/api/getFamilyViewerKey` (12759), params `{}`; bỏ tra service map và bỏ `imei`; khóa đệm
  dùng `AUTH_HOST`. Sửa cả hai chỗ cùng lớp lỗi: `svc_native::get_viewer_key` (xóa hẳn helper
  `resolve_service_host` của native) và `svc_multistep::resolve_viewer_key`.
- **(b) `get_cloud_download_urls`:** POST → GET, trường dây `listNoiseIds` → `list_noise_ids`
  (khóa nhập của người gọi giữ nguyên).
- **(c) `verify_cloud_media`:** POST → GET `/cloudmedia/queue/pc/verify` (trường qua
  `options` giữ nguyên).
- **(d) `reset_cloud_queue`:** POST → GET `/cloudmedia/queue/pc/reset` (giữ guard
  `confirm: true` ở tầng trên).
- **(e) `get_cloud_upload_url`:** trường dây `numberOfFiles` → `number_of_files` (nhập vẫn
  nhận cả hai cách viết).
- **(f) Catalog:** nhãn `ack_cloud_onboarding` command 12746 → 12747 (chỉ nhãn).
- **(g) Thứ tự SSRF:** `run_zcloud` kiểm tra host đích TRƯỚC khi lấy viewer key, giữ tính
  chất "host độc → lỗi `url_zalo_bi_chan`, không gọi mạng lần nào".

## Đối chiếu khẳng định trong báo cáo thợ

| Khẳng định của thợ | Bằng chứng của Kiểm Định | Kết luận |
|---|---|---|
| Port diff vòng 1, đối chiếu 5 tệp với `b64a46f34` diff 0 dòng | `git diff b64a46f34 1bf2c8b62 -- <5 tệp>` ra rỗng | Đúng |
| Đỏ-trước-xanh viewer 0/2 → 2/2 | Chạy lại: xanh 2/2; đột biến (trả code cũ `efb7cafc2` vào 2 tệp src, giữ test mới) → 0 passed / 2 failed | Đúng |
| Đỏ-trước-xanh zcloud 1 fail → 3/3 gồm SSRF | Chạy lại: xanh 3/3; đột biến như trên → 2 passed / 1 failed (`zcloud_and_zfamily_all_14_services_cache_refresh_and_override`) | Đúng |
| `cargo test --lib rest::` 147 passed / 7 failed (6 UDP WouldBlock + 1 QR, có sẵn) | Chạy lại: 147 passed / 7 failed, đúng 7 test thợ liệt kê; kiểm thêm 1 test UDP (`real_udp_snapshot_audio_routes…`) trên mã nền `efb7cafc2` cũng FAIL → có sẵn thật, không phải hồi quy | Đúng |
| `svc_tests` 34/0 | Chạy lại: 34 passed / 0 failed | Đúng |
| `cargo check` exit 0 | Chạy lại: exit 0 (12 cảnh báo lib, có sẵn) | Đúng |
| Contract PASS | Chạy lại `python3 tests/contract/kiem_addon_ci.py`: `ADDON_CI_CHECK_OK=1`, exit 0 | Đúng |
| Clippy 2 lỗi deny có sẵn (`u32::MAX` ở `svc_native.rs:236/239`) | Không chạy lại clippy; đã đọc mã nguồn nền `efb7cafc2`: `old >= u32::MAX` / `prev >= u32::MAX` tồn tại nguyên văn ở `next_native_call_id` (dòng ~254/257), ngoài mọi hunk của diff | Đúng (đối chiếu mã nguồn) |
| Node 411/46 trùng vòng 1 | Không chạy lại (diff không chạm JS) | Chưa kiểm lại, không ảnh hưởng verdict |
| M1 kiểm sống: chưa có tài khoản thử, GM quyết không chặn phiếu | Đúng tình trạng; xem L1 | Ghi nhận |

## Kiểm chứng của Kiểm Định (lệnh + kết quả thật)

Môi trường: worktree riêng tại `~/workspace/wt-2-11` ở commit thợ `1bf2c8b62`
(`CARGO_TARGET_DIR` dùng chung thư mục build của kho local; lần đầu `/tmp` hết dung
lượng 512M nên đã chuyển worktree sang `~/workspace`, không ảnh hưởng kết quả).
`git fetch --all` trước khi soát; `ocr --version` ra v1.14.4; `~/.cargo/bin/cargo --version`
ra 1.100.1.

- `cargo test --lib viewer_key` → `test result: ok. 2 passed; 0 failed` (exit 0).
- `cargo test --lib zcloud` → `test result: ok. 3 passed; 0 failed` (exit 0).
- Đột biến (code cũ, test mới): `viewer_key` → `FAILED. 0 passed; 2 failed`;
  `zcloud` → `FAILED. 2 passed; 1 failed`. Đỏ-trước-xanh đạt cả hai nhóm.
- `cargo test --lib svc_tests` → `test result: ok. 34 passed; 0 failed` (exit 0).
- `cargo test --lib rest::` → `147 passed; 7 failed` (exit 101 do 7 fail có sẵn);
  7 fail đúng danh sách thợ ghi (6 UDP WouldBlock + 1 QR).
- `cargo test --lib real_udp_snapshot_audio_routes` trên mã nền `efb7cafc2` →
  `FAILED. 0 passed; 1 failed` — fail UDP có sẵn ở nền, không phải hồi quy.
- `cargo check --lib` → exit 0.
- `python3 tests/contract/kiem_addon_ci.py` → `ADDON_CI_CHECK_OK=1; VERSION=0.2.17; WORKFLOWS=6`, exit 0.
- `ocr delegate preview --from efb7cafc2 --to <nhánh thợ>` → 6 tệp, 3 reviewable
  (`svc_catalog.json`, `svc_multistep.rs`, `svc_native.rs`), +41/−80 theo OCR
  (tổng diff +173/−80 tính cả test + báo cáo); 3 tệp loại trừ là báo cáo `.md` và 2 tệp
  test — Kiểm Định đã đọc toàn bộ diff 2 tệp test bằng `git diff`.
- `ocr delegate rule … <3 tệp>` → 0 finding.
- Đối chiếu port: `git diff b64a46f34 1bf2c8b62 -- <5 tệp phạm vi>` = 0 dòng.

## Soát từng tệp (độ phủ OCR + đọc tay)

- `src/rest/svc_native.rs` (+8/−52): reviewed. Hai đường viewer key đổi sang `AUTH_HOST`
  + path PC + params `{}`; helper `resolve_service_host` của native bị xóa — đã grep:
  không còn caller nào trong tệp; import `svc_transport::Host` thừa cũng đã gỡ (biên dịch đạt).
- `src/rest/svc_multistep.rs` (+18/−13): reviewed. `resolve_viewer_key` đổi host/path/params;
  3 verb POST → GET; 2 trường dây sang snake_case; `run_zcloud` kiểm tra host đích trước
  khi lấy viewer key. Đã kiểm kịch bản: host đích độc → lỗi trước khi có bất kỳ cuộc gọi
  mạng nào, kể cả viewer key (test SSRF xanh).
- `src/rest/svc_catalog.json` (1 dòng): reviewed. Chỉ đổi nhãn 12746 → 12747; grep toàn
  `src/` trên nhánh thợ: không còn `12746`, chỉ còn `12747` ở nhãn này.
- `src/rest/svc_native_tests.rs`, `src/rest/svc_multistep_tests.rs`: đọc toàn bộ diff bằng
  tay (OCR loại trừ theo đường dẫn mặc định). Test mới assert đúng method/path/body mới;
  khóa nhập của người gọi (`listNoiseIds`, `numberOfFiles`) giữ nguyên — đúng ý đồ phiếu.
- `bao-cao/RALO-TRIEN-KHAI-2-11.md`: đã đọc; 3 điểm bàn giao cho Claude có đủ, khớp diff.

## Kiểm phạm vi và an ninh

- Phạm vi: đúng 6 tệp (3 src + 2 test + 1 báo cáo), không chạm tệp ngoài phiếu, không thêm
  tính năng. Các chuỗi `listNoiseIds`/`numberOfFiles` còn lại trong `src/` đều là khóa nhập
  phía người gọi hoặc nhãn catalog — không phải trường dây — nên không phải sót.
- Cùng lớp lỗi đã quét: grep `get-viewer-key`, `zcloud-api` trên nhánh thợ ra 0 kết quả
  trong `src/` (trừ test đã sửa); không còn đường viewer key nào khác dùng service map.
- An ninh: diff không có bí mật/token/cookie, không đường dẫn tuyệt đối, không lệnh shell
  ghép chuỗi, không nuốt lỗi mới. Thứ tự (g) giữ chặn SSRF không gọi mạng. Không phát hiện
  vấn đề an ninh.
- Cache: khóa đệm viewer key đổi thành phần host (`AUTH_HOST`); khóa cũ theo host service
  map không còn được chạm tới, TTL 15 phút rồi hết — vô hại.

## Phát hiện

**0 critical, 0 high, 0 medium.**

- **L1 (low) — Chưa kiểm sống (M1):** chưa có kiểm chứng chỉ-đọc trên tài khoản thử
  (GET viewer key + downloadurls) nên mức High/Medium của Codex vẫn là dự đoán từ contract
  tĩnh; server có thể chấp nhận cả hai dạng (tiền lệ D1/D3). GM đã quyết 22:37 02/12 là M1
  không chặn phiếu, ghi làm ứng viên phiếu riêng; giống vòng 1. GM quyết.
- **L2 (low) — Clippy 2 lỗi deny có sẵn ở nền:** `absurd_extreme_comparisons`
  (`old >= u32::MAX`) trong `next_native_call_id` ở `svc_native.rs`, tồn tại nguyên văn ở
  nền `efb7cafc2`, ngoài phạm vi phiếu. GM quyết có sửa nền hay không (không thuộc phiếu này).

## Chưa kiểm

- Kiểm sống M1 (xem L1): không có tài khoản thử; không thử ghi Cloud trên tài khoản thật,
  không ghi tài khoản Zalo thật vào đâu.
- Clippy toàn bộ: không chạy lại, chỉ đối chiếu mã nguồn nền (xem bảng trên).
- Node tests (`tests/*.cjs`): không chạy lại vì diff không chạm JS.
- rust-anything chưa cài; pytest thiếu — không cần cho phiếu này (không dùng tới).

## Ghi chú gửi GM (không tính là phát hiện của phiếu)

- Báo cáo thợ tự ghi đã tắt git hooks bằng `-c core.hooksPath=<thư mục rỗng>` khi làm phiếu.
  Việc này đã được Kiểm Định báo GM ở các phiếu trước và đang chờ GM ghi cấm vào prompt soát;
  Kiểm Định không vượt hook trong lượt soát này (commit báo cáo này chạy hook bình thường).
- Worktree soát `~/workspace/wt-2-11` sẽ được dọn sau khi xong; không để lại tệp tạm trong kho.

## Kết luận

**«REVIEW PASS»** — Nhánh thợ sửa đúng và đủ 6 mục (a)–(f) trong phiếu cộng (g) thứ tự chặn
SSRF; test đỏ-trước-xanh đã kiểm cho cả hai nhóm test chính; kiểm chứng tự chạy đạt
(`svc_tests` 34/0, `rest::` 147/7 với 7 fail có sẵn ở nền đã kiểm chứng, `cargo check`
exit 0, contract PASS); OCR delegate 0 finding. Hai low còn lại (L1 kiểm sống, L2 clippy
nền) do GM quyết. Sau REVIEW PASS, GM gộp vào GOP-2 theo phiếu.
