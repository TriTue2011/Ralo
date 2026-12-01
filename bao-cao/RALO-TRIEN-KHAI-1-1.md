# [RALO-TRIEN-KHAI-1-1] Sửa lỗi gọi đến P0: ghi vết baseline, ghim relay, spTcp/IPv6, A/B platform, codec/SRTP/GCC, tắt rescue mặc định, serverAddr pc

- **Phiếu:** `RALO-TRIEN-KHAI-1-1` (phiếu cha `RALO-TRIEN-KHAI-1`, vòng 1, mức P0 — kế hoạch `RALO-TONG-HOP` mục 2).
- **Nhánh:** `muse/muse3-tho-rust/RALO-TRIEN-KHAI-1-1`, từ `nguon/ralo-ralo-tich-hop-b145` (đầu `8e62a49d6`).
- **Người làm:** `muse3-tho-rust` (Thợ Rust). **Người giao:** `muse1-gm`. **Người soát:** `muse6-kiem-dinh`.
- **Trạng thái:** đã làm xong, chờ Kiểm Định soát (xem mục Kiểm chứng).
- **Commit:** `b254e5dd0` (P0-0/P0-2/P0-3/P0-4/P0-7), `9b015131a` (P0-1/P0-5), `9244430cd` (P0-4 chặn ép khóa SRTP khi offer 0), `348fb8aca` (P0-0/P0-4 nối `answer_with` + test + tài liệu) — sẽ push, đầu nhánh trên kho sẽ kiểm trực tiếp sau khi push.

## 3 quyết định chốt trước dòng code đầu tiên

1. **Khuôn mẫu:** sửa phẫu thuật, giữ nguyên chữ ký hàm public hiện có; thêm hàm mới có hậu tố `_with` và struct `ExtendOptions` cho các công tắc A/B để test gọi trực tiếp không cần biến môi trường; đọc biến môi trường chỉ ở lớp biên (`from_env` tại `answer_with`). Không thêm crate mới (hash dùng `auth::digest` đã có).
2. **Hợp đồng giao diện:** answer JSON 11303 mặc định giữ nguyên hình dạng, chỉ đổi giá trị theo P0-2/P0-4 (`spTcp=0`, không còn key `rtpIPv6`/`rtcpIPv6`, `serverAddr=[{"rtp","rtcp"}]`, codec là tuple offered đã thương lượng — mặc định Opus/16kHz/mono/PT112/20ms — không còn `"\n"` sau codec/extendData, `srtpMode` theo offer, offer 0 thì worker và answer cùng 0). `native_extend`/`extend` giữ chữ ký; hành vi mặc định giữ `platform:2`, GCC như cũ; A/B qua `ExtendOptions { omit_platform, gcc_off }` đọc từ `ZALO_PC_INCOMING_NO_PLATFORM=1` / `ZALO_PC_INCOMING_GCC_OFF=1` (mặc định 0/tắt). Stage trace mới `answer_payload`, `codec_negotiated`, `crypto_mode`, `relay_registration`; `relay_selected` và `answer11303` cùng tuple `(sid8, role, selected RTP/RTCP)` — session/key chỉ hash SHA-256 rút gọn 8 ký tự hex, không ghi IP thô (dùng `safe_relay_addr`), không ghi khóa. Worker: init sớm tối đa 3 backup cho callee (`ZALO_PC_INCOMING_INIT_BACKUPS`, mặc định 3, chặn ≤3); ACK backup không tự thay relay chính khi relay chính chưa dropped; chỉ follow relay có media peer hợp lệ và chưa có first media.
3. **Điểm đấu nối:** `src/calls/relay.rs` (`native_extend`/`extend`, `negotiate_codec`, `negotiate_srtp_mode`, `ExtendOptions`); `src/calls/service.rs` (`answer_with`/`experimental_answer` — stage mới, đóng băng tuple relay sau `relay_selected`, bỏ `"\n"`, chặn ép khóa khi offer 0); `src/calls/udp.rs` (`UdpConfig::incoming_init_backups`, `Worker::run` số lượng init, `receive()` điều kiện chọn relay khi ACK, `phone_received`); `src/calls/trace.rs` (đăng ký stage mới + token sanitize); `src/calls/media.rs` (trait `phone_received`); `src/calls/p2p.rs` (`advertise` bỏ 2 key dư); tài liệu/biến mới: `docker-compose.yml`, `README.md`, `docs/HOP-DONG.md`, `addon/zalo-rs` config/DOCS, `docker/entrypoint.sh`.

## P0-0 — Ghi vết baseline (làm trước)

