# RALO-TRIEN-KHAI-2-10 — P1-9: Lưu bền khóa chống trùng (needACK/replay)

## Kết quả

Đã xong và chờ Kiểm Định soát: request phát lại trong 120 s sau khi khởi động lại Ralo nay bị loại bỏ như trùng lặp thay vì đổ chuông lại, nhờ lưu bền khóa chống trùng vào `call_dedup.json`.

- Phiếu: RALO-TRIEN-KHAI-2-10 (vòng 2, P1-9, ưu tiên trong nhóm P1 vì là lỗ hổng thật).
- Nền: `nguon/ralo-ralo-tich-hop-b145` @ `efb7cafc2`; nhánh `muse/muse3-tho-rust/RALO-TRIEN-KHAI-2-10`.
- Commit: `f0cd7707f` (bản sửa + 4 test mới).
- Người làm: muse3-tho-rust (Thợ Rust 1 — Core & Schema). Kiểm Định: muse6-kiem-dinh.

## 1. Tại sao lại có code đó

Ralo chỉ lọc trùng trong bộ nhớ: `EventDedup.seen` là `HashMap` khóa → `(Instant, kênh nhận)`, TTL 120 s, tối đa 4000 mục (`src/calls/service.rs`, hàm `duplicate()`). Khởi động lại là mất hết. Kịch bản lỗi thật theo phiếu: tạo cuộc gọi đến, Ralo khởi động lại trong lúc đang đổ chuông, request cũ được gửi lại trong 120 s → không còn khóa trong bộ nhớ → đổ chuông lại (lần 2) dù đó là cùng một request.

Hai đường chống trùng đã có trước đó không cứu được trường hợp này:

- `duplicate()` (khóa = digest `action|call_id|raw` đầy đủ) — mất khi khởi động lại.
- `incoming_request()` kiểm `store.has_call(call_id)` và kiểm tuổi event qua `ZALO_PC_INCOMING_MAX_AGE` (mặc định 120 s, `reason=stale_event`) — nhưng `CallStore` cũng chỉ trong bộ nhớ, và kiểm tuổi chỉ bỏ request **quá** 120 s; request **dưới** 120 s sau khởi động lại vẫn đi qua.

Vì vậy phiếu yêu cầu lưu bền tập khóa đã xử lý trong ~120 s gần nhất và nạp lại khi khởi động. Bản sửa chọn phương án 1 trong phiếu (lưu bền khóa), không chọn phương án 2 (lưu bền trạng thái cuộc gọi incoming/sent), vì khóa là điểm chặn duy nhất cho **mọi** action (`request`, `answer_ack`, `end_call`…) và thay đổi ít nhất: một hàm, một tệp, không đụng tới `CallStore`.

## 2. Dữ liệu từ đâu

- Khóa chống trùng: giữ nguyên công thức cũ, không đổi ngữ nghĩa — `crate::auth::digest("{action}|{call_id}|{raw}")` (`src/calls/service.rs:duplicate()`). `raw` là toàn bộ JSON gốc của event, nên cùng một request phát lại cho cùng một digest; request khác nội dung cho khóa khác.
- Thời điểm: mỗi khóa ghi kèm thời điểm wall-clock (`crate::auth::now()`, giây) lúc ghi nhận. Wall-clock là bắt buộc vì `Instant` đơn điệu không mang qua được lần khởi động lại; lúc nạp lại, `Instant` trong bộ nhớ được dựng lại bằng `now - tuổi`.
- Kênh nhận đầu tiên (`via`: `ws` / `ctrl_poll` / `msg_poll`): giữ nguyên từ bản ghi trong bộ nhớ, để vết trace sau khởi động lại vẫn ghi đúng `first_via=ws`.
- TTL 120 s và giới hạn 4000 mục: giữ nguyên số cũ; 120 s khớp `ZALO_PC_INCOMING_MAX_AGE` mặc định trong `docs/HOP-DONG.md` (bỏ event cuộc gọi đến quá cũ sau restart).
- Tệp bền: `call_dedup.json` trong cùng thư mục dữ liệu `dir` mà `CallService` đã nhận (`settings.dir`), đặt cạnh `answer_mode.json` — cùng mẫu đã có trong nhà, không thêm thư mục hay biến môi trường mới.
- Không bịa dữ liệu: phiếu cấm tự bịa lệnh ack needACK và yêu cầu chỉ làm sau khi bắt gói tin thật xác định transport (§1.8 N5, X14). Bản sửa **không chạm tới needACK** dưới mọi hình thức: không thêm/không đổi/không gửi lệnh ack nào. Nội dung §1.8 N4/N5/X14 không tìm thấy trong cây mã ở nền này (đã grep `N5|X14` trong `docs/*.md` và `RALO-TONG-HOP*.md` trên máy chủ — các tệp đó chỉ là mục lục ngắn); phạm vi làm theo đúng câu chữ của phiếu, không suy diễn thêm.

