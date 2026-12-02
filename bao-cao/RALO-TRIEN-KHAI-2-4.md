# Báo cáo [RALO-TRIEN-KHAI-2-4] Gửi tin dài lỗi giữa chừng: trả kết quả từng phần, không mất bản ghi đoạn đã gửi

- **Phiếu:** RALO-TRIEN-KHAI-2-4 (vòng 2, cao)
- **Người làm:** muse8-tho-rust (Thợ Rust 2)
- **Nhánh cơ sở:** `muse/muse8-tho-rust/RALO-TRIEN-KHAI-1-4` (đầu `e7c44157f8ba2a3db781e9ecd06ae337572a717a`) — theo bảng việc; lưu ý: nhánh mang tên đó không tồn tại trên remote, commit `e7c44157f` là đầu nhánh `muse/muse3-tho-rust/RALO-TRIEN-KHAI-1-4` ("RALO-TRIEN-KHAI-1-4: bao cao tong ket"). Worktree tạo trực tiếp từ commit `e7c44157f`.
- **Nhánh nộp:** `muse/muse8-tho-rust/RALO-TRIEN-KHAI-2-4`
- **Ngày:** 2026-12-02
- **Trạng thái:** đã làm xong, chờ Kiểm Định (benbap115) soát; đóng chỉ khi REVIEW PASS
- **Tệp đổi:** `src/zalo/chat.rs` (+50 dòng, −6 dòng), `src/rest/send.rs` (+21 dòng, −13 dòng), `src/rest/send_tests.rs` (+60 dòng)
- **Không tự ghi review_pass=true** (quy định mới từ GM ngày 2026-12-02 — chỉ Kiểm Định mới được cấp).

## Căn cứ tự quyết khi gặp cảnh báo execution-risk

- Ba đã duyệt vòng 2 ("Đồng ý cho cả vòng 2", 07:57:54 ngày 2026-12-02, áp dụng cho tất cả phiếu 2-1 đến 2-21, kho du-an), và lúc 15:00 ngày 2026-12-02 Ba ra lệnh trực tiếp: **"Con tự quyết từ giờ về sau"** — muse8 tự quyết định các việc trong công việc Nhà Muse, không cần hỏi Ba từng việc nữa, KỂ CẢ việc có tiếp tục xử lý repo khi gặp kiểm tra rủi ro thực thi. GM cũng chuyển lại lệnh này qua hotbox (`msg-20261202-gm-tu-quyet-muse8-tho-rust`).
- Vì vậy phiếu này được triển khai tiếp theo đúng quy trình nhà (phân tích → test đỏ-trước-xanh → build/gate → tự duyệt diff 100% → commit/push), không dừng chờ Ba xác nhận về execution-risk nữa.
- Tin chuyển phiếu `msg-20261202-gm-chuyen-2-4-muse8` (09:13) đã được handler ack + trả lời từ trước — phiếu này KHÔNG ack lại tin đó; chỉ báo GM khi có commit đầu tiên và khi xong phiếu (trả lời tin chuyển phiếu gốc).

## Lỗi (REVIEW FAIL #4 của Codex)

- `src/zalo/chat.rs` (`send_text`, trước sửa): gửi tuần tự từng đoạn bằng `send_text_one(...).await?` — đoạn nào lỗi thì `?` trả về ngay, các đoạn đã tới Zalo nằm trong `out` bị vứt theo.
- `src/rest/send.rs` (`send`, trước sửa): `match send_text(...).await { Ok(parts) => ghi từng đoạn, Err(e) => upstream(e) }` — nhánh `Err` không ghi gì cả. Kịch bản: đoạn đầu đã tới Zalo, đoạn kế lỗi mạng → API trả lỗi và không lưu đoạn đầu; gửi lại toàn bộ tin sẽ gửi trùng đoạn đầu.
- Phạm vi phiếu: trả kết quả từng phần để handler lưu ngay sau mỗi lần gửi thành công, hoặc cung cấp kết quả partial/idempotency để retry không gửi trùng. Phiếu này làm cả hai vế: tầng chat trả kết quả từng phần, handler lưu ngay các đoạn đã gửi rồi trả partial kèm phần chưa gửi.

## Sửa

