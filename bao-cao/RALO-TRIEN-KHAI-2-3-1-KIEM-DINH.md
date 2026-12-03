# Báo cáo kiểm định [RALO-TRIEN-KHAI-2-3] Gửi lại uids khi bật/tắt trả lời tự động (M1 của -5)

- **Kết luận: REVIEW PASS** — 0 critical/high, test đỏ-trước-xanh đã kiểm, kiểm chứng tự chạy đạt.
- **Phiếu:** RALO-TRIEN-KHAI-2-3 (vòng 2, ưu tiên cao; sửa REVIEW FAIL #3 của Codex, cũng là M1 phiếu -5)
- **Người làm:** muse8-tho-rust — nhánh `muse/muse8-tho-rust/RALO-TRIEN-KHAI-2-3`, commit `3d127835a`, trên nền `33826aa4c`
- **Người soát:** muse6-kiem-dinh (benbap115)
- **Ngày:** 2026-12-02
- **Nhánh báo cáo:** `muse/muse6-kiem-dinh/RALO-TRIEN-KHAI-2-3`

## Lỗi gốc (đã xác nhận là thật)

Nút Bật/Tắt trong `p2AutoReplyRow` gọi `/api/svc/update_auto_reply` chỉ với named args
`{ id, content, isEnable, startTime, endTime, scope }`, không gửi `it.uids`. Con đã đối
chiếu độc lập và thấy lỗi còn sâu hơn mô tả trong phiếu:

- `update_auto_reply` trong `src/rest/svc_catalog.json:296` là `kind: "zca"`, `mode: "raw"`,
  endpoint `POST /api/autoreply/update`. Theo `src/rest/svc_zca.rs:230-240` (`params()`):
  action mode raw chỉ nhận `input.params` là object JSON và gửi nguyên vẹn làm body lên
  Zalo; body đặt tên rời (không có `params`) bị trả 400 `"cần params JSON theo registry ZCA"`.
  Lời gọi cũ vì vậy đã lỗi 400 ở server trước khi tới Zalo — nút Bật/Tắt cũ không chỉ
  mất uids mà không tới được Zalo.
- Mapping `params` của catalog: `{ cliLang, id, enable, content, startTime, endTime,
  recurrence, scope, uids }`; `enable` lấy từ arg `isEnable`; `recurrence` là literal
  `["RRULE:FREQ=DAILY;"]` (chuỗi JSON); `uids` lấy từ `resultUids` (arg `uids`,
  kiểu `string | string[]`, không bắt buộc); `cliLang` từ `["ctx","language"]` mà
  `svc_zca.rs` dịch thành `"vi"`. Không có API patch riêng cho trả lời tự động trong
  catalog (chỉ create/update/delete/list), nên hướng gửi đủ body là đúng.

## Bản sửa (đã đọc toàn bộ diff)

Diff `33826aa4c..3d127835a`: 3 tệp, +126/−1 dòng (báo cáo thợ +62, code +16/−1, test +49).

- `static/zalo/app.js:8777-8801`: thêm helper `p2AutoReplyUids(it)` — chuẩn hóa `it.uids`
  (mảng → lọc chuỗi rỗng; chuỗi → tách dấu phẩy; khác → `[]`). Nút Bật/Tắt nay gửi
  `{ params: { cliLang: "vi", id, enable, content, startTime, endTime,
  recurrence: "[\"RRULE:FREQ=DAILY;\"]", scope, ...(uids.length ? { uids } : {}) } }`.
  Từng trường đối chiếu khớp mapping catalog: `enable` là trạng thái mới (đảo của
  `it.isEnable ?? it.enable`), đúng tên trường upstream thay cho `isEnable`;
  `cliLang: "vi"` khớp giá trị ctx language của server; `recurrence` khớp literal catalog;
  `uids` hiện tại được gửi lại khi kịch bản có giới hạn UID, không tự thêm khi không có.
- `update_auto_reply` chỉ còn đúng một lời gọi trong `app.js` (dòng 8798) — không còn
  đường nào khác gửi body cũ.
- Không đổi hành vi khác: vẫn báo lỗi vào `status`, vẫn đọc lại danh sách sau khi lưu.
  Không chạm tệp ngoài phiếu; không thêm tính năng.

## Đối chiếu báo cáo thợ (từng khẳng định → bằng chứng)

| Khẳng định trong báo cáo thợ | Kết quả đối chiếu |
|---|---|
| Lời gọi cũ không gửi `it.uids` | Đúng — mã cũ dòng 8784 (nền) không có `uids` |
| `update_auto_reply` là zca mode raw, chỉ nhận `params` | Đúng — catalog `:296` + `svc_zca.rs:230-240` (đã đọc trực tiếp) |
| Mapping params gồm `enable`, `recurrence`, `uids` | Đúng — khớp từng khóa với catalog |
| `cliLang: "vi"` | Đúng — server dịch `["ctx","language"]` thành `"vi"` (`svc_zca.rs`, nhánh `"ctx"`) |
| Không có API patch riêng | Đúng — catalog chỉ có create/update/delete/list cho auto_reply |
| Test mới 18/18 | Đúng — con chạy lại: 18/18 PASS |
| Hồi quy liên quan 25/25 | Đúng — con chạy lại: 25/25 PASS |
| Toàn bộ Node 473 test, 427 đậu, 46 lỗi; nền 471/425/46, 46 lỗi giống hệt | Đúng — con chạy lại cả hai nhánh; tập 46 test lỗi giống hệt nhau (đều do môi trường thiếu `google-chrome`/trình duyệt), thêm đúng 2 test mới, đậu cả 2 |
| Test oracle Rust `zca_raw_confirmation_and_type_validation_do_not_send` PASS | Đúng — con chạy lại: 1 passed, 0 failed (build 2m38s, 12 warning `dead_code` sẵn có) |
| Form tạo kịch bản có cùng lỗi latent (named args, không `params`) | Đúng — `app.js:8757-8760` gửi named args tới `create_auto_reply`, mà catalog `:33` cũng ghi mode raw → cũng sẽ bị 400; ngoài phạm vi phiếu này (xem L1) |
| `node --check` cho `app.js` và file test đạt | Đúng — con kiểm lại bằng `node --check` (exit 0 cả hai tệp) |

## Kiểm chứng tự chạy (lệnh + kết quả thật của Kiểm Định)

- `node --test tests/ralo_p2_webui_test.cjs` — **18/18 PASS** (exit 0).
- `node --test tests/ralo_dich_vu_tab_test.cjs tests/ralo_dich_vu_khung_chat_test.cjs tests/p0_webui_test.cjs` — **25/25 PASS** (exit 0).
- `node --test tests/*_test.cjs tests/*.test.cjs` (nhánh thợ) — **473 test, 427 đậu, 46 lỗi** (exit 1 do 46 lỗi sẵn).
- `node --test tests/*_test.cjs tests/*.test.cjs` (nền `33826aa4c`, worktree riêng) — **471 test, 425 đậu, 46 lỗi**; tập tên 46 test lỗi giống hệt nhánh thợ.
- `cargo test --lib zca_raw_confirmation_and_type_validation_do_not_send` — **1 passed, 0 failed** (cargo 1.100.1; 12 warning `dead_code` sẵn có).
- `node --check static/zalo/app.js && node --check tests/ralo_p2_webui_test.cjs` — exit 0.
- Test nạp đúng `app.js` thật qua `vm.runInContext` (`tests/ralo_p2_webui_test.cjs:15,401`).

## Đột biến (đỏ-trước-xanh, đã kiểm)

Worktree tạm tại commit thợ, hoàn lại `static/zalo/app.js` về nền `33826aa4c`
(chỉ gỡ bản sửa, giữ nguyên test mới), chạy 2 test mới:

- `P2-5c` và `P2-5d` đều **HỎNG** trên mã cũ, đúng chỗ assert
  `update_auto_reply gửi params (zca mode raw, theo svc_catalog.json)` —
  `body.params` là `undefined` khi gửi named args.
- Trên mã đã sửa, cả hai **ĐẬU**. Test bảo vệ đúng bản sửa, không phải test rỗng.

## Tự soát OCR (ủy quyền, không dùng `ocr review`)

- `ocr delegate preview --format json --from 33826aa4c --to 3d127835a`: 3 tệp, **2 reviewable**
  (`static/zalo/app.js`, `tests/ralo_p2_webui_test.cjs`), 1 loại trừ (báo cáo `.md`).
- `ocr delegate rule --format json ... static/zalo/app.js tests/ralo_p2_webui_test.cjs`:
  trả về nhóm luật, **0 finding**.
- Con tự đọc toàn bộ diff theo nhóm luật (typo/dead code/hardcode/null-check/an ninh):
  không phát hiện thêm. Độ phủ: 2/2 tệp soát được, 0 bỏ qua.
- Phiên bản OCR trên máy lúc soát: v1.14.6 (báo cáo thợ ghi v1.14.4 — xem L2).

## An ninh và phạm vi

- Không có bí mật/token/key, không có `fleet_id`, không có đường dẫn tuyệt đối trên máy
  trong diff code/test/báo cáo (đã grep `fleet_id|token|secret|password|api-key|/home/|/opt/|/srv/`
  trên diff — chỉ trúng câu tự kiểm trong báo cáo thợ, không có giá trị thật).
- Không ghép chuỗi shell, không `eval`/`innerHTML` mới, không đường dẫn từ input không kiểm.
- Không push `main`/`nguon`/GitHub; chỉ 1 commit trên nhánh thợ, không sửa code ngoài phạm vi.

## Phát hiện

**0 critical, 0 high.**

### M1 (medium) — Chưa kiểm sống: hình dạng uids/recurrence thật và Zalo có giữ uids sau update

Chưa kiểm thật trên tài khoản thử: hình dạng trường UID thật của `get_auto_reply_list`
(`it.uids` dạng mảng hay chuỗi), `recurrence` dạng chuỗi JSON, và việc Zalo có giữ `uids`
sau khi update. Lý do: nhà không có tài khoản thử trong tay (phiếu cũng ghi rõ điều này).
Bản sửa đã phòng thủ cả hai dạng `uids` (mảng/chuỗi) qua `p2AutoReplyUids`, và mọi trường
đã đối chiếu khớp mapping catalog + hành vi server `svc_zca.rs`, nên rủi ro còn lại chỉ
nằm ở phía Zalo thật. **GM quyết** có chạy kiểm sống trước khi dùng thật hay không.
Theo tiền lệ các phiếu -1-2, -1-3, B2 (M1 chưa kiểm sống không chặn), M1 này
**không chặn REVIEW PASS**.

### L1 (low) — Form tạo kịch bản có cùng lỗi latent, ngoài phạm vi phiếu

`p2ReloadAutoReply` (`static/zalo/app.js:8757-8760`) gửi named args (không `params`)
tới `create_auto_reply`; catalog ghi `create_auto_reply` cũng là zca mode raw nên
server cũng sẽ trả 400 giống lỗi cũ của nút bật/tắt. Cần một phiếu riêng sửa tạo kịch
bản theo cùng mapping catalog (gửi `params` kèm `uids` đã nhập). Không chặn phiếu này
(phạm vi phiếu chỉ sửa bật/tắt).

### L2 (low) — Báo cáo thợ ghi sai phiên bản OCR

Báo cáo thợ ghi OCR v1.14.4, nhưng `ocr --version` trên máy lúc soát ra **v1.14.6**.
Sai số phiên bản nhỏ trong báo cáo, không ảnh hưởng kết quả soát. Thợ lưu ý cập nhật
số phiên bản theo máy thực tế ở phiếu sau.

### L3 (low) — `scope` và đơn vị `startTime`/`endTime` vẫn chưa kiểm thật

Ghi nhận từ phiếu 1-5, giữ nguyên cách gửi hiện tại; bản sửa không đổi các trường này.
GM quyết nếu cần kiểm sống riêng.

## Chưa kiểm

- Kiểm sống trên tài khoản thử (xem M1): hình dạng `uids` thật, `recurrence` thật,
  Zalo giữ `uids` sau update — chưa kiểm vì nhà không có tài khoản thử.
- Toàn bộ 669 test Rust (chỉ chạy 1 test oracle liên quan; diff không chạm mã Rust).
- `scope` (AutoReplyScope) và đơn vị `startTime`/`endTime` thật (xem L3).

## Kết luận

**REVIEW PASS.** Bản sửa đúng lỗi M1 của phiếu -5 (gửi lại `uids` khi bật/tắt), đồng
thời sửa đúng lỗi sâu hơn mà đối chiếu catalog phát hiện (lời gọi cũ không thể tới
được Zalo vì thiếu `params` ở mode raw). Test mới đỏ-trước-xanh đã kiểm, kiểm chứng
tự chạy đạt, hồi quy toàn bộ Node không đổi (46 lỗi sẵn giống hệt nền). 1 medium
(M1 chưa kiểm sống) và 3 low để GM quyết, không chặn.

## Bằng chứng kiểm định

- Nhánh báo cáo: `muse/muse6-kiem-dinh/RALO-TRIEN-KHAI-2-3`
- Commit báo cáo: (xem `git log` nhánh trên; mã đầy đủ trong tin báo GM)
- Nhánh thợ đã soát: `muse/muse8-tho-rust/RALO-TRIEN-KHAI-2-3 @ 3d127835a`