## 3. Đã sửa những gì

Chỉ 2 tệp, trên nhánh `muse/muse3-tho-rust/RALO-TRIEN-KHAI-2-10`:

### `src/calls/service.rs` (+77/−9)

- Thêm 3 hằng: `DEDUP_TTL_SECS = 120.0`, `DEDUP_MAX_ENTRIES = 4000`, `DEDUP_FILE = "call_dedup.json"`.
- `EventDedup` từ `HashMap<String, (Instant, String)>` thành `HashMap<String, DedupEntry>` với `DedupEntry { at: Instant, wall: f64, via: String }`, cộng trường `path: PathBuf`.
- `EventDedup::load(dir)` (mới): đọc `dir/call_dedup.json`, chỉ giữ mục có tuổi wall-clock trong `[0, 120)` s; mục quá hạn, mục hỏng, tệp hỏng, tệp thiếu đều bị bỏ qua — khởi động không bao giờ hỏng vì tệp này; nếu tệp có mục bị bỏ thì ghi lại chỉ phần còn dùng được để tệp không phình.
- `EventDedup::save()` (mới): ghi toàn bộ khóa còn trong TTL ra đĩa bằng `crate::storage::write_private_atomic` (ghi nguyên tử qua tệp tạm, quyền 0600 — đúng mẫu `AnswerModes` ở `src/calls/answer_mode.rs`). Trả `None` khi chưa cấu hình đường dẫn (bản sao test-only qua `with_min_ring`), `Some(false)` khi ghi lỗi.
- `CallService::new_with_trace`: `event_dedup` nay nạp bằng `EventDedup::load(dir)` thay vì rỗng.
- `duplicate()`: giữ nguyên chữ ký, khóa, TTL, giới hạn 4000 và thứ tự kiểm tra; chỉ thêm một bước sau khi ghi nhận khóa mới — gọi `save()` ngay (write-through) rồi mới trả `None`. Lỗi ghi không chặn xử lý cuộc gọi, chỉ ghi vết trace `dedup_persist ok=false reason=persist_failed` (chuỗi tĩnh, không lộ đường dẫn). Bản sao test-only `with_min_ring` giữ `EventDedup::default()` như cũ (đường dẫn rỗng → không ghi bền).

### `src/calls/signaling_tests.rs` (+110)

4 test mới, đều mô phỏng khởi động lại bằng cách dựng lại `CallService` trên **cùng** thư mục dữ liệu (`restart_service`, giữ nguyên `FakeZalo` server và `Wire`):

1. `dedup_keys_survive_restart_request_replay_is_duplicate` — gửi `request` 921 qua `ws`, drop service, dựng lại, phát lại đúng batch qua `ctrl_poll` → trace `via=ctrl_poll ignored=true reason=duplicate same_raw=true first_via=ws`; đồng thời khẳng định `call_dedup.json` tồn tại.
2. `dedup_expired_keys_are_dropped_on_restart` — già hóa khóa đã lưu thành 300 s rồi khởi động lại, phát lại → tạo cuộc gọi mới (không còn `reason=duplicate same_raw=true`).
3. `dedup_answer_ack_replay_after_restart_is_noop` — `answer_ack` 923 phát lại sau khởi động lại chỉ để lại đúng 1 dòng `stage=answer_ack` trong trace.
4. `dedup_corrupt_file_does_not_break_startup` — ghi rác vào `call_dedup.json` trước khi dựng service → cuộc gọi đến vẫn vào bình thường, tệp được ghi lại thành JSON hợp lệ sau lần ghi khóa đầu.

### Ba quyết định trước dòng code đầu tiên (theo luật nhà)

