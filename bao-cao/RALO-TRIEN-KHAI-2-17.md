# [RALO-TRIEN-KHAI-2-17] P4-2 bước 2: sửa schema request_group_call theo PC

## KẾT QUẢ

**Xong, chờ Kiểm Định.** Sửa schema `request_group_call` (cmd 12433, `/api/voicecall/group/requestcall`) cho khớp đúng hình dạng Zalo PC: `{groupId, callId, typeRequest, data, partners}` thay cho `{groupId, callId, memberIds, callType, codec, imei}` tự đặt trước đây. Chỉ làm bước 2 của P4-2; KHÔNG làm bước 3-5 (nối create/incoming/join/answer/member-state/ping/cancel; handshake + media nhóm SFU; tracks/render).

## Ba quyết định (chốt trước dòng code đầu)

1. **Khuôn mẫu**: sao y `request_voice_call` (`src/rest/svc_native.rs:814-862`) — cùng cách đọc input (alias snake_case/camelCase, `type_request` kiểm chặt theo tập giá trị, codec mặc định `DEFAULT_CODEC`) + mẫu truyền thẳng `data` của `notify_group_call` (`:1743-1744`). Chỉ đổi `request_group_call` (`:1586-1625`) và test §2 của nó.
2. **Hợp đồng giao diện**: payload gửi lên `group/requestcall` đúng 5 trường PC — `groupId`, `callId`, `typeRequest` ∈ {5,6} (5 = voice nhóm, 6 = video nhóm), `data` (caller truyền thẳng nếu có, không thì `{"codec": <codec>}`), `partners` (mảng UID chuỗi, đúng danh sách `member_ids` cũ). Không còn `memberIds`, `callType`, `codec` cấp trên, `imei`. REST input giữ nguyên (group_id, member_ids, call_id?, video?, type_request/call_type?, codec?, data?) — chỉ đổi payload đi dây.
3. **Điểm đấu nối**: dispatch dòng 120 → `request_group_call`; test `moi_lam_all_14_group_call_services` §2 (`src/rest/svc_native_tests.rs:1744-1835`). Grep: không nơi nào khác gọi `request_group_call` ngoài dispatch + test + catalog. Catalog `svc_catalog.json:248` mô tả đúng input REST nên không đổi (cùng kiểu với `request_voice_call`, cũng không liệt kê `type_request`/`codec`).

## Lớp lỗi

**Tên trường và giá trị kiểu gọi tự đặt, lệch khỏi hợp đồng PC.** Handler cũ gửi `memberIds`/`callType`/`codec`/`imei` — PC không có các trường này ở `group/requestcall`; `callType` dùng giá trị 1/3 là kiểu gọi 1-1, trong khi PC dùng `typeRequest` với thang riêng cho nhóm (5/6). Cùng lớp: mọi handler voicecall tự đặt tên trường thay vì đối chiếu bundle PC. Sửa theo **nguyên tắc** (lấy đúng hình dạng + thang giá trị từ bundle PC), không theo danh sách.

## Bằng chứng PC (đối chiếu trực tiếp, bundle `~/workspace/tmp-pc/pc-compact.js`)

- Hình dạng: `static requestCallGroup(e,t,n,a,i){...o={groupId:e,callId:t,typeRequest:n,data:a,partners:i};...this._get(r,null,12433)}` + dispatcher `case 12433:{const{groupId:e,callId:t,typeRequest:i,data:r,partners:o}=n;...}` + bảng lệnh `W(12433,"/api/voicecall/group/requestcall")`. Đối chứng 1-1 cùng bundle: `requestCall` gửi `{calleeId,callId,codec,typeRequest,imei}` (cmd 11300) — đúng như code Rust 1-1 hiện tại.
- Giá trị `typeRequest`: `makeCall(e,t,n,a,i){...o=n?t?6:5:t?3:1;...data:{partner:s,type:o,groupInfo:i}}` — `n` là nhóm (guard `enable_group_call_for_user`), `t` là video: nhóm+video=6, nhóm+voice=5, 1-1+video=3, 1-1+voice=1. Khớp với chú thích webui Ralo `static/zalo/app.js:6639` (gọi VIDEO nhóm, typeRequest 6).
- `partners` = danh sách thành viên: webui gửi `partners` (member list) lên `/api/call/request`; handler Python đọc `codec,data,partners` (theo `docs/HOP-DONG.md`); cả họ lệnh nhóm trong bundle đều dùng `partners` (12433/12434/12435/12436/12437).
- `data`: bundle chỉ chứng minh `data` là trường riêng trong họ lệnh nhóm, không lộ nội dung `data` của 12433 (native caller nằm ngoài bundle JS). Nội dung mặc định `{"codec": codec}` là phép dịch có căn cứ — requestcall 1-1 gửi codec cấp trên, requestcall nhóm không có chỗ cho codec nên codec chỉ có thể đi trong `data` — và là **giả định cần kiểm sống**, đã ghi ở mục Chưa kiểm. Caller có thể truyền `data` riêng để ghi đè.

