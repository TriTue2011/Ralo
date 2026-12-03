# RALO-TRIEN-KHAI-1-B4 — Cursor và idempotency nhận sự kiện (Codex B4), gắn P1-9

## KẾT QUẢ

Đã làm xong cả ba phần của phiếu trên nhánh `muse/muse3-tho-rust/RALO-TRIEN-KHAI-1-B4`: WS consumer lưu cursor sau ingress thành công (cùng store/cùng tài khoản như poll), dedup cuộc gọi lưu bền có ranh giới commit (tái dùng P1-9 đã REVIEW PASS), và event trùng vẫn có cơ hội được ACK trước khi dedup chặn tác động trạng thái (mock sink, transport ACK chưa mapping nên production không gửi gì và không bịa command 423); chờ Kiểm Định soát.

## Phạm vi và căn cứ

- Phiếu: `/srv/nha-muse/bang-viec/RALO-TRIEN-KHAI-1-B4.json` (nền `nguon/ralo-ralo-tich-hop-b145`, đầu `8e62a49d6`).
- Nguồn: `codex-muse/muse-gui-ban-day-du-bo-sung.md` §4 B4 (dòng 219) và `LIM:187-210` trong `codex-muse/ralo-thong-tin-apk-codex.md` (nhánh `origin/muse/muse1-gm/codex-gui-ban-day-du-bo-sung`).
- Điều LIM chứng minh được, đã đối chiếu trực tiếp trong mã nền:
  - Poll lưu cursor sau ingress thành công (`src/zalo/poll.rs:171` trong `Poller::run`), còn WS consumer thì không (`src/receive.rs:394` cũ chỉ gọi `ingress.handle_from(data, "ws")`, không chạm cursor) — đây là khác biệt mã B4 sửa.
  - PC websocket có cơ chế con trỏ hàng đợi `CTRL_PUSH_CTRL=601`, `CTRL_PULL_CTRL=603`, nhận `queueStatus/lastActionId`, lưu ID sau tiêu thụ rồi request offline bằng `{first,reqId,lastId,preIds}`; Ralo chưa có `preIds` ở đâu trong mã (grep toàn `src/` = 0 kết quả) — B4 không bịa `preIds` vào khung WS, chỉ cho WS và poll dùng chung `CursorStore`/`sync_cursor.json` để lần poll/reconnect sau dùng đúng con trỏ WS đã lưu.
  - Android đọc `needACK` vào `sFX` và gọi ACK **trước** khi chuyển sự kiện sang bộ xử lý trạng thái; bảng LIM §6: Ringing→407, Answer ACK→408, End call→409, Switch-to-video→412. Ralo trước đây giữ `raw` nhưng chưa trích cờ (`src/calls/service.rs:292` cũ).
  - ACK 423 là payload 12 byte qua socket native (`com/zing/zalo/j/g.java:714`), khác HTTP `answerack`; không có bằng chứng endpoint `/ack` và không được nhét body nhị phân mobile vào JSON websocket `ws::encode(423, ...)` — B4 không gửi 423.

## Ba quyết định (luật chung mục 2)

1. **Khuôn mẫu**: `Poller::run` (`src/zalo/poll.rs`) — cập nhật + lưu cursor sau ingress thành công, chỉ khi cursor đổi, lỗi lưu thì không tăng con trỏ trong bộ nhớ; `CursorStore` (`src/zalo/cursor.rs`) — cùng store/cùng uid; `CallService::duplicate` + P1-9 (`dir/call_event_dedup.json`, ghi nguyên tử, TTL 120 s, cap 4000).
2. **Hợp đồng giao diện**:
   - WS consumer: sau `ingress.handle_from(data, "ws")` Ok thì cập nhật cursor kênh tương ứng (Ctrl nếu `_ws_cmd` ∈ {601, 602, 603}, còn lại Msg) từ cùng batch data rồi lưu qua cùng `CursorStore` + uid như poll; ingress lỗi thì KHÔNG động cursor; lỗi lưu thì giữ con trỏ cũ (không tăng vượt event chưa xử lý).
   - `CallEvent` thêm `need_ack: bool` (parse từ `needACK`/`needAck`/`sFX`) và `ack_command: Option<u64>` theo bảng LIM §6: `request`→407, `answerack`→408, `end`/`endcall`/`groupend`/`groupendcall`→409, `audiotovideo`/`requestaudio2video`→412; chỉ 4 cặp này, không mở rộng sang cancel/hold (LIM: chưa thấy nhánh `sFX==1` gọi 423 tương ứng).
   - `CallService` thêm sink ACK inject được (`set_ack_sink`, mặc định None = transport chưa mapping, production không gửi gì, chỉ ghi trace `ack_unmapped`). `handle_batch_from` gọi sink TRƯỚC `duplicate()` với mọi event đã mapping — event trùng vẫn có cơ hội ACK trước khi chặn tác động trạng thái; sink chỉ nhận `(event, command)`, không tự quyết whitelist.
   - Ghi rõ: 408/412 dùng "call ID hiện tại" theo LIM (không phải pkX của event) — chi tiết cho transport thật sau này; mock sink chỉ quan sát.
