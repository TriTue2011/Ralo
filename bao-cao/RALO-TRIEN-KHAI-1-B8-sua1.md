# RALO-TRIEN-KHAI-1-B8-sua1 — Sửa 2 điểm B8 theo soát benbap115

- Phiếu: RALO-TRIEN-KHAI-1-B8-sua1 (GM giao msg-20261201-gm-giao-B8-sua1-muse3, 12:04:36+07 ngày 2026-12-01, theo lệnh ba 12:02; đã ack 05:15:26Z, trễ ~50 giây so hạn 10 phút)
- Nền: nhánh `muse/muse1-gm/RALO-TRIEN-KHAI-1-B8`, đầu `f35ee5c8e`
- Nhánh: `muse/muse3-tho-rust/RALO-TRIEN-KHAI-1-B8-sua1`
- Người soát: muse6-kiem-dinh

## Đã sửa (đúng phạm vi, không sửa ngoài)

### M1 — Sửa nhãn dòng 183 dịch vụ (static/zalo/app.js:8688)
- Cũ: `Chưa kiểm chứng (trả unverified): 183 dịch vụ`
- Mới: `Trả unverified (zca hoặc multistep): 183 dịch vụ`
- Lý do: cụm "Chưa kiểm chứng" trùng với mục `Danh sách chưa kiểm chứng (247)` ngay bên dưới, gây nhầm (183 ≠ 247). Nhãn mới nói rõ đây là số dịch vụ **trả** unverified (zca hoặc multistep), khớp với dòng trace `unverified (zca hoac multistep): 183`.
- Giữ nguyên cả 2 số (183, 247) và toàn bộ logic — chỉ đổi nhãn.

### L3 — Fallback 'Tài khoản' cho trace khi chưa có nhãn (src/rest/info_api.rs)
- `service_status_trace`: nhãn tài khoản lấy bằng `row["nhan"].as_str().filter(|s| !s.trim().is_empty()).unwrap_or("Tài khoản")`.
- Trước đây: `unwrap_or("?")`, nhưng `nhan` luôn là chuỗi (rỗng `""` khi chưa đặt nhãn, do `accounts.metadata.label()` trả `""`), nên trace in ra nhãn **trống** (`  : dang nhap=...`), không phải `?`.
- Nay: thiếu/rỗng/chỉ khoảng trắng đều hiện `Tài khoản`, giống WebUI (`a.nhan || "Tài khoản"` ở app.js:8672). Không đổi JSON `/api/svc/status` (vẫn trả `nhan: ""` khi chưa đặt nhãn; WebUI đã tự fallback).

## Commit
1. `513822d28` — test ĐỎ cho M1 + L3 (Node test 2 fail đúng assertion nhãn mới, 2 pass/1 fail; Rust `svc_status_box_matches_catalog_and_b1` fail đúng dòng 377).
2. `0ee87db78` — sửa M1 + L3 (xanh lại, xem kiểm chứng dưới).
3. `<xem git log>` — báo cáo tổng kết này (commit sau 0ee87db78).

## Kiểm chứng (số thật, chạy trên máy con)
- `node --test tests/ralo_svc_status_box_test.cjs`: **3/3 pass** (trước sửa: 2 pass / 1 fail).
- `node --test tests/ralo_dich_vu_tab_test.cjs`: **9/9 pass**.
- `cargo test --lib rest::`: **148 pass / 7 fail** — cả 7 fail đều đã có sẵn, không nằm trong file sửa:
  - 6 fail `WouldBlock` (sandbox chặn UDP): 4 `rest::call_tests::*` (media_status, real_udp_snapshot_audio, real_video_snapshot_mjpeg, speaker_url_ssrf) + 2 `rest::p0_b1_tests::*` (b5_5_audio_in_unheld, p0_7_gain_audio_in_upgrade_video). Riêng test SSRF fail ở `unwrap()` trên `sendto` UDP, không phải ở assertion chặn SSRF.
  - 1 fail flaky: `rest::account_qr_tests::add_secondary_account_qr_receives_ws_601_transfer_after_login_and_syncs_messages` — chạy riêng thì **pass**.
  - 2 test trong phạm vi sửa (`rest::info_api::tests::svc_status_box_matches_catalog_and_b1`, `info_is_read_only_and_catalog_matches_dispatch`) đều pass.
- `python3 tests/contract/kiem_addon_ci.py`: **PASS** (`ADDON_CI_CHECK_OK=1; VERSION=0.2.17; WORKFLOWS=6`).
- `cargo clippy --all-targets`: **2 lỗi có sẵn** ở `src/rest/svc_native.rs:254` (`old >= u32::MAX`, `clippy::absurd_extreme_comparisons`) — file này không nằm trong diff của phiếu (sửa lần cuối ở commit 940d33187, thuộc nền), **không phải lỗi mới**, không sửa ngoài phạm vi. 346 warnings ở lib (đã có sẵn).
- `ocr delegate preview --from f35ee5c8e --to 0ee87db78`: **3 file reviewable / 3 total, 13 insertions / 2 deletions, 0 critical/high/medium** (không có phát hiện nào). Đã đọc tay đủ 3/3 file.
- `git diff --check`: sạch.

## Chưa kiểm
- Kiểm sống trên tài khoản thử: nhãn mới hiển thị đúng trên WebUI thật và trace xuất ra đúng khi tài khoản chưa có nhãn — cần GM/Kiểm Định chạy trên tài khoản thử (không dùng tài khoản thật).

## Ghi chú
- Lấy giờ +07 bằng `date -u -d "+7 hours"` (`TZ=Asia/Saigon date` trên máy con trả giờ UTC).
- Không đặt worktree/build trong /tmp (tmpfs 512M đầy — bài học ở -1-3).