## Đã làm gì

- `src/rest/svc_native.rs` (`request_group_call`):
  - `type_request`: đọc `type_request`/`typeRequest`/`call_type`/`callType`, kiểm chặt ∈ {5,6} (lỗi 400 `type_request phai la 5 hoac 6` nếu khác — giá trị 1/3 kiểu 1-1 bị từ chối); mặc định `video ? 6 : 5`.
  - `data`: `body["data"]` truyền thẳng nếu có (giống `notify_group_call`); không có thì `{"codec": codec}` (codec mặc định `DEFAULT_CODEC` opus/16000/1 payload 112, giữ nguyên cách đọc `codec` cũ).
  - Payload gửi `group/requestcall` đúng `{groupId, callId, typeRequest, data, partners}`; bỏ `memberIds`, `callType`, `codec` cấp trên, `imei`.
- Test `src/rest/svc_native_tests.rs` (§2 của `moi_lam_all_14_group_call_services`):
  - Video → toàn bộ body bằng đúng `{groupId:"grp-1", callId:102, typeRequest:6, data:{"codec": <mặc định>}, partners:["u1","u2"]}`.
  - Không video → `typeRequest: 5`, `partners: ["u1"]`, `data: {"codec": <mặc định>}`.
  - `type_request:5` tường minh thắng `video:true`; `data` caller truyền thẳng qua.
  - `type_request:3` → 400.
  - Lưu ý: `DEFAULT_CODEC` là private trong `svc_native` nên test khóa chuỗi mặc định bằng hằng cục bộ (test sẽ đỏ nếu mặc định đổi — đúng ý đồ).

## Kiểm chứng (lệnh + kết quả thật)

- Test đỏ trước (trên mã cũ): `cargo test --lib moi_lam_all_14_group_call_services` — **0 passed / 1 failed**: payload cũ `{callId:102, callType:3, codec:"[...]", groupId:"grp-1", imei:"fake-device", memberIds:["u1","u2"]}` ≠ payload mới mong đợi.
- Test xanh sau: cùng lệnh — **1 passed / 0 failed** (exit 0, 3,83 s).
- `cargo test --lib rest::` — nhánh: **147 passed / 7 failed** (154 test, 731,65 s). Nền `efb7cafc2` (worktree tạm `2-17-NEN-TMP`, đã xoá sau khi chạy): **147 passed / 7 failed** (724,93 s) — **cùng đúng 7 test fail**: 1 QR flaky (`add_secondary_account_qr_...`, `Elapsed(())`, chạy riêng PASS 10,57 s) + 6 fail `WouldBlock` UDP sandbox (`media_status_...`, `real_udp_snapshot_audio_...`, `real_video_snapshot_mjpeg_...`, `speaker_url_ssrf_...`, `b5_5_...`, `p0_7_...` — cả 6 fail cả khi chạy riêng, đều `Os { code: 11, kind: WouldBlock }`, đã có sẵn ở nền). Kết luận: không hồi quy.
- `cargo check --all-targets` — exit 0 (3m38s). Warning: lib 12, lib test 12 (8 trùng) — toàn cảnh báo có sẵn (deprecated `fetch_update`, import `SinkExt` thừa, biến `mut` thừa, hàm không dùng); không warning nào chạm `svc_native.rs`/`svc_native_tests.rs`.
- Node `node --test tests/*.cjs` — **457 test, 411 passed / 46 failed** (exit 1 do 46 fail nền): 45 thiếu Chrome (`spawn google-chrome ENOENT`) + 1 lỗi JS cũ (`syncMacVideoWindow is not defined`) — khớp đúng tập fail nền, không hồi quy (không đổi file JS nào).
- Contract `python3 tests/contract/kiem_addon_ci.py` — **PASS** (`ADDON_CI_CHECK_OK=1; VERSION=0.2.17; WORKFLOWS=6`, exit 0).
- `git diff --check` — sạch.

