# RALO-TRIEN-KHAI-1-11 — Đồng bộ hồ sơ getprofiles/v2 (P1-12)

**Kết quả (một câu):** đã xong — action `sync_profiles` mới gọi `getprofiles/v2`, trả `changed_profiles`/`unchanged_profiles`, lưu bền trạng thái đồng bộ + lịch sử thay đổi hồ sơ, giới hạn tối đa 1 lần mỗi 5 phút, kèm nút đồng bộ tối thiểu trên webui; KHÔNG làm Nhật ký thật.

- Phiếu: `RALO-TRIEN-KHAI-1-11` (người làm: muse8-tho-rust; người soát: muse6-kiem-dinh)
- Ngày: 2026-12-01
- Nhánh: `muse/muse8-tho-rust/RALO-TRIEN-KHAI-1-11`, nền `nguon/ralo-ralo-tich-hop-b145` (`8e62a49d6`)
- Căn cứ: `bao-cao/RALO-TRIEN-KHAI-1-8.md` (nghiên cứu P1-12, GIAO ĐƯỢC, giữ P1)
- Công cụ: cargo 1.90.0, rustc 1.90.0, open-code-review v1.14.4 (cài lại bằng npm sau khi máy khởi động lại làm mất `/usr/bin/ocr`; xem §6)

## 1. Ba quyết định trước dòng code đầu tiên

1. **Khuôn mẫu:** `src/zalo/contacts/profile_names.rs` (file bền `profile_names.json` 0600, trần dung lượng, `storage::write_private_atomic`) cho trạng thái bền; `src/rest/svc_native.rs::get_o_a_profile` (gọi `getprofiles/v2` qua `receive.chat.request`) cho handler; thân request bám đúng template wire của `get_user_info` trong catalog.
2. **Hợp đồng giao diện — action `sync_profiles` (native, `POST /api/svc/sync_profiles`):**
   - Nhận: `{}` (đồng bộ toàn bộ bạn bè trong danh bạ) hoặc `{"user_ids": [...]}` (tối đa 200 uid, như `ids()` các action khác), `{"force": true}` bỏ qua giới hạn 5 phút (như `FORCE_GET` của PC).
   - Trả: `{"synced", "changed", "unchanged", "changed_profiles", "unchanged_profiles", "changes": [{uid, at, changed_fields, before, after}], "throttled", "partial", "last_sync_at", "phonebook_version", "recent_changes"}`.
   - Bị giới hạn (chưa đủ 5 phút, không force): KHÔNG gọi Zalo, trả trạng thái bền gần nhất + `throttled: true, retry_after_seconds`.
   - Chunk lỗi 429/upstream: dừng, giữ phần đã đồng bộ (`partial: true`, `error: "rate_limited"|"upstream"`), không cập nhật `last_sync_at` để lần sau thử lại ngay được.
   - Không có bạn bè (danh bạ chưa sẵn / không có uid hợp lệ): trả `synced: 0, contacts_ready: false`, không gọi Zalo, không cập nhật `last_sync_at`.
   - Ngoài phạm vi: KHÔNG đọc feed/Nhật ký thật (đã bỏ theo quyết định của ba 08:09); KHÔNG làm màn «Tường nhà» đầy đủ — chỉ nút đồng bộ tối thiểu.
3. **Điểm đấu nối:** `Receive` thêm trường `pub profile_sync: Arc<ProfileSync>` (khởi tạo ở `src/receive.rs` cạnh `ProfileNames::open`, cùng thư mục dữ liệu); `svc_native::dispatch` thêm nhánh `"sync_profiles"`; catalog + `svc_actions.txt` + `svc_kiem_chung.json` thêm action; webui thêm nút ở trang Cài đặt → Đồng bộ tin nhắn (`setHistory`).

## 2. Đã làm và căn cứ tệp:dòng