1. **Khuôn mẫu:** `AnswerModes` (`src/calls/answer_mode.rs:12–47`) — tệp JSON trong `dir`, đọc `std::fs::read` + `serde_json::from_slice`, ghi `crate::storage::write_private_atomic` (0600, nguyên tử). Bám đúng mẫu này.
2. **Hợp đồng giao diện:** `duplicate(&event, via) -> Option<String>` giữ nguyên chữ ký và ngữ nghĩa (trả `Some(first_via)` nếu khóa đã thấy trong 120 s, `None` nếu mới và ghi nhận). Ngoài phạm vi: không đổi khóa/TTL/giới hạn, không bịa lệnh ack needACK, không thêm biến môi trường.
3. **Điểm đấu nối:** `duplicate()` là điểm duy nhất — mọi đường WS/poll đều qua `handle_batch_from` → `duplicate()` (grep: chỉ một nơi gọi `self.duplicate`, `src/calls/service.rs:348` trước sửa). Nạp lại ở `new_with_trace`, nơi duy nhất tạo `event_dedup`.

### Lớp lỗi và phạm vi grep

- Lớp lỗi: trạng thái chống trùng chỉ sống trong bộ nhớ nên mất khi khởi động lại — không phải lỗi khớp chuỗi hay thiếu danh sách. Sửa theo nguyên tắc: lưu bền tại điểm ghi nhận duy nhất, thay vì vá từng action.
- Cùng lớp còn chỗ nào: đã grep `event_dedup` — chỉ `duplicate()` dùng; `CallStore`/`offers`/`incoming_raw` cũng chỉ trong bộ nhớ nhưng phiếu chỉ giao khóa chống trùng, không mở rộng phạm vi sang lưu bền trạng thái cuộc gọi.

### Tương thích ngược

- Tệp `call_dedup.json` là mới: máy chưa có tệp → khởi động với dedup rỗng, hành vi y hệt trước sửa. Không có dữ liệu cũ cần chuyển đổi, không đổi định dạng của bất kỳ tệp nào khác.
- Tệp mới có thể bị xóa tay bất cứ lúc nào: lần khởi động sau chỉ mất lịch sử chống trùng trong 120 s gần nhất (trở về đúng hành vi cũ), không hỏng gì.
- Định dạng tệp: mảng JSON `[{"k": "<digest hex>", "t": <wall giây>, "v": "<via>"}]`; mục hỏng bị bỏ qua từng mục, không làm hỏng cả tệp.
- Tương thích xuôi: khóa cũ trong tệp quá 120 s tự hết hiệu lực ở lần nạp sau; không cần dọn tay.

## Kiểm chứng

- Rust: `rustc 1.100.1 (20ddd0171 2026-11-25)`, `cargo` theo `rustup` trên máy con.
- Test đỏ trước, xanh sau: 4 test mới **đều fail trên mã cũ** (thiếu tệp bền / phát lại không bị loại), rồi **4/4 xanh sau bản sửa**; các test dedup có sẵn vẫn xanh. Lệnh: `cargo test --lib dedup_` → `10 passed; 0 failed` (10 gồm 4 mới + 6 dedup có sẵn khớp tên).
- `cargo check --lib`: exit 0 (12 warning có sẵn từ trước, không warning mới).
- `cargo test --lib` toàn bộ trên nhánh: **620 passed; 54 failed** (674 test, gồm 4 test mới), exit 101, 1281.96s. Đối chiếu nền `efb7cafc2`: **617 passed; 53 failed** (670 test), exit 101, 1270.54s (chạy lại lần 2 lúc 20:20+07 — lần 1 bị restart runtime cắt giữa chừng ở `rest::receive_tests`, log dở; lần 2 chạy trọn). Chênh 4 test đúng bằng 4 test mới (674−670=4), cả 4 đều xanh trên nhánh. Fail set: 52 test fail chung cả hai (sandbox UDP/DNS/QR + flaky do tải, khớp mẫu các phiếu trước); 2 test chỉ fail trên nhánh — `calls::service::signaling_tests::answer_with_ignores_answerack_and_sync_answer_during_11303_and_connect_wait` và `rest::account_qr_tests::add_secondary_account_qr_receives_ws_601_transfer_after_login_and_syncs_messages` — chạy riêng đều PASS (0.71s / 13.75s), là flaky do tải, không phải hồi quy; 1 test chỉ fail trên nền (`zalo::ws::tests::ws_stops_when_events_receiver_is_dropped_and_resets_pong_on_hello`) lại xanh trên nhánh — cũng flaky. Kết luận: **không hồi quy**.
- Kiểm sống: **CHƯA KIỂM** — cần chủ máy kiểm theo cách phiếu dặn: chạy Ralo, tạo cuộc gọi đến, khởi động lại Ralo trong lúc đang đổ chuông, xem trace có `incoming_request ... reason=stale_event` hay đổ chuông lại; đặt `ZALO_PC_INCOMING_MAX_AGE=10` rồi gửi request cũ 30 s → phải thấy `stale_event`. Cần tài khoản TEST; nhà không có tài khoản thử nên để GM/Kiểm Định quyết.
- Node suite: không chạy — thay đổi chỉ chạm Rust (`src/calls/service.rs` + test Rust), không chạm tệp JS/contract/webui nào; phiếu cũng chỉ yêu cầu test khởi động lại (mock store). Nếu Kiểm Định yêu cầu thì chạy bổ sung.
- rust-anything gate: không áp dụng — phiếu này không chuyển mã Python sang Rust mà sửa logic Rust đã có.

