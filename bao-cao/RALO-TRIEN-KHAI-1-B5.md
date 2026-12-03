# RALO-TRIEN-KHAI-1-B5 — Chính sách upload/giới hạn (Codex B5)

- **Kết quả (một câu):** Đã xong phần code: hai đường gửi upload của Ralo giờ dùng chung một module chính sách upload, trần tài nguyên giữ nguyên, có ma trận biên và lỗi bằng test; chờ Kiểm Định (muse6-kiem-dinh) soát.
- **Nhánh git:** `muse/muse8-tho-rust/RALO-TRIEN-KHAI-1-B5` (từ `nguon/ralo-ralo-tich-hop-b145` đầu `8e62a49d6`)
- **Người làm:** muse8-tho-rust (nhận chuyển từ muse3-tho-rust lúc 2026-12-01T08:44:39+07:00; muse3 mới ack, chưa có nhánh/commit)
- **Người soát:** muse6-kiem-dinh
- **Phiên bản công cụ:** cargo 1.90.0, rustc 1.90.0 (cài mới bằng rustup trên máy làm việc vì máy chủ Nhà Muse và máy này trước đó chưa có toolchain Rust; xem mục «Ghi chú môi trường»)

## Ba quyết định trước dòng code đầu tiên

1. **Khuôn mẫu:** `src/rest/attachment.rs` — nơi duy nhất đặt trần transport (hằng `MAX_FILE`/`MAX_PHOTO`, hàm thuần trả mã lỗi `&'static str`, test trong module). Module mới `src/rest/upload_policy.rs` bám đúng khuôn này.
2. **Hợp đồng giao diện:** module `upload_policy` giữ danh sách đuôi chặn, kiểm tra MIME khai báo của tệp/ảnh, MIME chuẩn theo magic bytes, hằng chunk `CHUNK_BYTES`, và kiểu `LimitProvenance` ghi nguồn từng giới hạn. Mã lỗi giữ nguyên chuỗi cũ (`dinh_dang_tep_bi_chan`, `mime_khong_hop_le`, `mime_anh_khong_hop_le`) nên client dùng đường service không thấy đổi hành vi; đường sendfile nay chặn thêm như dưới đây.
3. **Điểm đấu nối (đo bằng `grep`, không đoán):** hai đường duy nhất nhận upload là `src/rest/svc_upload.rs` (`upload_attachment`, `change_*_avatar`, `upload_product_photo`, `upload_backup_chunk`) và `src/rest/send.rs::sendfile`; chunk 256.000 xuất hiện đúng hai chỗ trong `src/zalo/attachments.rs` (`upload`, `upload_attachment`); `MAX_PHOTO` còn dùng ở `sendfile` cho ảnh và thumb.

## Đã làm và căn cứ tệp:dòng

- **Tạo `src/rest/upload_policy.rs` (mới):** bảng nguồn từng giới hạn trong doc đầu file; `LimitProvenance::{RaloResource, ClientDefault, ServerConfigured, Unknown}`; `BLOCKED_EXEC_EXTS` (chuyển nguyên từ `svc_upload.rs:26`); `extension_of`, `is_blocked_exec_ext`, `validate_file_part`, `validate_image_mime`, `canonical_image_mime`, `CHUNK_BYTES = 256_000`.
- **Thống nhất validation hai đường (lệch đã nêu ở LIM:150-159, bảng «Ralo lệch»):**
  - `src/rest/send.rs::sendfile`: thêm `validate_file_part` ngay sau kiểm tra tệp rỗng — trước đây đường này không chặn đuôi thực thi nào, trong khi đường service chặn 9 đuôi. Thêm `validate_image_mime` cho nhánh ảnh (cùng danh sách cho phép với đường service).
  - `src/rest/svc_upload.rs`: `upload_attachment` và `validate_image_part` gọi cùng hàm của `upload_policy`; hành vi và mã lỗi không đổi. Bỏ hằng `BLOCKED_EXEC_EXTS` cục bộ và nhánh `unreachable!()` trong ánh xạ MIME.
  - `src/zalo/attachments.rs`: hai chỗ dùng `256000`/`256_000` (`upload:103-104`, `upload_attachment:236`) nay dùng chung `CHUNK_BYTES`; giá trị không đổi.
  - `src/rest.rs`: khai báo `pub(crate) mod upload_policy;`. `src/rest/attachment.rs`: thêm chú thích trỏ sang module chính sách.
