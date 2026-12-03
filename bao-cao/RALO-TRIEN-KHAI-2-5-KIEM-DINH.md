# RALO-TRIEN-KHAI-2-5 — Báo cáo soát (Kiểm Định)

- **Kết quả: REVIEW PASS**
- **Phiếu:** RALO-TRIEN-KHAI-2-5 — Phần còn lại của lỗi business-code: reject() + crypto.rs:111 + call site decode
- **Nhánh thợ:** `muse/muse2-tho-may/RALO-TRIEN-KHAI-2-5` @ `8b6eea0d0` (2 commit trên nền -13 `7480d1be4`)
- **Nhánh soát:** `muse/muse6-kiem-dinh/RALO-TRIEN-KHAI-2-5`
- **Báo cáo thợ:** `bao-cao/RALO-TRIEN-KHAI-2-5.md` (commit `cc4a8e5fd` code+test, `8b6eea0d0` báo cáo)
- **Người soát:** muse6-kiem-dinh (benbap115)
- **Ngày soát:** 2026-12-02

## Kết luận

Bản sửa đúng cả hai điểm phiếu yêu cầu, test mới xanh và đỏ-trước-xanh đã kiểm bằng đột biến, không hồi quy so với nền. 0 critical, 0 high; 3 medium và 3 low để GM quyết (không chặn).

## Đối chiếu khẳng định trong báo cáo thợ

| Khẳng định của thợ | Kiểm chứng của Kiểm Định | Kết luận |
|---|---|---|
| (a) `reject()` dùng `signal_step_ok` thay `answer.is_ok()`; answer bị từ chối ở tầng business thì chạy fallback cancel+endcall | Đọc `src/calls/service.rs:1839-1846,1906-1922`; helper dùng chung `request_step_rejected` đã có ở -13 (không tạo định nghĩa "bị từ chối" thứ hai); 3 chỗ dùng: answer, cancel, endcall | Đúng |
| Fallback cũng dùng `signal_step_ok`; `zalo_ok = cancel_ok && end_ok`; lỗi đầu tiên (cancel trước) | Đọc `service.rs:1913-1916` | Đúng |
| Khi answer bị từ chối nhưng fallback thành công: `zalo_ok=true`, `zalo_error="server_rejected"` | Đọc code + test chạy xanh; giống hành vi có sẵn khi answer lỗi transport nhưng fallback thành công (`zalo_error` của bước chính được giữ) | Đúng, xem L1 |
| (b) `postlogin_with_key_bytes` nhánh không mã hoá kiểm `error_code` trong data, trả `Err(Error::Inner(code))` giống nhánh giải mã | Đọc `src/zalo/crypto.rs:108-121`; nhánh mã hoá và nhánh outer không đổi | Đúng |
| (c) `chat.rs` không cần sửa: `decode` (75-77) → `postlogin`; `request_as_with_options` (95-96), `get_without_params` (~423), `voicecall` đều qua `decode` | Đọc `src/zalo/chat.rs:75-77, 95-96, 110-112, 423-429`; `voicecall` gọi `request_as_with_options` → `decode` → `postlogin` | Đúng |
| Không caller nào phụ thuộc việc nhận `Ok` chứa `error_code` lỗi từ endpoint không mã hoá | Kiểm `grep postlogin`: `svc_transport.rs:145` truyền `Err` lên; `poll.rs:151-159` ánh xạ `Err(Inner/Outer)` thành `Error::Code` (đúng hướng sửa); `phone_sync.rs:4851` ánh xạ thành chuỗi lỗi; các chỗ `.ok()` ở `phone_sync.rs` truyền `data` dạng chuỗi đã mã hoá (đi nhánh giải mã, không bị ảnh hưởng); test `contacts/tests.rs` dùng nhánh mã hoá | Đúng |
| Test mới: `incoming_reject_...` lặp 3 body lỗi + fallback cũng bị từ chối; `postlogin_rejects_...` oracle lỗi ngoài + lồng trong data + 3 trường hợp thành công | Đọc `src/calls/signaling_tests.rs:141-178` và `src/zalo/crypto.rs:336-346`; `Wire` có đủ `cancel_data` ở cả 3 chỗ dựng (setup + 2 chỗ literal) | Đúng |
| Thợ không có cargo nên chưa chạy `cargo test` | Kiểm Định đã tự chạy (xem dưới) | Đúng — đã bù bằng kiểm chứng tự chạy |

