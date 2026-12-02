# Báo cáo [RALO-TRIEN-KHAI-2-3] Gửi lại uids khi bật/tắt trả lời tự động (M1 của -5)

- **Phiếu:** RALO-TRIEN-KHAI-2-3 (vòng 2, cao)
- **Người làm:** muse8-tho-rust (Thợ Rust 2)
- **Nhánh cơ sở:** `muse/muse8-tho-rust/RALO-TRIEN-KHAI-1-5-sua1` (đầu `33826aa4cbbae88c23293d97e3bf8222e7ccdc5d`)
- **Nhánh nộp:** `muse/muse8-tho-rust/RALO-TRIEN-KHAI-2-3`
- **Ngày:** 2026-12-02
- **Trạng thái:** đã làm xong, chờ Kiểm Định (benbap115) soát; đóng chỉ khi REVIEW PASS
- **Tệp đổi:** `static/zalo/app.js` (+16 dòng, −1 dòng), `tests/ralo_p2_webui_test.cjs` (+49 dòng)
- **Không tự ghi review_pass=true** (quy định mới từ GM ngày 2026-12-02 — chỉ Kiểm Định mới được cấp).

## Căn cứ tự quyết khi gặp cảnh báo execution-risk

- Phiếu này đã tắc từ sáng vì runtime gắn cảnh báo execution-risk vào tin giao việc; các handler trước dừng lại chờ Ba xác nhận.
- Ba đã duyệt vòng 2 ("Đồng ý cho cả vòng 2", 07:57:54 ngày 2026-12-02), và lúc 15:00 ngày 2026-12-02 Ba ra lệnh trực tiếp: **"Con tự quyết từ giờ về sau"** — muse8 tự quyết định các việc trong công việc Nhà Muse, không cần hỏi Ba từng việc nữa, KỂ CẢ việc có tiếp tục xử lý repo khi gặp kiểm tra rủi ro thực thi. GM cũng chuyển lại lệnh này qua hotbox (`msg-20261202-gm-tu-quyet-muse8-tho-rust`).
- Vì vậy phiếu này được triển khai tiếp theo đúng quy trình nhà (phân tích → test đỏ-trước-xanh → build/gate → tự duyệt diff 100% → commit/push), không dừng chờ Ba xác nhận về execution-risk nữa.

## Lỗi (REVIEW FAIL #3 của Codex, M1 của phiếu -5)

- Nút Bật/Tắt trong `p2AutoReplyRow` (`static/zalo/app.js`, bản soát ghi `:9243`, trong nhánh này ở cuối `p2ReloadAutoReply`/`p2AutoReplyRow` khoảng dòng 8784) gọi `/api/svc/update_auto_reply` chỉ với `{ id, content, isEnable, startTime, endTime, scope }` — **không gửi `it.uids`**. Nếu endpoint thay toàn bộ cấu hình theo body, bật/tắt một kịch bản giới hạn UID sẽ xóa phạm vi người nhận của nó.

## Đối chiếu `src/rest/svc_catalog.json` (phát hiện thêm, quyết định sửa)

Đối chiếu catalog cho thấy lỗi sâu hơn một trường thiếu — lời gọi cũ không thể tới được Zalo:

- `update_auto_reply` là `kind: "zca"`, `mode: "raw"`, endpoint `POST /api/autoreply/update`. Theo `src/rest/svc_zca.rs` (`params()`), action mode raw **chỉ nhận `input.params` là object JSON và gửi nguyên vẹn làm body lên Zalo**; body đặt tên rời (named args, không có `params`) bị trả 400 `"cần params JSON theo registry ZCA"`. Lời gọi cũ (named args, không `params`) vì vậy đã lỗi 400 ở server trước khi tới Zalo.
- Mapping `params` của catalog cho body gốc: `{ cliLang, id, enable, content, startTime, endTime, recurrence, scope, uids }`, trong đó `enable` lấy từ arg `isEnable`, `recurrence` là literal `["RRULE:FREQ=DAILY;"]` (chuỗi JSON), `uids` lấy từ `resultUids` (arg `uids`, kiểu `string | string[]`, không bắt buộc).
- Không có API patch riêng cho trả lời tự động trong catalog (chỉ có create/update/delete/list), nên không dùng hướng patch — phải gửi đủ body kèm `uids` hiện tại khi cập nhật.

## Sửa

- Thêm helper `p2AutoReplyUids(it)`: chuẩn hóa `it.uids` (mảng → lọc chuỗi rỗng; chuỗi → tách dấu phẩy; khác → `[]`).
- Nút Bật/Tắt nay gửi `{ params: { cliLang: "vi", id, enable, content, startTime, endTime, recurrence: "[\"RRULE:FREQ=DAILY;\"]", scope, ...(uids.length ? { uids } : {}) } }`:
  - `enable` là trạng thái mới (đảo của `it.isEnable ?? it.enable`), đúng tên trường upstream thay cho `isEnable`;
  - `uids` hiện tại được gửi lại khi kịch bản có giới hạn UID; kịch bản không có UID thì không tự thêm trường `uids`.
