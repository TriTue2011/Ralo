# [RALO-TRIEN-KHAI-1-13] Kiểm tra business code đường trả lời 11303 đến (lỗi -9)

- **Kết quả:** đã sửa xong — body 11303 trả business code lỗi thì không còn được đánh dấu answered `ok=true` nữa; test mới đỏ trước trên mã cũ, xanh sau khi sửa; không có hồi quy so với nền.
- **Người làm:** muse3-tho-rust. **Người soát:** muse6-kiem-dinh.
- **Nhánh:** `muse/muse3-tho-rust/RALO-TRIEN-KHAI-1-13` (nền `nguon/ralo-ralo-tich-hop-b145`, đầu `8e62a49d6`).
- **Commit:** `70c3fed34` (sửa + test); báo cáo này là commit tiếp theo trên cùng nhánh.
- **Nguồn:** `bao-cao/RALO-TRIEN-KHAI-1-9.md` §3.3 (P0-5(c) phát hiện thêm).
- **Phiên bản công cụ:** cargo/rustc 1.100.1, rust-anything 4.1.0, OCR 1.14.4.

## 1. Ba quyết định trước dòng code đầu tiên

1. **Khuôn mẫu:** đường gọi đi 11301 trong cùng tệp (`src/calls/service.rs:1187-1222`) — đã dùng sẵn `request_step_rejected`, ghi `rejected=true`, lỗi `server_rejected`, kết thúc cuộc gọi. Bản sửa bám đúng khuôn này.
2. **Hợp đồng giao diện:** `answer_with` trả `Err(CallServiceError::Business("server_rejected"))` khi body 11303 bị từ chối; REST map `Business` thành HTTP 409 với code `server_rejected` (`src/rest/svc_native.rs:305-307`). Cuộc gọi ở lại trạng thái `incoming` (không đánh dấu answered, không ghi `answered_results`), media đã dừng, nên thử trả lời lại được. Nhánh `-101` giữ nguyên: warning, vẫn `ok=true` theo thiết kế đã có test (`incoming_duplicate_sources_answer_once_hold_11303_connected_webhook_and_peer_end`).
3. **Điểm đấu nối:** một điểm duy nhất — nhánh `Ok(ref val)` của `match response` trong `answer_with` (`src/calls/service.rs:1759`, trước đây là dòng 1756-1766 theo phiếu), ngay sau `experimental_answer`. Cả ba order early (1/2/3) đều đi qua cùng `early_response` nên cùng được sửa. Không đụng `voicecall`/crypto (lớp phong bì đã kiểm đúng tầng của nó), không đụng `reject`.

## 2. Lỗi thuộc lớp nào, đo bằng grep

- **Lớp lỗi:** không kiểm chứng kết quả — `Ok` ở tầng HTTP/crypto chỉ chứng minh giải mã được, không chứng minh server chấp nhận answer. Lớp crypto (`src/zalo/crypto.rs:232-244`, `Envelope::data`/`decode`) chỉ kiểm `error_code` ở phong bì rồi trả về `inner["data"]`; business code nằm **trong** `data` (vd `error_code: -9`) thì không tầng nào kiểm, và `answer_with` cũ chỉ đọc code ra để log rồi đánh dấu answered.
- **Chỗ cùng lớp đã đo:** `request_step_rejected` đã dùng ở đường gọi đi 11301 (`:1187`) và 11300 (`:1024-1029`); đường answer đến là chỗ duy nhất còn sót trong `answer_with`. `reject()` (`:1890-1896`, gửi `answer` status 3) cũng chỉ lấy `answer.is_ok()` làm `zalo_ok` — cùng lớp nhưng ngoài phạm vi phiếu này (từ chối thì `zalo_ok=false` chỉ ảnh hưởng fallback cancel/endcall, không đánh dấu answered sai); ghi ở mục rủi ro, không sửa.
- **Nguyên tắc, không danh sách:** sửa kiểm mọi business code khác 0 (`status != 0 || error_code != 0 || ok == false`, hàm `request_step_rejected` sẵn có), không hardcode riêng `-9`.

## 3. Đã làm gì

- `src/calls/service.rs:1759-1767` — trong nhánh `Ok` của `answer_with`: nếu `request_step_rejected(val)` thì ghi trace `answer_result code={code} ok=false rejected=true` và `error from=answer11303 reason=server_rejected`, dừng media (`stop_media`, `media_guard.armed = false`, đúng thứ tự như nhánh `Err` sẵn có), trả `Err(CallServiceError::Business("server_rejected"))`. Không đánh dấu `answered`, không ghi `answered_results`, không trả `ok=true`.
- `src/calls/signaling_tests.rs` — mock `Wire` thêm field `answer_data` (`:35`, `:48`, `:55`, `:1574`, `:1808`) để mock `/answer` trả `data` tùy ý trong khi `error_code` phong bì vẫn là 0 (đúng điều kiện lỗi thật: crypto `Ok`, business lỗi). Test mới `incoming_answer_rejected_by_business_code_is_not_marked_answered` (`:118-137`): lặp 3 body `{"error_code":-9}`, `{"status":7}`, `{"ok":false}`; mỗi ca assert answer trả Err `server_rejected`, trạng thái store vẫn `incoming`, không có `answered_results`, `media_sessions` rỗng, media đã dừng (`stop=101`); rồi trả lời lại với body tốt thì `ok=true` và trạng thái `answered` bình thường.

