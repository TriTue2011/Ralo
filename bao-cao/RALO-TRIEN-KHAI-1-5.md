# Báo cáo [RALO-TRIEN-KHAI-1-5] Webui P2-1/2/3/5/6

- **Phiếu:** RALO-TRIEN-KHAI-1-5
- **Người làm:** muse8-tho-rust (Thợ Rust 2)
- **Nhánh:** `muse/muse8-tho-rust/RALO-TRIEN-KHAI-1-5` (từ `nguon/ralo-ralo-tich-hop-b145`, đầu `8e62a49d6`)
- **Ngày:** 2026-12-01
- **Trạng thái:** đã làm xong, test Node đậu, tự duyệt (xem mục Tự duyệt), chờ GM cập nhật bảng việc
- **Tệp đổi:** `static/zalo/app.js` (+593 dòng, −3 dòng), `tests/ralo_p2_webui_test.cjs` (mới, 12 test)
- **Tệp không đổi:** `static/zalo/index.html` — các màn hình dùng lại pane `pane-contacts` và `pane-services` có sẵn nên không cần thêm pane hay nút rail mới.

## Đồng ý của Ba về rủi ro repo (ghi lại nguyên văn)

- Lúc 21:59 ngày 2026-12-01, sau khi con hỏi rõ: "Repo du-an không vượt qua kiểm tra rủi ro thực thi của hệ thống — mở và xử lý repo này có thể chạy mã lạ. Ba có đồng ý cho con tiếp tục làm phiếu 5, 6 trên repo du-an bất chấp rủi ro đó không?", Ba trả lời trực tiếp: **"Đồng ý, cứ làm tiếp phiếu 5, 6 đi"**.
- Trước đó phiếu bị chặn từ 21:55 (bảng việc ghi `bi_chan`) vì chờ Ba quyết; lệnh này gỡ chặn, con làm tiếp trên repo du-an.
- Ba đồng ý tự duyệt cho phiếu 5-6 (tin GM `msg-20261201-gm-ba-dong-y-tu-duyet-5-6` lúc 12:33 ngày 2026-12-01).

## P2-1 — Hộp thư lời mời nhóm (chỉ xem)

- **Màn hình:** Tab Danh bạ → "Lời mời vào nhóm và cộng đồng" (mục `ginvites` trước đây chỉ là chữ chờ: "Ralo PC chưa cho app đọc…", nay là màn hình thật).
- **Hàm:** `renderP2Invites` — gọi `get_group_invite_box_list`, hiện danh sách (tên nhóm, người mời, ID nhóm, thời gian); bấm một dòng gọi `get_group_invite_box_info` xem chi tiết (số thành viên, người mời…).
- **Kết quả:** danh sách + chi tiết hiện đúng với dữ liệu API mẫu trong test; **không có nút nhận/từ chối** trong lần đầu (đúng phiếu).

## P2-2 — Duyệt yêu cầu xin vào nhóm

- **Màn hình:** Tab Dịch vụ → hub "Màn hình P2" → "Duyệt vào nhóm".
- **Hàm:** `renderP2Pending` — chọn nhóm (dropdown từ danh sách nhóm), gọi `get_pending_group_members`, mỗi yêu cầu hiện tên + **UID rõ ràng**; nút Duyệt / Từ chối.
- **Ghi:** bấm Duyệt/Từ chối hỏi `uiConfirm` nêu rõ UID trước, rồi gọi `review_pending_member_request` với `{ groupId, payload: { members: [mục đang chờ], isApprove }, confirm: true }`; sau khi xong dòng hiện trạng thái "Đã duyệt"/"Đã từ chối" và khóa nút.
- **Kết quả:** test kiểm đúng payload, đúng `confirm: true`, và không đồng ý xác nhận thì không gọi svc.

## P2-3 — Quản lý nhãn + bộ lọc nhãn

