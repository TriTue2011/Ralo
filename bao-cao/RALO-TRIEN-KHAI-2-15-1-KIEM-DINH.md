# [RALO-TRIEN-KHAI-2-15] Kiểm định: chống cursor lùi khi WS và poll ghi cùng kênh — REVIEW PASS

## KẾT QUẢ

**REVIEW PASS.** Vòng 2 sửa đúng M1 (medium) của báo cáo kiểm định B4: con trỏ đồng bộ không còn lùi khi WS consumer và poller ghi cùng kênh lệch nhau — poll lưu Msg = 120, frame WS mang lastActionId = 110 đến sau, store vẫn giữ 120. Kiểm chứng tự chạy đạt: test cursor 4/4, `receive::` 17/17, `b4_` 12/12, `zalo::poll::` 6/6; đột biến (vô hiệu hoá điều kiện đơn điệu) làm cả 2 test mới HỎNG đúng chỗ; OCR delegate 3/3 tệp soát, 0 critical/high/medium. Không hồi quy: bộ test đầy đủ `cargo test --lib` tự chạy được **626 passed / 51 failed** — đúng tập 51 fail nền B4 (5 signaling relay + 1 DNS + 34 UDP + 4 `rest::call_tests` + 2 `p0_b1_tests` + 5 `phone_sync`, toàn lỗi sandbox; 7 test flaky thợ gặp đều xanh trong lượt này).

## Phạm vi soát

- Phiếu: `RALO-TRIEN-KHAI-2-15` — «B4 M1: chống cursor lùi khi WS và poll ghi cùng kênh», vòng 2 sửa M1 của `bao-cao/RALO-TRIEN-KHAI-1-B4-1-KIEM-DINH.md`.
- Nhánh thợ: `muse/muse3-tho-rust/RALO-TRIEN-KHAI-2-15` @ `a38836e5d`, nền `muse/muse3-tho-rust/RALO-TRIEN-KHAI-1-B4` @ `13faf311a` (merge-base `13faf311a`).
- Diff soát: 4 tệp, +162/−4 — 3 tệp mã (`src/zalo/cursor.rs` +97/−2, `src/receive.rs` +3/−1, `src/zalo/poll.rs` +3/−1) + 1 báo cáo thợ (`bao-cao/RALO-TRIEN-KHAI-2-15.md`, 59 dòng, không soát mã).
- Không chạm tệp ngoài phạm vi phiếu; không thêm tính năng, không đổi config/hook/cron, không thêm dependency.

## Đối chiếu từng khẳng định trong báo cáo thợ

| Khẳng định của thợ | Bằng chứng của Kiểm Định | Kết luận |
|---|---|---|
| `Cursor::update` chỉ tăng khi giá trị mới lớn hơn (so số khi parse được); `resetLastActionId` không đổi | Đọc `src/zalo/cursor.rs:22-27,73-79`: `moi_hon` so `i64` khi cả hai parse được, ngược lại giữ hành vi cũ (ghi đè); đường reset ở `:70-72` không đổi | Đúng |
| `CursorStore::save` lưu `max(đã lưu, mới)` từng trường, nguyên tử dưới mutex | Đọc `src/zalo/cursor.rs:111-125`: `effective.merge_newer(cursor)` chạy trong lúc giữ `self.data` lock; `merge_newer` (`:58-63`) gộp từng trường + hàng đợi | Đúng |
| WS consumer (`receive.rs:414-428`) và `Poller::run` (`poll.rs:172-185`) nạp lại bản sao cục bộ từ store sau khi lưu | Đọc diff: `*cursor = cursors.load(channel, &uid)` và `self.cursor = cursors.load(channel, &uid)`; biến `cursors`/`uid` có sẵn trong phạm vi cả hai chỗ | Đúng |
| Chỉ 2 nơi gọi `CursorStore::save` trong production | Grep: `src/receive.rs:423`, `src/zalo/poll.rs:177`; các `save` còn lại nằm trong test (`poll.rs:679`, `legacy_account_tests.rs:14`, `phone_sync.rs:14137`) | Đúng |
| `phone_sync.rs:5843` dùng `cursor.update` trên con trỏ cục bộ tăng dần nên hưởng lợi mà không đổi hành vi | Đọc `src/zalo/phone_sync.rs:5836-5843`: vòng long-poll, `cursor.update(&data)` với id tăng dần | Đúng |
| Test đỏ trước: 2 passed / 2 failed trên mã cũ | Kiểm Định tự đột biến (xem mục «Đột biến»): 2 passed / 2 failed, đúng 2 test mới hỏng | Đúng (tái hiện bằng đột biến) |
| Test xanh sau: cursor 4/4, `receive::` 17/17, `b4_` 12/12, `zalo::poll::` 6/6 | Tự chạy lại, xem mục «Kiểm chứng» | Đúng |
| `cargo test --lib` toàn bộ 619 passed / 58 failed, không hồi quy (51 chung nền B4 + 7 flaky) | Tự chạy lại: **626 passed / 51 failed** (677 test, 898,03 s, exit 101 do 51 fail nền). 51 fail đúng tập nền B4 mà Kiểm Định đã xác lập ở lượt B4 (623/52): 5 signaling relay + 1 DNS + 34 UDP + 4 `rest::call_tests` + 2 `p0_b1_tests` + 5 `phone_sync` — toàn lỗi sandbox (`Operation not permitted`/`WouldBlock`/`Elapsed(())`); 1 fail QR flaky của nền lần này xanh; 7 test flaky thợ gặp đều xanh trong lượt này; không fail nào chạm `cursor`/`receive`/`poll`/`b4_` | Đúng — không hồi quy; số thợ báo thấp hơn do 7 test flaky fail dưới tải ở lượt của thợ |
| `cargo check --all-targets` exit 0; lib 12 warning, lib test 12 (8 trùng), không warning nào chạm `cursor.rs`/`poll.rs`; 3 warning ở `receive.rs` có sẵn ở nền | Tự chạy lại, xem mục «Kiểm chứng» | Đúng |
| Node 411 passed / 46 failed khớp nền (45 thiếu Chrome + 1 lỗi JS cũ) | Tự chạy lại: 457 test, 411 passed / 46 failed, exit 1 do 46 fail nền | Đúng |
| Contract `kiem_addon_ci.py` PASS | Tự chạy lại: `ADDON_CI_CHECK_OK=1; VERSION=0.2.17; WORKFLOWS=6`, exit 0 | Đúng |
| OCR delegate 3/3 tệp, 0 critical/high/medium | Tự chạy lại, xem mục «Tự soát OCR» | Đúng |
| `git diff --check` sạch | Tự chạy: sạch | Đúng |

