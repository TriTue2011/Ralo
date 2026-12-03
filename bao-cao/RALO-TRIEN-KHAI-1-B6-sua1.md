# RALO-TRIEN-KHAI-1-B6-sua1 — Sửa 2 medium của B6 sau REVIEW PASS

**Kết quả: xong.** Sửa cả 2 medium (M1: ghi tệp lịch sử đồng bộ trong đường async; M2: `FeedCache::clear` panic khi khóa poison), kiểm chứng đạt: `cargo test rest::feed` 6/6 (5 cũ + 1 test mới), `cargo test storage::tests` 4/4 (3 cũ + 1 test mới), `node --test tests/zalo_tuong_nha_test.cjs` 6/6, `cargo check --all-targets` đạt.

Nhánh làm việc: `muse/muse8-tho-rust/RALO-TRIEN-KHAI-1-B6-sua1`, từ `c7f59d293` (đầu nhánh B6). Phiếu gốc: `muse/muse8-tho-rust/RALO-TRIEN-KHAI-1-B6`.

## Ba quyết định trước dòng code đầu tiên

1. **Khuôn mẫu**: xử lý poison theo mẫu có sẵn trong cây — `.lock().unwrap_or_else(|e| e.into_inner())` ở `src/calls/video.rs:218`, `src/calls/source.rs:196`; ghi bất đồng bộ theo `tokio::fs` đã dùng ở `src/rest/receive.rs:524` (tiền lệ `spawn_blocking` cho việc đồng bộ trong đường async ở `src/rest/send.rs:53`).
2. **Hợp đồng giao diện**:
   - `FeedHistory::record` thành `async`, vẫn trả `Vec<ProfileChange>` như cũ; ghi bền bằng `write_private_atomic_async` (tệp tạm độc quyền 0600 cùng thư mục, ghi + sync + đổi tên nguyên tử — cùng tính chất với bản đồng bộ). Lỗi ghi vẫn bỏ qua như trước (lịch sử là best-effort, không làm hỏng phản hồi `/api/feed`).
   - `FeedCache::clear` giữ nguyên chữ ký đồng bộ (3 chỗ gọi ở `src/rest/zalo_login.rs:242,413,490` đều là đường đồng bộ); khóa poison thì lấy lại dữ liệu cũ qua `into_inner()` rồi xóa cache — lần tải sau tải lại, không panic.
   - Ngoài phạm vi: không đổi route, JSON trả về, retention 90 ngày / 500 sự kiện, tên tệp `feed_history.json`.
3. **Điểm đấu nối**: `record` chỉ gọi từ `fetch_feed` (async) — đổi thành `.await` (`src/rest/feed.rs:788`); test đồng bộ duy nhất `profile_history_records_only_real_changes_and_persists` đổi sang `#[tokio::test]` + `.await`. `clear` không đổi chữ ký nên 3 chỗ gọi không đụng.

## Lớp lỗi (luật nhà §4)

- **M1 — I/O đồng bộ chặn executor trong đường async.** `FeedHistory::record` gọi `write_private_atomic` (std::fs) trong `fetch_feed` (async). Cùng lớp, đo bằng grep trong đường async của feed: chỉ có đúng chỗ ghi này (`FeedHistory::new` vẫn đọc đồng bộ nhưng nằm ở constructor `AccountRuntime`, không phải đường async, nên giữ nguyên). Sửa theo nguyên tắc: thêm `write_private_atomic_async` dùng `tokio::fs` và `record` thành async.
- **M2 — `unwrap()` trên `Mutex` có thể poison.** Grep `src/rest/feed.rs` thấy cùng lớp ở 6 chỗ: `clear` (dòng 64), `changes` (136), `record` (143), `fresh_cached` (413), `stale_cached` (427), `get_feed` (903). Sửa theo nguyên tắc: cả 6 chỗ dùng `.lock().unwrap_or_else(|e| e.into_inner())` — hành vi khi poison là dùng tiếp dữ liệu cũ thay vì panic cả request.

## Đã làm gì (căn cứ tệp:dòng)

