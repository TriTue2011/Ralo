# B7 — Tìm lịch sử local và trạng thái đồng bộ (tách P2-7)

- Phiếu: `RALO-TRIEN-KHAI-1-B7` (nguồn: Codex B7, `codex-muse/muse-gui-ban-day-du-bo-sung.md`)
- Nhánh: `muse/muse1-gm/RALO-TRIEN-KHAI-1-B7`, nền `nguon/ralo-ralo-tich-hop-b145` @ `8e62a49d6`
- Người làm: subagent GM làm thay smarthomebenbap (theo lệnh ba 01/12 10:14; em đó tạm dừng vì rào kiểm tra rủi ro trên máy nó)
- Người soát: muse6-kiem-dinh (benbap115)
- Ngày làm: 01/12/2026

## 1. Tóm tắt

Tìm kiếm trong lịch sử tin nhắn **đã lưu trên máy này** (SQLite `Store`), kèm trạng thái
đồng bộ, phân trang và cô lập theo tài khoản. Kết quả local **không** được gọi là toàn
bộ lịch sử trên server/điện thoại: mọi chỗ hiển thị đều ghi rõ phạm vi `local`.

- `Store::search_history`: khớp không phân biệt hoa-thường và không dấu (NFD + bỏ dấu
  tổ hợp, `đ`→`d`, chữ thường, gom khoảng trắng thừa — cùng quy tắc với `plain()` ở webui),
  lọc theo loại hội thoại / hội thoại cụ thể, mới nhất trước, phân trang.
- `GET /api/history/search`: trả `scope: "local"`, `total`/`returned`/`scanned`/
  `has_more`/`next_offset`, `account_uid`, `notice` ghi rõ phạm vi và một bản sao rút
  gọn trạng thái đồng bộ (`sync`).
- UI: ô tìm trong màn hình Lịch sử đồng bộ (`setHistory`), có ghi chú phạm vi, bấm kết
  quả thì mở đúng hội thoại; đang gõ trong ô tìm thì lượt làm mới 3 giây bỏ qua để khỏi
  mất con trỏ.
- Thêm phụ thuộc `unicode-normalization = 0.1.24` (chỉ dùng cho việc gấp chuỗi tìm kiếm).

## 2. Thay đổi

| Tệp | Thay đổi |
| --- | --- |
| `src/store.rs` | `fold_search_text()` + `Store::search_history()` + 1 test |
| `src/rest/receive.rs` | Handler `search_history()` (92 dòng) |
| `src/rest/receive_tests.rs` | 1 test handler (76 dòng) |
| `src/rest.rs` | Đăng ký route `GET /api/history/search` + thêm vào danh sách route kiểm 401 |
| `src/rest/account_registry.rs` | Đưa `/api/history/search` vào danh sách `scoped` để `?account=` chọn đúng runtime |
| `static/zalo/app.js` | Panel tìm trong `setHistory`: `historySearchScopeNote`, `historySearchRowText`, `historySearchThreadLabel`, giữ con trỏ khi gõ |
| `tests/contract/kiem_hop_dong.py` | Thêm `("GET", "/api/history/search?q=test")` vào `RECEIVE_ROUTES` |
| `tests/ralo_history_search.test.cjs` | Mới: 4 test Node |
| `Cargo.toml`, `Cargo.lock` | Thêm `unicode-normalization 0.1.24` |

Hai lỗi thật tìm ra lúc chạy test và đã sửa:

1. `fold_search_text("  ")` trả `"  "` thay vì `""` vì chưa gom khoảng trắng — đã
   thêm `split_whitespace().join(" ")` (gấp cả hai phía: từ khoá và nội dung tin).
2. Handler lúc đầu bỏ qua `?account=` vì `/api/history/search` chưa nằm trong danh
   sách `scoped` của `account_registry::context()` nên luôn dùng store của tài khoản
   mặc định — đã thêm đường dẫn vào danh sách, `?account=two` giờ trả đúng tin của
   tài khoản hai và `account_uid: "two"` (test handler kiểm).