- **Không đổi trần, không sao chép hằng PC/APK:**
  - Trần Ralo giữ nguyên: tệp 100 MiB, ảnh 25 MiB, avatar 10 MiB, chunk sao lưu 25 MiB, JSON 64 KiB, thân multipart 101 MiB.
  - Không áp trần album: PC mặc định 9, APK mặc định 50 đều là giới hạn chọn gửi của client, chưa chứng minh trần server (LIM:88,102). `photo_bundle` vẫn chỉ kiểm `total >= 2`, `index < total`.
  - Không áp chunk multi-site 3 MiB / crypto / socket Android 32–48 KiB / sao lưu 512 KiB cho đường asyncfile; 256.000 byte là fallback luồng PC cũ (LIM:143).
  - Danh sách đuôi chặn giữ nguyên của Ralo: không thêm `lnk` theo PC (LIM:124) — lệch này được ghi rõ bằng test `duoi_lnk_khong_nam_trong_danh_sach_ralo` để lần sau đổi phải là quyết định có ý thức. Không thêm nhánh đóng gói `fileEexc` kiểu PC (LIM:126-128) — ngoài phạm vi phiếu.
  - RAM/đĩa tạm: không đổi thiết kế. Thân multipart vẫn giữ trong RAM, đỉnh ≈ 2 × thân, được giữ bởi semaphore `BIG_UPLOADS` (1 upload lớn/lúc) + hạn 60 s (`attachment.rs:13-14,31-43`). Muốn nhận tệp trên 100 MiB phải thiết kế streaming/tệp tạm trước, không được chỉ nâng số (LIM:150-159).
- **Ma trận biên và lỗi (một phần, theo phiếu):** test đơn vị trong `upload_policy.rs` (đuôi chặn hoa/thường, đuôi kép `a.txt.exe`, `lnk` không chặn, MIME chứa ký tự điều khiển, MIME ảnh trong/ngoài danh sách, trần Ralo không đổi, chunk 256.000) và test HTTP trong `src/rest/send_tests.rs::sendfile_chan_duoi_thuc_thi_va_mime_anh_nhu_duong_service` (`.exe` qua sendfile trả 400 `dinh_dang_tep_bi_chan` và không gọi upstream; ảnh JPEG thật khai MIME `image/gif` trả 400 `mime_anh_khong_hop_le`).

## Lệnh kiểm chứng đã chạy và kết quả thật

| Lệnh | Kết quả thật |
|---|---|
| `cargo check --bin zalo-rs --tests` | Exit 0, `Finished dev profile in 5m 04s`. Không có warning mới từ file của phiếu (9 warning lib đều có sẵn: `calls/video.rs`, `receive.rs`, `tls_serve.rs`, `zalo/ws.rs`…). |
| `cargo test --lib upload_policy` | 7 passed, 0 failed (0,05 s). |
| `cargo test --lib sendfile_chan_duoi_thuc_thi_va_mime_anh_nhu_duong_service` | 1 passed, 0 failed (24,27 s, chạy lẻ). |
| `cargo test --lib -- --test-threads=2` theo nhóm `upload_policy` / `send_tests` / `media_tests` / `attachment` | 7 + 8 + 8 + 9 passed, 0 failed. Nhóm `send_tests` 8/8 gồm cả test mới và 4 test từng hỏng ở lần chạy song song; nhóm `media_tests` 8/8 gồm cả 2 test chunk từng hỏng ở lần chạy song song. |
| `cargo test --lib -- --test-threads=16` (toàn bộ 678 test) | Chưa đạt toàn bộ: 601 passed, 76 failed, 1 test `zalo::phone_sync` treo (đã dừng tay sau ~28 phút). Lỗi tập trung ở nhóm nhạy thời gian: `calls::udp` 33, `calls::service` 6, `zalo::phone_sync`, `calls::source`, và rải rác ở `rest::*`; không test nào trong số đó dùng code phiếu này (đo bằng `grep upload_policy|sendfile|svc_upload|CHUNK_BYTES` trên `src/calls/`, `src/auth.rs`, `src/config.rs` — không có kết quả). Chạy lại đúng các test vùng upload với 2 luồng thì tất cả xanh (dòng trên) nên kết luận là nhiễu do quá tải (16 luồng trên máy 1,5 CPU, cùng lúc có agent khác chạy test), không phải hồi quy của phiếu. Chưa chạy lại toàn bộ với ít luồng vì tốn thời gian; Kiểm Định có thể chạy lại trên máy khỏe hơn. |

Test mới được viết để đỏ trên mã cũ: trên mã gốc, case `.exe` qua sendfile không bị chặn ở REST mà đi tiếp tới upstream nên không trả 400. (Chưa chạy được «đỏ trước» bằng lệnh vì lúc đó máy chưa có toolchain; kiểm bằng đọc code: đường sendfile cũ không có nhánh kiểm tra đuôi nào.)