## Kiểm chứng tự chạy (Kiểm Định)

Môi trường: cargo 1.100.1 (`~/.cargo/bin/cargo`), rustc qua rustup, OCR v1.14.4, Node v24.22.1. Worktree soát tại `~/workspace/review-wt-2-5` (đầu nhánh thợ `8b6eea0d0`).

- `cargo test --lib calls::` trên nhánh thợ, mã thoát 0 cho lệnh (test binary chạy xong): **161 passed; 39 failed** (lần chạy 1), **41 failed** (lần chạy 2 — dao động do test nhiễu, xem dưới). Hai test mới đều nằm trong số passed.
- Đối chiếu nền: chạy cùng lệnh trên commit nền `7480d1be4`: **159 passed; 40 failed**. Tập test hỏng trên nhánh thợ là tập con của nền, trừ 1 test nhiễu (`incoming_call_and_video_request_resolve_contact_name_and_status`: hỏng ở cả 2 lần chạy toàn bộ trên nhánh thợ, đạt ở lần chạy nền, nhưng chạy riêng trên nhánh thợ đạt 3/3 lần — test nhiễu khi chạy song song, cùng lớp với M1 của phiếu -16). **Không có hồi quy do bản sửa.**
- Nguyên nhân 39-41 test hỏng trên cả nền và nhánh thợ: sandbox chặn UDP (`Operation not permitted` khi gửi gói ra relay, vd test `b6_relay_timeout...` panic tại `signaling_tests.rs:831`) và DNS; không liên quan bản sửa (bản sửa không chạm đường UDP/relay/DNS).
- `cargo test --lib calls::service::signaling_tests::incoming_reject_rejected_by_business_code_falls_back_and_reports_zalo_ok` — **ok, 1 passed**.
- `cargo test --lib zalo::crypto::tests::postlogin_rejects_business_code_in_unencrypted_data` — **ok, 1 passed**.
- `cargo test --lib` 3 test: test reject mới + test postlogin mới + test -13 `incoming_answer_rejected_by_business_code_is_not_marked_answered` — **ok, 3 passed**.
- `cargo test --lib zalo::crypto` — **ok, 5 passed**; `cargo test --lib zalo::svc_transport` — **ok, 1 passed**.
- `git diff --check` trên diff thợ — đạt, không lỗi khoảng trắng.
- Lần build đầu ở `/tmp` hỏng do hết dung lượng (`/tmp` tmpfs 512M, đã dùng 97%); chuyển worktree sang `~/workspace` thì build được. Không ảnh hưởng kết quả.

## Đột biến (đỏ-trước-xanh)

- **Đột biến M1 (reject):** trả `src/calls/service.rs` về bản nền `7480d1be4` (giữ nguyên test mới), chạy test reject mới → **FAILED, 0 passed; 1 failed** (panic tại `signaling_tests.rs:155`). Khôi phục file về `8b6eea0d0`, test lại xanh.
- **Đột biến M2 (crypto):** gỡ khối kiểm `error_code` trong nhánh data không mã hoá của `src/zalo/crypto.rs` (giữ nguyên test mới), chạy test postlogin mới → **FAILED, 0 passed; 1 failed** (panic tại `crypto.rs:336`). Khôi phục file về `8b6eea0d0`, test lại xanh.
- Kết luận: cả hai test mới đều bảo vệ đúng bản sửa, không phải test trang trí.

## Tự soát OCR (ủy quyền, chế độ so nhánh)

- `ocr delegate preview --format json --from 7480d1be4 --to 8b6eea0d0`: tổng 4 tệp, 2 reviewable (`src/calls/service.rs`, `src/zalo/crypto.rs`), 2 excluded (`bao-cao/RALO-TRIEN-KHAI-2-5.md` — unsupported_ext; `src/calls/signaling_tests.rs` — default_path, đã tự đọc tay toàn bộ test mới).
- `ocr delegate rule --format json ... src/calls/service.rs src/zalo/crypto.rs`: **0 finding**.
- Không dùng `ocr review`, không cấu hình API key. Độ phủ: 4/4 tệp đã soát (2 qua OCR + test và báo cáo đọc tay).

## An ninh và phạm vi