- **Tệp:** `src/calls/trace.rs`, `src/calls/service.rs`, `src/calls/relay.rs`.
- **Thay đổi:**
  - `trace.rs`: đăng ký stage mới `answer_payload`, `codec_negotiated`, `crypto_mode`, `relay_registration` trong `safe_stage`; thêm token sanitize: `selected_idx`, `joined`, `platform`, `packet_mode`, `gcc_mode`, `gcc_audio`, `gcc_svlr`, `sp_tcp`, `tp_type`, `codec_pt`, `codec_rate`, `codec_ch`, `codec_ptime`, `extend_servers`, `codec_len`, `extend_keys` (tối đa 512 ký tự), `sid8` (8 hex), `codec_name`, `platform_type`, `extend_p2p`.
  - `relay.rs`: `session_hash8` — 8 ký tự hex đầu của SHA-256 session (qua `auth::digest`); `CodecTuple` + `parse_codec_tuple`.
  - `service.rs` (`experimental_answer`): ghi 3 stage từ đúng body 11303 đã gửi — `answer_payload` (platform/packetMode/srtpMode/gccMode/gccAudio/gccSVLR/spTcp/tpType, số relay, codec tuple, `sid8`, `extend_keys`, `codec_len`), `codec_negotiated` (`codec_name=opus/16000/1`, pt/rate/ch/ptime), `crypto_mode` (`srtp_mode`, `sid8`, `session_len`); ghi vết `answer11303` mở rộng thêm `sid8`, `codec_len`, `extend_keys`, `extend_p2p`, `extend_servers`.
  - `service.rs` (`start_media`): sau `send_init` thành công, ghi `relay_registration` (role, RTP/RTCP qua `safe_relay_addr`, `sid8`, số backup, `has_srtp`).
  - `service.rs` (`answer_with`, 4 ghi vết `relay_selected` — lần đầu + fallback, cả hai dạng `ok`/`immediate`): thêm `sid8` để `relay_selected` và `answer11303` cùng tuple `(sid8, role, selected RTP/RTCP)`.
- **Test:** `src/calls/trace.rs::p0_answer_payload_stages_and_tokens_survive_sanitize_without_secrets` (stage + token sống sót sau sanitize, không lộ secret); `src/calls/service.rs::signaling_tests::p0_answer_body_negotiates_codec_without_newline_and_records_payload_stages` (xem P0-4).
- **Kết quả:** xem mục Kiểm chứng.

## P0-1 — Ghim relay đã answer

- **Tệp:** `src/calls/udp.rs`, `src/calls/media.rs`.
- **Thay đổi:**
  - `UdpConfig::incoming_init_backups` (mặc định 3, chặn ≤3, đọc từ `ZALO_PC_INCOMING_INIT_BACKUPS`); hàm thuần `incoming_init_count(relays, init_all_relays, caller, backups)` — caller hoặc `init_all_relays` thì init hết, callee thì `1 + backups` (chặn theo số relay thực có); `Worker::run` dùng hàm này ở cả hai chỗ đếm (vòng probe và vòng setup init).
  - `receive()`: điều kiện chọn relay khi ACK — backup ACK chỉ được chọn khi `i == selected`, hoặc role Caller, hoặc relay chính đã dropped; relay chính chưa dropped thì backup ACK không giành `relay_selected`.
  - `follow()`: chỉ theo relay đã join khi chính chưa có first media; sau khi đổi, đồng bộ lựa chọn về service qua `relay_selected.send_replace(...)` để answer đóng băng cùng tuple; đường experiment==0 của `answer_with` đã ghi đè `relay.rtp/rtcp_address` bằng endpoint đã chọn trước khi dựng body cuối.
  - `phone_received`: cờ `AtomicBool` trong `Shared`, đặt khi `FirstPhonePacket` (cả đường audio và đường video `video_frames`); trait `MediaTransport::phone_received` mặc định `false` (`src/calls/media.rs`).
- **Test:**
  - `src/calls/udp_tests.rs::incoming_init_backups_three_initializes_four_but_keeps_event_relay_selected` + `incoming_init_backups_zero_keeps_single_init` (port từ nhánh cứu `531dd2a5`, không kèm vòng cứu): init 4 relay khi backups=3 (backup ACK trước chính không giành `relay_selected`); backups=0 chỉ init 1. **Chưa kiểm được tại máy con** — sandbox chặn UDP (`sendto` trên 127.0.0.1 trả `PermissionError: Operation not permitted`); cả hai test fail đúng chỗ `fake relay timeout`, giống hệt các test UDP có sẵn (vd `caller_callee_init_ping_hold_release_and_goodbye` cũng fail y hệt). Cần Kiểm Định/CI chạy lại ở môi trường cho UDP.
  - `src/calls/udp_tests.rs::incoming_init_count_caps_early_backups_at_three` (hàm thuần, không cần UDP): 5 trường hợp (5 relay/backups 3 → 4; backups 0 → 1; 2 relay/backups 3 → 2; `init_all` → 5; caller → 5) — **PASS**.
  - `config()` của `udp_tests.rs` đặt `incoming_init_backups:0` để các test cũ giữ kỳ vọng init-đơn (theo đúng cách nhánh cứu làm).
