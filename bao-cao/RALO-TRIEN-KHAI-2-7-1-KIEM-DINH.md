# [RALO-TRIEN-KHAI-2-7] KIỂM ĐỊNH vòng 1 — REVIEW PASS

- **Phiếu:** RALO-TRIEN-KHAI-2-7 — "LOW - Cờ phone_received chưa dùng: nối vào guard hoặc bỏ cờ" (vòng 2, sửa REVIEW FAIL #7 của Codex, mức low)
- **Nhánh thợ:** `muse/muse8-tho-rust/RALO-TRIEN-KHAI-2-7` @ `497317305` (1 commit, cha `3f2eb2d2c`)
- **Người soát:** muse6-kiem-dinh (benbap115)
- **Kết luận: «REVIEW PASS»** — 0 critical/high/medium; 2 low (GM quyết, không chặn).

## Kết quả một câu

Bản sửa đúng: bỏ cờ chết `phone_received` (không caller nào đọc), mọi đường đổi relay/rescue đã có guard bằng `Worker::first`/`media_seen`, tín hiệu "đã có media đầu" đã tới tầng service qua `MediaEvent::FirstPhonePacket`; kiểm chứng tự chạy cho tập lỗi giống hệt bản gốc (không hồi quy).

## Bảng đối chiếu báo cáo thợ

| Khẳng định trong báo cáo thợ | Kiểm chứng của con | Đúng/sai |
|---|---|---|
| Không caller nào gọi `.phone_received(` trong `src/` | `git grep phone_received 497317305` — 0 kết quả trong `src/`; chỉ còn nhắc trong báo cáo lịch sử `bao-cao/RALO-TRIEN-KHAI-1-1.md`, báo cáo 2-7 và `docs/HOP-DONG.md:165` (đã sửa câu) | Đúng |
| Số dòng gốc: `udp.rs:170, 302, 333-334, 854, 921`; `media.rs:154` | Kiểm trên worktree gốc `3f2eb2d2c`: đúng đủ 7 vị trí, khớp từng dòng | Đúng |
| `Worker::follow()` chặn khi `first \|\| media_seen` | `src/calls/udp.rs:647`: `if i==self.selected \|\| self.first \|\| self.media_seen \|\| ... {return;}` | Đúng |
| `relay_media_allowed()`/`video_relay_allowed()` chỉ cho relay phụ khi `!first && !media_seen` | `udp.rs:869-879`: `i==self.selected \|\| (!self.first && !self.media_seen && role==Callee && ... && !switched)` | Đúng |
| Đường peer_end đổi relay chặn bằng `!self.first` | `udp.rs:697`: đổi relay chỉ ở nhánh else (đòi `!self.first`); khi `self.first` thì kết thúc cuộc gọi (`PeerEnded` + stop) | Đúng |
| Đường ACK type-02 chọn relay chặn bằng `!self.first` | `udp.rs:732`: `let select=!self.first && (...)` | Đúng |
| `first`/`media_seen` đặt đúng tại hai chỗ từng đặt cờ | Audio `udp.rs:848-849`: `self.first=true` ngay trước `FirstPhonePacket`; video `udp.rs:915-916` tương tự; `media_seen` đặt ở `udp.rs:808` khi gói type-4 về relay đã chọn | Đúng |
| Tầng service không có đường rescue/đổi relay nào đọc cờ | `grep rescue src/calls/*.rs` (trừ comment/biến môi trường): 0 kết quả; `MediaLost` → `service.finish(call_id, "dead_media")` (`service.rs:2205-2209`) kết thúc cuộc gọi; `FirstPhonePacket` xử lý ở `service.rs:2192` (ghi vết + báo connected) | Đúng |
| Cơ chế cứu vốn cố tình không port | `bao-cao/RALO-TRIEN-KHAI-1-1.md:70`: "không port `rescue_switched`/`rescue_relay`/kênh oneshot cứu"; `docs/HOP-DONG.md:165` (trước sửa) ghi cùng quyết định của chủ máy | Đúng |
| Trait mặc định `false` là bẫy cho caller tương lai | Đã bỏ phương thức mặc định ở `media.rs:153-154`; kiểm 6 implementor (`AccountMedia`, `Fake`, `FakeFailBind`, `FakeMedia` x2, `FakeSelfMedia`, `UdpMedia`) — không implementor nào override phương thức này nên không vỡ API | Đúng |
| `cargo test calls::` 168 đậu / 42 lỗi, giống hệt gốc | Con chạy lại (xem mục kiểm chứng): nhánh 168/42 (lần 1: 169/41 do 1 test nhạy giờ); gốc `3f2eb2d2c` 167/43 (lần 1) và 169/41 (lần 2); hợp các lần chạy: mọi test lỗi ở nhánh đều lỗi ở gốc ít nhất 1 lần — 0 hồi quy | Đúng |

## Thay đổi đã soát (diff `3f2eb2d2c..497317305`, 4 tệp, +48/−11)

- `src/calls/udp.rs` (+3/−8): bỏ trường `phone_received: AtomicBool` trong `Shared`, bỏ khởi tạo, bỏ getter `UdpMedia::phone_received`, bỏ 2 lần `store(true)` ở đường audio và video; giữ nguyên `first_packet=true` và gửi `MediaEvent::FirstPhonePacket`.
- `src/calls/media.rs` (+0/−2): bỏ phương thức mặc định `MediaTransport::phone_received` và dòng doc.
- `docs/HOP-DONG.md` (+1/−1): sửa câu `ZALO_PC_INCOMING_RESCUE` — guard chặn đổi relay sau media đầu là `Worker::first`/`media_seen`, ghi rõ cờ đã bỏ ở phiếu này.
- `bao-cao/RALO-TRIEN-KHAI-2-7.md` (+44): báo cáo thợ.
- Không sửa `bao-cao/RALO-TRIEN-KHAI-1-1.md` (báo cáo lịch sử, giữ nguyên) — đúng.

## Kiểm chứng tự chạy (cargo 1.100.1, `~/.cargo/bin/cargo`)

Lệnh theo phiếu: `cargo test calls::`.

- **Nhánh thợ `497317305`** (worktree `~/workspace/review-wt-2-7`): lần 1: 169 đậu / 41 lỗi; lần 2: **168 đậu / 42 lỗi** (khớp đúng số thợ ghi), 472 test lọc ra. Danh sách 42 test lỗi đã lưu (`/tmp/fail-branch.txt`).
- **Gốc `3f2eb2d2c`** (worktree `~/workspace/review-wt-2-7-base`): lần 1: 167 đậu / 43 lỗi; lần 2: 169 đậu / 41 lỗi. Hợp 2 lần chạy gốc so với nhánh: mọi test lỗi ở nhánh đều lỗi ở gốc ít nhất 1 lần (`comm -23` rỗng) — **0 hồi quy**.
- **2 test nhạy (dao động giữa các lần chạy, cả hai phía):** `calls::udp::tests::browser_mic_backlog_is_bounded_to_160ms_and_never_errors` (giới hạn 160ms, máy chia sẻ 1.5 CPU) và `calls::service::signaling_tests::incoming_call_and_video_request_resolve_contact_name_and_status` (panic `unwrap()` trên `None` ở `signaling_tests.rs:351`, đua thứ tự phân giải tên liên hệ — không chạm `phone_received`, không chạm dòng sửa). Cả hai đều khi đậu khi lỗi ở cả nhánh lẫn gốc, không phải hồi quy.
- **42 lỗi còn lại đều là lỗi môi trường VM** như thợ mô tả: sandbox chặn gửi UDP (`Operation not permitted`, `Resource temporarily unavailable`), DNS (`dns_cache_khong_nho_loi`), vài test nhạy giờ; không lỗi nào nhắc `phone_received` hay chạm dòng sửa.
- **Đột biến (tương đương cho bản xóa mã chết):** không có test mới nào được thêm — đúng, vì thay đổi chỉ xóa mã chết, không đổi hành vi. Phép kiểm tương đương là chạy lại trên mã gốc (đã gỡ bản sửa): tập lỗi giống hệt nhánh (chênh lệch duy nhất là 2 test nhạy giờ nói trên). Khôi phục cờ cũng không đổi hành vi vì không có reader nào — đã chứng minh bằng grep, không cần chạy thêm.

## Tự soát OCR (ủy quyền, chỉ `ocr delegate`)

- `ocr --version`: open-code-review v1.14.7 (máy soát; thợ không ghi phiên bản OCR trong báo cáo).
- `ocr delegate preview --format json --from 3f2eb2d2c --to 497317305`: 4 tệp, 2 soát được (`src/calls/media.rs`, `src/calls/udp.rs`), 2 loại trừ (`.md`, `unsupported_ext`).
- `ocr delegate rule --format json` trên 2 tệp soát được: 0 finding (chế độ delegate chỉ trả luật, con tự soát theo luật).
- Tự soát theo luật: diff chỉ là xóa (không thêm `unwrap`/`expect`/`panic`, không `unsafe`, không thay đổi thứ tự khóa/atomic — chỉ bớt 2 lần ghi atomic trên đường nóng); không vỡ API (không implementor nào override phương thức đã bỏ); không bí mật, không đường dẫn tuyệt đối, không dữ liệu người dùng trong diff. **0 finding.**

## An ninh và phạm vi

- An ninh: không có bí mật/token/đường dẫn tuyệt đối/dữ liệu người dùng trong diff; không lệnh shell ghép chuỗi; không nuốt lỗi mới (chỉ xóa ghi cờ).
- Phạm vi: đúng 4 tệp trong phạm vi phiếu; không thêm tính năng, không refactor ngoài đề.
- Không sửa code người khác, không push main/GitHub.

## Lưu ý về base (cho bước gộp GOP-2, GM quyết)

- Nhánh thợ tạo từ `muse/muse3-tho-rust/RALO-TRIEN-KHAI-1-1` @ `3f2eb2d2c`. Ghi chú của GM "khác cơ sở vòng 2 `efb7cafc2` đúng 1 commit" chưa chính xác theo nghĩa cây mã: `efb7cafc2` là commit chụp cây, cây của nó giống hệt `8e62a49d6` (`git diff 8e62a49d6 efb7cafc2` rỗng); còn `3f2eb2d2c` chứa 5 commit công việc P0 của -1-1 trên `8e62a49d6`. So với `efb7cafc2`, nhánh này khác **6 commit / 653 insertions / 15 tệp** (`git diff --stat efb7cafc2..497317305`), gồm toàn bộ delta P0 của -1-1 (relay/service/trace/udp/tests) cộng 1 commit bỏ cờ. Phần P0 này đã REVIEW PASS ở phiếu -1-1 (commit `a9041faf9`), nên không chặn verdict — nhưng khi gộp GOP-2 phải tính là nhánh mang theo cả công việc -1-1, không chỉ riêng bản bỏ cờ.
- Merge-base của nhánh thợ với `efb7cafc2` là `67bca1dc7`.

## Lỗi còn lại (low, GM quyết)

- **L1 — Ghi chú base của GM chưa chính xác (xem mục trên):** nhánh mang cả delta P0 của -1-1 so với base vòng 2, không chỉ 1 commit. Cần GM ghi chú đúng cho bước gộp GOP-2. Không chặn PASS vì phần P0 đã REVIEW PASS.
- **L2 — Tệp `.md` phiếu ghi sai người nhận:** `bang-viec/RALO-TRIEN-KHAI-2-7.md` ghi người nhận `muse3-tho-rust`, trong khi JSON giao `muse8-tho-rust` (đúng người làm). Metadata phiếu cũ, nhờ GM sửa.

## Mục chưa kiểm + lý do

- **Kiểm sống / cuộc gọi thật:** chưa kiểm bằng tài khoản Zalo thật hay relay thật (phạm vi phiếu cấm thử lệnh GHI trên tài khoản thật; thay đổi chỉ xóa cờ chết, đã chứng minh không đổi hành vi bằng tập test giống hệt — kiểm sống không thêm thông tin cho verdict này).
- **42 test lỗi môi trường:** cần chạy lại `cargo test calls::` trên máy cho phép UDP loopback để thấy toàn bộ xanh; con đã chứng minh chúng lỗi giống hệt ở bản gốc.
- **Toàn bộ test suite:** phiếu chỉ yêu cầu `cargo test calls::` nên con không chạy full suite (472 test ngoài phạm vi bị lọc ra).
- **Clippy:** không chạy (phiếu chỉ yêu cầu `cargo test calls::`; thay đổi là xóa mã, biên dịch đã chứng minh qua test).
- **Báo cáo thợ không ghi phiên bản OCR tự soát:** thợ không ghi đã chạy OCR delegate; con đã chạy thay (0 finding, xem trên).

## Bằng chứng kiểm định

- Nhánh báo cáo: `muse/muse6-kiem-dinh/RALO-TRIEN-KHAI-2-7` (commit báo cáo xem `git log`).
- `cargo test calls::` nhánh: 168 đậu / 42 lỗi (lần 2); gốc `3f2eb2d2c`: 167/43 (lần 1), 169/41 (lần 2); hợp tập lỗi trùng nhau, 0 hồi quy.
- `ocr delegate preview`: 4 tệp / 2 soát được / 0 finding; `ocr delegate rule` trên `src/calls/media.rs`, `src/calls/udp.rs`: 0 finding.
- `git grep phone_received 497317305`: 0 kết quả trong `src/`.
- Không ghi được phiếu (quyền root:muse-gm) — nhờ GM tự cập nhật `trang_thai=xong`, `review_pass=true`.
