# [RALO-TRIEN-KHAI-2-15] B4 M1: chống cursor lùi khi WS và poll ghi cùng kênh

## KẾT QUẢ

**Xong, chờ Kiểm Định.** Sửa M1 (medium) của báo cáo kiểm định B4: con trỏ đồng bộ không còn lùi khi WS consumer và poller ghi cùng kênh lệch nhau — poll lưu Msg = 120, frame WS mang lastActionId = 110 đến sau, store vẫn giữ 120. Kiểm chứng: test đỏ trước xanh sau, `cargo test --lib zalo::cursor::` 4/4, `receive::` 17/17, `b4_` 12/12, `zalo::poll::` 6/6, OCR delegate 0 critical/high/medium (3/3 tệp soát).

## Ba quyết định (chốt trước dòng code đầu)

1. **Khuôn mẫu**: `Cursor::update` + `CursorStore::save` sau ingress thành công — mẫu đã có ở `Poller::run` (`src/zalo/poll.rs:161-185`) và WS consumer (`src/receive.rs:414-428`). Sửa tại điểm chung thấp nhất (`CursorStore::save`, nơi duy nhất hai writer cùng ghi) và tại nơi tính giá trị mới (`Cursor::update`).
2. **Hợp đồng giao diện**: `Cursor::update(&mut self, data)` giữ nguyên chữ ký — trường số (`lastActionId`, `lastActionIdOther`, `queues[].lastId`) chỉ tăng khi giá trị mới parse được dạng số và lớn hơn giá trị cũ; giá trị không parse được dạng số giữ hành vi cũ (ghi đè); đường `resetLastActionId` (server chủ động reset) giữ nguyên. `CursorStore::save` giữ nguyên chữ ký — lưu `max(đã lưu, mới)` từng trường, nguyên tử dưới mutex của store. Hai writer nạp lại bản sao cục bộ từ store sau khi lưu thành công.
3. **Điểm đấu nối**: hai writer là WS consumer (`src/receive.rs:414-428`) và `Poller::run` (`src/zalo/poll.rs:172-185`); điểm chung là `CursorStore::save` (`src/zalo/cursor.rs`). Đo bằng grep: chỉ 2 nơi gọi `CursorStore::save` trong production (`src/receive.rs:423`, `src/zalo/poll.rs:177`); `phone_sync.rs:5843` dùng `cursor.update` trên con trỏ cục bộ tăng dần nên hưởng lợi mà không đổi hành vi.

## Lớp lỗi

**Ghi đè vô điều kiện lên con trỏ đơn điệu.** `Cursor::update` ghi đè `lastActionId` khi giá trị mới khác rỗng; `CursorStore::save` ghi đúng con trỏ được đưa; hai writer giữ bản sao cục bộ nạp một lần lúc spawn (`src/receive.rs:405-406`, `src/zalo/poll.rs:242` qua `spawn_poll`). Cùng lớp: `update` (2 trường scalar + `queues.lastId`), `save`, cả hai bản sao cục bộ. Sửa theo **nguyên tắc** (max theo số khi parse được), không theo danh sách. Căn cứ: báo cáo kiểm định B4 `bao-cao/RALO-TRIEN-KHAI-1-B4-1-KIEM-DINH.md` §M1 (nhánh `muse/muse6-kiem-dinh/RALO-TRIEN-KHAI-1-B4`, đã đối chiếu trực tiếp qua `git show`).

## Đã làm gì

- `src/zalo/cursor.rs`:
  - Thêm `moi_hon(cu, moi)`: cả hai parse được `i64` thì mới > cũ mới lấy; ngược lại lấy mới (giữ hành vi cũ cho id không phải số, ví dụ `"recovered"` trong test poller).
  - `Cursor::update`: chỉ tăng từng trường scalar khi mới hơn; `merge_queues` chỉ thay mục hàng đợi khi `lastId` mới lớn hơn; đường `resetLastActionId` không đổi.
  - Thêm `Cursor::merge_newer(&mut self, other)`: gộp đơn điệu từng trường.
  - `CursorStore::save`: trước khi ghi, gộp `max(đã lưu, mới)` — nguyên tử dưới mutex nên hai writer ghi đồng thời cũng không lùi nhau.