## Đã kiểm theo nhóm luật

- **Đúng sai / hành vi trước–sau.** Kịch bản phiếu: poll lưu Msg = 120, frame WS mang lastActionId = 110 đến sau. Trước sửa: `update` ghi đè vô điều kiện và `save` ghi đúng con trỏ được đưa nên store lùi 120 → 110, poll sau giao lại event 111–120 đã tiêu thụ. Sau sửa: cả ba lớp đều đơn điệu — `update` chặn 110 (`cursor.rs:73-79`), `save` lấy max với giá trị đã lưu (`cursor.rs:111-125`), hai writer nạp lại từ store sau khi lưu (`receive.rs:426`, `poll.rs:180`) nên bản sao cục bộ cũng không tụt. Test `hai_writer_lech_nhau_store_khong_lui` tái hiện đúng kịch bản này (120 rồi 110 → vẫn 120; 130 → 130) cộng 8 luồng ghi đồng thời 110–117 xen 130 → cuối vẫn 130.
- **Đường `resetLastActionId` (server chủ động reset) không đổi:** `update` vẫn reset về giá trị server gửi (`cursor.rs:70-72`); test khẳng định reset 81 vẫn có hiệu lực.
- **Giá trị không phải số:** `moi_hon` trả `true` khi parse `i64` thất bại nên giữ hành vi cũ (ghi đè). Đường này được test poller dùng (`poll.rs:299` chờ param bắt đầu bằng `"recovered,"`) và test `zalo::poll::` 6/6 vẫn xanh — không đổi hành vi khôi phục.
- **Hàng đợi (`queues[].lastId`):** `merge_queues` cũng đơn điệu (`cursor.rs:43-48`); test khẳng định 7 rồi 5 → vẫn 7, 9 → 9.
- **Đồng thời:** `save` gộp max trong lúc giữ mutex của store nên hai writer ghi đồng thời không lùi nhau; test 8 luồng khẳng định.
- **Người gọi khác của `update`:** `poll.rs:94` (backfill, dãy tăng dần) và `phone_sync.rs:5843` (long-poll, dãy tăng dần) — tính đơn điệu khớp bản chất dãy tăng dần nên không đổi hành vi thực tế; các test liên quan đều xanh (`receive::` 17/17, `b4_` 12/12, `zalo::poll::` 6/6).
- **An ninh:** không bí mật, token, đường dẫn tuyệt đối hay dữ liệu người dùng trong diff; `parse::<i64>()` xử lý qua `match`, không `unwrap` mới ở đường production; không lệnh shell/SQL ghép chuỗi; không log bí mật; không `unwrap`/`expect`/`panic!` mới ngoài test. `save` vẫn giữ mutex trong lúc ghi tệp (mẫu có sẵn, không đổi).
- **Phạm vi:** đúng 3 tệp mã trong phạm vi phiếu + báo cáo thợ; không sửa tệp khác.

## Đột biến

Vô hiệu hoá điều kiện đơn điệu trong `moi_hon` (`src/zalo/cursor.rs:24`, `(Ok(cu), Ok(moi)) => moi > cu` thành `=> true`, tức trở lại ghi đè vô điều kiện), chạy `cargo test --lib zalo::cursor::`:

- `update_khong_lui_khi_frame_mang_last_action_id_cu_hon` — FAILED (assert ở `cursor.rs:171`, nhận `"110"` thay vì `"120"`)
- `hai_writer_lech_nhau_store_khong_lui` — FAILED (assert ở `cursor.rs:206`, store lùi sau khi WS lưu 110)
- 2 test cũ vẫn xanh. Kết quả: **2 passed / 2 failed** — đúng 2 test mới bảo vệ bản sửa, khớp khẳng định «đỏ trước» của thợ. Đã khôi phục tệp nguyên vẹn sau đột biến (`git diff` sạch trước khi viết báo cáo).

## Kiểm chứng (lệnh + kết quả thật của Kiểm Định)

Môi trường: cargo/rustc 1.100.1, Node v24.22.1, OCR v1.14.4. Worktree soát: `~/workspace/review-wt-2-15` @ `a38836e5d`.

- `cargo test --lib zalo::cursor::` — **4 passed / 0 failed** (exit 0). Lần chạy đầu bị OOM-kill ở bước biên dịch lib test (máy 6 GB, chạy song song với Node); chạy lại với `CARGO_BUILD_JOBS=1 cargo test -j 1` thì đạt.
- `cargo test --lib receive::` — **17 passed / 0 failed** (exit 0).
- `cargo test --lib b4_` — **12 passed / 0 failed** (exit 0).
- `cargo test --lib zalo::poll::` — **6 passed / 0 failed** (exit 0).
- `cargo test --lib` toàn bộ — **626 passed / 51 failed** (677 test, 898,03 s, exit 101 do 51 fail nền). Phân loại 51 fail: 5 `calls::service::signaling_tests` + 1 `calls::source::tests` (DNS) + 34 `calls::udp::tests` + 4 `rest::call_tests` + 2 `rest::p0_b1_tests` + 5 `zalo::phone_sync::tests` — đúng tập fail nền B4 đã xác lập ở lượt kiểm định B4 (623/52; 1 fail QR flaky của nền lần này xanh). Không fail nào chạm `cursor`/`receive`/`poll`/`b4_`. 7 test flaky thợ liệt kê đều xanh trong lượt này. Kết luận: không hồi quy do mã 2-15.
- `cargo check --all-targets` — **exit 0**. Lib 12 warning, lib test 12 warning (8 trùng); không warning nào ở `cursor.rs`/`poll.rs`; warning ở `receive.rs` nằm ngoài hunk sửa (`:284` biến `mut` thừa, `:1751`/`:2111` import `SinkExt` thừa trong test) — đều có sẵn ở nền.
- `node --test tests/*.cjs` — **457 test, 411 passed / 46 failed** (exit 1 do 46 fail nền: 45 thiếu Chrome `spawn google-chrome ENOENT` + 1 lỗi JS cũ `syncMacVideoWindow is not defined`), khớp nền.
- `python3 tests/contract/kiem_addon_ci.py` — **PASS** (`ADDON_CI_CHECK_OK=1; VERSION=0.2.17; WORKFLOWS=6`, exit 0).
- `git diff --check 13faf311a..a38836e5d` — sạch.

## Tự soát OCR

- `ocr delegate preview --format json --from 13faf311a --to a38836e5d`: **3 tệp reviewable / 1 excluded** (báo cáo `.md`), +162/−4 — khớp báo cáo thợ (+103/−4 mã, 59 dòng báo cáo).
- `ocr delegate rule` cho cả 3 tệp (`src/zalo/cursor.rs`, `src/receive.rs`, `src/zalo/poll.rs`) chỉ trả danh sách rule, không có finding tự động; tự soát theo rule trên diff đã đọc: **0 critical / 0 high / 0 medium**.
- Độ phủ: 3/3 tệp mã đã soát, 0 bỏ qua (tệp `.md` không phải mã).

## Phát hiện

**0 critical / 0 high / 0 medium.** Còn 1 low, GM quyết, không chặn phiếu:

- **L1 (low) — `lastActionId` vượt quá `i64` rơi về hành vi cũ (ghi đè) thay vì so sánh số** (`src/zalo/cursor.rs:22-27`). Thợ đã ghi nhận trong báo cáo. Id thực tế là số nhỏ nên không ảnh hưởng thực tế; hành vi rơi về là hành vi cũ, an toàn hơn việc chặn ghi. Không yêu cầu sửa.

## Chưa kiểm

- **Kiểm sống trên tài khoản TEST** (WS + poll chạy đồng thời, frame WS đến trễ sau reconnect): nhà không có tài khoản thử, không dùng tài khoản thật — như thợ đã ghi. Hậu quả nếu còn lùi: chỉ giao lại event đã tiêu thụ, dedup hai lớp hấp thụ (kết luận M1 ở B4). GM quyết có chạy kiểm sống hay không; không chặn phiếu theo tiền lệ B4.
- Chưa kiểm trên máy macOS (không liên quan — code Rust đa nền tảng, test chạy trên Ubuntu 24.04).

## Nộp

- Nhánh kiểm định: `muse/muse6-kiem-dinh/RALO-TRIEN-KHAI-2-15`, báo cáo này.
- Nhánh thợ: `muse/muse3-tho-rust/RALO-TRIEN-KHAI-2-15` @ `a38836e5d`, nền `13faf311a`.