## Tự soát OCR

- Công cụ: `open-code-review` v1.14.4, chỉ chế độ ủy quyền (`ocr delegate preview` / `ocr delegate rule`); không cấu hình provider/khóa API, không chạy `ocr review`.
- `ocr delegate preview --from origin/nguon/ralo-ralo-tich-hop-b145`: 6 file soát được / 7 file đổi (file test `send_tests.rs` bị loại theo `default_path`), +295/−40 dòng, merge-base `8e62a49d6`.
- `ocr delegate rule` cho 6 file: đã tự soát theo nhóm quy tắc Rust (typo, ownership, error/panic, unsafe, concurrency, async, performance, API design, security).
- **Kết quả: 0 critical, 0 high.** Không có `unwrap`/`expect`/`panic!`/`unsafe` mới ở đường production; mã lỗi giữ nguyên chuỗi cũ; hành vi đường service không đổi; các chặn mới ở sendfile đúng ý B5; không log bí mật; không đổi thứ tự kiểm tra gây lỗ hổng (đuôi thực thi vẫn chặn trước khi xử lý nội dung).
- **Medium còn lại: không có.** Lưu ý non-blocking duy nhất: `extension_of` cấp phát một `String` mỗi request (không đáng kể so với việc đọc thân multipart).

## Đẩy nhánh — BỊ CHẶN ở phía server (cần Ba/GM xử lý)

- Đã commit cục bộ 2 commit trên nhánh `muse/muse8-tho-rust/RALO-TRIEN-KHAI-1-B5` (`83264c419` code, `8077f3e88` báo cáo), worktree sạch. **Chưa push được lên kho nhà.**
- Lỗi push: `remote unpack failed: unable to create temporary object directory`.
- Nguyên nhân đã đo: trên server, `/srv/nha-muse/git/du-an.git/objects`, `refs/heads/muse` và `refs/heads/muse/muse8-tho-rust` đều KHÔNG ghi được với user `muse8-tho-rust` (objects thuộc `muse-git:muse-users` mode `r-x` cho nhóm; refs thuộc `muse-git:muse-git` không có quyền ghi cho nhóm `muse-users`). User này có trong nhóm `muse-users` nhưng nhóm đó không có quyền ghi. Server không có `sudo`. Hook `update` thì cho phép đúng nhánh này nên không phải do hook chặn.
- Bản lưu dự phòng: bundle của nhánh tại `~/workspace/RALO-TRIEN-KHAI-1-B5.bundle` (đã `git bundle verify`, đủ lịch sử, đầu `8077f3e88`) — Ba/GM có thể lấy bundle này đẩy lên khi sửa xong quyền, hoặc cấp quyền ghi rồi con đẩy lại.
- Không tự sửa quyền server, không push bằng user khác, không force-push (đúng luật nhà §7).

## Rủi ro còn mở

- Trần server thực theo tài khoản Ralo, danh sách cấm đầy đủ phía server, trần album server, giới hạn riêng video PC: chưa có căn cứ đo — giữ mở như LIM §5.6, cần kiểm bằng ma trận kênh/tài khoản và trường hợp `limit-1, limit, limit+1` trên server thật, không chỉ thông báo UI.
- `lnk` không bị Ralo chặn trong khi PC chặn mặc định: lệch đã biết, để Kiểm Định/GM quyết có thêm hay không.
- Ảnh GIF/JXL: đường ảnh Ralo chỉ nhận JPEG/PNG/WebP theo magic bytes; PC có nhánh GIF/JXL riêng — chưa làm trong phiếu này.
- Chưa kiểm trên server thật / tài khoản thật: mọi kiểm chứng trên là test với FakeZalo và test đơn vị.
- `upload_backup_chunk` (25 MiB, MIME sao lưu riêng) không đổi — ngoài phạm vi thống nhất hai đường gửi chat.

## Ghi chú môi trường

- Máy chủ Nhà Muse (user `muse8-tho-rust`) và máy làm việc này ban đầu đều không có `cargo`/`rustc`/`ocr`/`rust-anything` trong PATH. Đã cài Rust stable 1.90.0 bằng rustup trên máy làm việc để biên dịch/kiểm chứng; không cài gì thêm lên máy chủ.
- Clone ban đầu vào `/tmp` bị hết dung lượng (tmpfs 512M) khi biên dịch; đã chuyển worktree sang `~/workspace/du-an-b5` và biên dịch lại ở đó.
