# RALO-TRIEN-KHAI-1-B6 — Tường thay đổi hồ sơ (dịch vụ mới)

- Phiếu: `RALO-TRIEN-KHAI-1-B6` — «Tường thay đổi hồ sơ (Codex B6) - dịch vụ mới»
- Ngày: 2026-12-01
- Người làm: muse8-tho-rust (Thợ Rust 2)
- Người soát: muse6-kiem-dinh (chưa có REVIEW PASS)
- Nhánh làm việc: `muse/muse8-tho-rust/RALO-TRIEN-KHAI-1-B6`, nhánh cơ sở `nguon/ralo-ralo-tich-hop-b145`, đầu `8e62a49d6`
- Nguồn: `codex-muse/muse-gui-ban-day-du-bo-sung.md` (tham-khao `304658cdd`), căn cứ I:51,56,67-68; `du-an/TUONG-NHA-DUONG-DI.md:20-31` (bản `df50c41db`)

## 0. Kết quả

Đã triển khai xong dịch vụ «Thay đổi hồ sơ»: tái dùng `get_user_info`/`get_my_profile`/`get_avatar_list` đã có, ghi biến động hồ sơ từ snapshot local bền theo từng tài khoản rồi trình bày timeline, UI gọi đúng tên «Thay đổi hồ sơ». Kiểm chứng: Rust `rest::feed` 5/5 test đạt, UI `node --test` 6/6 đạt, `cargo check` không còn warning nào từ mã mới. Chưa kiểm sống với tài khoản Zalo thật; chưa có REVIEW PASS của Kiểm Định nên phiếu CHƯA xong.

## 1. Ba quyết định trước dòng code đầu tiên

1. **Khuôn mẫu**: commit `df50c41db` («Ralo: Tường nhà — dòng thời gian bạn bè đổi ảnh đại diện/bìa/trạng thái + kho ảnh đại diện», 27/11) làm mẫu cho fetch/proxy/cache/UI — nhưng commit đó không nằm trên nhánh cơ sở (`git merge-base` rỗng, nhánh cơ sở là snapshot «chụp cây»), nên port thủ công từng phần sang đầu `8e62a49d6` rồi đối chiếu bằng test, thay vì cherry-pick. Mẫu lưu bền theo tài khoản: `AccountHealth::open(dir)`/`SessionStore` trong cùng thư mục tài khoản, ghi bằng `storage::write_private_atomic` (`src/storage.rs:32`).
2. **Hợp đồng giao diện**:
   - `GET /api/feed` trả `{ok, items[], my_avatars[], changes[], profiles_count, history_retention_days: 90, history_max_events: 500, cached, stale, ...}`; item kind mới `profile_change` có `feed_id` dạng `change_<uid>_<kind>_<at_ms>`, `status_badge` là «Đổi ảnh đại diện» / «Đổi ảnh bìa» / «Đổi trạng thái» / «Đổi tên hiển thị», `content`/`media_list` theo kind.
   - `GET /api/feed/image?url=...` proxy ảnh qua `file_inbox`, chỉ chấp nhận `image/*`, chặn SVG, giới hạn 15 MiB.
   - Lỗi: 401 `chua_dang_nhap_app`/`chua_dang_nhap`, 400 `thieu_url`, 502 `khong_tai_duoc_nhat_ky` (trả cache cũ nếu có).
   - Ngoài phạm vi: đọc/đăng bài Nhật ký thật (chỉ có trên socket mobile, phiên PC không có API — theo I:67-68), like/comment, chiều «Không xem nhật ký người này» (PC không có API, chỉ có chiều chặn người khác xem nhật ký của mình qua `block_view_feed`).
3. **Điểm đấu nối**: `src/rest.rs` (`mod feed` + 2 route sau `/api/file/*`), `src/rest/account_registry.rs::context` (scoped `/api/feed`, `/api/feed/image`), `src/rest/zalo_login.rs::AccountRuntime` (thêm `feed_cache` + `feed_history` theo thư mục tài khoản), `static/zalo/{index.html, app.css, app.js}` (tab `feed`). Không thêm action svc mới: `get_user_info`/`get_my_profile`/`get_avatar_list`/`block_view_feed` đã có trong `src/rest/svc_catalog.json` (B1 §3.1 đếm đúng 325 action, 0 lệch).

## 2. Đã làm gì (kèm căn cứ)

### 2.1. Backend Rust — `src/rest/feed.rs` (mới, 1499 dòng)

Port từ `df50c41db:src/rest/feed.rs` (1186 dòng) và thêm lịch sử bền — phần phiếu yêu cầu mà bản 27/11 chưa có («chưa có lịch sử biến động bền vững», I:56):