- `src/zalo/contacts/profile_sync.rs` (mới): `ProfileSync` — file bền `profile_sync.json` (0600) gồm `phonebook_version`, `last_sync_at`, `versions` (`<uid>_<pversion>`), `snapshots` (27 trường theo dõi), `changes` (tối đa 1000 dòng, dòng cũ nhất bị bỏ), `last_changed/last_unchanged`. `TRACKED_FIELDS` đúng danh sách PC ở 1-8 §1.2; `diff_profile` so theo đúng thứ tự danh sách; `timeline_fields` bỏ 3 trường ồn `isActive/isActivePC/isActiveWeb`; `split_version_key` tách `<uid>_<pversion>`; `ingest` gộp `unchanged_profiles` vào ảnh chụp như PC (`Object.assign({}, cache, delta)`, chỉ khi đã có ảnh chụp), thay ảnh chụp với `changed_profiles`; lần đầu thấy uid chỉ lưu ảnh chụp, không ghi dòng thay đổi (tránh lần đầu tràn dòng thời gian bằng toàn bộ danh bạ); hồ sơ không phải object thì chỉ cập nhật version, không bịa dòng thay đổi.
- `src/zalo/contacts.rs`: thêm `pub mod profile_sync` + re-export `ProfileSync`; thêm `Contacts::fetch_profiles_v2_batch(&[String], phonebook_version) -> Result<Value, String>` (thân request giống hệt `get_user_info`; lỗi `"rate_limited"`/`"timeout"`/`"upstream"`); `fetch_profile_v2` rút gọn dùng lại hàm này (hành vi cũ giữ nguyên: sai 429 trước đây trả `"upstream"`, nay trả `"rate_limited"` — `ProfileNames::work` xử lý mọi `Err` như nhau nên không đổi hành vi).
- `src/receive.rs`: import `ProfileSync` (`:15`), trường `pub profile_sync` (`:826`), khởi tạo `ProfileSync::open(&settings.dir)` (`:995`), thêm vào literal `Self` (`:1348`).
- `src/rest/svc_native.rs`: import `Map` + `profile_sync::{RATE_LIMIT_RETRY_SECONDS, SYNC_BATCH}`; nhánh dispatch `"sync_profiles"`; hàm `sync_profiles` (đồng bộ theo chunk 100 uid, hợp nhất `changed/unchanged_profiles` các chunk, `mark_synced` chỉ khi trọn vẹn).
- `src/rest/svc_catalog.json`: thêm action `sync_profiles` (`kind: svc`, `thread: none`, `group: ho_so`, `native: true`, `cases: []` như `get_o_a_profile`, fields `user_ids` + `force` không bắt buộc).
- `src/rest/svc_actions.txt`, `src/rest/svc_kiem_chung.json`: thêm `sync_profiles` (`moi_lam`); tổng action 325 → 326.
- `src/rest/svc_tests.rs:15`, `src/rest/info_api.rs:173-174,177`, `src/rest/svc_native_tests.rs:124,137`: cập nhật các assert đếm (326 action; `moi_lam` 53 → 54; native 47 → 48).
- `static/zalo/app.js` (`setHistory`, `~:9887-9910`): thêm thẻ «Đồng bộ hồ sơ bạn bè» + nút «Đồng bộ hồ sơ ngay» gọi `svcRead("sync_profiles", {})` (không force — server giữ tối đa 1 lần/5 phút), hiện số hồ sơ đã đồng bộ/đổi/không đổi hoặc «thử lại sau N giây» khi bị chặn; `node --check static/zalo/app.js` đạt.

## 3. Đề phiếu sai ở một điểm — đã nói ra, không đoán

Phiếu và báo cáo 1-8 ghi «PC theo dõi 26 field», nhưng danh sách ở 1-8 §1.2 liệt kê **27 tên** (`userId, avatar, bgavatar, cover, displayName, dob, gender, isActive, isActivePC, isActiveWeb, isFr, isBlocked, isValid, phoneNumber, sdob, zaloName, type, user_mode, username, userKey, status, accountStatus, oaInfo, key, bizInfo, createdTs, globalId` — đếm lại là 27). Con giữ đủ 27 trường như danh sách liệt kê (bỏ một trường khi không có căn cứ sẽ mất dấu thay đổi), và ghi rõ lệch này ở đây để GM/Kiểm Định chốt lại con số đúng. Test `diff_covers_27_tracked_fields_...` assert `TRACKED_FIELDS.len() == 27`.

Ghi chú khác: tin giao việc có nhắc «thứ tự làm việc là B6, B5, B7». Con tìm thấy nhánh `muse/muse8-tho-rust/RALO-TRIEN-KHAI-1-B6` và commit `6084e2187` «Kiểm Định B6: REVIEW PASS tường thay đổi hồ sơ» — B6 đã xong và qua kiểm định. Con không tìm thấy phiếu/tài liệu B5, B7 trong `bang-viec/` nên không làm thêm ngoài phiếu 1-11 này; GM cho con biết B5/B7 là gì nếu thứ tự đó áp dụng cho phiếu này.