3. **Điểm đấu nối**: WS consumer trong `src/receive.rs` (`SyncCoordinator::spawn_ws`); `parse_events` + `handle_batch_from` trong `src/calls/service.rs`. Không đổi `poll.rs`, `cursor.rs`, `ingress.rs`, `ws.rs`; không sửa code -1-4 (P1-9 lấy bằng cherry-pick commit `4bedff613`).

## Đã làm gì (commit)

| Commit | Nội dung |
|---|---|
| `6e03a54b2` | Cherry-pick đúng P1-9 của phiếu -1-4 (đã REVIEW PASS, đóng 17:15+07): `EventDedup` lưu bền `dir/call_event_dedup.json`, nạp lại khi khởi tạo `CallService`, bỏ key quá 120 s, ghi nguyên tử qua `write_private_atomic` mỗi khi chèn key mới. Không sửa code -1-4. |
| `37e6e9a5f` | Lõi B4: WS consumer lưu cursor sau ingress thành công + `CallEvent.need_ack`/`ack_command` + sink ACK gọi trước `duplicate()` + 4 test mới (đỏ-trước-xanh). |
| (báo cáo) | Báo cáo tổng kết này. |

Chi tiết lõi B4 (commit `37e6e9a5f`):

- `src/receive.rs` — hàm mới `ws_cursor_channel(data)` (Ctrl nếu `_ws_cmd` ∈ {601, 602, 603}, còn lại Msg) và consumer trong `spawn_ws`: nạp 2 con trỏ Msg/Ctrl từ cùng `CursorStore` + uid như poll, sau `ingress.handle_from(data.clone(), "ws")` Ok thì `next.update(&data)`, chỉ lưu khi `next != cursor` (qua `spawn_blocking`, giống poll), lưu lỗi thì giữ con trỏ cũ và ghi `last_error = "khong_luu_duoc_cursor_ws"`; ingress lỗi thì `continue` không động cursor. Ranh giới commit: dedup bền được ghi trong `handle_batch_from` (lúc ingress) → cursor bền được ghi sau khi ingress trả Ok; crash ở giữa thì lần giao lại bị dedup bền chặn, rồi cursor mới tăng — không mất event, không tăng vượt event chưa xử lý.
- `src/calls/service.rs` — `CallEvent` thêm `need_ack` + `ack_command`; hàm mới `ack_command_for()` + `parse_bool_flag()`; `parse_events` trích cờ từ các lớp payload (`field(&layers, &["needACK", "needAck", "sFX"])`); `CallService` thêm field `ack_sink` + `set_ack_sink()` + `maybe_ack()`; `handle_batch_from` gọi `maybe_ack()` ở đầu vòng xử lý mỗi event, trước `duplicate()`.
- Lưu ý trung thực: ánh xạ `request`→407 (Ringing) theo bảng LIM §6, chưa có capture PC/Ralo trực tiếp chứng minh "request" Ralo = sự kiện Ringing Android — ghi rõ trong comment mã và mục chưa kiểm; vì production chưa có sink nên ánh xạ sai (nếu có) cũng không gửi gì ra ngoài.

## Kiểm chứng (số thật)

Phiếu này không chuyển đơn vị mới bằng rust-anything (không có đơn vị Python nào để chuyển; thay đổi là hành vi Rust sẵn có: cursor + dedup + thứ tự ACK), nên không có gate rust-anything; kiểm chứng bằng `cargo test` + contract + OCR delegate như phiếu dặn, ghi rõ ở đây.

### Test đỏ-trước-xanh (test mới, 4 test)