## 3. Endpoint `GET /api/history/search`

Tham số:

| Tham số | Nghĩa |
| --- | --- |
| `q` (bắt buộc) | Từ khoá, tối đa 200 ký tự; rỗng hoặc chỉ khoảng trắng → `q_khong_duoc_trong` |
| `type` | `user` \| `group`; sai → `type phai la user\|group` |
| `thread_id` | Chỉ tìm trong một hội thoại; không ghi `type` thì mặc định `user` |
| `count` | 1–50, mặc định 20; sai → `count phai la so nguyen tu 1 den 50` |
| `offset` | Số nguyên ≤ 1.000.000; sai → `offset_khong_hop_le` |
| `account` | Uid tài khoản; không có → tài khoản mặc định; sai → 404 `khong_ro_tai_khoan` |

Trả về (JSON): `ok`, `source: "db"`, `scope: "local"`, `account_uid`, `query`,
`thread_type`, `thread_id`, `returned`, `total`, `scanned`, `has_more`,
`next_offset` (null khi hết trang), `messages` (đã `heal`, đã enrich tên người
gửi/placeholder như lịch sử thường), `sync` (`stage`, `detail`, `progress`,
`synced_threads`, `added_messages`, `updated_at`, `busy`), `notice`.

Chưa đăng nhập → 401. Chỉ đọc kho local, không gọi server Zalo, không ghi gì.

Quy tắc đếm: tin đã thu hồi và tin `system` bị loại **trước** khi đếm `total`, nên
`total` khớp đúng số tin trả được (không lệch trang cuối). `scanned` là số dòng
không phải `system` trong phạm vi đã quét.

## 4. Phạm vi local — không gọi là toàn bộ server

- `scope` luôn là `"local"`; `notice` ghi: "Chỉ tìm trong lịch sử đã lưu trên máy
  này — đã quét N tin, tìm thấy M kết quả. Đây KHÔNG phải toàn bộ lịch sử trên
  server/điện thoại; tin chưa đồng bộ hoặc đã bị xóa theo hạn lưu sẽ không xuất
  hiện."
- UI ghi cùng một câu ngay trên panel tìm và trong dòng trạng thái kết quả.
- `sync` kèm theo cho thấy đồng bộ đang ở giai đoạn nào, để người dùng tự biết
  lịch sử có thể chưa đầy đủ.
- Cô lập tài khoản: mỗi tài khoản chỉ tìm trong kho SQLite của chính nó
  (`Store` mở theo uid); test kiểm `account=two` chỉ thấy 1 tin của tài khoản hai.
- Tìm toàn cục trên server không làm trong phiếu này (nghiên cứu riêng, theo phiếu).

## 5. Test đã chạy (máy làm: Rust 1.90.0, Node v24.22.1)

| Test | Kết quả |
| --- | --- |
| `store::tests::search_history_matches_text_case_and_diacritics_with_scope_and_pagination` | PASS (0,37 giây) — gấp `"Hà Nội ĐÃ Xong"` → `"ha noi da xong"`, `"  "` → `""`; khớp không dấu, lọc user/group/thread, phân trang 2/2 → 2/1, rỗng, `count=0` |
| `rest::receive_tests::history_search_returns_local_matches_with_scope_and_pagination` | PASS (6–24 giây, dao động theo máy) — 401 khi chưa đăng nhập; lỗi `q`/`type`/`count`; tìm `"ha noi"` ra 3 tin, mới nhất trước; `scope: "local"`, `notice` chứa "KHÔNG phải toàn bộ"; `sync.stage: "idle"`; `thread_id=peer-a` ra 1 tin; phân trang `count=2`: trang 1 (2 tin, `has_more: true`, `next_offset: 2`), trang 2 (1 tin, `has_more: false`); `account=two` ra đúng 1 tin `n1`, `account_uid: "two"` |
| `node --test tests/ralo_history_search.test.cjs` | PASS 4/4 — ghi chú phạm vi, dòng kết quả, app.js gọi endpoint/không `innerHTML`/giữ con trỏ/mở đúng hội thoại, Rust đăng ký endpoint + trả scope local |
| `node --check static/zalo/app.js` | OK |
| `cargo test --lib` (toàn bộ) | **619 passed / 53 failed**, 1342,90 giây; cả 2 test B7 đều `ok` trong bộ này (xem §6) |
| `cargo clippy --lib` | 2 lỗi `deny` ở `src/rest/svc_native.rs:254,257` (so sánh `>= u32::MAX`) — **có sẵn trên nền, tệp này B7 không đụng**; code B7 không sinh thêm lỗi/warning mới nào |

