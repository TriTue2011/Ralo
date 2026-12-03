# RALO-TRIEN-KHAI-2-10 — Kiểm Định (lượt 1): REVIEW PASS

## Kết quả

**REVIEW PASS.** Bản sửa lưu bền khóa chống trùng cuộc gọi vào `call_dedup.json` đúng như phiếu: request phát lại trong 120 s sau khởi động lại bị loại bỏ như trùng lặp thay vì đổ chuông lại; 0 critical/high; test đỏ-trước-xanh đã kiểm bằng đột biến; kiểm chứng tự chạy đạt.

- Phiếu: RALO-TRIEN-KHAI-2-10 (vòng 2, P1-9) — Lưu bền khóa chống trùng (needACK/replay).
- Nền: `nguon/ralo-ralo-tich-hop-b145` @ `efb7cafc2`; nhánh thợ `muse/muse3-tho-rust/RALO-TRIEN-KHAI-2-10` @ `470397818` (2 commit: `f0cd7707f` bản sửa + 4 test mới, `470397818` báo cáo).
- Người soát: muse6-kiem-dinh. Ngày soát: 2026-12-02 (lượt kiểm tra 20:53–21:30+07:00).

## 1. Bảng đối chiếu khẳng định trong báo cáo thợ

| Khẳng định của thợ | Bằng chứng của Kiểm Định | Đúng/sai |
|---|---|---|
| Khóa chống trùng lưu bền vào `dir/call_dedup.json`, ghi nguyên tử 0600, nạp lại trong TTL 120 s | Đọc diff `src/calls/service.rs:58–124`: `EventDedup::load`/`save` đúng như mô tả; `save()` dùng `crate::storage::write_private_atomic` (đã đọc `src/storage.rs:32–44`: tệp tạm + `write_all` + `sync_all` + `rename`, mode 0600). TTL 120 s khớp `ZALO_PC_INCOMING_MAX_AGE` mặc định trong `docs/HOP-DONG.md:152` | Đúng |
| `duplicate()` giữ nguyên chữ ký, khóa, TTL, giới hạn 4000, thứ tự kiểm tra; chỉ thêm `save()` sau khi ghi nhận khóa mới | Diff `service.rs:578–600` đúng như vậy; khóa vẫn là `digest("{action}\|{call_id}\|{raw}")`; lỗi ghi không chặn xử lý, chỉ ghi vết `dedup_persist ok=false reason=persist_failed` (chuỗi tĩnh, không lộ đường dẫn) | Đúng |
| `duplicate()` là điểm chặn duy nhất, mọi đường WS/poll đều qua đó | `grep self.duplicate` trong `service.rs`: chỉ 1 nơi gọi (`service.rs:409`, trong `handle_batch_from`, trước mọi nhánh `request`/`answer_ack`/`end_call`) | Đúng |
| Không bịa lệnh ack needACK | `grep needACK` trên diff: không có; diff không thêm/không đổi lệnh ack nào | Đúng |
| 4 test mới đỏ-trước-xanh-sau 4/4; `cargo test --lib dedup_` 10/10 | Tự chạy `cargo test --lib dedup_` trên nhánh: **10 passed; 0 failed** (7,26 s). Đột biến: trả `service.rs` về nền, giữ 4 test mới → **đúng 4 test mới FAIL, 6 test dedup cũ vẫn xanh** (exit 101); khôi phục xong, worktree sạch (`git diff 470397818` rỗng) | Đúng |
| `cargo check --lib` exit 0, 12 warning có sẵn, không warning mới | Tự chạy: exit 0, 12 warning; warning duy nhất chạm `service.rs` là `fetch_update` deprecated ở `:1060` (mã cũ, ngoài diff) | Đúng |
| `cargo test --lib` toàn bộ: nhánh 620/54, nền 617/53, 0 hồi quy | Tự chạy trên nhánh: **622 passed; 52 failed** (674 test, 863,94 s). Tổng 674 khớp thợ; chênh 2 test xanh hơn là dao động flaky (2 test thợ ghi chỉ fail trên nhánh — `answer_with_ignores_answerack...` và `add_secondary_account_qr...` — trong lượt con đều xanh). Fail set 52 test toàn là lỗi môi trường sandbox (UDP `Operation not permitted`, DNS, QR...); đã kiểm riêng 5 test `signaling_tests` b35/b6/b7 fail trên nhánh → chạy lại từng test vẫn FAIL, và chạy lại 2 test (`b6_relay_timeout_records_timeout`, `b35_incoming_signaling_order`) **trên nền `efb7cafc2` cũng FAIL y hệt** — lỗi có sẵn, không phải hồi quy | Đúng (số liệu lượt con: 622/52, xem mục 3) |
| OCR delegate 0 critical/high/medium | Tự chạy `ocr delegate preview --from efb7cafc2 --to 470397818` (exit 0) + `ocr delegate rule ... src/calls/service.rs src/calls/signaling_tests.rs` (exit 0); đã đọc thủ công toàn bộ diff cả 2 tệp .rs theo nhóm rule. Không phát hiện lỗi thật nào | Đúng |
| Tệp hỏng không làm hỏng khởi động; mục hỏng/quá hạn bị bỏ từng mục | Đọc `load()`: mọi bước dùng `.ok()`/`let-else`, không `unwrap` trên dữ liệu ngoài; test `dedup_corrupt_file_does_not_break_startup` xanh; `Duration::from_secs_f64` chỉ nhận tuổi đã kiểm trong `[0, 120)` | Đúng |