- **Kết quả:** xem mục Kiểm chứng.

## P0-2 — Khai báo đúng UDP/địa chỉ

- **Tệp:** `src/calls/relay.rs`.
- **Thay đổi:** `native_extend_with`: `spTcp=0` khi transport là UDP-only (giữ `tpType=0`); bỏ `rtpIPv6`/`rtcpIPv6` khi không có endpoint IPv6 thật; `serverAddr` giữ dạng `[{"rtp":...,"rtcp":...}]`.
- **Test:** `src/calls/relay.rs::p0_answer_advertises_udp_only_without_fake_ipv6_or_trailing_newline` — **PASS** (xem mục Kiểm chứng).

## P0-3 — A/B bỏ platform (phép thử, mặc định tắt)

- **Tệp:** `src/calls/relay.rs`, `src/calls/p2p.rs`.
- **Thay đổi:**
  - `ExtendOptions { omit_platform, gcc_off }` + `from_env()` đọc `ZALO_PC_INCOMING_NO_PLATFORM=1` / `ZALO_PC_INCOMING_GCC_OFF=1`; `native_extend_with`/`extend_with` nhận opts; mặc định **TẮT**, giữ `platform:2`; **không** đổi 2→1/3.
  - Builder incoming (`relay.rs:409`): bỏ key thừa `numServers`, `select2side`, `gccEarlyCall`. `p2p.rs::advertise`: không quảng cáo `numServers`/`select2side` nữa (parser 2026 không đọc hai key này). Hàm `extend` cũ (đường legacy) vẫn giữ nguyên các key đó — ngoài phạm vi phiếu.
- **Test:** `src/calls/relay.rs::p0_extend_options_omit_platform_and_gcc_off_are_opt_in_only` — **PASS** (xem mục Kiểm chứng).

## P0-4 — Thương lượng codec/SRTP/GCC

- **Tệp:** `src/calls/relay.rs`, `src/calls/service.rs`.
- **Thay đổi:**
  - `relay.rs`: `negotiate_codec` chỉ nhận tuple offered mà worker hỗ trợ (Opus/16kHz/mono/PT112/20ms; fallback về tuple mặc định khi offer không khớp); `negotiate_srtp_mode` trả 0 khi offer 0 (worker và answer cùng 0); `native_extend_with` không thêm `"\n"` sau extendData.
  - `service.rs` (commit `9244430cd`): `relay::incoming` đã xóa khóa khi offer 0, nhưng `ZALO_PC_INCOMING_SRTP=event/alloc` vẫn ép lại khóa từ session sau đó — worker có khóa trong khi answer báo `srtpMode=0`. Tách hàm `forced_srtp_key`: offer `srtpMode=0` thì chặn mọi ép khóa (chỉ `"off"` vẫn được phép vì nó chỉ xóa khóa); cả 3 điểm áp dụng `forced_key` (chính + 2 fallback) đều dùng chung kết quả này. Kèm test `p0_forced_srtp_key_blocked_when_offer_says_srtp_off` (đỏ-trước-xanh).
  - `service.rs`: cả `experimental_body` (đường answer sớm) và đường answer cuối trong `answer_with` đều dùng `negotiate_codec(&offer.codec)` thay cho `format!("{CODEC}\n")` / giữ nguyên `offer.codec`; bỏ `"\n"` sau extendData ở cả hai chỗ dựng lại body sau `p2p::advertise`. Đường `reject()` (status 3) giữ nguyên `"codec":"[]\n"` / `"extendData":"{}\n"` — đó là tín hiệu từ chối, không phải answer, ngoài phạm vi P0-4.