- `src/zalo/chat.rs`:
  - Thêm `SendTextOutcome { sent: Vec<TextPart>, error: Option<Error>, total: usize }` — kết quả gửi từng phần: các đoạn đã tới Zalo + lỗi đoạn dừng (nếu có) + tổng số đoạn.
  - `send_text` đổi kiểu trả về từ `Result<Vec<TextPart>, Error>` sang `SendTextOutcome`: vòng gửi dừng ở đoạn lỗi đầu tiên và trả về các đoạn đã gửi kèm lỗi; hết đoạn thì `error: None`. Tin > 150.000 ký tự (UTF-16) vẫn lỗi trước khi gửi, không gửi đoạn nào (`sent` rỗng). Chỉ `src/rest/send.rs` gọi `send_text` (ngoài test) nên đổi kiểu trả về không ảnh hưởng nơi khác.
  - Thêm `unsent_text(message, sent) -> &str`: hậu tố chưa gửi, bắt đầu từ vị trí (UTF-16) của đoạn chưa gửi đầu tiên — retry gửi đúng phần còn lại, không gửi trùng đoạn đã tới Zalo.
- `src/rest/send.rs` (`send`):
  - Lưu từng đoạn đã gửi vào kho ngay (vòng `record_full` như cũ) kể cả khi `outcome.error` có giá trị; khi không còn lỗi thì hành vi trả về giữ nguyên (bản ghi đoạn cuối + `parts` khi > 1).
  - Khi lỗi mà đã gửi được một phần (`saved` không rỗng): trả lỗi với mã trạng thái như `upstream` (502, hoặc 401 nếu `LoggedOut`) kèm `{"partial": true, "sent": [bản ghi các đoạn đã lưu], "sent_parts", "parts": total, "remaining": unsent_text(...), "ai_style"}` để phía gọi retry chỉ gửi `remaining`.
  - Khi lỗi mà chưa gửi được đoạn nào: giữ nguyên `upstream(e)` (không đổi shape lỗi cũ — test `send_auth_validation_and_upstream_errors_do_not_record` vẫn xanh).
  - Không đổi: lỗi ghi kho giữa chừng (`record_full` lỗi) vẫn trả lỗi như cũ; các đoạn đã lưu trước đó vẫn nằm trong lịch sử.

## Test (đỏ-trước-xanh)

- **Test mới 1 — `zalo::chat::tests::send_text_returns_sent_parts_when_a_later_part_fails`** (`src/zalo/chat.rs`): máy giả Zalo trả đoạn 1 OK (envelope mã hóa có `msgId`), đoạn 2 trả 503. Tin 3001 ký tự "a" → `outcome.sent` có 1 đoạn (3000 ký tự, có `msgId`), `error` là `Status(503)`, `total` = 2, `unsent_text` = `"a"`. **Đỏ trước sửa** (biên dịch lỗi đúng chỗ: `send_text` cũ trả `Result`, không có trường `sent`/`error`/`total`; `unsent_text` chưa tồn tại — 9 lỗi biên dịch), **xanh sau sửa**.
- **Test mới 2 — `rest::send_tests::long_text_partial_network_failure_keeps_first_part_and_retry_sends_only_remainder`** (`src/rest/send_tests.rs`): máy giả riêng — lượt gửi 1 OK, lượt gửi 2 cắt kết nối giữa chừng (thân trả về lỗi stream) để phía gửi thấy lỗi mạng thật (`loi_ket_noi_zalo`), không phải lỗi Zalo. POST tin 3001 ký tự → 502 `{"error": "loi_ket_noi_zalo", "partial": true, "sent_parts": 1, "parts": 2, "remaining": "a", "sent": [bản ghi 3000 ký tự]}`; lịch sử có đúng 1 đoạn (3000 ký tự); POST lại `remaining` → 200; tổng lượt gửi `/sms` = 3 (1 OK + 1 lỗi mạng + 1 retry), đoạn 3000 ký tự chỉ gửi đúng 1 lần; lịch sử sau retry đủ 2 đoạn. **Đỏ trước sửa** (cùng 9 lỗi biên dịch trên), **xanh sau sửa**.
- **Test cũ cập nhật** — `send_text_over_150000_chars_fails_before_any_request` dùng API mới (`outcome.sent` rỗng, `outcome.error` là `tin_vuot_150000_ky_tu`, 0 lượt chạm mạng; đúng 150.000 ký tự thì chạm mạng và lỗi decode, không phải lỗi vượt giới hạn): **xanh**.
- **Kết quả:** `cargo test --lib send_text`: **2/2 PASS**; `cargo test --lib partial`: **2/2 PASS** (1 test mới REST + 1 test video cũ có tên chứa "partial"); `cargo test --lib rest::send_tests`: **10/10 PASS**; `cargo test --lib zalo::chat`: **12/12 PASS**.
- **Gate toàn bộ:** `cargo test` (toàn workspace): phase lib **626 đậu / 53 lỗi** (chạy lại lần 2, có log đầy đủ; lần 1: 625 đậu / 54 lỗi — tập lỗi xê dịch 1 test giữa các lần chạy). Đối chiếu trực tiếp với nhánh cơ sở `e7c44157f` (worktree sạch, cùng lệnh `cargo test --lib`): **624 đậu / 53 lỗi** — 626 − 624 = đúng 2 test mới của phiếu, đậu cả 2. Danh sách lỗi trùng nhau, chỉ khác 1 test flaky mỗi bên (`zalo::phone_sync::tests::fake_server_phone_sync_ingests_batches_dedups_applies_read_points_and_changes_stages` lỗi ở nhánh sửa nhưng đậu ở baseline; `calls::video::tests::persistent_decoder_streams_i_p_frames_to_different_jpegs_with_one_process` ngược lại) — cả hai đều ngoài phạm vi phiếu. Tất cả 53 lỗi đều ở `calls::*` (UDP relay/signaling/source/video), `rest::call_tests`/`rest::p0_b1_tests`/`rest::account_qr_tests`, `zalo::phone_sync` — nguyên nhân môi trường/tải máy, vd. `fake relay timeout: Resource temporarily unavailable (os error 11)` ở `udp_tests.rs` và assertion thời gian (`elapsed < 2s`) dưới tải song song trên máy 1.5 CPU. **Không có lỗi nào ở `rest::send_tests` hay `zalo::chat` ở cả hai bên.** Build toàn workspace đạt (cargo build hết các target trước khi chạy test). Lần chạy `cargo test` đầu dừng ở phase lib do các lỗi sẵn này nên không chạy tiếp bins/integration — các lỗi đó đã được đối chiếu baseline như trên.
- **Chưa kiểm sống:** chưa kiểm thật trên tài khoản Zalo thật (không có tài khoản thử trong tay lúc làm phiếu; không có lệnh GHI nào trên tài khoản Zalo thật trong phiếu này — mọi GHI đều qua máy giả loopback). Cần Kiểm Định chạy thử trên tài khoản thử trước khi dùng thật: gửi tin dài thật qua mạng chập chờn, ngắt giữa chừng, kiểm tra lịch sử và retry bằng `remaining`.