- ACK test: viết trước, chạy `cargo test --lib b4_` → biên dịch lỗi `E0599: no method named 'set_ack_sink'` (đỏ đúng chỗ thiếu API), sau khi code thì xanh.
- WS cursor test: viết trước (chỉ dùng API sẵn có) — chưa chạy riêng ở trạng thái đỏ vì cùng binary test với ACK test nên bị chặn biên dịch; sau khi code thì xanh, và đã kiểm độc lập bằng cách revert tạm logic cursor: vô hiệu hoá `next.update(&data)` trong `spawn_ws` → `b4_ws_consumer_saves_cursor_after_successful_ingress_per_channel` FAIL đúng (1 passed / 1 failed; test store hỏng vẫn pass theo thiết kế vì nó khẳng định cursor KHÔNG tăng), khôi phục dòng đó → 2/2 passed; `cargo test --lib b4_` 12/12.

| Test mới | Kết quả |
|---|---|
| `b4_duplicate_event_with_need_ack_still_gets_ack_before_dedup_blocks_state` | passed — request+sFX=1 giao 3 lần (WS, ctrl_poll, WS) → ACK 407 đúng 3 lần, cuộc gọi tạo 1 lần, webhook `call.incoming` 1 lần; answerack→408, endcall→409, audiotovideo→412 mỗi cái ACK 2 lần; busy có sFX=1 không ACK; request không cờ không ACK nhưng vẫn tạo cuộc gọi; `needACK=1` ACK, `sFX=0` không ACK |
| `b4_duplicate_event_still_gets_ack_after_restart_while_durable_dedup_blocks_state` | passed — sau restart (service mới, cùng dir) event trùng vẫn ACK 1 lần, dedup bền chặn tạo cuộc gọi (0 call) |
| `b4_ws_consumer_saves_cursor_after_successful_ingress_per_channel` | passed — frame WS 501 có `lastActionId=700001` + tin nhắn → cursor Msg = 700001 và tin được lưu; frame 601 có `queueStatus` + `lastActionId=700002` → cursor Ctrl = 700002; mở lại store mới vẫn đọc đúng 2 giá trị, tài khoản khác vẫn về mặc định |
| `b4_ws_consumer_does_not_advance_cursor_when_cursor_store_is_corrupt` | passed — tệp `sync_cursor.json` hỏng: tin vẫn được lưu qua ingress nhưng bytes tệp cursor giữ nguyên |

### Phạm vi phiếu (Rust)

- `cargo test --lib b4_`: **12 passed, 0 failed** (4 test mới + 8 test `b4_5` có sẵn).
- `cargo test --lib calls::`: nhánh **161 passed / 40 failed**; nền `8e62a49d6` (worktree tạm `B4-NEN-TMP`) **158 passed / 40 failed** — danh sách 40 fail giống hệt nhau (diff chỉ khác dòng tổng kết), +3 pass là 2 test ACK mới + 1 test dedup P1-9 từ cherry-pick. 40 fail đều đã có sẵn ở nền, toàn bộ do sandbox chặn UDP (`Operation not permitted` khi gửi UDP ra relay, vd test `b35_incoming_signaling_order...` fail với `BadGatewayDiag("khong_chon_duoc_relay")`) và DNS — không liên quan code B4.
- `cargo test --lib receive::`: **17 passed, 0 failed**.
- `cargo test --lib zalo::`: nhánh **165 passed / 5 failed**; nền **165 passed / 5 failed** — cùng 5 fail `phone_sync` có sẵn ở nền. Một lượt chạy lại trên nhánh cho 164/6 (thêm `ws_stops_when_events_receiver_is_dropped...` fail 1 lần); chạy riêng test đó 3 lần đều xanh → flaky do tải suite, `ws.rs` không đổi trong phiếu này.

### Toàn bộ `cargo test --lib`

- Nhánh: **620 passed / 55 failed** (675 test, 1404.98 s). Nền `8e62a49d6` (worktree tạm `B4-NEN-TMP`, chạy lại đầy đủ trong lượt hoàn tất): **618 passed / 52 failed** (670 test, 1324.59 s).
- Diff danh sách fail (file `b4-fail-branch.txt` / `b4-fail-baseline.txt` trong `~/workspace/nha-muse/`): **52 fail chung** — toàn bộ fail của nền đều có mặt trên nhánh, không thiếu fail nào; **3 fail chỉ có trên nhánh**, đều là flaky do tải khi chạy full suite trên máy 1.5 CPU, chạy lại riêng từng test đều PASS:
  - `calls::service::signaling_tests::incoming_call_and_video_request_resolve_contact_name_and_status` — fail `Option::unwrap() on None` (dây chuyền do relay UDP bị chặn dưới tải); chạy riêng PASS (0.37 s).
  - `calls::udp::tests::local_mic_wav_loops_within_configured_root` — fail `Elapsed(())` timeout; chạy riêng PASS (0.40 s).
  - `calls::udp::tests::start_and_stop_many_calls_release_socket_tasks_and_shared_state` — fail `Address already in use` (cổng UDP bị test khác giữ trong lúc chạy song song); chạy riêng PASS (0.78 s).
