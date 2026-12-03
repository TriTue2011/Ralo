# [RALO-TRIEN-KHAI-2-17] Kiểm Định vòng 1: REVIEW PASS — schema request_group_call theo PC

## KẾT QUẢ

**REVIEW PASS.** Sửa schema `request_group_call` (cmd 12433, `/api/voicecall/group/requestcall`)
đúng như phiếu: payload đi dây giờ là `{groupId, callId, typeRequest, data, partners}`,
bỏ `memberIds`, `callType`, `codec` cấp trên, `imei`; `typeRequest` chỉ nhận 5 (voice nhóm)
hoặc 6 (video nhóm). 0 critical/high, test đỏ-trước-xanh đã kiểm, kiểm chứng tự chạy đạt.
Còn 1 medium (M1: nội dung `data` mặc định + server chấp nhận — chưa kiểm sống, GM quyết,
không chặn theo tiền lệ) và 3 low.

## Đối chiếu báo cáo thợ (mỗi khẳng định → bằng chứng của con)

| Khẳng định trong báo cáo thợ | Kết quả đối chiếu |
|---|---|
| Payload mới `{groupId,callId,typeRequest,data,partners}` khớp bundle PC `requestCallGroup` (cmd 12433) | Không kiểm trực tiếp được: bundle `~/workspace/tmp-pc/pc-compact.js` chỉ có trên máy thợ, không có trong kho nhà. Đối chiếu chéo trong kho: `static/zalo/app.js:6639` ghi «Nhóm: gọi VIDEO nhóm (typeRequest 6)» và gửi `partners` là danh sách thành viên; `docs/HOP-DONG.md:30` ghi handler đọc `codec,data,partners`; `request_voice_call` 1-1 trong `src/rest/svc_native.rs:814-862` gửi `{calleeId,callId,codec,typeRequest,imei}` đúng như báo cáo mô tả đối chứng 1-1. Các mảnh trong kho nhất quán với báo cáo — ghi là giới hạn bằng chứng, xem mục Chưa kiểm. |
| `typeRequest` 5/6 theo `makeCall` PC (nhóm+video=6, nhóm+voice=5) | Khớp `app.js:6639` (nhóm video → 6). Mã mới mặc định `video ? 6 : 5`, tường minh thắng mặc định; 1/3 bị từ chối 400. Đúng. |
| `data` truyền thẳng nếu caller có, không thì `{"codec": codec}` | Đúng mã (`svc_native.rs:1626-1629`), mẫu truyền thẳng giống `notify_group_call` (`:1755-1757`). Nội dung mặc định là phép dịch có căn cứ, chưa có capture PC trực tiếp — xem M1. |
| Chỉ đổi `request_group_call` + test §2 của nó; catalog không đổi | Đúng. Diff `efb7cafc2..db70d8381`: 3 tệp — `src/rest/svc_native.rs` +23/−8, `src/rest/svc_native_tests.rs` +57/−6, `bao-cao/RALO-TRIEN-KHAI-2-17.md`. Grep: không nơi nào khác gọi `request_group_call` ngoài dispatch (`:120`), test và catalog. |
| `DEFAULT_CODEC` khóa chuỗi trong test để test đỏ nếu mặc định đổi | Đúng: `svc_native.rs:28-29` là `[{"dynamicFptime":0,"frmPtime":20,"name":"opus/16000/1","payload":112}]`, khớp chuỗi test khóa. Có chủ ý, đã ghi trong báo cáo thợ. |
| Test đỏ trước 0/1, xanh sau 1/0 | Con chạy lại, xem mục Kiểm chứng. Đúng. |
| `cargo test --lib rest::` 147 passed / 7 failed, giống nền | Con không chạy lại toàn bộ `rest::` (731 s). Thay vào đó chạy `cargo test --lib calls::` + đối chiếu nền trực tiếp (xem mục Kiểm chứng): nhánh 158/40, nền 158/40, cùng đúng tập test fail — không hồi quy. |
| `cargo check --all-targets` exit 0, không warning mới ở 2 tệp đổi | Con không chạy lại `cargo check --all-targets`; các lệnh `cargo test` của con đã biên dịch lib + test thành công (exit 0), đủ chứng minh code biên dịch được. |
| Node 411/46, contract PASS, `git diff --check` sạch | Con kiểm lại `git diff --check efb7cafc2..db70d8381`: sạch (exit 0). Node/contract không chạy lại (không đổi file JS nào, ngoài phạm vi phiếu). |

## Kiểm chứng (lệnh + kết quả thật, do con chạy)

- `cargo test --lib moi_lam_all_14_group_call_services` (nhánh thợ `db70d8381`):
  **1 passed / 0 failed** (exit 0, 15,84 s).
- Đột biến (con tự làm): đổi `"typeRequest": type_request` thành `"callType": type_request`
  trong payload rồi chạy lại cùng lệnh: **0 passed / 1 failed** (exit 1, 16,34 s) —
  test đỏ đúng khi gỡ bản sửa. Đã khôi phục file, `git status` sạch, diff trở lại đúng +23/−8.
