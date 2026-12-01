# Báo cáo tổng kết — RALO-TRIEN-KHAI-1-4

- Phiếu: RALO-TRIEN-KHAI-1-4 (Nhà Muse, Thợ Rust muse3-tho-rust)
- Nhánh: `muse/muse3-tho-rust/RALO-TRIEN-KHAI-1-4`, nền `nguon/ralo-ralo-tich-hop-b145` @ `8e62a49d6`
- Giao: 2026-11-30 23:34:27+07 (đã ack, không ack lại). Phạm vi theo B1 (msg-20261201-cap-nhat-B1-cho-muse3).
- Trạng thái: đã làm xong cả 5 mục (P1-5, P1-6, P1-7, P1-9, P1-10), chờ Kiểm Định soát.

## Commit

| Hash | Nội dung |
| --- | --- |
| f9f9d9524 | P1-10: chia tin theo ngân sách 3.000 byte/tin của Zalo PC |
| 4bedff613 | P1-9: lưu bền dedup cuộc gọi, sống qua khởi động lại |
| 8dd0d4842 | P1-7: action invite_members_v2 (POST /api/group/invite/v2, cmd 12444) |
| 8202e0779 | P1-5 + P1-6 (webui): gửi danh thiếp và thu hồi nhiều tin |
| 3b2fb88d5 | Sửa hồi quy do P1-5/P1-7 gây ra ở test Node |
| 17d028faf | Bỏ 2 unwrap theo tự soát OCR delegate (không đổi hành vi) |

## P1-10 — Chia tin dài theo ngân sách 3.000 byte (commit f9f9d9524)

- `byte_len` theo đúng thuật toán PC `getStringByteLength` (đơn vị UTF-16; 128–2047 +1, 2048–65535 +2, cặp surrogate = 4 byte); `find_index_break` theo đúng `findIndexBreak` của PC (ngắt tại newline/dấu câu, ký tự ngắt tốt nhất trong `,;)!?.` khi ký tự sau là khoảng trắng hoặc cuối chuỗi); `split_text` trả `Vec<TextChunk{text, start}>` (start = vị trí UTF-16 trong tin gốc; phần còn lại trim như PC `getRemainText`); `mentions_for_range`/`styles_for_range` (mention vượt đoạn bị bỏ, style cắt theo biên đoạn).
- `MSG_BYTE_LIMIT=3000`, `MSG_CHECK_THRESHOLD=1500`, `SEND_TEXT_MAX_CHARS=150000`; `send_text` đổi sang trả `Result<Vec<TextPart>, Error>`; handler `send.rs` lưu từng đoạn vào kho (mỗi đoạn một mã tin), trả bản ghi đoạn cuối + `"parts": n` khi n>1; kiểm 150000 ký tự cả ở handler (400 `tin_vuot_150000_ky_tu`) và chat layer.
- **Lệch PC có ghi rõ trong code + commit:** khi không có ký tự ngắt, PC trả threshold 1500 đơn vị UTF-16 (tin 3001 ASCII thành 1500+1501); Ralo dùng ngân sách byte (3000+1) để đúng "3000 byte/đoạn" của phiếu.
- **Lưu ý:** REST giới hạn JSON 64 KiB (`MAX_JSON`, src/rest.rs:35) nên tin 150001 ký tự qua REST bị 413 trước khi tới handler; giới hạn 150000 được kiểm ở tầng chat. Test wire dùng 413 cho trường hợp này.
- Kiểm chứng: unit `split_text_uses_pc_byte_budget`, `split_mentions_and_styles_rebase_per_chunk`; wire `long_text_splits_at_3000_bytes_and_overlong_text_is_rejected_before_sending` (3001 ASCII → 2 lượt /sms 3000+1, history 2 tin; nhóm mention ở đoạn 2: đoạn 1 đi `/api/group/sendmsg`, đoạn 2 đi `/api/group/mention` với mentionInfo pos 0), `send_text_over_150000_chars_fails_before_any_request` (150001 ký tự → lỗi `tin_vuot_150000_ky_tu`, 0 lượt chạm mạng; đúng 150000 thì được gửi).

## P1-9 — Lưu bền dedup cuộc gọi (commit 4bedff613, ưu tiên)