## 6. Đối chiếu 53 test đỏ — không phải do B7

53 test đỏ đều nằm trong các mô-đun B7 **không đụng tới**: `calls::udp::tests` (34),
`zalo::phone_sync::tests` (5), `calls::service::signaling_tests` (5),
`rest::call_tests` (4), `rest::p0_b1_tests` (2), `rest::account_qr_tests` (1),
`receive::tests` (1), `calls::source::tests` (1). Đây là nhóm test UDP/media/DNS/
đồng bộ điện thoại — đúng nhóm đã biết là đỏ trong sandbox (báo cáo -1: riêng
`calls::` đã 42 đỏ vì sandbox chặn UDP/DNS).

Kiểm đối chứng trên nền sạch `8e62a49d6` (stash code B7, build lại, chạy đúng các
mô-đun đỏ):

- Cùng đỏ y hệt trên nền: signaling 5, dns 1, account_qr 1, call_tests 4,
  p0_b1 2, phone_sync 5, UDP 20 (khi chạy theo mô-đun).
- 14 test UDP còn lại (đỏ trong bộ đầy đủ của B7) cũng đỏ khi chạy **lẻ từng test
  trên binary nền sạch** — lỗi đều là `fake relay timeout: Resource temporarily
  unavailable (os error 11)`, tức gói UDP giả không tới kịp trong 500 ms trên máy
  ảo này; không liên quan code B7 (B7 không đụng `calls/*`).
- `receive::tests::sync_retry_loop...` đỏ 1 lần trong bộ đầy đủ nhưng PASS khi chạy
  lẻ cả trên nền sạch (2,79 giây) lẫn trên code B7 (2,86 giây) — đỏ theo tải chạy
  song song, không phải hồi quy.
- Số đỏ dao động giữa các lần chạy (lần chạy đầy đủ trước đó: 621 passed / 51
  failed), càng cho thấy nhóm này không ổn định trên máy ảo này.

## 7. Chưa kiểm được

- `tests/contract/kiem_hop_dong.py` (kiểm hộp đen HTTP): cần server đang chạy +
  tài khoản thử — không chạy được trên máy làm (không có phiên Zalo thật, và quy
  tắc cấm lệnh ghi trên tài khoản thật). Route đã đăng ký và đã có trong
  `RECEIVE_ROUTES`; Kiểm Định chạy contract khi có server.
- UI chỉ kiểm bằng test Node + `node --check`, chưa mở trình duyệt thật để bấm tay.
- Chưa chạy trên máy thật / Ralo `:8095` (không đụng theo quy tắc phiếu).

## 8. Ghi chú cho Kiểm Định

- Chạy lại 2 test Rust B7 + `node --test tests/ralo_history_search.test.cjs` trên
  máy của em; chạy contract `kiem_hop_dong.py` khi có server thử.
- Nên kiểm thêm: từ khoá có nhiều khoảng trắng (`"ha  noi"`), tin đã thu hồi có
  khớp từ khoá (phải bị loại khỏi `total`), và `?account=<uid lạ>` trả 404.
- Không cần chạy lại toàn bộ `cargo test --lib` nếu máy em cũng chặn UDP/DNS —
  53 đỏ ở §6 đã đối chứng là có sẵn trên nền.