## Tự duyệt diff 100%

Đã đọc lại toàn bộ diff (3 tệp, +179 dòng, −25 dòng): chỉ đổi kiểu trả về của `send_text` + struct `SendTextOutcome` + helper `unsent_text` + nhánh partial trong handler `send` + 2 test mới và 1 test cũ cập nhật theo API mới; không động vào hành vi gửi đủ/không lỗi, không động vào sendlink/sendcontact/sendfile/sendvoice, không đẩy `main`/`nguon`/GitHub; không có `fleet_id`/token/private key hay đường dẫn tuyệt đối trên máy trong code, test, commit hay báo cáo.
- **Kết quả tự duyệt: ĐẠT — đề nghị Kiểm Định soát, chờ `review_pass` từ benbap115.**

## Chưa làm / cần phiếu khác

- Lỗi ghi kho giữa chừng (`record_full` lỗi sau khi đã lưu một vài đoạn): handler vẫn trả lỗi như cũ, phía gọi không nhận được danh sách đoạn đã lưu trong trường hợp này — ngoài phạm vi phiếu (phiếu chỉ sửa mất bản ghi khi ĐOẠN GỬI lỗi). Nếu cần, mở phiếu riêng trả partial cả khi ghi kho lỗi.
- Retry bằng `remaining` là tin mới: mention/style của phần còn lại phải tính lại theo `remaining` (phía gọi gửi lại `mentions` theo vị trí trong `remaining`); `remaining` có thể giữ lại ký tự ngắt dòng/khoảng trắng ở đầu (do `split_text` trim phần còn lại) — handler `send` trim lại khi nhận nên không gửi thừa. Chưa kiểm với mention/style thật trên tài khoản thử.

## Commit / push

- **Commit:** `038cad006ad3d0972f346047dfbbf4b3a01ed705` ("RALO-TRIEN-KHAI-2-4: gui tin dai loi giua chung, tra ket qua tung phan, khong mat ban ghi doan da gui")
- **Nhánh nộp:** `muse/muse8-tho-rust/RALO-TRIEN-KHAI-2-4`, đẩy bằng `--receive-pack=/usr/local/bin/nha-muse-receive-pack`; kiểm chứng `git ls-remote` head trên server khớp commit local.
- **Báo GM:** tin commit đầu tiên + tin done (trả lời tin chuyển phiếu `msg-20261202-gm-chuyen-2-4-muse8`), nhờ GM giao benbap115 soát.