- `CallService` thêm field `dedup_path: PathBuf`; `new_with_trace` nạp `dir/call_event_dedup.json` (danh sách `{key, saved_at}` mili-giây unix), bỏ key quá 120s (`DEDUP_TTL_MS=120_000`), cap 4000 key mới nhất, key nạp lại mang via `"persisted"`; `duplicate()` ghi nguyên tử qua `write_private_atomic` mỗi khi chèn key mới (bỏ qua lỗi ghi); `with_min_ring` (cfg test) cũng cập nhật `dedup_path`.
- KHÔNG bịa lệnh ack needACK (không có bằng chứng PC nào cho lệnh đó).
- Kiểm chứng: test `call_event_dedup_survives_restart_within_120s` (helper `restart_service` dựng lại Chat + CallService cùng root dir và cùng FakeZalo server; event 71 bị drop sau restart, event 72 vẫn qua, key quá 120s — sửa saved_at về quá khứ 130000ms — không bị chặn; file sau restart có 1 key mới).

## P1-7 — Action `invite_members_v2` (commit 8dd0d4842)

- Port bộ đánh giá raw 11 dòng từ commit de6feefdc của -1-3 vào `svc_zca.rs::params()` (chỉ mẫu `"<arg>.replace(/^g/, \"\")"`; ghi chú trong code là trùng với -1-3 để GM gộp).
- Catalog entry `invite_members_v2` (mode template, endpoint `["POST","group","/api/group/invite/v2"]`, args groupId string required / members string[] required / memberTypes number[] optional, params grid raw / members arg / memberTypes arg / imei ctx / clientLang ctx, encrypted, 1 case mẫu g123 + [u1,u2] + [0,0] → body {grid:"123", members, memberTypes, imei:"fake-device", clientLang:"vi"}). Đếm 325→326: svc_actions.txt (chèn đúng dòng 2, giữ cấu trúc 2 dòng), svc_kiem_chung.json (entry mới `"moi_lam"`), svc_tests.rs:15, info_api.rs (total 326, moi_lam 53→54), doc text kiem_svc_catalog.py:401 (325→326).
- PC: v2 = nhiều thành viên (kèm loại) vào MỘT nhóm; multi = MỘT thành viên vào NHIỀU nhóm (cmd 12605); invite đơn cmd 11186. Body v2: `{grid, members, memberTypes, imei, clientLang}` → cmd 12444.
- Kiểm chứng: test `invite_members_v2_sends_exact_pc_params` (POST /api/group/invite/v2 đúng body; không memberTypes vẫn gửi được, key bị lược). **Hồi quy đã sửa ở commit 3b2fb88d5:** 3 test Node trong tests/ralo_dich_vu_tab_test.cjs khẳng định số 325 cũ (test 2/3/4) — đã cập nhật lên 326 / moi_lam 54 / 320 thẻ mặc định.

## P1-5 — Gửi danh thiếp 1-1 + nhóm (commit 8202e0779)

- `Chat::send_contact` (chat.rs): nhóm POST `/api/group/contact` (cmd 11827, grid bỏ tiền tố 'g', visibility 0, imei), 1-1 POST `/api/message/contact` (cmd 11774, toId); body `{qrCodeUrl, oaShortLink, clientId, ttl}` + `gContactId` nếu có, không thì `contactId`. Theo đúng `forwardContactOA` của PC.
- Route POST `/api/thread/{id}/sendcontact` (send.rs, đăng ký rest.rs sau sendlink): validate contact_id/name/avatar/qr_code_url/oa_short_link/g_contact_id là chuỗi, ttl mặc định theo conversation_ttl; bản ghi kind `"contact"`, text = tên, raw.content = `{action:"recommened.user" (đúng lỗi chính tả PC), description: JSON {qrCodeUrl}, params: contact_id, thumb: avatar, title: tên}`.
- Webui: mục "Gửi danh thiếp" trong menu btn-more; dialog chọn liên hệ theo mẫu openForward (nguồn S.friends, tìm kiếm, bấm là gửi); thẻ danh thiếp trong bubbleBody (tên + "Danh thiếp Zalo"); export `openContactDialog` trong `__ZALO_TEST_HOOK__`. Tên hiển thị dùng `displayName(f)` (placeholder trung tính khi chưa có tên — sửa theo test P0-3 ở commit 3b2fb88d5, trước đó dùng `f.name || f.id` bị test cấm fallback ID thô).
- **Lệch convention có ghi rõ:** grid nhóm bỏ tiền tố 'g' theo PC (`getGroupIdFromConversationId`), khác convention truyền nguyên id của send_text/send_link.
- Kiểm chứng: wire `contact_wire_group_and_user_match_pc_forward_contact` (user/group đúng path/body PC, lịch sử có raw.content.action, 400 khi thiếu/sai contact_id hoặc type, không gửi); Node `ralo_1_4_webui_test.cjs` (dialog gửi đúng body, thẻ danh thiếp hiển thị đúng).

## P1-6 — Thu hồi nhiều tin đã chọn, CHỈ webui (commit 8202e0779)