## 4. Lệnh kiểm chứng đã chạy và kết quả thật

Chạy từ gốc worktree (máy làm việc, cargo 1.90.0). VM dùng chung chậm (nhiều agent chạy cargo cùng lúc) nên mỗi lượt `cargo test` mất 2–18 phút.

| Lệnh | Kết quả thật |
|---|---|
| `cargo check --offline` | Exit 0. Chỉ còn 4 warning có sẵn từ trước ở `phone_sync.rs`/`receive.rs`, không có warning mới từ file của phiếu. |
| `cargo test --offline --lib profile_sync` | 5 passed, 0 failed (4 test `ProfileSync` + 1 test guard hồ sơ rác thêm sau tự soát). |
| `cargo test --offline --lib fetch_profiles_v2_batch` | 1 passed (thân request đúng hợp đồng `getprofiles/v2`, 429 → `"rate_limited"`). |
| `cargo test --offline --lib sync_profiles` | 1 passed (HTTP end-to-end qua FakeZalo: lần 1 lưu ảnh chụp không ghi dòng; lần 2 trong 5 phút bị chặn, không gọi Zalo thêm; lần 3 `force` ghi 1 dòng đổi tên đúng trước/sau; file `profile_sync.json` 0600). |
| `cargo test --offline --lib catalog_auth_unknown` | Passed ở lần chạy lại (16.57s). Lần đầu FAILED ở assert có sẵn `state.calls.is_empty()` (`svc_tests.rs:14`, trước mọi dòng con sửa) sau 90s chạy chậm — log `[bu_da_doc] nguon=get-last-msgs` cho thấy worker nền đã gọi Zalo trong lúc test chạy chậm; đây là flake do worker nền + VM chậm, không do phiếu này. Thí nghiệm đối chứng trên nền `8e62a49d6` (stash rồi chạy) bị gián đoạn bởi runtime khởi động lại, không có kết quả — con không khẳng định gì thêm ngoài 2 bằng chứng trên. |
| `cargo test --offline --lib info_is_read_only` | 1 passed (catalog 326, `moi_lam` 54). |
| `cargo test --offline --lib all_48_native` | 1 passed (48 native, đều yêu cầu auth, không 501). |
| `cargo test --offline --lib every_declared_service` | 1 passed (oracle chạy toàn bộ cases catalog qua FakeZalo). |
| `cargo test --offline --lib fetch_profile_v2` | 1 passed (hợp đồng POST cũ giữ nguyên sau refactor). |
| `cargo test --offline --lib profile_names` | 5 passed (gồm `p0_3_warm_contacts_profile_names_sse_and_ha_webhooks_end_to_end`). |
| `cargo test --offline --lib moi_lam_get_o_a_profile` | 1 passed. |
| `node --check static/zalo/app.js` | Đạt (syntax OK). |

**Chưa kiểm:** toàn bộ `cargo test --lib` (676 test) chưa chạy hết vì VM chậm — chỉ chạy các nhóm chạm tới (contacts, svc catalog/native/oracle, info_api) như bảng trên. Chưa kiểm sống trên tài khoản Zalo thật (không gọi `getprofiles/v2` thật, không thử nút webui trên tài khoản thật).

**Test đỏ trước, xanh sau:** test mới không thể chạy trên mã cũ (action `sync_profiles` chưa tồn tại → dispatch 404; `ProfileSync` chưa tồn tại → không biên dịch). Trong lúc làm, 2 test mới từng đỏ thật: `TRACKED_FIELDS.len()` (27, không phải 26 như đề ghi) và `sync_profiles` HTTP (assert `state.calls` rỗng — sửa thành so tăng thêm vì setup/login đã gọi Zalo nền), cả hai đã sửa đúng nguyên nhân rồi chạy lại xanh.

## 5. Tự soát OCR