- `fetch_feed` (`src/rest/feed.rs`, hàm `fetch_feed`): gọi `get_my_profile` (`GET /api/social/profile/me-v2`), `get_avatar_list` (`GET /api/social/avatar-list`), `get_user_info` (`POST /api/social/friend/getprofiles/v2`, tối đa 120 bạn, lô 40) qua `Receive.chat.request`; ảnh CDN đổi `.jxl` thành `.jpg` rồi đi qua proxy `/api/feed/image?url=...`; cache 5 phút trong `FeedCache` (khóa single-flight).
- `FeedHistory` (`src/rest/feed.rs`, struct `FeedHistory`): snapshot + biến động lưu ở `<thư mục tài khoản>/feed_history.json`, ghi bằng `write_private_atomic`. Quy tắc ghi — chỉ tạo sự kiện khi giá trị cũ và mới đều khác rỗng và khác nhau (4 field: avatar, cover, status, display_name); lần thấy đầu tiên chỉ lưu snapshot, không tạo sự kiện; field vắng (rỗng) không xoá snapshot cũ và không tạo bài giả; `at_ms` lấy `lastActionTime` khi hợp lệ, không thì lấy giờ tải. Retention: giữ tối đa 500 sự kiện, sự kiện quá 90 ngày và snapshot không thấy lại sau 180 ngày thì dọn khi ghi.
- `get_feed`/`image` (`src/rest/feed.rs`): `GET /api/feed` (kèm `?force=1` để tải lại) và `GET /api/feed/image`. `image` chặn URL ngoài Zalo (`FileInboxError::Blocked` → 403), chặn SVG/không phải ảnh (415), ảnh quá lớn (413). Đã sửa một lệch so với bản 27/11: thêm nhánh `FileInboxError::Timeout` vào nhóm 502 (enum ở cây này có thêm biến thể `Timeout`, `src/zalo/file_inbox.rs`).
- Lịch sử được đưa vào timeline: mỗi sự kiện thành một item kind `profile_change` (badge đúng kind, media là ảnh mới đối với avatar/cover, content là trạng thái/tên mới), sắp xếp cùng các item hiện trạng theo `timestamp_ms` giảm dần. Payload trả thêm mảng `changes` để UI/kiểm chứng đối chiếu.

### 2.2. Đấu nối — 3 tệp, 13 dòng thêm

- `src/rest.rs:31`: `mod feed;`; `src/rest.rs:165-166`: route `/api/feed` và `/api/feed/image` ngay sau các route `/api/file/*`.
- `src/rest/account_registry.rs:60-61`: thêm `/api/feed`, `/api/feed/image` vào danh sách scoped để `?account=` chọn đúng tài khoản (tài khoản tách biệt).
- `src/rest/zalo_login.rs:67-68,154-155`: `AccountRuntime` thêm `feed_cache` và `feed_history` (khởi tạo với thư mục tài khoản trong `load`); `zalo_login.rs:242,408,490`: xoá `feed_cache` khi phiên kết thúc/đăng nhập/đăng xuất. Lịch sử (`feed_history`) KHÔNG xoá khi đăng xuất — đó là dữ liệu bền của tài khoản; tài khoản khác dùng thư mục khác nên không lẫn.

### 2.3. UI — tên đúng «Thay đổi hồ sơ»

Theo phiếu («UI gọi đúng tên thay đổi hồ sơ»), toàn bộ chuỗi hiển thị dùng «Thay đổi hồ sơ» thay vì «Tường nhà» như bản 27/11; định danh kỹ thuật giữ nguyên (`feed`, `/api/feed`, `pane-feed`) để không phá hợp đồng test:

- `static/zalo/index.html`: nút rail `data-tab="feed"` nhãn «Thay đổi hồ sơ», pane `#pane-feed` tiêu đề «Thay đổi hồ sơ» + nút `#btn-feed-refresh`.
- `static/zalo/app.css`: luật 2 cột + ẩn `.listcol` cho `data-tab="feed"` (kể cả breakpoint phone) và toàn bộ style `.feed-*` (cuối tệp).
- `static/zalo/app.js` (+230 dòng): `ICONS.feed`/`feed_fill`; state `S.feed/feedErr/feedLoading/feedFilter/feedBlocked`; `WIDE` thêm `feed`; `setTab("feed")` gọi `renderFeed()`; khối `feedImgUrl`/`feedAvatar`/`loadFeed`/`toggleFeedBlock`/`renderFeed` (chèn trước `renderWatch`); reset feed khi đổi tài khoản trong `boot()`; listener `#btn-feed-refresh`; đưa `renderFeed, loadFeed, feedImgUrl, toggleFeedBlock` vào `__ZALO_TEST_HOOK__`. Mọi `<img>` đều qua `feedImgUrl` (chỉ chấp nhận `https?://` → proxy hoặc `/api/feed/image?...` có sẵn; `javascript:`/`data:`/`//` trả rỗng); nút «Ẩn nhật ký của tôi với người này» gọi `POST /api/svc/block_view_feed` với `{user_id, is_block_feed}`; thẻ của chính mình không có nút thao tác; không có nút «Không xem nhật ký người này» (API không tồn tại).