- Nút "Thu hồi" trên `renderSelBar` (app.js:5387), disabled khi không có tin chọn nào thỏa `canUndo` (m._out && raw.msgId && raw.cliMsgId); hàm `undoMulti` lọc canUndo, `uiConfirm`, POST `/api/svc/undo_multi_message` (action hiện có) với `threadBody()` + `msgs:[{msg_id, cli_msg_id}]`, xong đánh dấu `S.recalled` từng tin + `exitSelect()` + toast. Export `undoMulti`, `renderSelBar`, `selectedMsgs` trong test hook.
- **KHÔNG đổi đường gọi** `/api/group/undomulti` hay `/api/message/undomulti` — chưa có bằng chứng trực tiếp, server có thể chấp nhận cả 2 tên (theo B1 D3).

### Đối chiếu PC-vs-Ralo — thu hồi nhiều tin (P1-6, theo B1 D3)

| | Zalo PC (`undoMultiMessage`, pc-compact.js) | Ralo hiện tại (`undo_multi_message`, src/rest/svc_native.rs:1219-1297, dispatch svc.rs:92) |
| --- | --- | --- |
| Nhóm — đường gọi | POST `/api/group/multi_undomsg`, cmd 12116 | POST `/api/group/undomulti` |
| 1-1 — đường gọi | POST `/api/message/multi_undo`, cmd 12115 | POST `/api/message/undomulti` |
| Body nhóm | `{grid, msgs}` | `{grid, msgs, clientId, imei, visibility: 0}` |
| Body 1-1 | `{toid, msgs}` | `{toid, msgs, clientId, imei}` |
| Item trong `msgs` | `{cliMsgId: <id mới>, cliMsgIdUndo: <cliMsgId gốc>, globalMsgId}` | `{globalMsgId, cliMsgId}` (cliMsgId = id gốc) |
| clientId/imei/visibility | KHÔNG có trong body | Có clientId + imei (cả 2 loại); nhóm thêm visibility: 0 |

- Bằng chứng chưa có: chưa chạy thật trên tài khoản thử nên chưa biết server có chấp nhận `/api/group/multi_undomsg` + `/api/message/multi_undo` hay không, và chưa biết server có bắt buộc đúng tên đó hay chấp nhận cả 2 tên (B1 D3 ghi server có thể chấp nhận cả 2). Vì vậy KHÔNG đổi đường gọi trong phiếu này — chỉ thêm UI gọi action hiện có.
- Nếu Kiểm Định/GM chạy sống và thấy server từ chối `undomulti` thì sửa `svc_native.rs:1260/1263` sang `multi_undomsg`/`multi_undo` + đổi item msgs sang dạng PC (`cliMsgId` mới + `cliMsgIdUndo` gốc + `globalMsgId`, bỏ clientId/imei/visibility) — đã ghi rõ vị trí, không cần soát lại toàn bộ.

## Tự soát OCR delegate

- `ocr delegate preview --from 8e62a49d6 --to HEAD`: 16 file / 12 reviewable / 4 excluded (3 file test `default_path` + `svc_actions.txt` `unsupported_ext`); +1356/−37 dòng.
- `ocr delegate rule --from 8e62a49d6 <12 file reviewable>`: đọc 229 dòng rule (Rust / JSON / JS / Python), tự soát toàn bộ diff theo rule.
- Kết quả: **0 critical/high/medium**. 2 low duy nhất là 2 `unwrap()` trong code mới (ghi dedup `to_vec(...).unwrap()`, description danh thiếp `to_string(...).unwrap()`) — đã sửa ở commit 17d028faf (không đổi hành vi: ghi chỉ khi `to_vec` Ok; description dùng `Value::to_string()` vốn không fail, chuỗi JSON ra giống hệt). Các unwrap còn lại trong diff đều an toàn theo rule: `unwrap_or`/`unwrap_or_default`, unwrap sau khi đã validate (text() trong handler sau vòng kiểm tra key), unwrap trong test, hoặc `coerce(...)?` đã bảo đảm bool trước khi `.as_bool().unwrap()` (arm `bool01` port từ -1-3).
- Ghi chú JS: dialog danh thiếp dùng 1 inline style tĩnh cho dòng "Chưa có liên hệ nào" — cùng kiểu với code sẵn có trong file (renderMsgs dùng `style: "margin:auto"`), không phải style động; `sendContact`/`undoMulti` await `api()` không try/catch — cùng mẫu với `undoMsg`/`sendRaw` sẵn có (`api()` trả `{error}` khi lỗi HTTP; chỉ throw khi 401 thiếu đăng nhập app / 423 khóa riêng tư, đúng hành vi chung của app).

## Kiểm chứng tổng

