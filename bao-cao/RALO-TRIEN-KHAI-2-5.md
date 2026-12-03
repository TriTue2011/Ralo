# RALO-TRIEN-KHAI-2-5 — Phần còn lại của lỗi business-code: reject() + crypto.rs:111 + call site decode

- **Phiếu:** RALO-TRIEN-KHAI-2-5 (vòng 2, sửa REVIEW FAIL #5 của Codex — báo cáo `codex-muse/ralo-soat-muse-v1.md`)
- **Nhánh:** `muse/muse2-tho-may/RALO-TRIEN-KHAI-2-5`
- **Nền:** `muse/muse3-tho-rust/RALO-TRIEN-KHAI-1-13` @ `7480d1be4` ("Bao cao tong ket phieu RALO-TRIEN-KHAI-1-13")
- **Commit code + test:** `cc4a8e5fd`
- **Kiểm định:** benbap115 (muse6-kiem-dinh)

## Bối cảnh

Phiếu -13 đã sửa phần lớn lỗi này ở đường trả lời (service.rs:1759-1767: body 11303 có business code lỗi → `Err`, không đánh dấu answered; test `incoming_answer_rejected_by_business_code_is_not_marked_answered` xanh), nhưng Codex chỉ soát 7 phiếu có mã (-1..-7) nên không thấy -13. Phiếu này sửa phần còn lại:

1. `reject()` (service.rs:1890-1896) lấy `answer.is_ok()` làm `zalo_ok` — cùng lớp lỗi như -13: tin hiệu 11303 (answer status 3) bị từ chối ở tầng business (body mang `error_code != 0` / `status != 0` / `ok == false`) vẫn được báo `zalo_ok=true`.
2. Đường không mã hoá `src/zalo/crypto.rs:111` trả `payload.data` mà không kiểm `error_code` trong data, và các call site `src/zalo/chat.rs:75-77, 95-96`.

## Thay đổi

### (a) `src/calls/service.rs` (+18/-3)

- Helper mới `signal_step_ok(result: &Result<Value, chat::Error>) -> (bool, &'static str)` ngay sau `request_step_rejected`: `Ok` + bị từ chối (business code) → `(false, "server_rejected")`; `Ok` sạch → `(true, "")`; `Err` → `(false, public_error(err))`. Dùng chung logic đã có ở -13 (`request_step_rejected`), không tạo định nghĩa "bị từ chối" thứ hai.
- `reject()`: `zalo_ok`/`zalo_error` của bước answer lấy từ `signal_step_ok(&answer)` thay cho `answer.is_ok()` / `answer.err()`. Khi answer bị từ chối ở tầng business, `zalo_ok=false` → chạy fallback cancel + endcall như khi lỗi transport.
- Fallback cũng dùng `signal_step_ok` cho cả cancel và endcall (trước đây cũng dùng `.is_ok()`): `zalo_ok = cancel_ok && end_ok`; khi fallback thất bại, `zalo_error` lấy lỗi đầu tiên (cancel trước, endcall sau).
- Hành vi giữ nguyên khi answer thành công thật (`zalo_ok=true`, không fallback) và khi answer lỗi transport (fallback như cũ). Lưu ý: khi answer bị từ chối nhưng fallback thành công, `zalo_ok` cuối là `true` (fallback đã huỷ cuộc gọi) nhưng `zalo_error` vẫn giữ `"server_rejected"` để ghi nhận bước answer chính bị từ chối — giống hành vi có sẵn khi answer lỗi transport nhưng fallback thành công (lỗi bước chính vẫn được ghi lại).

### (b) `src/zalo/crypto.rs` (+20/-1)

- `postlogin_with_key_bytes`, nhánh data **không** phải chuỗi (không mã hoá): trước khi trả `payload["data"]`, kiểm `error_code` trong data; nếu khác 0 thì trả `Err(Error::Inner(code))`, giống hệt nhánh giải mã (inner check). Trước đây nhánh này trả data không kiểm tra — đó là dòng 111 trong phiếu.
- Không đổi nhánh mã hoá (đã kiểm inner `error_code` từ trước) và không đổi nhánh outer `error_code` (đã kiểm từ trước).

### (c) `src/zalo/chat.rs` — đã soát, **không cần sửa**

- `decode` (75-77) gọi `crypto::postlogin`; `request_as_with_options` (95-96) và `get_without_params` (~423) đều gọi `decode` — mọi response HTTP đều đi qua `decode` → `postlogin`. Sửa `postlogin` là sửa được cả ba call site; `voicecall` cũng đi qua `request_as_with_options` → `decode` → `postlogin`. File này không đổi.

## Test

### Test mới

1. `src/calls/signaling_tests.rs` — `incoming_reject_rejected_by_business_code_falls_back_and_reports_zalo_ok` (test tokio, dùng mock `Wire` đã có; thêm field `cancel_data` + nhánh `/cancel` vào mock để điều khiển body trả về của cancel, khởi tạo ở cả 3 chỗ dựng `Wire`):
   - Lặp 3 body lỗi business cho answer 11303 (`{"error_code":-9}`, `{"status":7}`, `{"ok":false}`): `reject(Some(102))` trả `ok==true`, store detail `"user_rejected"`, đã gọi đủ `/answer` (status 3) + fallback `/cancel` + `/endcall`, `zalo_ok==true` (fallback thành công), `zalo_error=="server_rejected"`.
   - Trường hợp fallback cũng bị từ chối (call 103, answer + cancel đều `{"error_code":-9}`): `zalo_ok==false`, `zalo_error=="server_rejected"`.
2. `src/zalo/crypto.rs` — `postlogin_rejects_business_code_in_unencrypted_data` (test thường, key `"MDEyMzQ1Njc4OWFiY2RlZg=="`):
   - Lỗi ngoài `{"error_code":19000,...}` → `Err(Error::Outer(Some(19000)))`.
   - Lỗi lồng trong data không mã hoá `{"error_code":0,"data":{"error_code":-9}}` → `Err(Error::Inner(Some(-9)))`; `{"error_code":114}` → `Err(Error::Inner(Some(114)))`.
   - Thành công giữ nguyên: `{"error_code":0,"data":{"ok":true}}` → `Ok`; `{"error_code":0,"data":{"error_code":0}}` → `Ok` (error_code 0 không phải lỗi); `{"error_code":0,"data":42}` → `Ok(42)` (data không phải object thì không có gì để kiểm).

### Kiểm chứng đã làm (tĩnh, vì không có cargo — xem mục chưa kiểm)

- `git diff --stat`: 3 file, +74/-6 (`service.rs` +18/-3, `signaling_tests.rs` +42/-3, `crypto.rs` +20/-1). `git diff --check`: đạt.
- Đối chiếu tay từng hunk: `signal_step_ok` đúng 1 định nghĩa + 3 chỗ dùng (answer, cancel, endcall); tên 2 test mới mỗi tên chỉ xuất hiện 1 lần; `Wire` khởi tạo đủ `cancel_data` ở cả 3 chỗ (setup + 2 chỗ dựng nhiều dòng), không trùng lặp; `chat.rs` không đổi.
- Đã truy vết logic từng assertion của 2 test mới theo đúng đường code (mock → `postlogin`/`decode` → `request_step_rejected`/`signal_step_ok` → `reject()`): các giá trị kỳ vọng (`zalo_ok`, `zalo_error`, `user_rejected`, có gọi cancel/endcall) khớp với code đã sửa.
- Đã kiểm các caller của `postlogin`: mọi caller trong test đều truyền `data` dạng chuỗi đã mã hoá (đi nhánh giải mã, không bị ảnh hưởng); trong `src/calls`, chỉ service calls kiểm `error_code` trong giá trị `Ok` đã giải mã (service.rs:1194, 1831, qua `request_step_rejected`), không caller nào phụ thuộc vào việc nhận `error_code` lỗi nằm trong `Ok` từ endpoint không mã hoá — nên việc `postlogin` trả `Err` thay cho `Ok` ở nhánh không mã hoá không phá caller nào. Các test cũ dùng mock `Wire` vẫn nhận `{"ok":true}` cho `/cancel` khi `cancel_data` là `None` (giữ nguyên hành vi cũ).

## Mục chưa kiểm + lý do

- **cargo test** (`cargo test calls::` và test `postlogin_*` trong crypto): chưa kiểm — máy không có cargo/rustc, ba chưa duyệt cài bộ công cụ. Nhờ Kiểm Định chạy `cargo test calls::` (và `cargo test postlogin`) khi soát. Test đã viết theo đúng mẫu có sẵn (mock `Wire`, `setup`, `request_step_rejected`, `postlogin`/`json!`/`Error` đã có trong module test) nên kỳ vọng biên dịch được, nhưng chưa được biên dịch thật.
- **Kiểm sống trên tài khoản thử**: chưa kiểm — không có tài khoản thử cho worker (giống phiếu -2). Không thử lệnh GHI nào trên tài khoản Zalo thật.
- **Tự soát OCR**: chưa kiểm — `ocr` chưa cài. Đã tự đọc lại toàn bộ diff: không file debug/tạm, không đường dẫn tuyệt đối, không secret, chỉ sửa file trong phạm vi phiếu.

## Ghi chú ngoài phạm vi (không sửa trong phiếu này)

- `Envelope::data()` (crypto.rs ~221, đường envelope v2) có cùng mẫu "trả data không kiểm `error_code`" — ngoài phạm vi phiếu (đường QR/login, không phải chat/calls). Ghi lại để làm phiếu riêng nếu GM quyết.
- `end()` (service.rs:1917-1945) có cùng lớp lỗi (`zalo_endcall_ok: result.is_ok()`) — ngoài phạm vi phiếu (phiếu chỉ nêu `reject()`). Ghi lại để làm phiếu riêng nếu GM quyết.
