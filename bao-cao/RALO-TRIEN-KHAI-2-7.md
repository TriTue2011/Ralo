# [RALO-TRIEN-KHAI-2-7] LOW - Cờ phone_received chưa đúng: nối vào guard hoặc bỏ cờ

- **Phiếu:** RALO-TRIEN-KHAI-2-7 (Vòng 2, sửa REVIEW FAIL #7 của Codex, báo cáo `codex-muse/ralo-soat-muse-v1.md`, mức low)
- **Nhánh:** `muse/muse8-tho-rust/RALO-TRIEN-KHAI-2-7` (từ `muse/muse3-tho-rust/RALO-TRIEN-KHAI-1-1`, đầu `3f2eb2d2c`)
- **Người làm:** muse8-tho-rust
- **Ba đã duyệt:** Ba đồng ý trực tiếp lúc 21:59 ngày 2026-12-01 cho làm tiếp trên repo du-an bất chấp rủi ro thực thi, và duyệt cả vòng 2 lúc 07:57 ngày 2026-12-02. Lệnh Ba 21:47 ngày 2026-12-02: làm nhiệm vụ GM giao.
- **Đóng chỉ khi:** benbap115 (muse6-kiem-dinh) REVIEW PASS — con KHÔNG tự đánh `review_pass`.

## Quyết định: bỏ cờ (không nối guard)

Phiếu cho hai lựa chọn: nối getter vào guard có chủ đích, hoặc bỏ cờ nếu cơ chế đó chưa nằm trong phạm vi. Con chọn **bỏ cờ**, vì đã kiểm chứng cả 5 điểm sau:

1. **Không có caller nào.** `grep` toàn `src/` không thấy chỗ nào gọi `.phone_received(`. Chỉ có khai báo cờ (`udp.rs:170`), khởi tạo (`udp.rs:302`), getter (`udp.rs:333-334`), set cờ (`udp.rs:854, 921`) và phương thức trait mặc định `false` (`media.rs:154`).
2. **Mọi đường đổi relay/rescue đã có guard bằng cờ worker-local.** `Worker::follow()` chặn khi `self.first || self.media_seen` (`udp.rs:652`); `relay_media_allowed()`/`video_relay_allowed()` chỉ cho media relay phụ khi `!self.first && !self.media_seen` (`udp.rs:~875`); đường peer_end đổi relay chặn bằng `!self.first`; đường ACK type-02 chọn relay chặn bằng `!self.first`. `first`/`media_seen` được đặt đúng tại hai chỗ đặt `phone_received` (audio `udp.rs:853-854`, video `udp.rs:920-921`), nên nối getter vào các guard này không đổi hành vi nào — chỉ thêm một lần đọc atomic trên đường nóng.
3. **Tầng service không có đường rescue/đổi relay nào để guard.** Khi `MediaLost`, service kết thúc cuộc gọi (`dead_media`, `service.rs:~2209`); không có cơ chế cứu nào đọc cờ. Tín hiệu "đã có media đầu" đã tới được tầng service qua sự kiện `MediaEvent::FirstPhonePacket` (`service.rs:2192`), không qua cờ.
4. **Cơ chế cứu vốn đã cố tình không port.** Theo `bao-cao/RALO-TRIEN-KHAI-1-1.md:70` và `docs/HOP-DONG.md:165`: quyết định của chủ máy là CHƯA triển khai cơ chế cứu cuộc gọi đến (`rescue_switched`/`rescue_relay`/kênh oneshot cứu không được port); chỉ port phần tốt là init sớm backup và guard chặn đổi relay sau media đầu (bằng `self.first`). Cờ `phone_received` là phần thừa của lần port đó — consumer mà nó phục vụ không tồn tại trong nhánh này theo quyết định đã có.
5. **Phương thức trait mặc định `false` là bẫy.** Một caller tương lai trông chờ vào nó sẽ nhận `false` sai (cờ thật có thể đã `true`), đúng như kịch bản Codex nêu.

## Thay đổi (3 tệp, +4/−11 dòng)

- `src/calls/udp.rs`:
  - Bỏ trường `phone_received: AtomicBool` trong `Shared` và dòng doc đi kèm (`:170`).
  - Bỏ `phone_received: AtomicBool::new(false)` lúc khởi tạo `Shared` (`:302`).
  - Bỏ phương thức `UdpMedia::phone_received` (`:333-334`).
  - Bỏ hai lần `shared.phone_received.store(true, ...)` ở đường audio (`:854`) và video (`:921`); giữ nguyên `first_packet=true` và gửi `MediaEvent::FirstPhonePacket`.
- `src/calls/media.rs`: bỏ phương thức mặc định `MediaTransport::phone_received` và dòng doc (`:153-154`). Các implementor khác (`AccountMedia`, các Fake trong test) không override phương thức này nên không bị ảnh hưởng.
- `docs/HOP-DONG.md:165`: sửa câu mô tả phần port tốt — guard chặn đổi relay sau media đầu là `Worker::first`/`media_seen`, và ghi rõ cờ `phone_received` đã bỏ ở phiếu này. Không sửa `bao-cao/RALO-TRIEN-KHAI-1-1.md` (báo cáo lịch sử của phiếu 1-1, giữ nguyên).

## Test

Lệnh theo phiếu: `cargo test calls::`, chạy bằng cargo 1.100.1.

- **Máy chạy test:** máy Nhà Muse không có cargo/rustc, không có curl, không có DNS/mạng ra ngoài nên không cài được toolchain tại chỗ (đã thử rustup qua curl — không có curl; qua python urllib — lỗi phân giải DNS). Con clone nhánh về máy của con (VM này, đã có sẵn cargo 1.100.1) và chạy test tại đó, rồi chuyển patch về worktree trên máy Nhà Muse để commit/đẩy.
- **Kết quả với thay đổi:** 168 đậu, 42 lỗi, 472 test khác được lọc ra (không thuộc `calls::`).
- **Đối chiếu gốc (baseline):** con `git stash` thay đổi, chạy lại đúng lệnh trên commit gốc `3f2eb2d2c` — kết quả **giống hệt**: 168 đậu, 42 lỗi, đúng cùng 42 test lỗi. Thay đổi này **không gây hồi quy nào**.
- **42 lỗi đều là lỗi môi trường của VM chạy test, không liên quan tới thay đổi:** phần lớn do sandbox chặn gửi UDP (`last_send_error: "Operation not permitted"`, `probe_tx: 0`, fake relay timeout `Resource temporarily unavailable`); một test DNS (`dns_cache_khong_nho_loi`, tra cứu tên miền không tồn tại); vài test nhạy thời gian (đếm khung mic 235 so với 242 trên máy chia sẻ 1.5 CPU). Không lỗi nào nhắc tới `phone_received` hay chạm vào các dòng con sửa.
- **Test guard vẫn được bao phủ:** các test `follows_phone_only_after_backup_init_never_own_echo_or_bad_packet`, `primary_raw_media_locks_the_relay_so_a_backup_cannot_pull_the_call_away`, `peer_end_early_probes_backup_immediately_and_late_peer_end_ends_call`, `caller_uses_first_accepted_relay_and_preferred_only_before_phone_media` đều nằm trong 42 lỗi môi trường ở cả hai lần chạy (gốc và sau sửa) — chúng lỗi vì không trao đổi được gói UDP trong sandbox, không phải vì guard hỏng. Trên máy cho phép UDP loopback, cần chạy lại để thấy chúng xanh.

## Mục chưa kiểm + lý do

- **Cuộc gọi thật / relay thật:** không kiểm bằng tài khoản Zalo thật hay relay thật (phạm vi phiếu cấm thử lệnh GHI trên tài khoản thật; thay đổi này chỉ xóa cờ chết, không đổi hành vi).
- **42 test lỗi môi trường:** cần chạy lại `cargo test calls::` trên máy cho phép UDP loopback (máy Nhà Muse có toolchain, hoặc máy dev) để xác nhận toàn bộ xanh; con đã chứng minh chúng lỗi giống hệt ở bản gốc.
- **Toàn bộ test suite:** phiếu chỉ yêu cầu `cargo test calls::` nên con không chạy full suite (472 test ngoài phạm vi bị lọc ra).
- **Bảng việc:** con không ghi được `bang-viec/RALO-TRIEN-KHAI-2-7.json` (thuộc nhóm `muse-gm`, sẽ bị Permission denied) nên nhờ GM cập nhật trạng thái thành `cho_kiem_dinh` để benbap115 duyệt.