- `cargo test --lib` toàn bộ: **616 passed / 61 failed (677 test, 2243s)** trên HEAD cuối 17d028faf. Nền trước P1-5/P1-6 (code tới commit 8dd0d4842): 621 passed / 55 failed (676 test, 1605s). Chênh lệch ròng +6 fail, NHƯNG 9 fail chỉ có ở lần chạy cuối đều là flaky do chạy song song, đã chứng minh bằng chạy lại tuần tự: `rest::send_tests -- --test-threads=1` 9/9 xanh (gồm cả 4 test send_tests fail), `sticker_detail_endpoint_validates_and_normalizes` 1/1 xanh, `rest::svc_tests -- --test-threads=1` 35/35 xanh (gồm catalog_auth, get_noised_ids, oracle, dynamic_zca). Cả 9 đều fail ở cùng một mẫu: assert `state.calls.is_empty()` nhưng tác vụ nền `bu_da_doc` (get-last-msgs) xen vào đúng cửa sổ assert — do suite sửa -1-3 chạy song song trên cùng máy (1,5 CPU chia sẻ) từ 08:27, làm suite cuối chậm 2243s so với nền 1605s; 3 fail ở nền lần này lại pass (flaky chiều ngược). Trừ 9 flaky thì còn 52 fail sandbox đã biết, khớp nhóm nền (UDP "Operation not permitted"/"fake relay timeout", DNS, socket, timing). **Kết luận: không hồi quy do mã phiếu gây ra.**
- `node --test tests/*.cjs`: **461 test, 415 passed / 46 failed** (khớp nền -1-3: 415/46). 46 fail = 45 thiếu Chrome (`spawn google-chrome ENOENT`) + 1 lỗi JS cũ có sẵn (`syncMacVideoWindow is not defined` ở renderCallCard, tests/zalo_dong_bo_trang_thai_test.cjs:227). Test mới `tests/ralo_1_4_webui_test.cjs` 4/4 passed.
- `python3 tests/contract/kiem_addon_ci.py`: **PASS** (`ADDON_CI_CHECK_OK=1; VERSION=0.2.17; WORKFLOWS=6`).
- `cargo check --all-targets`: **exit 0** (12 warning có sẵn từ trước, không warning mới).
- `git diff --check`: sạch (đã chạy trước mỗi commit).
- Phạm vi test Rust theo phiếu: `cargo test --lib contact_wire_group_and_user` 1 passed; `call_event_dedup_survives_restart_within_120s` passed; `invite_members_v2_sends_exact_pc_params` passed; các test P1-10 (split_text / long_text_splits / send_text_over_150000) passed.

## Điểm chưa kiểm (cần GM/Kiểm Định chạy trên tài khoản thử)

- Gửi danh thiếp thật (1-1 + nhóm): server có trả đúng bản ghi MSG_CONTACT không, điện thoại có hiện thẻ danh thiếp không; `qr_code_url`/`oa_short_link` thật lấy từ liên hệ (hiện handler nhận từ client, webui gửi chuỗi rỗng khi liên hệ không có).
- Thu hồi nhiều tin thật: server có chấp nhận `undomulti` hiện tại không; nếu không thì cần đổi sang `multi_undomsg`/`multi_undo` theo bảng đối chiếu trên.
- Invite members v2 thật (cmd 12444): server có nhận grid/members/memberTypes không.
- Dedup cuộc gọi sau restart thật (khởi động lại app, kiểm event trùng không xử lý lại).
- Chia tin dài thật: tin >3000 byte gửi qua điện thoại có hiện đủ các đoạn, mention/style có đúng vị trí không.
- Giá trị `topic.type` khi unpin, ngữ nghĩa v2-vs-v1, phản hồi sự kiện thật, trường hồ sơ thật (đã ghi ở -1-3, vẫn chưa kiểm).

## Tin đã báo GM (hotbox, đã kiểm cả inbox lẫn outbox)

- Commit đầu: `20261201T074409Z-muse3-tho-rust-msg-20261201-first-commit-RALO-TRIEN-KHAI-1-4.json`, nội dung 2026-12-01T14:44:09+07:00 — INBOX_OK + OUTBOX_SERVER_OK + SAME_CONTENT.
- Xong P1-5/P1-6: `20261201T080100Z-muse3-tho-rust-msg-20261201-done-P1-5-P1-6-RALO-TRIEN-KHAI-1-4.json`, nội dung 2026-12-01T15:01:00+07:00 — INBOX_OK + OUTBOX_SERVER_OK + SAME_CONTENT.
- Báo xong phiếu: `msg-20261201-done-RALO-TRIEN-KHAI-1-4`, gửi ngay sau khi push và kiểm trực tiếp đầu nhánh trên kho (tên file theo giờ UTC lúc gửi, kiểm cả inbox GM lẫn outbox).