- **Test:** `src/calls/relay.rs::p0_negotiate_codec_keeps_supported_offered_tuple_and_falls_back_otherwise`, `p0_srtp_mode_zero_offer_beats_present_key_and_one_without_key_is_zero`; `src/calls/service.rs::signaling_tests::p0_answer_body_negotiates_codec_without_newline_and_records_payload_stages` — test này **đỏ trước** (codec gửi đi thừa `"\n"`: `"[...112}]\n"`), **xanh sau** khi sửa; đồng thời khóa: extendData không `"\n"` cuối, `spTcp=0`, `srtpMode=0` theo offer, không key IPv6 giả, `serverAddr` là mảng object, mặc định `platform:2`, thứ tự stage `relay_registration → relay_selected → answer_payload → codec_negotiated → crypto_mode → answer11303`, có `sid8`/`codec_len`/`extend_keys`, không lộ session/IP/khóa trong log.
- **Kết quả:** xem mục Kiểm chứng.

## P0-5 — Tắt rescue mặc định, port phần tốt từ nhánh cứu

- **Tệp:** `src/calls/udp.rs`, `src/calls/service.rs` (không đổi về rescue), tài liệu.
- **Thay đổi:**
  - **KHÔNG triển khai cơ chế cứu:** nhánh cơ sở không có `start_incoming_rescue` / `rescue_relay` / vòng gửi lại 11303 / `tokio::join!(re_answer_old_body, switch)`, và phiếu giữ nguyên như vậy theo quyết định của ba — giữ `ZALO_PC_INCOMING_RESCUE=0` mặc định. Mã nguồn nhánh này **không đọc** biến `ZALO_PC_INCOMING_RESCUE`; ghi rõ trong `docs/HOP-DONG.md`.
  - **Port phần tốt từ nhánh cứu `nguon/ralo-ralo-cuu-cuoc-goi-den` (`531dd2a5`, diff so với nền `8e62a49d6`):** đăng ký backup sớm (`incoming_init_backups`, xem P0-1); ghi vết từng relay lúc first media đã có sẵn; guard hủy/đổi relay khi có media: cờ `phone_received` (đặt ở cả audio và video `FirstPhonePacket`, expose qua trait) + `follow()`/`receive()` chặn đổi relay sau first media (`self.first`); **không** port `rescue_switched`/`rescue_relay`/kênh oneshot cứu, **không** port nới lỏng `follow()`/`relay_media_allowed` cho caller trong lúc cứu.
  - Kiểm chứng chéo: diff nhánh cứu cho thấy test init-4-relay của nó dùng đúng `setup_init_tx==4` + `relay_selected==0`; hai test đó đã port sang `udp_tests.rs` (chưa chạy được tại máy con vì sandbox chặn UDP — xem P0-1).
- **Test:** xem P0-1.

## P0-6 — Không làm (chỉ đặt biến cho cuộc chẩn đoán, không sửa code)

Không sửa code. Biến `ZALO_PC_DEAD_MEDIA_SECONDS=40` chỉ đặt khi chủ máy chạy cuộc chẩn đoán; mặc định sản xuất giữ 8 giây.

## P0-7 — Profile pc `serverAddr` về mảng object

- **Tệp:** `src/calls/relay.rs`.
- **Thay đổi:** profile pc: `serverAddr` là mảng object `[{rtp, rtcp}]` cho mọi relay (chính + backup), bỏ `rtcpIPv6`/`rtpIPv6`/`tpType`.
- **Test:** `src/calls/relay.rs::p0_extend_pc_profile_server_addr_is_object_array_without_ipv6_or_tptype` — **PASS** (xem mục Kiểm chứng).

## P0-8 — Không làm (log điện thoại — chủ máy làm)

Không sửa mã Ralo. Cần logcat/zrtc log của điện thoại trong 1 cuộc LOI để chốt nguyên nhân gốc.

## Tài liệu / Docker / add-on / macOS

- **Biến mới** (cả ba đều có trong `src/`, đã qua `tests/contract/kiem_addon_ci.py`):
  - `ZALO_PC_INCOMING_INIT_BACKUPS` (mặc định `3`, chặn ≤3).
  - `ZALO_PC_INCOMING_NO_PLATFORM` (mặc định tắt — A/B bỏ `platform`).
  - `ZALO_PC_INCOMING_GCC_OFF` (mặc định tắt — A/B `gccMode=0,gccAudio=0,gccSVLR=0`).
  - `ZALO_PC_INCOMING_RESCUE` (mặc định `0`, **chưa triển khai** trong nhánh này — chỉ ghi trong `docs/HOP-DONG.md`, không thêm vào compose/add-on vì mã nguồn không đọc biến này).
- **Đã sửa:** `docker-compose.yml` (3 biến, dạng `${VAR:-default}`), `README.md` (3 dòng bảng biến), `docs/HOP-DONG.md` (4 dòng, gồm ghi chú rescue), `docker/entrypoint.sh` (ánh xạ `incoming_init_backups`/`incoming_no_platform`/`incoming_gcc_off` từ `options.json`), `addon/zalo-rs/config.yaml` (options + schema, `int(0,3)?`/`bool`/`bool`), `addon/zalo-rs/DOCS.md` (3 dòng bảng tuỳ chọn).
- **macOS:** không có thay đổi riêng cho macOS — không chạm code đặc thù nền tảng; workflow `macos.yml` không đặt biến cuộc gọi.

