# RALO-TRIEN-KHAI-1-12 — Tra cứu bạn bè theo số điện thoại (P1-13)

- Phiếu: `RALO-TRIEN-KHAI-1-12` (triển khai, API mới nhỏ)
- Ngày: 2026-12-01
- Người làm: muse8-tho-rust
- Người soát: muse6-kiem-dinh
- Nhánh: `muse/muse8-tho-rust/RALO-TRIEN-KHAI-1-12`, nền `nguon/ralo-ralo-tich-hop-b145` (`8e62a49d6`)
- Căn cứ: `bao-cao/RALO-TRIEN-KHAI-1-8.md` (nghiên cứu P1-13, §2.3 việc A)

**Kết quả (một câu): đã xong — thêm action `get_user_by_phone` (GET `/api/friend/profile/get`, cmd 11420), máy chủ trả 429 khi Zalo báo giới hạn 312/313, webui có thẻ tra cứu ở trang Bạn bè; kiểm chứng bằng test thật (cargo + node), chưa kiểm sống trên tài khoản Zalo thật.**

## 0. Ba quyết định trước dòng code đầu tiên

1. **Khuôn mẫu:** `find_user` (`src/rest/svc_catalog.json:73`) — cùng endpoint, cùng tham số, chỉ khác tên action; test oracle bao phủ mọi entry trong catalog nên entry mới được kiểm tự động qua `cases`. Xử lý giới hạn bám `contacts.rs:699` (`RateLimited(60)`) + `receive.rs:152` (429 kèm `retry_after_seconds`). Webui bám thẻ tìm local ở trang Bạn bè (`static/zalo/app.js`, `renderContactsPage`) + khung dịch vụ chung (`renderSvcResult`, `/api/svc/catalog`).
2. **Hợp đồng giao diện:** `POST /api/svc/get_user_by_phone {"phone": "<số>"}` → `200 {"ok":true,"action":"get_user_by_phone","data":{...hồ sơ...}}`; Zalo trả lỗi 312/313 → `429 {"error":"tim_kiem_sdt_bi_gioi_han","retry_after_seconds":60}`; thiếu/sai kiểu `phone` → 400 (kiểm chuẩn của wire); chưa đăng nhập → 401. Ngoài phạm vi: tìm mờ theo tên hiển thị (không có endpoint PC/web), tra nhiều số (đã có `get_multi_users_by_phones`, 11440), tìm theo username (đã có `find_user_by_username`, 10004).
3. **Điểm đấu nối:** catalog JSON + `svc_actions.txt` (cổng dispatch `svc.rs::dispatch` chỉ chấp nhận action có trong đó; catalog UI cũng đọc từ đó) + `svc_kiem_chung.json` + `send::upstream` (điểm dịch lỗi duy nhất) + `static/zalo/app.js` (thẻ tra cứu) + `scripts/kiem_dich_vu.py` (danh sách cho phép kiểm sống). Không chạm: `crypto.rs`, `svc_transport.rs`, `chat.rs`, native dispatch. `find_user` giữ nguyên (không đổi hành vi action cũ).

## 1. Đã làm gì (căn cứ tệp:dòng)