## 4. Kiểm chứng (lệnh + kết quả thật)

- Test mới trên mã cũ (trước commit sửa): **ĐỎ** — `answer()` trả `Ok {"ok":true,"status":"answered",...}` với body `{"error_code":-9}` (đúng lỗi phiếu mô tả). Sau khi sửa: **XANH** — `cargo test --lib calls::service::signaling_tests::incoming_answer_rejected_by_business_code_is_not_marked_answered` → `1 passed`.
- `cargo test --lib calls::`: **159 passed / 40 failed**. Baseline chạy lại trên nền sạch `8e62a49d6` (worktree tạm, đã xóa): **158 passed / 40 failed** — danh sách 40 test fail giống hệt nhau, chỉ tăng đúng 1 pass là test mới, **không hồi quy**. Cả 40 fail đều do sandbox máy con, không do phiếu này: 34 × `calls::udp::tests::*` panic ở `UdpSocket::bind("127.0.0.1:0")` (`src/calls/udp_tests.rs:5`); 5 × `b35/b6/b7` trong `signaling_tests` (bind UDP thật / đếm gói UDP `probe_tx`/`type02_rx` không bao giờ tới); 1 × `calls::source::tests::dns_cache_khong_nho_loi` (DNS sandbox phân giải được `khong-ton-tai.invalid`).
- `node --test tests/*.cjs` (58 file): **pass 411 / fail 46** — 45 × `spawn google-chrome ENOENT` (máy con không cài Chrome), 1 × `ReferenceError: syncMacVideoWindow is not defined` trong test call.js (mã JS cũ). Phiếu không chạm file JS nào.
- `python3 tests/contract/kiem_addon_ci.py`: **PASS** — `ADDON_CI_CHECK_OK=1; VERSION=0.2.17; WORKFLOWS=6`.
- `git diff --check`: sạch.
- `cargo clippy --lib --all-targets`: **2 lỗi sẵn có, không phải của phiếu này** — `clippy::absurd_extreme_comparisons` (deny mặc định) tại `src/rest/svc_native.rs:254,257`, file không đụng tới; 0 cảnh báo clippy nào ở `service.rs`/`signaling_tests.rs`. Không sửa vì ngoài phạm vi (cần GM quyết như vụ clippy 1 dòng trước đây).
- rust-anything gate: phiếu này là sửa logic trong app Ralo, không có đơn vị port rust-anything nào (`port.rs` không đụng), nên không chạy vòng analyze → gate; kiểm chứng bằng `cargo test` như phiếu -1-1. Ghi rõ để không nhận vơ gate.

## 5. Tự soát OCR

- `ocr delegate preview --from 8e62a49d6 --to HEAD`: **1 reviewable / 2 total, 38 insertions / 3 deletions** (loại file test theo luật mặc định; đã đọc tay đủ 2/2). Tự soát theo bộ rule của `ocr delegate rule` trên `src/calls/service.rs`: **0 critical / 0 high / 0 medium** — không unwrap/panic/unsafe mới, không giữ lock qua await (lệnh return nằm sau mọi await; `stop_media` khóa ngắn như nhánh Err sẵn có), guard drop đúng (AnsweringGuard gỡ khỏi tập answering; media_guard đã disarm sau khi dừng media), trace chỉ ghi code số, không ghi bí mật hay địa chỉ relay.
- Không có bí mật/token/khóa/cookie, không có đường dẫn máy tuyệt đối trong diff.

## 6. Còn lại / rủi ro đã biết

- `reject()` (`src/calls/service.rs:1890-1896`) cùng lớp lỗi nhưng ngoài phạm vi phiếu: `zalo_ok` chỉ lấy từ `answer.is_ok()`. Cần phiếu riêng nếu GM muốn sửa.
- 40 test `calls::` fail ở máy con vì sandbox chặn UDP/DNS (đã đối chiếu baseline, giống hệt nền sạch). Kiểm Định cần chạy lại `cargo test --lib calls::` ở máy soát có UDP để thấy xanh hết.
- 2 lỗi clippy sẵn có ở `src/rest/svc_native.rs:254,257` — cần GM quyết có sửa không, không tự sửa ngoài phạm vi.
- Ý nghĩa cụ thể của `-9` (mã lỗi server nào) chưa xác minh từ capture thật; bản sửa xử lý mọi business code khác 0 theo nguyên tắc chung, không suy đoán riêng cho `-9`.