### 2.4. Kiểm thử — `tests/zalo_tuong_nha_test.cjs` (mới, 654 dòng) + test Rust mới

- Port từ `df50c41db:tests/zalo_tuong_nha_test.cjs` (629 dòng), đổi chuỗi «Tường nhà» thành «Thay đổi hồ sơ» ở 6 chỗ, giữ nguyên các ca: HTML/CSS rail+pane, render JS trong VM, chip lọc + làm mới, chặn xem nhật ký, XSS + kiểm tra đột biến bỏ proxy, hợp đồng JSON Rust.
- Thêm vào ca hợp đồng Rust một item `profile_change` («Đổi ảnh đại diện», `change_435550501_avatar_1762958439000`) và cập nhật kỳ vọng: feed-sub «2 cập nhật · 1 ảnh đại diện · đệm», 5 thẻ `<img>`.
- Test Rust mới `profile_history_records_only_real_changes_and_persists` (`src/rest/feed.rs`, cuối module test): lần thấy đầu không tạo sự kiện; không đổi không tạo sự kiện; mất field không tạo sự kiện và không xoá snapshot; đổi avatar+trạng thái tạo đúng 2 sự kiện với cũ/mới đúng; mở lại cùng thư mục vẫn đủ 3 sự kiện; sự kiện quá 90 ngày bị dọn.

## 3. Lệnh kiểm chứng + kết quả thật

Chạy trên máy kiểm chứng (Rust 1.90.0, Node v24.22.1; máy chủ Nhà Muse không có cargo/docker/node và không có mạng ra ngoài nên không build tại chỗ — xem §5):

| Lệnh | Kết quả |
|---|---|
| `node --test tests/zalo_tuong_nha_test.cjs` | **6/6 đạt** (6 test, 0 hỏng). Lần chạy đầu 5/6 do kỳ vọng sai số `<img>` (4 thay vì 5 — quên 1 thumb kho ảnh); đã sửa kỳ vọng thành 5 rồi chạy lại 6/6. |
| `cargo test --offline --lib rest::feed` | **5/5 đạt** (4 test port từ 27/11 + 1 test lịch sử mới), 32,19 s. |
| `cargo test --offline feed` (lượt đầu, trước khi sửa assert header) | 7 đạt / 3 hỏng: 1 do test cũ so toàn bộ `HeaderMap` trong khi `send()` ở cây này trả header thật (axum gắn `content-type`) — đã sửa test chỉ so mã + thân; 2 test `calls::udp` hỏng do hết giờ fake relay (xem §5, không liên quan mã này). |
| `cargo check --offline` (sau khi sửa visibility) | `Finished dev profile`, **9 warning, 0 warning từ mã mới** — 9 warning đều ở tệp có sẵn (`video.rs`, `receive.rs`, `zalo_login.rs` field `dir` không đọc, `tls_serve.rs`, `phone_sync.rs`, `ws.rs`). |
| `node --check static/zalo/app.js`, `node --check tests/zalo_tuong_nha_test.cjs` | Đạt (cú pháp JS hợp lệ). |

Chưa chạy: `cargo test` toàn bộ (chỉ chạy phạm vi `rest::feed` + `calls::udp::tests` — xem §5) và kiểm sống với tài khoản Zalo thật (không có tài khoản thử trên máy kiểm chứng).

## 4. Tự soát OCR (chế độ ủy quyền)

- Chỉ dùng `ocr delegate preview` / `ocr delegate rule` (OCR v1.14.5 tại chỗ); không chạy `ocr review`, không cấu hình khoá API. Tệp `tham-khao/open-code-review-delegate-SKILL.md` không có trong cây cơ sở nên làm theo chế độ ủy quyền trong prompt vai.
- `ocr delegate preview`: **8/8 tệp soát được, 2533 dòng thêm, 8 dòng xoá.** Đã đọc toàn bộ diff 8 tệp và đối chiếu với rule Rust + JS lấy từ `ocr delegate rule`.
- Lỗi đã sửa sau soát:
  - `private_interfaces` (Rust, 3 warning từ `cargo check`): `FeedHistory::changes`/`record` để `pub(super)` trong khi kiểu `ProfileChange`/`SocialUserProfile` là private — đã hạ xuống phương thức private (chỉ dùng trong module `feed`), check lại 0 warning từ `feed.rs`.
  - Test `feed_requires_app_login_and_zalo_session` so toàn bộ `HeaderMap` — đã sửa chỉ so mã + thân (xem §3).