- `src/storage.rs:45-72` — thêm `write_private_atomic_async(path, bytes)`: tên tệp tạm `.zrs-<token>.tmp` bằng `auth::random_token()` như bản đồng bộ, `create_new(true)`, mode 0600, `write_all` + `sync_all` + `rename` bằng `tokio::fs`, lỗi thì dọn tệp tạm.
- `src/rest/feed.rs:133-141` — `save_locked` (đồng bộ) thành `save_bytes_async` (bất đồng bộ, nhận bytes đã tuần tự hoá).
- `src/rest/feed.rs:148-232` — `record` thành `async`; phần giữ khóa tách thành khối riêng, chỉ mang `Vec<u8>` đã tuần tự hoá (Send) ra ngoài rồi mới `.await` ghi. Chi tiết này bắt buộc: `std::sync::MutexGuard` là `!Send`, giữ nó qua `.await` làm future của `record` thành `!Send` và `get_feed` mất trait `Handler` của axum (đã gặp lỗi biên dịch `E0277` ở lần thử đầu với `drop(data)` rồi sửa bằng khối scope; compiler xác nhận qua assert `Send` tạm thời, đã gỡ sau khi sửa xong).
- `src/rest/feed.rs:64,141,153,431,442,921` — 6 chỗ `.lock().unwrap()` thành `.lock().unwrap_or_else(|e| e.into_inner())`.
- `src/rest/feed.rs:788` — `history.record(&profiles, now_ms).await`.
- Test mới `src/rest/feed.rs` — `feed_cache_clear_recovers_from_poisoned_lock`: làm poison khóa bằng `catch_unwind` + panic khi đang giữ khóa, rồi `clear()` không được panic và cache vẫn dùng được (`fresh_cached`/`stale_cached` trả `None`, `clear` lần 2 vẫn chạy). Test này đỏ trên mã cũ theo đúng ngữ nghĩa std (khóa poison + `unwrap()` = panic) — suy ra từ ngữ nghĩa thư viện chuẩn, không chạy riêng trên mã cũ.
- Test mới `src/storage.rs` — `async_atomic_write_keeps_permissions_and_failed_replace`: ghi mới mode 0600, ghi đè, thay thế thư mục bị chặn thì giữ nguyên nội dung cũ, thư mục cha thiếu thì lỗi.

## Lệnh kiểm chứng + kết quả thật

Phiên bản công cụ: cargo 1.90.0, rustc 1.90.0, node v24.22.1, ocr 1.14.5. Lưu ý: `cargo` nằm ở `~/.cargo/bin`, không có trong PATH mặc định; `git fetch/push` tới kho nhà cần `GIT_SSH_COMMAND='ssh -F /home/hatch/.ssh/config -o BatchMode=yes'` (ssh mặc định không đọc config đó nên rớt kết nối qua proxy).

Baseline trước sửa (đầu nhánh `c7f59d293`):

- `cargo test rest::feed` — 5 passed, 0 failed.
- `node --test tests/zalo_tuong_nha_test.cjs` — pass 6, fail 0.

Sau sửa:

- `cargo check --all-targets` — đạt (chỉ warning có sẵn trong cây, không thêm warning mới).
- `cargo test --lib rest::feed` — **6 passed, 0 failed** (5 cũ + `feed_cache_clear_recovers_from_poisoned_lock` mới).
- `cargo test --lib storage::tests` — **4 passed, 0 failed** (3 cũ + `async_atomic_write_keeps_permissions_and_failed_replace` mới).
- `node --test tests/zalo_tuong_nha_test.cjs` — **pass 6, fail 0**.
- `cargo test --lib` toàn bộ với bộ lọc `feed` còn lọt 2 test UDP (`calls::udp::tests::large_200kb_keyframe_is_paced_over_time_and_tracks_keyframes_and_rtcp_feedback`, `calls::udp::tests::twcc_feedback_is_emitted_for_authenticated_audio_extensions`) — **đã kiểm bằng `git stash` trên mã gốc: 2 test này cũng hỏng trên mã gốc (0 passed, 2 failed)**, không liên quan tới sửa này, không đụng tới.

## Tự soát OCR (ủy quyền, `ocr delegate preview` / `ocr delegate rule`)

- Số tệp soát/tổng: 2/2 (`src/rest/feed.rs`, `src/storage.rs`); tổng thay đổi +178/−90 theo `ocr delegate preview` (bao gồm cả test).
- Lỗi critical/high đã sửa: 0 phát sinh thêm. Đã đối chiếu từng nhóm luật: không giữ khóa đồng bộ qua `.await` (khối scope trong `record`; guard cache trong `get_feed` chỉ giữ quanh phép gán đồng bộ); không dùng API đồng bộ trong đường async (ghi lịch sử đã chuyển sang `tokio::fs`); không thêm `unwrap()`/`expect()` ở đường chạy thật (chỗ `unwrap()` còn lại duy nhất trong `feed.rs` nằm trong test poison, cố ý); lỗi ghi lịch sử bỏ qua có chủ ý như hành vi cũ; ghi nguyên tử nên hủy giữa chừng không làm rách tệp (tệp tạm sót được dọn theo `STALE_TMP` có sẵn).
- Medium còn lại: không.

## Rủi ro còn mở

- Lỗi ghi `feed_history.json` vẫn bỏ qua lặng (giữ hành vi cũ của B6): nếu đĩa đầy, lịch sử biến động mất mà không báo — chấp nhận được vì feed vẫn trả dữ liệu tươi từ API.
- `FeedHistory::new` vẫn đọc tệp đồng bộ lúc khởi tạo `AccountRuntime` — không nằm trong đường async từng request, không đổi theo phiếu này.
- 2 test UDP hỏng sẵn trên mã gốc (xem trên) — ngoài phạm vi phiếu.