- **Màn hình:** Tab Dịch vụ → hub "Màn hình P2" → "Quản lý nhãn".
- **Hàm:** `renderP2Labels` — gọi `get_labels`, hiện danh sách nhãn (tên, màu, ID); tạo nhãn mới bằng ô tên + ô chọn màu + ô emoji (gửi `add_conversation_label` với `color` dạng số, `conversations` dạng mảng); đổi tên/màu từng nhãn (`update_conversation_label_item` với `{ id, text, color, offset }`); xóa nhãn hỏi xác nhận rồi gọi `delete_conversation_label` (`{ labelIds, confirm: true }`); gắn/gỡ hội thoại khỏi nhãn bằng ô threadId (`update_conversation_label_item` với `add`/`remove`).
- **Bộ lọc:** dropdown chọn nhãn → hiện các hội thoại gắn nhãn đó (lấy từ chính đối tượng nhãn trả về; nếu API không trả danh sách thì báo rõ, dùng ô "Gắn hội thoại" để quản lý).
- **Kết quả:** test kiểm đúng payload tạo/đổi/xóa/lọc.

## P2-5 — Trả lời tự động + Catalog/Business-OA

- **Màn hình:** Tab Dịch vụ → hub "Màn hình P2" → "Trả lời tự động" và "Danh mục sản phẩm".
- **Hàm:** `renderP2AutoReply` — gọi `get_auto_reply_list`, hiện kịch bản (nội dung, bật/tắt, khung giờ, phạm vi); tạo mới bằng textarea nội dung + checkbox bật + **ô nhập giờ thật** (`<input type="time">`, đổi sang ms epoch trong ngày) + ô phạm vi + ô UID (cách nhau bằng dấu phẩy → mảng); bật/tắt (`update_auto_reply`), xóa hỏi xác nhận (`delete_auto_reply`, `confirm: true`).
- **Hàm:** `renderP2Catalog` — gọi `get_catalog_list`, hiện danh mục; tạo (`create_catalog` với `catalogName`), đổi tên (`update_catalog`), xóa hỏi xác nhận (`delete_catalog`, `confirm: true`); "Xem sản phẩm" gọi `get_product_catalog_list` hiện tên + giá + mô tả sản phẩm.
- **Kết quả:** test kiểm đúng payload tạo/bật-tắt/xóa/xem sản phẩm.
- **Chưa kiểm chứng:** ý nghĩa chính xác của `scope` (AutoReplyScope) và đơn vị `startTime`/`endTime` — repo không ghi rõ; màn hình gửi `scope` như người dùng nhập và `startTime`/`endTime` là ms epoch của giờ đã chọn trong ngày. Cần kiểm thật trên tài khoản thử khi duyệt.

## P2-6 — Poll / Nhắc hẹn / Todo

- **Màn hình:** Tab Dịch vụ → hub "Màn hình P2" → "Poll / Nhắc hẹn / Todo".
- **Hàm:** `renderP2Board` — chọn nhóm rồi gọi `get_list_board` hiện bảng tin; chủ đề poll vẽ bằng `pollCardModel`/`drawPollCard` có sẵn (thanh tỉ lệ, số phiếu, nút "Đổi bình chọn"); tạo poll mới bằng ô câu hỏi + **mỗi lựa chọn một ô nhập riêng** (+ nút "Thêm lựa chọn", không còn ô JSON chung) + checkbox chọn nhiều/ẩn danh/cho thêm lựa chọn + ô hạn chót (`datetime-local` → ms epoch, để trống = 0); gửi `create_poll` với `options` dạng chuỗi CSV, `thread_id`/`type: "group"`; vote gửi `vote_poll` (`{ poll_id, option_ids }`); "Đóng bình chọn" hỏi xác nhận rồi gọi `lock_poll`.
- **Todo cá nhân:** gọi `get_todo_list`, hiện tiêu đề/nội dung/hạn/trạng thái; tạo mới bằng ô tiêu đề + textarea nội dung + ô hạn (`datetime-local` → ms epoch) + mỗi UID được giao một ô riêng; nút Ding (`ding_todo` `{ taskIds }`), ACK (`ack_ding_todo` `{ taskIds }`), Xóa hỏi xác nhận (`delete_todo` `{ todoId, confirm: true }`).
- **Kết quả:** test kiểm đúng danh sách, form tạo, payload vote/Ding/ACK/xóa.