## Tự soát OCR

- `ocr delegate preview --format json --from efb7cafc2 --to HEAD`: **2 tệp total / 1 reviewable** (+80/−14): `src/rest/svc_native.rs` +23/−8 (reviewable); `src/rest/svc_native_tests.rs` +57/−6 (excluded: default_path). Đã đọc tay đủ 2/2 tệp.
- `ocr delegate rule` cho `svc_native.rs` chỉ trả danh sách rule, không có finding tự động; tự soát theo rule: **0 critical / 0 high / 0 medium**. Không `unwrap`/`expect`/`panic!` mới; không `unsafe`; không bí mật, token, đường dẫn tuyệt đối hay dữ liệu người dùng trong diff; lỗi input trả 400 có thông báo rõ ràng; `v.clone()` một lần trên `data` của caller là cần thiết.
- Lưu ý: `type_request` ngoài {5,6} trả 400 — hành vi chặt hơn mã cũ (mã cũ nhận mọi số rồi gửi thẳng `callType`). Đây là ý đồ sửa (giá trị 1/3 là kiểu 1-1, gửi lên nhóm là sai), nhưng caller nào đang gửi `call_type:1` cho nhóm sẽ nhận 400 thay vì gửi sai lặng lẽ — đã ghi trong báo cáo để GM biết.

## Chưa kiểm

- Kiểm sống trên tài khoản TEST (gọi nhóm thật, xem server có cấp phòng + trả RTP/ZRTC không): con không có tài khoản/nhóm thử, không dùng tài khoản thật — nhờ GM cung cấp tài khoản thử hoặc chạy kiểm sống giúp. Đặc biệt cần xác nhận 2 điểm: (1) server chấp nhận `data: {"codec": ...}` (nội dung `data` là phép dịch có căn cứ, chưa có capture PC trực tiếp); (2) `typeRequest` 5/6 được server nhận cho gọi nhóm (đã có căn cứ bundle PC + webui, nhưng chưa có phản hồi server thật).
- Chưa kiểm trên máy macOS (không liên quan — code Rust đa nền tảng, test chạy trên máy con Ubuntu 24.04).
- Bước 3-5 của P4-2 KHÔNG làm theo phiếu (nối create/incoming/join/answer/member-state/ping/cancel; handshake + media nhóm SFU; tracks/render) — địa chỉ máy chủ SFU ở PC chưa xác định (X7), không bắt đầu khi chưa có bằng chứng. Lưu ý cho phiếu sau: hình dạng bước 2 (`send_request_group_call`, cmd 12434) theo bundle là `{calleeId, callId, callType, data, session, partners, groupId}` — khác cả tên trường lẫn thứ tự so với mã hiện tại, nhưng ngoài phạm vi phiếu này nên không sửa.

## Nộp

- Nhánh: `muse/muse3-tho-rust/RALO-TRIEN-KHAI-2-17`, nền `efb7cafc2`.
- Commit: `7edc06ac1` (code + test) + báo cáo này.
- Đầu nhánh trên kho (đã kiểm trực tiếp): PENDING.
- Tin báo GM: `msg-20261202-first-commit-RALO-TRIEN-KHAI-2-17` (md5 `80d1c6d6e4c0f64f37cf4bef040df7f0`, khớp inbox GM + outbox server + outbox local); tin xong: PENDING.
- Môi trường: rustc/cargo 1.100.1, rust-anything 4.1.0, OCR 1.14.4, Node v24.22.1.
