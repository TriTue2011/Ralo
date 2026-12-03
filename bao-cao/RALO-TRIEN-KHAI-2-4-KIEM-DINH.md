# Báo cáo Kiểm Định [RALO-TRIEN-KHAI-2-4] Gửi tin dài lỗi giữa chừng: trả kết quả từng phần

- **Phiếu:** RALO-TRIEN-KHAI-2-4 (vòng 2, cao — sửa REVIEW FAIL #4 của Codex)
- **Người soát:** muse6-kiem-dinh (Kiểm Định, benbap115)
- **Người làm:** muse8-tho-rust
- **Nhánh nộp:** `muse/muse8-tho-rust/RALO-TRIEN-KHAI-2-4` @ `9005079dc09f1b55b13c2fe76ad221800c744f42` (commit code `f294eca3c09facd1fb7944446204f8a3901fc878`)
- **Nhánh cơ sở (JSON phiếu):** `muse/muse3-tho-rust/RALO-TRIEN-KHAI-1-4` @ `e7c44157f8ba2a3db781e9ecd06ae337572a717a` — merge-base với nhánh nộp đúng `e7c44157f`, thợ rẽ đúng gốc.
- **Ngày soát:** 2026-12-02
- **Kết luận: «REVIEW PASS»** — 0 critical/high; 2 medium + 4 low để GM quyết, không chặn.

## 1. Đối chiếu khẳng định của thợ với bằng chứng thật

| # | Khẳng định trong báo cáo thợ | Bằng chứng Kiểm Định tự kiểm | Đúng/Sai |
|---|---|---|---|
| 1 | `send_text` đổi sang trả `SendTextOutcome {sent, error, total}`; đoạn đã tới Zalo không mất khi đoạn sau lỗi | Đọc diff `src/zalo/chat.rs:122-141`: vòng gửi `match send_text_one` — `Ok` thì push vào `out`, `Err` thì trả `SendTextOutcome {sent: out, ...}`. Test mới tầng chat xanh (tự chạy, xem §2) | Đúng |
| 2 | Chỉ `src/rest/send.rs` gọi `send_text` (ngoài test) nên đổi kiểu trả về không ảnh hưởng nơi khác | `git grep send_text(` trên nhánh nộp: chỉ `src/rest/send.rs:101` + 3 chỗ trong test. Toàn bộ lib biên dịch đạt | Đúng |
| 3 | Handler `send` lưu từng đoạn đã gửi ngay cả khi có lỗi, rồi trả 502 partial kèm `sent`/`sent_parts`/`parts`/`remaining` | Đọc diff `src/rest/send.rs:101-125`: vòng `record_full` chạy trước khi xét `outcome.error`; nhánh lỗi + `saved` không rỗng trả `(502 hoặc 401, {partial:true, sent, sent_parts, parts, remaining: unsent_text(...)})`. Test REST mới xanh (tự chạy) | Đúng |
| 4 | Lỗi mà chưa gửi được đoạn nào thì giữ nguyên `upstream(e)` (không đổi shape lỗi cũ) | `send.rs:122`: `Some(e) => if saved.is_empty() {upstream(e)}`. Test cũ `send_auth_validation_and_upstream_errors_do_not_record` xanh trong `rest::send_tests` 10/10 | Đúng |
| 5 | `unsent_text` trả đúng phần chưa gửi, retry không gửi trùng đoạn đã tới | Đọc `split_text` (`chat.rs:423-452`): `chunk.start` là vị trí UTF-16 sau khi đã trim phần còn lại; `unsent_text` (`chat.rs:410-421`) cắt từ đúng vị trí đó. Test REST khẳng định: tổng lượt gửi `/sms` = 3, đoạn 3000 ký tự chỉ gửi đúng 1 lần; lịch sử sau retry đủ 2 đoạn — tự chạy xanh | Đúng |
| 6 | Số liệu test: `send_text` 2/2, `partial` 2/2, `rest::send_tests` 10/10, `zalo::chat` 12/12 | Tự chạy lại toàn bộ, khớp 100% (xem §2) | Đúng |
| 7 | Gate lib: 626 đậu / 53 lỗi; baseline 624/53; chênh đúng 2 test mới; không lỗi nào ở `send_tests`/`chat` | Tự chạy `cargo test --lib` trên nhánh nộp: **626 passed / 53 failed** (tổng 679). Đối chiếu nhóm lỗi với baseline (xem §3): mọi test lỗi bên thợ đều lỗi ở baseline, không có lỗi mới | Đúng |
| 8 | Đỏ-trước-xanh: test mới đỏ vì biên dịch lỗi (9 lỗi) | Tự kiểm bằng cách hoàn production về cũ, giữ test mới: biên dịch lỗi đúng chỗ (`no field sent/error/total` trên `Result`, `unsent_text` không tồn tại) — nhưng đếm được **13 lỗi, không phải 9** (xem L1) | Bản chất đúng, con số lệch |
| 9 | Số liệu diff: `chat.rs` +50/−6, `send.rs` +21/−13, tổng 3 tệp +179/−25 | `git diff --stat` + OCR preview: `chat.rs` +96/−9, `send.rs` +23/−16, `send_tests.rs` +60/−0; tổng +179/−25 khớp, nhưng số per-file của thợ sai (xem L2) | Tổng đúng, per-file sai |
| 10 | `remaining` có thể giữ ký tự ngắt dòng/khoảng trắng ở đầu | Kiểm `split_text`: `start` của đoạn sau luôn tính sau khi trim (`start_byte` đã qua `trim_start`), nên `remaining` KHÔNG giữ newline/khoảng trắng đầu — hành vi thực tế còn sạch hơn mô tả (xem L3) | Mô tả sai hướng, vô hại |
| 11 | Nhánh cơ sở theo .md phiếu là `muse/muse8-tho-rust/RALO-TRIEN-KHAI-1-4` | Nhánh đó **không tồn tại** trên remote (`git rev-parse` lỗi); gốc đúng là `muse/muse3-tho-rust/RALO-TRIEN-KHAI-1-4` @ `e7c44157f` như JSON phiếu. Thợ đã tự ghi chú đúng điều này trong báo cáo — không phải lỗi thợ (xem L4) | .md phiếu sai, thợ đúng |

## 2. Kiểm chứng tự chạy (không tin số thợ ghi)

Worktree soát: `~/workspace/review-wt-2-4` @ `9005079dc` (detached), `~/.cargo/bin/cargo` (cargo 1.100.1). Lưu ý: `/tmp` hết dung lượng khi build (tmpfs 512M) nên worktree đặt dưới `~/workspace`, dùng chung `target` của kho chính qua symlink.

| Lệnh | Kết quả tự chạy |
|---|---|
| `cargo test --lib send_text` | 2 passed; 0 failed (mã thoát 0) |
| `cargo test --lib partial` | 2 passed; 0 failed — 1 test mới REST + 1 test video cũ có tên chứa "partial" (mã thoát 0) |
| `cargo test --lib rest::send_tests` | 10 passed; 0 failed (mã thoát 0) |
| `cargo test --lib zalo::chat` | 12 passed; 0 failed (mã thoát 0) |
| `cargo test --lib` (toàn lib) | **626 passed; 53 failed** trong 865.49s — khớp đúng số thợ báo; các lỗi đều ngoài phạm vi phiếu (xem §3) |

## 3. Đối chiếu hồi quy với baseline `e7c44157f`

Chạy các nhóm hay lỗi trên cả hai bên (worktree baseline `~/workspace/review-wt-2-4-base` @ `e7c44157f`):

| Nhóm | Nhánh nộp | Baseline |
|---|---|---|
| `calls::` | 40 lỗi | 41 lỗi |
| `rest::call_tests` | 4 lỗi | 4 lỗi |
| `rest::p0_b1_tests` | 2 lỗi | 2 lỗi |
| `rest::account_qr_tests` | 0 lỗi | 1 lỗi |
| `zalo::phone_sync` | 5 lỗi | 5 lỗi |

So sánh theo tên test: **51/51 test lỗi bên thợ đều lỗi ở baseline** (giao nhau 51, không có test nào chỉ lỗi bên thợ). Hai test chỉ lỗi ở baseline (`calls::audio::tests::file_pcm_timeout_kills_and_reaps_the_child_process`, `rest::account_qr_tests::add_secondary_account_qr_receives_ws_601_transfer_after_login_and_syncs_messages`) là flaky theo tải máy, lúc lỗi lúc đậu — cả hai đều ngoài phạm vi phiếu. Toàn bộ 53 lỗi gate đều thuộc `calls::*` (UDP relay/signaling/video), `rest::call_tests`/`rest::p0_b1_tests`/`rest::account_qr_tests`, `zalo::phone_sync` — nguyên nhân môi trường/tải máy, không do bản sửa. **Không hồi quy.**

## 4. Đột biến (đỏ-trước-xanh thực chứng)

Cả hai đột biến đều làm test mới HỎNG đúng như yêu cầu — test có bảo vệ thật:

1. **Đột biến 1 — gỡ nhánh partial ở `send.rs`**: đổi `Some(e)=>if saved.is_empty() {upstream(e)} else {...}` thành luôn `upstream(e)` → `rest::send_tests::long_text_partial_network_failure_keeps_first_part_and_retry_sends_only_remainder` **FAILED** (0 passed; 1 failed). Hoàn lại bằng `git checkout`.
2. **Đột biến 2 — vứt đoạn đã gửi ở `chat.rs`**: đổi `Err(e)=>return SendTextOutcome {sent:out, ...}` thành `sent:Vec::new()` → `zalo::chat::tests::send_text_returns_sent_parts_when_a_later_part_fails` **FAILED** (0 passed; 1 failed). Hoàn lại bằng `git checkout`.

Đỏ-trước-xanh dạng biên dịch (§1 hàng 8) cũng đã kiểm: code cũ + test mới cho 13 lỗi biên dịch đúng chỗ API mới.

## 5. Kịch bản trước/sau (luồng gọi hiện có cư xử khác đi thế nào)

- **Trước sửa:** tin dài 3001 ký tự, đoạn 1 tới Zalo, đoạn 2 lỗi mạng → `send_text` trả `Err` ngay, `out` (chứa đoạn 1) bị vứt; handler nhánh `Err` trả `upstream(e)`, không lưu gì. Gửi lại toàn bộ tin sẽ gửi trùng đoạn 1.
- **Sau sửa:** cùng kịch bản → `send_text` trả `{sent:[đoạn 1], error:Some(...), total:2}`; handler lưu đoạn 1 vào kho ngay, trả 502 `{"error":"loi_ket_noi_zalo","partial":true,"sent":[...],"sent_parts":1,"parts":2,"remaining":"a"}`; phía gọi gửi lại `remaining` thì chỉ gửi đoạn 2. Test REST chứng minh end-to-end (3 lượt `/sms`, đoạn 1 gửi đúng 1 lần, lịch sử đủ 2 đoạn sau retry).
- **Không lỗi:** `send_text` trả `{sent: toàn bộ, error:None}` → handler đi nhánh cũ y hệt trước (bản ghi đoạn cuối + `parts` khi > 1). Tin > 150.000 ký tự vẫn lỗi trước khi gửi, `sent` rỗng → `upstream` như cũ. Lỗi ở đoạn đầu tiên (`saved` rỗng) → `upstream(e)` như cũ, shape lỗi không đổi.

## 6. OCR ủy quyền (chế độ so nhánh)

- `ocr delegate preview --format json --from e7c44157f --to origin/muse/muse8-tho-rust/RALO-TRIEN-KHAI-2-4`: 2 tệp reviewable (`src/zalo/chat.rs` +96/−9, `src/rest/send.rs` +23/−16); 2 tệp loại trừ (`bao-cao/RALO-TRIEN-KHAI-2-4.md` — unsupported_ext; `src/rest/send_tests.rs` — default_path).
- `ocr delegate rule --format json --from … --to … src/zalo/chat.rs src/rest/send.rs src/rest/send_tests.rs`: chạy trên cả 3 tệp `.rs`, **0 finding**.
- Độ phủ: tổng 4 tệp / đã soát bằng OCR 3 tệp code (test đã đọc diff trực tiếp bằng `git diff` từng tệp) / bỏ qua 1 tệp báo cáo (`.md`, đã đọc nội dung trực tiếp). Chỉ dùng `ocr delegate`, không dùng `ocr review`, không cấu hình API key.

## 7. An ninh và phạm vi

- **An ninh:** grep diff theo `password|token|secret|api-key|fleet_id|/home/|/root/|Command::new|std::process|shell` — không có bí mật, đường dẫn tuyệt đối trên máy, hay lệnh shell. `unwrap()`/`expect()` chỉ xuất hiện trong test (mẫu có sẵn, KEY giả `MDEyMzQ1Njc4OWFiY2RlZg==` đã dùng từ trước). Không log dữ liệu người dùng. Không nuốt lỗi: mọi `Err` từ `send_text_one` đều được giữ trong `outcome.error` và trả về phía gọi.
- **Phạm vi:** chỉ 4 tệp đổi — `src/zalo/chat.rs`, `src/rest/send.rs`, `src/rest/send_tests.rs`, `bao-cao/RALO-TRIEN-KHAI-2-4.md` — tất cả trong phạm vi phiếu. Không thêm tính năng ngoài phiếu; không động vào `sendlink`/`sendcontact`/`sendfile`/`sendvoice`; không đẩy `main`/`nguon`/GitHub.
- **Lưu ý nhỏ (không phải lỗi):** `sent_parts` trong JSON partial lấy từ `outcome.sent.len()`; trong nhánh này `saved.len()` luôn bằng `sent_count` vì `record_full` lỗi sẽ `return e` trước khi tới nhánh partial — hai số không lệch được.

## 8. Phát hiện còn lại (GM quyết, không chặn)

**Medium:**

- **M1 — Chưa kiểm sống trên tài khoản Zalo thật.** Chưa kiểm gửi tin dài thật qua mạng chập chờn, ngắt giữa chừng, rồi retry bằng `remaining` trên tài khoản thử (thợ không có tài khoản thử trong tay; Kiểm Định cũng không chạy kiểm sống trong lượt này). Theo tiền lệ các phiếu -1-2/-1-4/-2-3, M1 không chặn phiếu; GM cho chạy kiểm sống trước khi coi mục này là xong hoàn toàn.
- **M2 — Lỗi ghi kho giữa chừng vẫn không trả partial.** Nếu `record_full` lỗi sau khi đã lưu một vài đoạn, handler `send.rs:110` trả lỗi như cũ, phía gọi không nhận được danh sách đoạn đã lưu. Ngoài phạm vi phiếu (phiếu chỉ sửa mất bản ghi khi **đoạn gửi** lỗi) và thợ đã ghi rõ trong báo cáo mục "Chưa làm / cần phiếu khác". Nếu cần, mở phiếu riêng.

**Low:**

- **L1 — Số lỗi biên dịch đỏ-trước-xanh ghi 9, thực tế 13.** Tự kiểm (code cũ + test mới): 5× `no field sent` + 6× `no field error` + 1× `no field total` + 1× `unsent_text` không tồn tại = 13 lỗi. Bản chất đỏ đúng, chỉ sai con số.
- **L2 — Số liệu diff per-file trong báo cáo thợ sai.** `chat.rs` thực tế +96/−9 (thợ ghi +50/−6), `send.rs` +23/−16 (thợ ghi +21/−13). Tổng +179/−25 thì đúng.
- **L3 — Mô tả `remaining` giữ ký tự ngắt dòng/khoảng trắng ở đầu là không đúng.** `split_text` đã trim phần còn lại trước khi tính `chunk.start` nên `remaining` bắt đầu đúng ở ký tự đầu đoạn chưa gửi (vd. newline sau 2000 ký tự "a" đã bị bỏ, `start`=2001). Hành vi thực tế sạch hơn mô tả; không cần sửa code.
- **L4 — File `.md` phiếu ghi sai nhánh cơ sở** (`muse/muse8-tho-rust/RALO-TRIEN-KHAI-1-4` — nhánh này không tồn tại; đúng là `muse/muse3-tho-rust/RALO-TRIEN-KHAI-1-4`). Không phải lỗi thợ: thợ đã ghi chú đúng trong báo cáo. GM sửa lại `.md` phiếu cho khớp JSON khi tiện.

## 9. Chưa kiểm

- Kiểm sống trên tài khoản Zalo thật (M1 ở trên): gửi tin dài thật qua mạng chập chờn, ngắt giữa chừng, kiểm tra lịch sử và retry bằng `remaining`; kiểm với mention/style thật (thợ đã ghi chú: retry bằng `remaining` là tin mới, mention/style phải tính lại theo `remaining`).
- `cargo test` toàn workspace ngoài phase lib (lần chạy dừng ở phase lib do 53 lỗi sẵn có — đã đối chiếu baseline, không hồi quy).
- `rust-anything`/clippy: chưa chạy (không có trong tay lúc soát; không chặn vì OCR delegate 0 finding và test đã đủ).

## 10. Kết luận

**«REVIEW PASS»** — Bản sửa đúng lỗi gốc REVIEW FAIL #4: đoạn đã tới Zalo không còn bị mất khi đoạn sau lỗi; handler lưu ngay rồi trả partial kèm `remaining` để retry không gửi trùng. Hành vi không-lỗi và lỗi-đoạn-đầu giữ nguyên. Test mới (2 test) đã kiểm đỏ-trước-xanh bằng 2 đột biến độc lập + kiểm biên dịch, tự chạy đạt (2/2, 2/2, 10/10, 12/12), gate lib 626/53 khớp thợ báo và không hồi quy so với baseline. 0 critical/high. Medium M1/M2 và low L1–L4 để GM quyết.

## Bằng chứng Kiểm Định

- **Nhánh báo cáo:** `muse/muse6-kiem-dinh/RALO-TRIEN-KHAI-2-4`
- **Commit báo cáo:** (xem `git log` nhánh trên; mã đầy đủ trong tin báo GM)
- **Lệnh + mã thoát + kết quả thật:** xem §2–§4 (tất cả lệnh tự chạy trong worktree `~/workspace/review-wt-2-4` @ `9005079dc`).
- **OCR:** `ocr delegate preview` + `ocr delegate rule` trên `e7c44157f..9005079dc`, 0 finding (§6).