- `src/receive.rs:414-428` (WS consumer) và `src/zalo/poll.rs:172-185` (`Poller::run`): sau khi `save` thành công, nạp lại con trỏ cục bộ từ store (`cursors.load(channel, &uid)`) thay vì giữ `next` — bản sao cục bộ không tụt dưới giá trị writer kia vừa lưu.
- Test mới trong `src/zalo/cursor.rs` (2 test):
  - `update_khong_lui_khi_frame_mang_last_action_id_cu_hon`: 120 rồi 110 → vẫn 120; 130 → 130; id không phải số vẫn ghi đè; reset vẫn có hiệu lực; `queues.lastId` 7 rồi 5 → vẫn 7, 9 → 9.
  - `hai_writer_lech_nhau_store_khong_lui`: poll lưu 120, WS (bản sao cục bộ 100) lưu 110 → store vẫn 120; WS lưu 130 → store 130; 8 luồng ghi đồng thời 110–117 xen 130 → cuối vẫn 130.

## Kiểm chứng (lệnh + kết quả thật)

- Test đỏ trước (trên mã cũ, trước khi sửa): `cargo test --lib zalo::cursor::` — 2 passed / 2 failed (2 test mới fail đúng chỗ: `left: "110"`, `right: "120"`).
- Test xanh sau: `cargo test --lib zalo::cursor::` — **4 passed / 0 failed** (exit 0).
- `cargo test --lib receive::` — **17 passed / 0 failed** (exit 0).
- `cargo test --lib b4_` — **12 passed / 0 failed** (exit 0).
- `cargo test --lib zalo::poll::` — **6 passed / 0 failed** (exit 0).
- `cargo test --lib` toàn bộ (lần 2, chạy xong 13:59:44+07) — **619 passed / 58 failed**, 677 test, 2485,73 s. Đối chiếu danh sách fail với `b4-fail-branch.txt` (55 fail trên nhánh B4, mã giống hệt nền `13faf311a`): **51 fail chung** — toàn bộ là fail sandbox đã biết (UDP `Operation not permitted`/`WouldBlock`/timeout, DNS, QR flaky); **7 fail chỉ có ở lần 2**, chạy lại riêng từng test đều PASS nên là flaky do tải (lần 2 chạy song song với 1 lượt full-suite khác của tiến trình song song trên cùng máy 1,5 CPU nên chậm hơn hẳn lần 1: 2485,73 s so với 1520 s): `receive::tests::startup_and_periodic_read_sync_uses_get_last_msgs_when_lp_chat_has_no_markers` (lỗi `Elapsed(())`, chạy riêng 1 passed/15,40 s), `rest::group_polls::tests::poll_routes_read_fresh_group_and_protect_members_before_kickout` (15,20 s), `rest::multi_tests::profile_route_validates_batches_and_keeps_cache_and_cooldown_per_account` (8,81 s), `rest::multi_tests::two_cookie_jars_poll_ws_dedup_contacts_send_history_calls_cursors_and_webhooks_stay_separate` (11,39 s), `rest::svc_tests::new_account_pin_biz_and_scan_url_services_validation` (7,20 s), `rest::svc_tests::oracle::every_declared_service_matches_python_on_fake_zalo` (9,28 s), `rest::svc_tests::transport::dynamic_zca_domains_require_map_and_validate_raw_input_first` (7,60 s). Ngược lại, **4 fail trong danh sách B4 lại xanh ở lần 2** (flaky chiều ngược). Lần 1: 624/53, 677 test, 1520 s (log bị cắt nên +1 fail chưa xác định; lần 2 đã đối chiếu đầy đủ thay cho lần 1). Kết luận: không hồi quy do mã 2-15; 2 test mới đều xanh trong cả 2 lần chạy đầy đủ.
- `cargo check --all-targets` — exit 0. Warning: lib 12, lib test 12 (8 trùng) — không có warning nào chạm `cursor.rs`/`poll.rs`; 3 warning ở `receive.rs` (:284 biến `mut` thừa, :1751/:2111 import `SinkExt` thừa) đều có sẵn ở nền.
- Node `node --test tests/*.cjs` — **457 test, 411 passed / 46 failed** (exit 1 do 46 fail nền): 45 thiếu Chrome (`spawn google-chrome ENOENT`) + 1 lỗi JS cũ (`syncMacVideoWindow is not defined`) — khớp đúng tập fail nền.
- Contract `python3 tests/contract/kiem_addon_ci.py` — **PASS** (`ADDON_CI_CHECK_OK=1; VERSION=0.2.17; WORKFLOWS=6`, exit 0).
- `git diff --check 13faf311a..HEAD` — sạch.