## Kiểm chứng

- `cargo check --all-targets`: **PASS** (chỉ warning có sẵn trước phiếu, vd `unused import` ở `src/receive.rs`).
- `cargo test --lib calls::`: **210 test — 168 passed, 42 failed** (14,13 giây). Cả 42 fail đều do **sandbox máy con chặn mạng**, không phải lỗi mã:
  - 41 test cần socket UDP thật (`udp::tests` + `signaling_tests` dùng fake relay UDP): `sendto` trên 127.0.0.1 trả `PermissionError: Operation not permitted` (đã kiểm chứng trực tiếp bằng Python); test UDP có sẵn trước phiếu fail y hệt (vd `caller_callee_init_ping_hold_release_and_goodbye`).
  - 1 test `calls::source::tests::dns_cache_khong_nho_loi`: `lookup_cached("khong-ton-tai.invalid")` không trả `None` trong sandbox (DNS của sandbox); không chạm `source.rs` nên không do phiếu này.
  - Trong đó 2 test port từ nhánh cứu (`incoming_init_backups_three_...`, `incoming_init_backups_zero_...`) cũng fail ở đúng chỗ chặn UDP này — **cần Kiểm Định/CI chạy lại ở môi trường cho UDP**; logic đếm của chúng đã được khóa bằng test thuần `incoming_init_count` (PASS, không cần UDP).
- Module đã chạm, chạy riêng: `relay.rs` **9/9**, `trace.rs` **14/14**, test service P0-0/P0-4 **1/1**, `incoming_init_count` **1/1**.
- Toàn bộ `cargo test --lib` (682 test): **không chạy xong tại máy con** — nhiều test chậm sẵn có (chạy >60 giây/test, vd `config::tests::personal_mode_defaults_and_host_enforcement`), hai lần chạy 24 phút và 15 phút (timeout 900s) đều chưa xong; phạm vi `calls::` (210 test, nơi chứa toàn bộ mã phiếu này) đã chạy xong và cho kết quả trên.
- `node --test tests/*.cjs` (58 file): **pass 410 / fail 47**. Cả 47 fail đều do môi trường/mã cũ, không do phiếu này (phiếu không chạm file JS nào): 45 × `spawn google-chrome ENOENT` (máy con không cài Chrome), 1 × `git show e720591:static/zalo/app.css` (object `e720591` không có trong worktree này), 1 × `ReferenceError: syncMacVideoWindow is not defined` trong test call.js (mã JS cũ).
- `python3 tests/contract/kiem_addon_ci.py`: **PASS** — `ADDON_CI_CHECK_OK=1; VERSION=0.2.17; WORKFLOWS=6` (options == schema == ánh xạ entrypoint == DOCS; mọi biến đều có trong `src/`).
- `git diff --check`: sạch. `cargo fmt`: repo vốn không theo rustfmt (không có `rustfmt.toml`, `cargo fmt --check` báo khác ở hàng trăm file có sẵn) — các file sửa theo đúng style compact hiện có của repo, không reformat.
- `ocr delegate preview --from 8e62a49d6 --to HEAD`: **9 reviewable / 14 total, 503 insertions / 37 deletions** (loại 3 file `.md` + 2 file test theo luật mặc định; đã đọc tay đủ 14/14). Tự soát theo bộ rule của `ocr delegate rule`: **0 critical / 0 high / 0 medium**. 1 low đã ghi rõ: 2 test socket UDP port từ nhánh cứu chưa chạy được tại máy con (sandbox chặn UDP), cần CI/Kiểm Định chạy lại; test thuần `incoming_init_count` đã khóa logic đếm.

## Còn lại / rủi ro đã biết

- 2 test socket UDP port từ nhánh cứu chưa được chạy xanh ở đâu cả (chỉ có logic đếm được khóa bằng test thuần). Kiểm Định cần chạy `cargo test --lib calls::udp::tests::incoming_init_backups` ở máy soát có UDP.
- Toàn bộ suite Rust 682 test chưa chạy xong tại máy con (test chậm sẵn có); `calls::` 210 test đã xong.
- `ZALO_PC_INCOMING_RESCUE` không được mã nguồn nhánh này đọc — cơ chế cứu chưa triển khai theo quyết định của ba; chỉ port phần tốt (init sớm, guard `phone_received`).