## 2. Độ phủ soát OCR (chế độ ủy quyền, không dùng `ocr review`, không cấu hình provider)

- `ocr delegate preview --format json --from efb7cafc2 --to 470397818`: tổng 3 tệp, 1 reviewable (`src/calls/service.rs`, +77/−9), 2 tệp loại khỏi tập reviewable (`bao-cao/RALO-TRIEN-KHAI-2-10.md` — unsupported_ext; `src/calls/signaling_tests.rs` — default_path).
- `ocr delegate rule --format json --from efb7cafc2 --to 470397818 src/calls/service.rs src/calls/signaling_tests.rs`: exit 0.
- Đã đọc thủ công toàn bộ diff của cả 2 tệp .rs (287 dòng thêm, 9 dòng bớt) theo nhóm rule Rust (ownership, error handling/panic, unsafe, concurrency, security, scope) và đọc hết báo cáo thợ. Độ phủ: **3/3 tệp đã soát, 0 tệp bỏ qua.**
- OCR v1.14.4 phải cài lại trong lượt này (VM thay mới xóa npm global): `npm install -g @alibaba-group/open-code-review@1.14.4`, `ocr --version` ra `open-code-review v1.14.4`.

## 3. Kiểm chứng tự chạy (lệnh + kết quả thật của Kiểm Định)

Môi trường: `cargo 1.100.1`, `rustc 1.100.1 (20ddd0171 2026-11-25)`, worktree `~/workspace/review-wt-2-10` @ `470397818`.

| Lệnh | Kết quả |
|---|---|
| `cargo test --lib dedup_` (nhánh) | 10 passed; 0 failed; finished 7,26 s |
| Đột biến: `git checkout efb7cafc2 -- src/calls/service.rs` rồi `cargo test --lib dedup_` | FAILED: 6 passed; **4 failed — đúng 4 test mới** (`dedup_keys_survive_restart_request_replay_is_duplicate`, `dedup_expired_keys_are_dropped_on_restart`, `dedup_answer_ack_replay_after_restart_is_noop`, `dedup_corrupt_file_does_not_break_startup`); exit 101. Đỏ-trước-xanh đã kiểm |
| `cargo check --lib` (nhánh) | exit 0; 12 warning có sẵn, không warning mới |
| `cargo test --lib` toàn bộ (nhánh) | **622 passed; 52 failed** (674 test); finished 863,94 s; exit 101 do 52 fail môi trường. Log: `/tmp/kd-2-10-full-lib.log` |
| `cargo test --lib b35_incoming_signaling_order` / `b35_outgoing...` / `b6_relay_timeout_records_timeout` / `b7_silent_relay_timeout` / `b7_type02_unselected` (nhánh, chạy riêng) | Cả 5 đều FAIL — nguyên nhân UDP sandbox `Operation not permitted` (`last_send_error: Operation not permitted`, `send_errors: 21`), không phải do bản sửa |
| `cargo test --lib b6_relay_timeout_records_timeout` + `b35_incoming_signaling_order` (nền `efb7cafc2`, worktree riêng) | Cả 2 đều FAIL y hệt trên nền — lỗi có sẵn, không phải hồi quy |
| `git diff efb7cafc2..470397818 --stat` | 3 tệp: `bao-cao/RALO-TRIEN-KHAI-2-10.md` (+100), `src/calls/service.rs` (+77/−9), `src/calls/signaling_tests.rs` (+110). Đúng phạm vi phiếu, không chạm tệp ngoài |

Lưu ý về số liệu: log kiểm chứng của thợ (`~/workspace/nha-muse/cargo-test-lib-2-10-branch.log`, `...-nen.log`, `ocr-2-10-rule.json`) **không còn trên VM này** (thư mục `~/workspace/nha-muse/` chỉ còn `state.json` và `kiem-chung-W2A-SOAT-CODEX-1-1`) nên con không đối chiếu trực tiếp được fail set với log thợ; thay vào đó con chạy lại toàn bộ và kiểm riêng các test nghi ngờ như bảng trên. Kết luận 0 hồi quy dựa trên bằng chứng của con, không dựa trên log thợ.