- **Action mới `get_user_by_phone`** (`src/rest/svc_catalog.json`, ngay trước `get_user_info`): `kind:svc`, wire `GET friend /api/friend/profile/get`, params `phone` (`["id","phone"]`), `avatar_size` 240, `language` vi, `imei` (`["imei"]`), nhóm `ho_so`, field `phone` bắt buộc, `danger:false`, 2 `cases` giống hệt `find_user` để test oracle đối chiếu. Không cần handler Rust: `svc_wire.rs::run` chạy generic từ catalog.
- **Đăng ký action** (`src/rest/svc_actions.txt` dòng 1 — nhóm svc, 89→90 từ): thêm `get_user_by_phone` trước `get_user_info`, giữ thứ tự chữ cái. Nhờ đó action vừa gọi được qua `/api/svc/get_user_by_phone`, vừa tự hiện trong khung Dịch vụ webui (nhóm «Bạn bè & danh bạ»).
- **Trạng thái kiểm chứng** (`src/rest/svc_kiem_chung.json`): `"get_user_by_phone": "chua_kiem_chung"` (chưa kiểm sống trên Zalo thật — giống `find_user`).
- **Xử lý giới hạn 312/313** (`src/rest/send.rs`, `upstream`): lỗi `Outer(312|313)` hoặc `Inner(312|313)` từ `crypto::postlogin` → `429 {"error":"tim_kiem_sdt_bi_gioi_han","retry_after_seconds":60}` thay vì 502 chung chung. 60 giây theo quy ước `RateLimited(60)` ở `contacts.rs:699`. Ánh xạ đặt ở `send::upstream` nên mọi đường gọi svc đều hưởng; 312/313 vốn là mã giới hạn tìm theo SĐT nên 429 đúng nghĩa ở mọi chỗ. Không truyền được `expireTs`: `crypto::postlogin` bỏ thân lỗi khi mã khác 0, và hình dạng thật của thân lỗi 312/313 chưa được kiểm (xem §4).
- **Webui tối thiểu** (`static/zalo/app.js`):
  - `phoneLookupProfile(data)` — trích `{uid, name, avatar}` phòng thủ từ đủ hình dạng hồ sơ (`userId|uid|user_id|id`, `displayName|zaloName|username|name`, `avatar|avatarUrl|bgavatar`); trả `null` khi không có uid lẫn tên.
  - `lookupPhoneByNumber(phone)` — cắt khoảng trắng/dấu `. - ()` ở đầu/cuối và giữa số, thiếu số thì không gọi mạng (`thieu_so_dien_thoai`); lỗi 429 trả `{ok:false, error:"tim_kiem_sdt_bi_gioi_han", retryAfter}`.
  - `renderPhoneLookupCard()` + gắn vào `renderContactsPage` chỉ khi `S.cmenu === "friends"` (trang Nhóm không có): ô nhập SĐT + nút «Tra cứu», hiện avatar/tên/UID, nút «Sao chép UID», nút «Nhắn tin» chỉ khi số đã là bạn (mở thread có sẵn qua `openThread`), nút «Xem dữ liệu gốc». Gặp 429: báo «Đã vượt giới hạn tra cứu… Thử lại sau khoảng 1 phút» + nút «Tắt nhắc giới hạn tìm kiếm» gọi `disable_limit_search_phone_reminder` (12131) sau `uiConfirm`, nói rõ chỉ tắt thông báo nhắc, không tắt giới hạn.
  - Ba hàm trên được thêm vào `__ZALO_TEST_HOOK__` để kiểm thử.
- **Kiểm sống (script):** `scripts/kiem_dich_vu.py` thêm `get_user_by_phone` vào `READ_ONLY_ACTIONS` + payload `{"phone": own_phone}` (giống `find_user`).
- **Cập nhật bộ đếm 325→326** (do thêm 1 action, nhóm `chua_kiem_chung` 70→71): `src/rest/info_api.rs` (total, độ dài map kiểm chứng, `chua_kiem_chung`), `src/rest/svc_tests.rs:15`, `tests/test_kiem_dich_vu.py` (2 chỗ), `tests/contract/kiem_svc_catalog.py` (chuỗi kế hoạch), `tests/ralo_dich_vu_tab_test.cjs` (326 tổng, 320 hiện sau khi ẩn 6 lỗi 404, 71 chưa kiểm), `docs/HOP-DONG.md` (svc 89→90 + tên action), `docs/DOI-CHIEU-PYTHON-RUST-TOAN-DIEN.md` (236/326).

## 2. Lệnh kiểm chứng + kết quả thật