## Tự soát OCR (chế độ ủy quyền, `ocr delegate` — không dùng `ocr review`, không cấu hình provider)

- `ocr delegate preview --from efb7cafc2`: 1 tệp reviewable (`src/calls/service.rs`, +77/−9); `signaling_tests.rs` bị loại khỏi tập reviewable theo `default_path` nhưng vẫn lấy rule cho cả hai tệp.
- `ocr delegate rule src/calls/service.rs src/calls/signaling_tests.rs` → `ocr-2-10-rule.json` (exit 0). Đã tự đọc diff đối chiếu từng nhóm rule.
- **0 critical / 0 high / 0 medium.**
- Một điểm đã cân nhắc, giữ nguyên (ghi lại để Kiểm Định khỏi hỏi lại): `duplicate()` giữ mutex `event_dedup` trong lúc `save()` ghi tệp (blocking I/O dưới khóa — nhóm rule Concurrency có nêu). Giữ nguyên vì (a) cần write-through: thả khóa rồi mới ghi sẽ tạo cửa sổ mất khóa nếu tiến trình chết giữa chừng — đúng lớp lỗi phiếu giao sửa; ghi sau khi thả khóa còn có thể làm mất khóa của luồng khác do last-writer-wins; (b) chi phí nhỏ: tệp tối đa 4000 mục, chỉ ghi khi có khóa **mới** (bản trùng không ghi), tần suất là tần suất event cuộc gọi đến, không phải per-message. Mutex không giữ qua `.await` (hàm đồng bộ, đã `drop` trước khi ghi vết trace).
- Các điểm đã kiểm: nạp tệp hỏng không panic (mọi bước dùng `.ok()`/`let-else`, `Duration::from_secs_f64` chỉ nhận tuổi đã kiểm trong `[0, 120)`); tệp bền chỉ chứa digest + thời gian + nhãn kênh, không chứa session key, caller id hay raw payload; ghi vết lỗi dùng chuỗi tĩnh, không lộ đường dẫn máy; không `unsafe`, không API mới, không `unwrap` trên dữ liệu ngoài.

## Rủi ro còn mở

1. **M1 (medium, GM quyết): kiểm sống chưa làm** — như mục Kiểm chứng trên; cần tài khoản TEST + chủ máy khởi động lại Ralo lúc đang đổ chuông.
2. Wall-clock nhảy lùi giữa lúc ghi và lúc khởi động lại: tuổi tính ra âm → khóa bị bỏ lúc nạp, phát lại có thể đổ chuông lại (trở về đúng hành vi cũ, không crash, không sai trạng thái). Hiếm, chấp nhận được; sửa triệt để cần thêm đồng hồ đơn điệu bền — ngoài phạm vi phiếu.
3. Ghi tệp mỗi lần có khóa mới (write-through + fsync): với tần suất event cuộc gọi thì không đáng kể; nếu sau này có nguồn event tần suất cao đi qua `duplicate()` thì cần đo lại và cân nhắc ghi gộp.

## Hồ sơ

- Báo cáo này: `bao-cao/RALO-TRIEN-KHAI-2-10.md` (trong nhánh).
- Tin GM: đã báo bắt đầu (`msg-20261202-bat-dau-RALO-TRIEN-KHAI-2-10`, md5 `4cfe4871`) và commit đầu (`msg-20261202-progress-RALO-TRIEN-KHAI-2-10-commit-dau`, md5 `9b1280e3`), cả hai khớp inbox GM/outbox.
- Log kiểm chứng: `~/workspace/nha-muse/cargo-test-lib-2-10-branch.log`, `cargo-test-lib-2-10-nen.log`, `ocr-2-10-rule.json`.