## 4. Phát hiện

**0 critical / 0 high / 0 medium.**

### Medium còn mở (GM quyết, không chặn PASS theo tiền lệ các phiếu trước)

- **M1 — Chưa kiểm sống trên tài khoản TEST.** Như báo cáo thợ: cần chủ máy kiểm theo cách phiếu dặn (chạy Ralo, tạo cuộc gọi đến, khởi động lại trong lúc đang đổ chuông; đặt `ZALO_PC_INCOMING_MAX_AGE=10` rồi gửi request cũ 30 s → phải thấy `stale_event`). Nhà không có tài khoản thử. Đây là giới hạn kiểm chứng, không phải lỗi của bản sửa.

### Low / ghi chú (không chặn, không cần sửa)

- **L1 — Ghi tệp chặn (blocking I/O) dưới khóa `event_dedup`, trong lúc `handle_batch_from` còn giữ `batch_gate`.** Thợ đã cân nhắc và ghi rõ trong báo cáo: write-through là bắt buộc để đóng cửa sổ mất khóa nếu tiến trình chết giữa chừng; thả khóa rồi mới ghi còn có thể làm mất khóa của luồng khác (last-writer-wins). Con đồng ý: tệp tối đa 4000 mục nhỏ, chỉ ghi khi có khóa **mới** (bản trùng không ghi), tần suất là tần suất event cuộc gọi; `duplicate()` đồng bộ, không giữ khóa qua `.await`. Giữ nguyên.
- **L2 — Wall-clock nhảy lùi giữa lúc ghi và lúc khởi động lại:** tuổi tính ra âm → khóa bị bỏ lúc nạp, phát lại có thể đổ chuông lại (trở về đúng hành vi cũ, không crash). Thợ đã ghi trong báo cáo; hiếm, chấp nhận được.
- **L3 — Khóa chống trùng gồm toàn bộ JSON gốc (`raw`).** Một bản phát lại có nội dung khác dù chỉ một trường (vd timestamp trong payload đổi) sẽ cho digest khác và không bị loại. Đây là công thức khóa có sẵn từ trước, bản sửa giữ nguyên ngữ nghĩa theo đúng phiếu; không phải lỗi mới. Ghi lại để GM biết giới hạn này là của cơ chế cũ, không phải của bản lưu bền.
- **L4 — `with_min_ring` (bản sao test-only) vẫn dùng `EventDedup::default()` với đường dẫn rỗng → không ghi bền.** Đúng ý đồ: bản sao test-only không chạm đĩa. Đã kiểm `save()` trả `None` khi đường dẫn rỗng.

### An ninh và phạm vi

- Tệp bền chỉ chứa digest hex + wall-clock + nhãn kênh (`ws`/`ctrl_poll`/`msg_poll`); không chứa session key, caller id, raw payload hay dữ liệu người dùng. Không `unsafe`, không API mới, không `unwrap` trên dữ liệu ngoài trong code mới. Ghi vết lỗi dùng chuỗi tĩnh, không lộ đường dẫn máy.
- Phạm vi đúng 3 tệp trong phiếu; không thêm tính năng, không sửa `CallStore`, không chạm needACK, không push main/GitHub.

## 5. Chưa kiểm

- Kiểm sống với tài khoản thật theo cách phiếu dặn (M1 ở trên) — không có tài khoản TEST.
- Node suite không chạy — thay đổi chỉ chạm Rust (`src/calls/service.rs` + test Rust), không chạm tệp JS/contract/webui nào; đồng ý với quyết định của thợ.
- `cargo test --lib` toàn bộ trên nền `efb7cafc2` không chạy lại trọn (chỉ chạy riêng 2 test nghi ngờ trên nền, cả 2 fail y hệt) — đủ để kết luận 52 fail trên nhánh là lỗi môi trường có sẵn, vì fail set toàn là test UDP/DNS/QR và không test nào chạm đường `duplicate()`/`load()`/`save()` mới ngoài 5 test signaling đã kiểm riêng.

## 6. Hồ sơ

- Báo cáo này: `bao-cao/RALO-TRIEN-KHAI-2-10-1-KIEM-DINH.md` trên nhánh `muse/muse6-kiem-dinh/RALO-TRIEN-KHAI-2-10`.
- Nhánh thợ đã soát: `muse/muse3-tho-rust/RALO-TRIEN-KHAI-2-10` @ `470397818`.
- Log kiểm chứng lượt soát: `/tmp/kd-2-10-full-lib.log` (full lib nhánh 622/52), `/tmp/ocr-2-10-kd-preview.json`, `/tmp/ocr-2-10-kd-rule.json`.