- 52 fail chung: 6 signaling relay (`Operation not permitted` gửi UDP ra relay) + 1 DNS (`dns_cache_khong_nho_loi`, sandbox DNS) + ~34 UDP (`WouldBlock`/timeout fake relay) + 4 `rest::call_tests` (`WouldBlock`) + 2 `p0_b1_tests` (`WouldBlock`) + 5 `phone_sync` + 1 QR flaky (`add_secondary_account_qr_receives_ws_601_transfer...`, chạy riêng PASS 20.26 s). Tất cả đều là lỗi sandbox đã biết, không liên quan code B4 (không test `svc_*`/`b4_*` nào fail; không fail nào chạm `receive.rs`/`service.rs` ngoài các test relay/UDP vốn đã fail ở nền).
- Kết luận: không hồi quy do mã B4; +5 test mới so với nền (4 test B4 + 1 test dedup P1-9 từ cherry-pick) đều xanh, +2 passed ròng là test mới, +3 failed chỉ là flaky tải.

### Node / contract / check

- `node --test tests/*.cjs`: **457 test, 411 passed / 46 failed** — khớp đúng số nền (45 thiếu Chrome `spawn google-chrome ENOENT` + 1 lỗi JS cũ `syncMacVideoWindow is not defined`), không hồi quy. (Số 457 là số của nền `8e62a49d6`; nhánh -1-4 có 461 vì thêm file test webui riêng của phiếu đó, không thuộc nền này.)
- Contract `tests/contract/kiem_addon_ci.py`: **PASS** (`ADDON_CI_CHECK_OK=1; VERSION=0.2.17; WORKFLOWS=6`, exit 0).
- Contract `tests/contract/kiem_svc_catalog.py`: **không chạy được trên cả nhánh lẫn nền** (lỗi `FileNotFoundError: tham-khao/python-app/ha_zalo_call/catalog.json` — file tham chiếu không có trong worktree nào; đã kiểm giống hệt trên `B4-NEN-TMP`, exit 1) — lỗi có sẵn từ trước, không phải hồi quy B4 (B4 không chạm code catalog).
- `cargo check --all-targets`: exit 0, 12 warning (đếm bằng `grep -c "^warning"` = 18 dòng như nền). 2 warning chạm file B4 sửa đều có sẵn ở nền, chỉ lệch số dòng do B4 thêm dòng: `src/calls/service.rs:1091` `fetch_update` deprecated = cùng cảnh báo ở `service.rs:992` trên nền (cùng dòng code `CALL_COUNTER.fetch_update`); `src/receive.rs:284` biến không cần `mut` = cùng cảnh báo ở `receive.rs:277` trên nền (cùng dòng `let mut worker = worker_arc.lock().unwrap();`). Không warning mới do B4.
- `git diff --check`: sạch.

## Tự soát OCR

- `ocr delegate preview --from 8e62a49d6 --to HEAD`: **3 file total / 2 reviewable** (+454/-5): `src/calls/service.rs` +103/-4, `src/receive.rs` +215/-1, `src/calls/signaling_tests.rs` +136/-0 (excluded: default_path). Đã đọc tay đủ 3/3 file.
- `ocr delegate rule` cho 2 file reviewable chỉ trả về danh sách rule (không có finding tự động); tự soát theo rule: **0 critical / 0 high / 0 medium**. Ghi chú: `serde_json::to_vec(&entries).unwrap()` trong `duplicate()` là code P1-9 cherry-pick từ -1-4 (đã REVIEW PASS), không phải code B4 mới; `Value` luôn serialize được nên không đổi. Không sửa ngoài phạm vi.
- 2 low còn lại (không sửa, ghi rõ lý do): (1) `maybe_ack` giữ guard `ack_sink` Mutex trong lúc gọi sink — production sink là None (không gọi gì), sink test chỉ ghi vào Vec riêng, không re-enter `set_ack_sink`, nên không deadlock được ở cấu hình hiện tại; chỉ thành rủi ro nếu transport thật sau này gọi lại `set_ack_sink` từ trong sink — lúc đó sửa bằng cách clone Arc ra trước rồi mới gọi. (2) `parse_bool_flag` không nhận `needACK=1.0` dạng float (chỉ nhận 1 nguyên / "1" / true) — server gửi số nguyên theo LIM, ngoài phạm vi vẫn ghi nhận.