## Tự soát OCR

- `ocr delegate preview --format json --from 13faf311a --to HEAD`: **3 tệp reviewable / 0 excluded** (+103/−4): `src/zalo/cursor.rs` +97/−2, `src/receive.rs` +3/−1, `src/zalo/poll.rs` +3/−1.
- `ocr delegate rule` cho cả 3 tệp chỉ trả danh sách rule, không có finding tự động; tự soát theo rule: **0 critical / 0 high / 0 medium**. Không bí mật, token, đường dẫn tuyệt đối hay dữ liệu người dùng trong diff; `parse::<i64>()` xử lý qua `match` (không `unwrap`); không lệnh shell/SQL ghép chuỗi; không log bí mật.
- Lưu ý: giá trị `lastActionId` vượt quá `i64` sẽ rơi về hành vi cũ (ghi đè) thay vì so sánh số — chấp nhận được vì id thực tế là số nhỏ, và hành vi cũ là an toàn hơn việc chặn ghi.

## Chưa kiểm

- Kiểm sống trên tài khoản TEST (WS + poll chạy đồng thời, frame WS đến trễ sau reconnect): con không có tài khoản/nhóm thử, không dùng tài khoản thật — nhờ GM cung cấp tài khoản thử hoặc chạy kiểm sống giúp. Hậu quả nếu còn lùi: chỉ giao lại event đã tiêu thụ, dedup hai lớp hấp thụ (như Kiểm Định đã kết luận ở M1).
- Chưa kiểm trên máy macOS (không liên quan — code Rust đa nền tảng, test chạy trên máy con Ubuntu 24.04).

## Nộp

- Nhánh: `muse/muse3-tho-rust/RALO-TRIEN-KHAI-2-15`, nền `13faf311a`.
- Commit: `f619344b4` (code + test) + báo cáo này.
- Đầu nhánh trên kho lúc gửi tin xong (đã kiểm trực tiếp): `a6db4a4ae2a9893908a61b5bd64be1c56a080c97` (= HEAD local lúc đó; commit ghi md5 này đẩy sau sẽ thành đầu nhánh mới — tin xong ghi đúng đầu lúc gửi, như tiền lệ B4).
- Tin báo GM: `msg-20261202-progress-RALO-TRIEN-KHAI-2-15-commit-dau` (md5 `f5ff7651ab5f5a5c0e0a9524da52110e`, khớp inbox GM + outbox server + outbox local); tin xong: `msg-20261202-done-RALO-TRIEN-KHAI-2-15` (md5 `79aa9e256c63442467a71ecf79e469b9`, khớp inbox GM + outbox server + outbox local).
- Môi trường: rustc/cargo 1.100.1, rust-anything 4.1.0, OCR 1.14.4, Node v24.22.1.