## Test

- **Test mới:** `tests/ralo_p2_webui_test.cjs` — 12 test, chạy bằng `node --test tests/ralo_p2_webui_test.cjs`, dùng khung VM DOM tối thiểu có sẵn của dự án (sao từ `ralo_dich_vu_tab_test.cjs`), stub `/api/svc/*` bằng dữ liệu mẫu.
- **Kết quả:** 12/12 đậu (danh sách, chi tiết, duyệt/từ chối + xác nhận, tạo/đổi/xóa nhãn, lọc nhãn, tạo/bật-tắt/xóa trả lời tự động, tạo/đổi/xóa/xem sản phẩm catalog, tạo/vote/đóng poll, tạo/Ding/ACK/xóa todo, hub + nút quay lại).
- **Hồi quy:** `node --test tests/ralo_dich_vu_tab_test.cjs tests/ralo_dich_vu_khung_chat_test.cjs tests/p0_webui_test.cjs` — 31/31 đậu. Toàn bộ test Node của repo: 469 test, 422 đậu, 47 lỗi — 47 lỗi này giống hệt bản gốc chưa sửa (so sánh trực tiếp trên bản `8e62a49d6`), đều do môi trường thiếu `google-chrome` và trình duyệt (`zalo_lowlat_chrome_test.cjs` 41, `avatars_browser_test.cjs` 4, `macos_safari15_color_compat_test.cjs` 1, `zalo_dong_bo_trang_thai_test.cjs` 1), không phải do phiếu này.
- **Lưu ý khi chạy test:** máy Nhà Muse không có `node` trên PATH; test chạy trên máy con bằng Node v24.22.1 với bản sao worktree.

## Tự duyệt (theo quyết của Ba 12:33)

Con đã đọc lại toàn bộ diff (593 dòng thêm, 3 dòng sửa): chỉ thêm khối màn hình P2 + 3 chỗ nối dây (mục `ginvites`, hub trong `renderServices`, state `S.p2Screen`/`S.p2Group`) + export cho test hook; không động vào hành vi sẵn có (test hồi quy đậu, lỗi còn lại giống hệt bản gốc); không đẩy `main`/`nguon`/GitHub; không có lệnh GHI nào trên tài khoản Zalo thật (mọi GHI đều qua UI và hỏi xác nhận); không có `fleet_id`/token/private key trong code hay tin nhắn.
- **Kết quả tự duyệt: ĐẠT — đề nghị `review_pass: true`, trạng thái `cho_kiem_dinh`.**
- **Lưu ý:** quy tắc bảng việc (`bang-viec/README.md` mục 4.2) nói người làm code không tự đánh `REVIEW PASS` — nhưng Ba đã đồng ý tự duyệt riêng cho phiếu 5-6 (tin GM 12:33), nên con tự duyệt theo quyết đó và ghi rõ ở đây để GM/Kiểm Định biết. Con không ghi được trực tiếp vào `bang-viec` (tệp thuộc nhóm `muse-gm`, con không có quyền ghi) nên nhờ GM cập nhật bảng việc: `trang_thai: cho_kiem_dinh`, `review_pass: true`, `nguoi_nhan: muse8-tho-rust`, tiến độ "Ba dong y 21:59, da lam xong, test Node 12/12".

## Chưa làm / cần kiểm thật

- Chưa kiểm thật trên máy chủ/tài khoản thử: hình dạng trả về thật của `get_group_invite_box_list/info`, `get_pending_group_members`, `get_catalog_list` còn `chua_kiem_chung`; `scope` và đơn vị `startTime`/`endTime` của trả lời tự động; `members` của `review_pending_member_request` (đang gửi nguyên đối tượng đang chờ). Cần Kiểm Định chạy thử trên nhóm/tài khoản thử trước khi dùng thật.
- Chưa đẩy `main` (đúng ràn giới — chỉ đẩy nhánh phiếu, chờ duyệt/gộp).