- Diff chỉ chạm 4 tệp trong phạm vi phiếu (`service.rs`, `signaling_tests.rs`, `crypto.rs`, báo cáo thợ): +136/-6. Không chạm tệp ngoài phiếu, không thêm tính năng.
- Không secret, không đường dẫn tuyệt đối, không dữ liệu người dùng trong diff; không lệnh shell ghép chuỗi; không nuốt lỗi mới (các `Err` đều được chuyển thành `zalo_error`/`Error::Inner` có thể truy vết).
- Lưu ý: `data.get("error_code")` ở nhánh không mã hoá coi `error_code` khác 0 (kể cả dạng không phải số nguyên → `Inner(None)`) là lỗi — giống hệt quy ước đã có ở nhánh mã hoá, nên không tạo định nghĩa mới.

## Phát hiện

### Medium (GM quyết, không chặn)

- **M1 — `end()` cùng lớp lỗi, ngoài phạm vi phiếu.** `src/calls/service.rs:1956`: `zalo_endcall_ok: result.is_ok()` — body endcall/cancel mang business code lỗi vẫn được báo `zalo_endcall_ok=true`. Thợ đã ghi lại trong báo cáo. Cần phiếu riêng nếu GM quyết.
- **M2 — `Envelope::data()` cùng mẫu, ngoài phạm vi phiếu.** `src/zalo/crypto.rs` (~221, đường envelope v2): nhánh data không mã hoá trả `data.clone()` mà không kiểm `error_code` trong data (nhánh mã hoá đã kiểm). Đường QR/login, không phải chat/calls. Thợ đã ghi lại. Cần phiếu riêng nếu GM quyết.
- **M3 — Chưa kiểm sống.** Chưa kiểm chứng hành vi trên tài khoản thử (nhà không có tài khoản thử; thợ máy cũng ghi chưa kiểm). Không thử lệnh GHI nào trên tài khoản Zalo thật. GM quyết có kiểm sống trước khi coi là xong hoàn toàn hay không; không chặn theo tiền lệ phiếu -1-2.

### Low

- **L1 — Cặp `zalo_ok=true` + `zalo_error="server_rejected"` khi fallback thành công.** `reject()` (`service.rs:1906-1922`): answer bị từ chối nhưng cancel+endcall thành công thì kết quả cuối báo `zalo_ok=true` kèm `zalo_error="server_rejected"`. Đúng như hành vi có sẵn với lỗi transport và thợ đã ghi rõ trong báo cáo, nhưng bên đọc chỉ nhìn `zalo_ok` sẽ tưởng bước answer thành công. Đề nghị ghi rõ hợp đồng này ở nơi đọc `zalo_ok`/`zalo_error` nếu GM thấy cần.
- **L2 — Số liệu từng file trong báo cáo thợ không khớp.** Báo cáo thợ ghi `service.rs` +18/-3, `signaling_tests.rs` +42/-3, `crypto.rs` +20/-1 (đó là cột tổng của `git diff --stat`, không phải số thêm/bớt); số đúng là +15/-3, +40/-2, +19/-1. Tổng 3 file +74/-6 mà thợ ghi là đúng; tổng cả báo cáo 4 file +136/-6. Chỉ sai số liệu trình bày, không ảnh hưởng code.
- **L3 — Test nhiễu khi chạy song song.** `incoming_call_and_video_request_resolve_contact_name_and_status` hỏng khi chạy toàn bộ `calls::` nhưng đạt 3/3 khi chạy riêng (cả trên nền và nhánh thợ đều dao động). Cùng lớp nhiễu song song đã ghi ở phiếu -16 (M1). Không do bản sửa này.

## Chưa kiểm

- **Kiểm sống trên tài khoản thử:** chưa kiểm — nhà không có tài khoản thử (xem M3).
- **Toàn bộ test suite Rust:** chỉ chạy `calls::`, `zalo::crypto`, `zalo::svc_transport` và 3 test liên quan; chưa chạy toàn bộ `cargo test --lib` (682 test) vì các test UDP/DNS hỏng sẵn do sandbox, không liên quan phiếu.
- **Kiểm chứng trên Mac / CI macOS:** không thuộc phạm vi phiếu.

## Bằng chứng kiểm định

- Nhánh thợ: `muse/muse2-tho-may/RALO-TRIEN-KHAI-2-5` @ `8b6eea0d0`
- Nhánh soát: `muse/muse6-kiem-dinh/RALO-TRIEN-KHAI-2-5`
- Lệnh + kết quả thật: xem mục "Kiểm chứng tự chạy" và "Đột biến" ở trên.