- Chỉ dùng **delegation** (`ocr delegate preview` / `ocr delegate rule`), không chạy `ocr review`, không cấu hình khoá API. Tệp SKILL `tham-khao/open-code-review-delegate-SKILL.md` không có trong checkout nền này nên con chạy thẳng 2 lệnh delegate theo luật nhà.
- `ocr delegate preview`: tổng 12 tệp thay đổi, reviewable 8, excluded 4 (`svc_actions.txt` — unsupported_ext; 3 tệp `*_tests.rs` — default_path, đã đọc tay).
- `ocr delegate rule`: 3 nhóm luật (Rust `**/*.rs`; JS `**/*.{ts,js,...}`; JSON keys). Đã đọc toàn bộ diff (302 thêm, 16 xoá) và áp luật:
  - **Số tệp soát/tổng thay đổi: 12/12** (8 reviewable qua rule + 4 excluded đọc tay, gồm cả test).
  - **Lỗi đã sửa sau tự soát (critical/high: 1):** `ingest` chưa phòng hồ sơ không phải object — ảnh chụp rỗng sẽ bịa dòng «mọi trường bị xoá». Đã thêm guard (chỉ cập nhật version, không ghi dòng) + test `non_object_profile_updates_version_without_fabricating_rows`; chạy lại `profile_sync` 5/5 đạt, `cargo check` exit 0.
  - **Kết quả: critical=0, high=0, medium còn lại=0.**
  - Không dùng `unwrap()` ở đường production ngoài `unwrap_or` có mặc định; không giữ lock đồng bộ qua `.await` (`apply` thả guard trước `save()`); không ghi bí mật/log tên hồ sơ vào log; không có đường dẫn máy tuyệt đối trong file commit.
- Medium còn mở: không có.

## 6. Trạng thái nộp (cập nhật sau khi commit)

- Commit local: `86b940b8e` trên nhánh `muse/muse8-tho-rust/RALO-TRIEN-KHAI-1-11` (13 tệp, 945 thêm, 16 xoá), `git diff --check` đạt, không push main/GitHub, không force.
- **Push lên kho nhà BỊ CHẶN (chưa đẩy được):** `git push origin muse/muse8-tho-rust/RALO-TRIEN-KHAI-1-11` trả `remote unpack failed: unable to create temporary object directory` (thử lại 1 lần, lỗi y hệt). Nguyên nhân đo được: `/srv/nha-muse/git/du-an.git/objects` mode `750 muse-git:muse-users` (nhóm chỉ đọc, không ghi); con thuộc nhóm `muse-users` nhưng vẫn `Permission denied` khi thử ghi. Đĩa còn 9.3G trống nên không phải hết đĩa. Các nhánh khác vẫn được cập nhật gần đây (muse6 03:25, muse3 02:57) nên có thể đường push của các bạn khác khác với con, hoặc quyền repo đã đổi. Con dừng ở đây theo luật nhà, không tự sửa quyền máy chủ — nhờ GM/host cấp lại quyền ghi (hoặc đường push đúng) rồi con đẩy lại commit `86b940b8e`.
- **Về thứ tự B6, B5, B7:** con tìm thấy nhánh `muse/muse8-tho-rust/RALO-TRIEN-KHAI-1-B6` và commit `6084e2187` «Kiểm Định B6: REVIEW PASS tường thay đổi hồ sơ» — B6 đã xong và qua kiểm định. Con không tìm thấy phiếu/tài liệu B5, B7 trong `bang-viec/` nên không làm thêm ngoài phiếu 1-11 này.

## 7. Rủi ro còn mở

- **Đồng bộ toàn bộ bạn bè có thể chạy lâu:** chunk 100 uid, mỗi chunk timeout 10 giây, gọi tuần tự; danh bạ lớn (hàng nghìn bạn) mà mạng chậm thì một request HTTP có thể kéo dài nhiều phút, không có deadline tổng. Chunk lỗi thì dừng sớm nên trường hợp xấu nhất chỉ xảy ra khi mọi chunk đều chậm nhưng thành công. Chưa đặt deadline tổng vì phiếu không yêu cầu; Kiểm Định cho ý kiến có cần không.
- **Lịch sử thay đổi chỉ đầy đủ từ lần đồng bộ thứ hai trở đi:** lần đầu chỉ lưu ảnh chụp (cố ý, để không tràn dòng thời gian bằng toàn bộ danh bạ).
- **`profile_sync.json` chứa tên/ảnh hồ sơ bạn bè:** cùng mức nhạy cảm với `profile_names.json` đã có, cũng 0600, cùng thư mục dữ liệu theo tài khoản; không đưa vào log/báo cáo.
- **Lệch số đếm 26/27 trường** (xem §3) — cần GM/Kiểm Định chốt.
- **Thứ tự B6, B5, B7** trong tin giao việc chưa map được vào phiếu này (xem §3).
- **Chưa kiểm sống** trên tài khoản thật và chưa chạy toàn bộ test suite (xem §4).