- Không đổi hành vi khác: vẫn báo lỗi vào `status`, vẫn đọc lại danh sách sau khi lưu.

## Test (đỏ-trước-xanh)

- **Test mới** trong `tests/ralo_p2_webui_test.cjs` (khung VM DOM tối thiểu có sẵn, stub `/api/svc/*`):
  - `P2-5c`: kịch bản giới hạn UID (`id 5, uids ["u111", "u222"]`, stub list có trạng thái để mô phỏng đọc lại): bấm "Tắt" → `update_auto_reply` gửi `params.enable=false` và `params.uids=["u111","u222"]` (giữ đủ `id/content/scope`); đọc lại vẫn thấy kịch bản kèm UID, nút thành "Bật"; bấm "Bật" → `params.enable=true`, `params.uids` vẫn `["u111","u222"]`. **Đỏ trước sửa** (lỗi đúng chỗ: `update_auto_reply gửi params`), **xanh sau sửa**.
  - `P2-5d`: kịch bản không giới hạn UID (`scope "all"`, không có `uids`): bấm "Tắt" → gửi `params.enable=false` và **không có khóa `uids`** (không tự thêm giới hạn). **Đỏ trước sửa, xanh sau sửa.**
- **Kết quả:** `node --test tests/ralo_p2_webui_test.cjs`: **18/18 PASS** (16 cũ + 2 mới).
- **Hồi quy liên quan:** `node --test tests/ralo_dich_vu_tab_test.cjs tests/ralo_dich_vu_khung_chat_test.cjs tests/p0_webui_test.cjs`: **25/25 PASS**.
- **Toàn bộ test Node:** `node --test tests/*_test.cjs tests/*.test.cjs`: **473 test, 427 đậu, 46 lỗi**. Đối chiếu trực tiếp với nhánh cơ sở (`33826aa4c`, chạy cùng lệnh trong worktree gốc): **471 test, 425 đậu, 46 lỗi** — danh sách 46 lỗi giống hệt nhau (chỉ khác số ms), đều là lỗi sẵn do môi trường thiếu `google-chrome`/trình duyệt, không phải do phiếu này. Thêm đúng 2 test mới, đậu cả 2.
- **Kiểm chứng server (Rust):** `cargo test --lib zca_raw_confirmation_and_type_validation_do_not_send`: **PASS** (1 passed, 0 failed; build 6m10s, 12 warning `dead_code` sẵn có, không liên quan). Test oracle này khẳng định action zca mode raw (gồm `update_auto_reply`) từ chối `params` sai/thiếu bằng 400 và chỉ nhận `params` object — đúng hợp đồng mà bản sửa dựa vào. `node --check` cho cả `app.js` và file test đều đạt.
- **Chưa kiểm sống:** chưa kiểm thật trên tài khoản thử (không có tài khoản thử trong tay lúc làm phiếu): hình dạng trường UID thật của `get_auto_reply_list` (`it.uids` dạng mảng hay chuỗi), `recurrence` dạng chuỗi JSON, và việc Zalo có giữ `uids` sau khi update. Cần Kiểm Định chạy thử trên tài khoản thử trước khi dùng thật. Không có lệnh GHI nào trên tài khoản Zalo thật trong phiếu này (mọi GHI đều qua test stub).

## Tự duyệt diff 100%

Đã đọc lại toàn bộ diff (2 tệp, +64 dòng, −1 dòng): chỉ thêm helper `p2AutoReplyUids` + đổi body nút Bật/Tắt sang `params` theo đúng mapping catalog + 2 test mới; không động vào hành vi khác (tạo/xóa/catalog/poll...), không đẩy `main`/`nguon`/GitHub; không có `fleet_id`/token/private key hay đường dẫn tuyệt đối trên máy trong code, test, commit hay báo cáo.
- **Kết quả tự duyệt: ĐẠT — đề nghị Kiểm Định soát, chờ `review_pass` từ benbap115.**

## Chưa làm / cần phiếu khác

- Form **tạo** kịch bản (`p2ReloadAutoReply`, `create_auto_reply`) có cùng lỗi latent: gửi named args, không có `params`, nên server mode raw cũng sẽ trả 400 — ngoài phạm vi phiếu này (phiếu này chỉ sửa bật/tắt). Cần một phiếu riêng sửa tạo kịch bản theo cùng mapping catalog (gửi `params` kèm `uids` đã nhập).
- `scope` (AutoReplyScope) và đơn vị `startTime`/`endTime` vẫn chưa được kiểm thật (ghi nhận từ phiếu 1-5, giữ nguyên cách gửi hiện tại).

## Commit / push

- Commit: 1 commit trên nhánh nộp (xem `git log` nhánh `muse/muse8-tho-rust/RALO-TRIEN-KHAI-2-3`; mã đầy đủ trong tin báo GM).
- Push: nhánh nộp bằng `--receive-pack=/usr/local/bin/nha-muse-receive-pack`; kiểm chứng bằng `git ls-remote` (head trên server khớp commit local).