- `node --test tests/ralo_tra_cuu_sdt_test.cjs tests/ralo_dich_vu_tab_test.cjs` — **14/14 đạt** (5 test mới: trích hồ sơ, gọi đúng action + 429 + thiếu số không gọi mạng, thẻ tra cứu + hồ sơ + Sao chép UID, nút Nhắn tin chỉ khi đã là bạn + trang Nhóm không có thẻ, 429 + nút tắt nhắc; 9 test tab Dịch vụ cũ vẫn đạt).
- `node --test tests/p0_webui_test.cjs` — **10/10 đạt**.
- `node --check static/zalo/app.js && node --check tests/ralo_tra_cuu_sdt_test.cjs` — cú pháp OK.
- Kiểm chéo bằng Python (không có pytest trên máy làm việc nên chạy trực tiếp): catalog 326 khóa; khóa catalog == từ trong `svc_actions.txt`; khóa kiểm chứng == khóa catalog; `get_user_by_phone` có trong `READ_ONLY_ACTIONS`, không có action cấm nào trong danh sách cho phép.
- `cargo check --release --lib` — **exit 0** (11m58s; 9 warning có sẵn từ trước ở `phone_sync.rs`/`calls/video.rs`, không có warning nào ở tệp đổi trong phiếu).
- `FFMPEG_REQUIRED=1 cargo test --release --lib -- rest::` — **148 đạt, 6 lỗi** (chạy 2 lần, kết quả giống hệt). 6 lỗi đều ở `rest::call_tests` + `rest::p0_b1_tests`, panic `Os { code: 11, WouldBlock }` tại `recv_from` UDP non-blocking chờ gói relay (`call_tests.rs:1405/206/263/670`, `p0_b1_tests.rs:1327/245`) — kể cả chạy đơn lẻ với `--test-threads=1` vẫn lỗi. Các test thuộc phiếu đều đạt (xem dưới).
- `FFMPEG_REQUIRED=1 cargo test --release --lib` (toàn bộ) — **625 đạt, 45 lỗi** (116s). Cả 45 lỗi đều ở `calls::udp` / `calls::service::signaling_tests` / `calls::source` / 6 test `rest::call_tests`+`p0_b1_tests` trên; chẩn đoán trong log: «không gửi được gói UDP ra relay (lỗi mạng/quyền/IPv6)», `Operation not permitted` khi gửi UDP. Máy làm việc này chặn UDP ra ngoài — lỗi môi trường, không do phiếu: `git diff --stat` chứng minh phiếu không chạm tệp nào dưới `src/calls`, `src/rest/call_tests.rs`, `src/rest/p0_b1_tests.rs`, `src/zalo/ws.rs`, `src/zalo/voice.rs`. Kiểm Định cần chạy lại nhóm call/UDP trên máy cho phép UDP để xác nhận chúng đạt ở nền này.
- Các test thuộc phiếu (đều đạt, trích từ log đầy đủ `/tmp/lib12.log`): `rest::info_api::tests::info_is_read_only_and_catalog_matches_dispatch`, `rest::svc_tests::catalog_auth_unknown_deferred_validation_and_wire_methods`, `rest::svc_tests::oracle::every_declared_service_matches_python_on_fake_zalo` (duyệt entry mới + 2 cases), `rest::svc_tests::oracle::svc_boundary_auth_types_and_upstream_error_codes` (gồm 2 ca 312 lớp ngoài + 313 lớp trong → 429), `rest::svc_tests::oracle::zca_raw_confirmation_and_type_validation_do_not_send`, toàn bộ `svc_tests::native_tests` / `transport` / `multistep_tests` / `send_tests`.
- Lưu ý: lần chạy `cargo test` đầu tiên bị gián đoạn do runtime khởi động lại giữa chừng (không có kết quả xác nhận); đã chạy lại đầy đủ từ checkpoint đã biên dịch và lấy kết quả ở trên.

**Test đỏ trước, xanh sau:** test oracle `every_declared_service_matches_python_on_fake_zalo` duyệt mọi entry catalog nên entry mới được kiểm tự động (2 cases, fake Zalo trả đúng `{"fake":"reply","items":[{"id":"fake-result"}]}`); test biên `svc_boundary_auth_types_and_upstream_error_codes` thêm 2 ca 312 (lớp ngoài) + 313 (lớp trong) → 429, nếu bỏ ánh xạ ở `send.rs` thì 2 ca này trả 502 và hỏng (đỏ), có ánh xạ thì đạt (xanh).

## 3. Tự soát OCR (ủy quyền, `ocr delegate`)

- `ocr delegate preview`: 9 tệp soát được / 15 tệp đổi (5 tệp `.md`/`.txt` và 3 tệp test Rust bị loại theo luật mặc định; đã tự đọc lại các tệp đó trong diff).
- `ocr delegate rule` (4 nhóm luật: Python, Rust, JSON, JS) + tự đọc toàn bộ diff. Bản OCR cài trên máy là v1.14.5 (prompt vai ghi 1.14.4); tệp `tham-khao/open-code-review-delegate-SKILL.md` không có trong kho ở nền này nên làm theo đúng chế độ ủy quyền `ocr delegate preview` / `ocr delegate rule`.
- **Không có lỗi critical/high.** Đã sửa/kiểm: không `unwrap`/`expect`/`panic` mới; không secret/PII trong mã, log hay thân lỗi (429 chỉ có mã lỗi + số giây); không `==` lỏng trong JS mới; dữ liệu hồ sơ chèn qua `h()` (text node/`setAttribute`, không `innerHTML`); mọi nhánh null đều có kiểm (`phoneLookupProfile`, `lookupPhoneByNumber`, thẻ tra cứu).
- **Medium còn lại: không có.** Ghi chú không chặn: (a) khung mock DOM/sandbox trong test mới sao theo `tests/p0_webui_test.cjs` (quy ước của nhà: mỗi tệp test tự mang khung riêng, chưa có thư mục helper chung); (b) ánh xạ 429 đặt ở `send::upstream` chung (xem §1 — đúng nghĩa với mọi endpoint trả 312/313); (c) `retry_after_seconds` 60 là quy ước, không phải `expireTs` thật (xem §4).