- Medium còn lại:
  - `FeedHistory::record` ghi tệp JSON đồng bộ trong đường async `fetch_feed` (ghi nguyên tử, tệp ≤500 sự kiện nên nhỏ; chấp nhận được, ghi nhận để Kiểm Định biết).
  - `FeedCache::clear()` dùng `.lock().unwrap()` theo đúng mẫu có sẵn trong cây (panic chỉ khi mutex đã poison vì panic khác đang giữ khóa).

## 5. Rủi ro còn mở / việc chưa làm

1. **Chưa kiểm sống với tài khoản Zalo thật.** Mọi kiểm chứng trên đều dùng máy giả (`FakeZalo`) và dữ liệu mẫu. Cần Kiểm Định kiểm sống `GET /api/feed` + proxy ảnh trên tài khoản thử trước khi REVIEW PASS. Đặc biệt cần xác nhận `getprofiles/v2` trả `changed_profiles` đúng hình dạng đã parse (bản 27/11 đã đo trên PC 26.11.10, chưa đo lại trên 26.11.12).
2. **Test `calls::udp` hỏng trên máy kiểm chứng do môi trường, không do mã này.** Đã đo: gửi UDP loopback trên máy kiểm chứng bị chặn (`PermissionError: [Errno 1] Operation not permitted`), nên 34/44 test `calls::udp::tests` hết giờ ở helper `next()` (`src/calls/udp_tests.rs:11`); chạy riêng 1 test vẫn hỏng. Diff của phiếu không chạm `src/calls/` nên không gây ra. Cần chạy lại `cargo test` toàn bộ trên máy chủ/máy dựng có UDP.
3. **Máy chủ Nhà Muse không có toolchain.** Máy chủ không có cargo/rustc/docker/node và không có mạng ra ngoài (DNS lỗi) nên không thể `cargo build`/`cargo test` tại chỗ; mọi build/test ở trên chạy trên máy kiểm chứng từ cùng đầu `8e62a49d6` (Rust 1.90.0, đúng `rust:1.90` trong `Dockerfile`). Khi máy chủ có toolchain, chạy lại `cargo test --offline --lib rest::feed` và `node --test tests/zalo_tuong_nha_test.cjs` trước khi giao Kiểm Định.
4. **Nhánh làm việc trên máy chủ bị đổi giữa chừng.** Lúc bắt đầu, worktree chung `~/du-an` đang ở nhánh B6; trong lúc kiểm chứng, worktree đã bị chuyển sang nhánh `muse/muse8-tho-rust/RALO-TRIEN-KHAI-1-12` (cùng đầu `8e62a49d6`). Đã sao lưu 8 tệp sang `/tmp/b6-deliver/`, khôi phục worktree chung về sạch, rồi commit B6 trong worktree riêng `/tmp/b6-wt` để không động vào nhánh B12. Worktree riêng đã dọn sau khi push (xem §6).
5. **Thời gian biến động lấy từ `lastActionTime`.** `lastActionTime` đổi theo mọi hoạt động, không chỉ đúng field đổi — mốc giờ của sự kiện là xấp xỉ, không phải giờ đổi thật từ máy chủ. Đã ghi rõ trong code và không bịa thêm mốc nào khác.
6. **Chưa đồng bộ `svc_kiem_chung.json`.** Không thêm action svc mới nên ledger 325 mục không đổi; trạng thái kiểm chứng của 4 action tái dùng (`get_user_info`, `get_my_profile`, `get_avatar_list`, `block_view_feed`) giữ nguyên như B1 đã ghi.

## 6. Nộp

- Commit trên nhánh `muse/muse8-tho-rust/RALO-TRIEN-KHAI-1-B6` (đẩy bằng `--receive-pack` theo luật nhà, không đẩy `main`); commit thực hiện trong worktree riêng `/tmp/b6-wt` để không động vào worktree chung đang ở nhánh B12 (dọn worktree riêng sau khi push).
- Tệp đổi: `src/rest/feed.rs` (mới), `src/rest.rs`, `src/rest/account_registry.rs`, `src/rest/zalo_login.rs`, `static/zalo/index.html`, `static/zalo/app.css`, `static/zalo/app.js`, `tests/zalo_tuong_nha_test.cjs` (mới), `bao-cao/RALO-TRIEN-KHAI-1-B6.md` (mới, chính tệp này).
- Đề nghị Kiểm Định (`muse6-kiem-dinh`) soát theo §5 mục 1 và cho REVIEW PASS/FAIL.