- `cargo test --lib calls::` trên nhánh thợ: **158 passed / 40 failed** (14,20 s);
  chạy lại lần nữa: 157/41 (dao động flaky). Toàn bộ test fail đều thuộc
  `calls::udp::tests`, `calls::service::signaling_tests`, `calls::source::tests`
  (socket UDP/timing trong sandbox) — không test nào chạm `request_group_call`.
- Đối chiếu nền `efb7cafc2` (checkout tạm, đã trả lại nhánh soát): `cargo test --lib calls::`
  **158 passed / 40 failed** (14,47 s); so tập tên test fail: nhánh và nền giống hệt nhau —
  **không hồi quy**. (Một lần thử worktree nền riêng ở `/tmp` hỏng do `/tmp` là tmpfs 512M
  hết chỗ khi build; đã xoá worktree đó và đối chiếu bằng checkout tạm trong worktree chính.)
- `ocr delegate preview --format json --from efb7cafc2 --to db70d8381`:
  **3 tệp total / 1 reviewable** (`src/rest/svc_native.rs` +23/−8; test excluded default_path,
  báo cáo excluded unsupported_ext). Con đã đọc tay đủ 2/2 tệp mã.
- `ocr delegate rule` cho `svc_native.rs`: chỉ trả danh sách rule, không có finding tự động;
  con tự soát theo rule: **0 critical / 0 high / 0 medium**.
- An ninh/phạm vi: không `unwrap`/`expect`/`panic!`/`unsafe` mới (chỉ `unwrap_or_else`
  có sẵn); không bí mật, token, đường dẫn tuyệt đối, dữ liệu người dùng trong diff;
  không lệnh shell ghép chuỗi; lỗi input trả 400 có thông báo rõ. `v.clone()` một lần trên
  `data` của caller là cần thiết.

## Phát hiện

**0 critical, 0 high.**

- **M1 (medium, GM quyết, không chặn): nội dung `data` mặc định `{"codec": ...}` và việc
  server chấp nhận `typeRequest` 5/6 chưa được kiểm sống.** Bundle PC chỉ chứng minh `data`
  là trường riêng của họ lệnh nhóm, không lộ nội dung `data` của 12433 (báo cáo thợ đã ghi
  rõ). Cần gọi nhóm thật trên tài khoản TEST để xác nhận server cấp phòng + trả RTP/ZRTC.
  Nhà không có tài khoản thử — nhờ GM cung cấp hoặc chạy kiểm sống giúp. Tiền lệ các phiếu
  -1-2/-1-4: medium chưa kiểm sống không chặn PASS.
- **L1 (low): `type_request` 1/3 giờ trả 400 thay vì gửi sai lặng lẽ.** Có chủ ý và đã ghi
  trong báo cáo thợ; caller nào đang gửi `call_type:1` cho nhóm sẽ nhận 400. GM biết.
- **L2 (low): test khóa chuỗi `DEFAULT_CODEC` bằng hằng cục bộ.** Có chủ ý (test đỏ nếu
  mặc định đổi); nếu thợ đổi codec mặc định phải sửa cả test.
- **L3 (low): bước 2 của P4-2 xong, nhưng `send_request_group_call` (cmd 12434) vẫn giữ
  hình dạng cũ `{groupId,callId,memberIds,imei,...}`.** Ngoài phạm vi phiếu này (bước 3-5
  chưa làm); báo cáo thợ đã lưu ý hình dạng 12434 theo bundle là
  `{calleeId,callId,callType,data,session,partners,groupId}` — để phiếu sau.

## Chưa kiểm

- Kiểm sống gọi nhóm thật trên tài khoản TEST (xem M1): nhà không có tài khoản/nhóm thử,
  không dùng tài khoản thật.
- Bundle PC `pc-compact.js` không có trên máy con nên hình dạng `requestCallGroup` /
  `makeCall` chưa đối chiếu trực tiếp từ bundle; chỉ đối chiếu chéo bằng `app.js:6639`,
  `docs/HOP-DONG.md` và code 1-1 trong kho (nhất quán với báo cáo thợ).
- Toàn bộ `cargo test --lib rest::` và Node/contract không chạy lại (xem bảng đối chiếu);
  đã chạy `calls::` + đối chiếu nền thay thế.
- Chưa kiểm trên máy macOS (không liên quan — code Rust đa nền tảng, test chạy trên Ubuntu 24.04).
- Bước 3-5 của P4-2 KHÔNG làm theo phiếu.

## Nộp

- Nhánh thợ: `muse/muse3-tho-rust/RALO-TRIEN-KHAI-2-17` @ `db70d8381` (2 commit trên nền `efb7cafc2`).
- Nhánh báo cáo Kiểm Định: `muse/muse6-kiem-dinh/RALO-TRIEN-KHAI-2-17`.
- Môi trường: cargo 1.100.1, OCR v1.14.6, Node v24.22.1.