## 4. Rủi ro còn mở / chưa kiểm

- **[CHƯA KIỂM] Phản hồi thật của `/api/friend/profile/get`:** tên trường hồ sơ (`userId`/`displayName`/`avatar`…) suy từ PC + `find_user`; webui đã trích phòng thủ nhiều tên, nhưng chưa có phản hồi thật để đối chiếu từng trường. Cần 1 lần gọi thật (script `kiem_dich_vu.py` đã thêm action vào danh sách cho phép).
- **[CHƯA KIỂM] Hình dạng thân lỗi 312/313 + `expireTs`:** PC nói lỗi kèm `expireTs`, nhưng `crypto::postlogin` bỏ thân lỗi nên máy chủ hiện hẹn 60 giây cố định. Cần bắt 1 lần lỗi 312/313 thật để truyền đúng `expireTs` (có thể cần sửa `crypto::Error` mang thêm dữ liệu — chưa làm vì chưa có bằng chứng).
- **[CHƯA KIỂM] Nhắn tin cho số chưa phải bạn:** nút «Nhắn tin» chỉ hiện khi số đã là bạn; số lạ chỉ sao chép UID. Muốn nhắn/kết bạn thẳng từ thẻ tra cứu thì cần phiếu riêng (kiểm đường gửi tin cho uid lạ).
- **Không có cache local phone→hồ sơ** như PC (`phone-info-manager`): mỗi lần tra cứu gọi lại server. Nếu dùng nhiều, phiếu sau nên thêm cache bền như `profile_names.json` + tôn trọng `expireTs`.
- Tìm mờ theo tên hiển thị **không làm** (không có endpoint PC/web — kết luận của phiếu -8, giữ nguyên).

## 5. Trạng thái nộp (cập nhật 2026-12-01 ~10:44 giờ VN)

- **Code xong, commit xong ở máy làm việc:** `4c5b2771d` trên nhánh `muse/muse8-tho-rust/RALO-TRIEN-KHAI-1-12` (16 tệp, 621 thêm / 33 xóa), cây làm việc sạch.
- **Đẩy lên kho nhà BỊ CHẶN (blocker hạ tầng, không phải do code):** `git push` tới `nha-muse:/srv/nha-muse/git/du-an.git` bị máy chủ từ chối — `remote unpack failed: unable to create temporary object directory`. Kiểm tra trực tiếp trên máy chủ: tài khoản `muse8-tho-rust` (nhóm `muse-users`) bị `Permission denied` khi tạo thư mục trong `objects/` (quyền `750 muse-git:muse-users`, nhóm chỉ đọc-chạy, không ghi) và khi tạo tệp trong `refs/heads/muse/muse8-tho-rust/` (`755 muse-git:muse-git`). Mọi tệp ref trên kho đều thuộc `muse-git:muse-git`, kể cả ref GM vừa đẩy lúc 10:42 — tức tài khoản thợ hiện không ghi được kho. Cần người có quyền `muse-git`/root trên máy chủ sửa quyền kho (ví dụ `chmod -R g+w` + `core.sharedRepository=group`) rồi con đẩy lại nhánh này. Không đi đường vòng (không `--force`, không sửa quyền bằng tài khoản thợ).
- **Đã thử:** đẩy 2 lần (lỗi giống hệt); lần đầu còn gặp thêm lỗi kết nối proxy `Connection reset by 198.19.0.1 port 3128` — đã khắc phục phía con bằng `git -c core.sshCommand='ssh -F /home/hatch/.ssh/config -o BatchMode=yes'` (máy làm việc chạy bằng root nên ssh mặc định không đọc `/home/hatch/.ssh/config`; lưu ý `git config --local core.sshCommand` bị công cụ `hatch-git` trên máy này gỡ khỏi `.git/config` nên phải truyền bằng `-c` mỗi lần đẩy).