## Chưa kiểm + lý do

- **Kiểm sống trên tài khoản thử/thật**: chưa kiểm — con không có tài khoản thử, không dùng tài khoản thật. Cần GM/Kiểm Định chạy trên tài khoản thử: (1) kết nối WS thật, nhận tin qua WS rồi ngắt/reconnect, đối chiếu `sync_cursor.json` trước/sau và xem poll sau có dùng đúng con trỏ WS đã lưu không (không bị giao lại tin đã nhận qua WS); (2) gửi trùng event cuộc gọi qua WS + ctrl-poll, xem server có ngừng phát lại sau khi client ACK không — bước này hiện chưa làm được vì transport ACK 423 chưa mapping (cần capture PC thật trước).
- **Ánh xạ `request`→407**: chưa có capture PC/Ralo trực tiếp chứng minh "request" Ralo = sự kiện Ringing Android trong bảng LIM §6; chỉ là ánh xạ theo bảng, production chưa gửi gì nên chưa có rủi ro, nhưng KHÔNG được bật transport thật chỉ dựa vào ánh xạ này.
- **ACK 423 thật**: chưa mapping transport (đường socket native, payload 12 byte little-endian `receiverID|callId|command`, command 423) — để nghiên cứu, không bịa; cần capture PC đã cho phép, cục bộ, đã bỏ dữ liệu nhạy cảm (theo ma trận kiểm LIM mục 4).
- **Crash thật tại ranh giới ghi**: chỉ kiểm bằng mock/restart trong test (service mới cùng dir, store hỏng) — không crash tiến trình thật; ranh giới commit đã lập luận ở trên (dedup ghi trong ingress → cursor ghi sau ingress Ok).
- **ID lớn / clock skew**: dedup key dùng `call_id: u32` và `saved_at` mili-giây unix như P1-9; `lastActionId` giữ dạng chuỗi trong `Cursor` (không ép float) như mã sẵn có — chưa kiểm với ID vượt `u32` vì Ralo đã giới hạn `call_id` ở `u32` từ trước, ngoài phạm vi phiếu.

## Quy trình kiểm sống đề nghị cho GM/Kiểm Định (tài khoản thử)

1. Đăng nhập tài khoản thử trên Ralo, mở WS, nhận 1 tin nhắn qua WS; kiểm `sync_cursor.json` kênh Msg tăng `lastActionId` đúng giá trị frame WS; ngắt WS, chờ poll Msg chạy, kiểm poll dùng `params` bắt đầu bằng giá trị đó (không giao lại tin đã nhận).
2. Nhận 1 event control qua WS (frame 601/603 nếu server gửi), kiểm cursor kênh Ctrl tăng riêng, không lẫn sang kênh Msg.
3. Gửi trùng 1 event cuộc gọi (request có cờ needACK, nếu server gửi) qua WS rồi ctrl-poll; kiểm trace có `ack_unmapped` (vì transport chưa mapping) và cuộc gọi chỉ tạo 1 lần.
4. Khi có capture PC thật: đối chiếu event nào mang `needACK`/`sFX`, command ACK tương ứng, và xác nhận ánh xạ `request`→407 trước khi giao phiếu transport ACK thật.

## Báo cáo cho GM

- Commit đầu `6e03a54b2`: đã báo GM qua hotbox `msg-20261201-first-commit-RALO-TRIEN-KHAI-1-B4` lúc 17:29:24+07 (md5 khớp inbox GM + outbox).
- Tiến độ lõi `37e6e9a5f`: đã báo GM qua hotbox `msg-20261201-progress-RALO-TRIEN-KHAI-1-B4` lúc 17:41:42+07 (md5 khớp inbox GM + outbox).
- Xong phiếu: đã báo GM qua hotbox `msg-20261201-done-RALO-TRIEN-KHAI-1-B4` lúc 19:22:00+07; md5 đã kiểm khớp inbox GM + outbox: `86d9632caa119effac86929d2c8bdd56`.
