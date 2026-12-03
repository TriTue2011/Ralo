# Báo cáo gộp RALO-TRIEN-KHAI-2-GOP (vòng 2)

## 1. Vì sao có mã này

Gộp toàn bộ công việc vòng 1 tồn đọng (15 nhánh) + vòng 2 của các thợ (10 nhánh) +
patch cuối RALO-TRIEN-KHAI-2-8 (vòng 2) + báo cáo Kiểm Định vào một nhánh duy nhất
`muse/muse3-tho-rust/RALO-TRIEN-KHAI-2-GOP`, nền `efb7cafc2`, để Codex soát gộp rồi
ba cho Claude soát cuối. Mỗi nhánh gộp bằng 1 commit riêng (`--no-ff`), không gộp
nguyên nhánh review (chỉ checkout tệp `bao-cao/*KIEM-DINH*.md`).

## 2. Dữ liệu lấy từ đâu

- 15 nhánh vòng 1 + 10 nhánh vòng 2: đầu nhánh đã kiểm SHA trước khi gộp (36 SHA).
- Patch `RALO-TRIEN-KHAI-2-8-vong2.patch` (490 dòng, sha256
  `88a9d9b2f6e48770a3820d920e98caabe772499c4f4698f96bc95f22792b70fa`) — bản cuối
  của 2-8, Codex soát lần 3 REVIEW PASS.
- `tests/contract/kiem_svc_catalog.py` của Codex, nhánh
  `nguon/codex-muse-ralo-2-8-soat-lan-3` @ `3cb283995`.
- 11 tệp báo cáo Kiểm Định từ 10 nhánh review (`muse/muse6-kiem-dinh/...`).
- Số đếm dịch vụ đếm THẬT từ `src/rest/svc_catalog.json` + `svc_actions.txt` sau
  mỗi lần gộp, không tin số trong comment của nhánh.

## 3. Đã thay đổi gì

### Bước 1 — vòng 1 (15/15, xong)

| Nhánh | Commit gộp | Ghi chú |
|---|---|---|
| -10 | 3bbcb9198 | Test mới `ralo_bao_cao_vi_pham` 9/9 |
| -11 | 4549bda1e | Thêm khóa `sync_profiles` (moi_lam) |
| -12 | 14ff8a230 | Xung đột `svc_actions.txt`: hợp nhất 2 token mới → tổng 327 |
| (đồng bộ số đếm) | 99861483f | 326→327 khóa, moi_lam 53→54, chua_kiem_chung GIỮ 71 |
| -13 | ba69b78a9 | Chỉ Rust |
| -14 | 248b83e13 | Ẩn dịch vụ advanced mặc định; dedup P1-9 bản -14 (về sau bị thay, xem dưới) |
| -15 | 6bfb14bfe | Cloud tab 8/8 |
| -16 | c799ecee7 | Xóa `resolve_service_host` khỏi svc_native.rs; `get_viewer_key` dùng AUTH_HOST |
| -5-sua1 | c6d389961 | P2 webui 16/16 |
| B2 | c5235652e | Chỉ Rust |
| B5 | 0c2482ece | Chỉ Rust |
| B6 | 8edff4f68 | Feed 6/6 |
| B6-sua1 | cad799509 | Chỉ Rust |
| B7 | 91f6ce190 | Tìm trong lịch sử 4/4 |
| B8 | 7dbd3235e | Status box 3/3 (đồng bộ số đếm trong commit gộp) |
| B8-sua1 | 800eacd04 | Chỉ sửa test status box |

### Bước 2 — vòng 2 (10/10, xong)

| Nhánh | Commit gộp | Ghi chú |
|---|---|---|
| 2-1 | 8368bd3de | Kiểm pull ẩn danh 4/4 |
| 2-3 | e80bda9c4 | P2 webui 18/18 |
| 2-4 | 897ec3969 | Thêm khóa `invite_members_v2` (moi_lam) → tổng 328; 7 file xung đột |
| 2-5 | 325e4f06c | Chỉ Rust |
| 2-6 | 01fdd0ce3 | XÓA 15 file .pyc đã track từ nền; `kiem_khong_pyc.py` đạt |
| 2-7 | dd397cd95 | P0 của -1-1 (không gộp lại -1-1); calls:: +12/13 passed, 2 test UDP mới fail theo mẫu sandbox |
| 2-10 | 45268dbac | Dedup P1-9: GIỮ bản 2-10, XÓA bản -14 (xem §4) |
| 2-11 | dfbd4bb01 | Giữ `sync_profiles`, `resolve_service_host` vẫn xóa |
| 2-15 | 8d74b2e27 | Giữ bản dedup 2-10 + tính năng `ack_sink` của 2-15 |
| 2-17 | bdd579162 | Sạch; group_call 1/1 |

### Bước 3 — patch 2-8 + kiểm tra catalog của Codex (ccf483893)

- Patch không áp sạch: 2 hunk lỗi. `svc_zca.rs`: cây gộp đã có bản `"raw"` hẹp của -14
  (chỉ đúng dạng `.replace(/^g/, "")`, bỏ qua lặng lẽ dạng khác) → THAY bằng bản tổng
  quát của 2-8 (mọi prefix `[A-Za-z0-9_-]` + replacement, lỗi rõ thay vì bỏ qua).
  `app.js`: hunk hook cuối — thêm tay 6 tên board vào danh sách hook hiện tại.
  Phần còn lại áp sạch qua bản lọc.
- `tests/contract/kiem_svc_catalog.py` của Codex @ 3cb283995: `valid_template_expr`
  chấp nhận đủ 191 template expr trong catalog gộp (0 lỗi), gồm 3 raw
  (`invite_members_v2`/`pin_board_topic`/`unpin_board_topic` grid). Sửa chuỗi báo
  cáo 325→328 theo số thật gộp.
- Thêm `btn-report` vào mock DOM `ralo_dich_vu_khung_chat_test.cjs`.

### Bước 4 — báo cáo Kiểm Định (0bb1b223d)

Checkout CHỈ 11 tệp `*-KIEM-DINH*.md` từ 10 nhánh review (2-1 có 2 tệp). Không
checkout `bao-cao/RALO-TRIEN-KHAI-2-N.md` của nhánh review (bản gộp đã có).

## 4. Các sửa chữa tích hợp (không thuộc nhánh nào)

1. **Dedup P1-9 thống nhất một bản (2-10, 2-15):** -14 và 2-10 cùng làm dedup bền
   bằng 2 cách khác nhau; 2-15 (dựa trên B4) mang lại toàn bộ bản -14 qua
   auto-merge. Quyết: giữ MỘT bản 2-10 (`call_dedup.json`, `EventDedup::load/save`,
   TTL 120s — đúng thiết kế Kiểm Định REVIEW PASS), xóa `load_dedup`,
   `DEDUP_TTL_MS`/`DEDUP_MAX`, trường `dedup_path`, đoạn nạp ở ctor; giữ tính năng
   thật của 2-15 (`ack_sink`: trường + `set_ack_sink` + dùng trong `duplicate`).
   Bỏ test `call_event_dedup_survives_restart_within_120s` của -14; đổi lệnh
   `restart_service` trong test B4 sang dạng sync của 2-10.
2. **`btn-report` (lỗi của -10, lan ra 22 tệp test):** `app.js` gọi
   `$("btn-report").addEventListener(...)` không kiểm null khi tải; mọi test có
   mock DOM riêng đều vỡ. Đã thêm `"btn-report"` vào mock của 22 tệp test
   (8 tệp trong lúc gộp từng nhánh + 14 tệp khi chạy kiểm cuối).
3. **CSS Safari 15 (B6, -10):** `.feed-badge` dùng `color-mix(` trần ngoài
   `@supports` → bỏ color-mix, giữ viền `var(--line)` (test cuộn-xuống cấm mọi
   color-mix sau `.msgs-stage`). `.report-payload` và `.feed-content` thiếu
   `overflow-wrap: break-word;` trước `anywhere` → bổ sung.
4. **`box.appendChild` → `box.append` (B7):** `setHistory()` gọi appendChild mà
   mock DOM của test lịch sử cũ không có (mock chỉ có `append`, như `h()` dùng).
   Đổi 1 từ, hành vi trên trình duyệt thật không đổi.
5. **Số đếm dịch vụ (sự thật sau gộp):** tổng **328**, moi_lam **55**,
   chua_kiem_chung **71**, noi_san 24, da_kiem_chung 40, co_tac_dung 124, manual 3,
   zalo_404 6, loi 5; handler wire 82, zca 169, native 48, multistep 15, legacy 6,
   upload 5, manual 3, chua_trien_khai 0; unverified (zca hoặc multistep) 184;
   chua-list 250; advanced-hidden 198, default 124, advanced-on 322, both-on 328.
   `svc_actions.txt` giữ 2 đoạn đã xếp theo thứ tự của HEAD, chèn
   `invite_members_v2` trước `invite_user_to_groups`.

## 5. Kiểm chứng cuối (trên nhánh gộp)

- **Node toàn bộ** `node --test tests/*.cjs`: **538 test, 492 passed / 46 failed**.
  Tập 46 fail KHỚP Y HỆT nền `efb7cafc2` (457 test, 411/46): 45 thiếu Chrome
  (`spawn google-chrome ENOENT`, môi trường sandbox) + 1 `syncMacVideoWindow is
  not defined`. Không hồi quy; 81 test mới từ các nhánh gộp đều đạt.
- **Rust:** `cargo check --lib` đạt. `cargo test --lib` toàn bộ: **682 passed /
  55 failed** (log `gop2-cargo-full.log`, chạy 1345s). So với nền `efb7cafc2`
  (622/53): +60 passed (test mới từ các nhánh gộp), fail mới chỉ có 3 — 2 test
  UDP mới của 2-7 (chữ ký sandbox, chỉ đạt trên CI có UDP thật) + 1 test QR
  flaky (chạy lẻ ĐẠT); 1 test phone_sync của nền nay đạt. **Không hồi quy.**
  Kiểm từng phần đã xong: `dedup` 17/17, `b4_` 12/12, signaling_tests 47/5
  (5 fail khớp nền), pin 2-8 1/1, group_call 1/1. `rest::` chạy đủ 1 lần: 175/8,
  trong đó 7 fail khớp nền, 1 fail (status box, số đếm cũ 325) đã sửa xong và
  chạy lẻ đạt — chưa chạy lại đủ rest:: sau sửa (nằm trong lần chạy toàn bộ).
- **Hợp đồng:** `kiem_khong_pyc.py` ĐẠT (0 .pyc, 1760 tệp track);
  `kiem_pull_an_danh.sh` ĐẠT; `kiem_addon_ci.py` ĐẠT; `kiem_loader.py` ĐẠT (0 hỏng);
  `kiem_macos_ralo.py` ĐẠT. `kiem_svc_catalog.py` KHÔNG chạy được (thiếu
  `tham-khao/python-app/ha_zalo_call/catalog.json`, không có ở đâu — Codex cũng
  gặp y vậy; đã kiểm validator của Codex bằng tay trên 191 expr: 0 lỗi).
  `kiem_hop_dong`/`kiem_m6` cần máy chủ đang chạy; `kiem_m10_binary`/
  `kiem_m11_video`/`kiem_m4b_wire` cần module/binary chưa build; `kiem_m4b/m5_snapshot`
  cần tệp contract trong `target/` chưa sinh.
- **"Test P2":** trong phiếu không có định nghĩa trong repo. Kiểm thay thế đã dùng:
  `node --check` file JS đổi + chạy test Node liên quan + kiểm .pyc (0 mới).

## 6. Điều kiện có sẵn từ nền (để GM quyết, không tự sửa)

- 15 file `.pyc` đã track tại nền — ĐÃ XÓA bởi gộp 2-6 (ghi nhận thay đổi này).
- `tests/contract/kiem_svc_catalog.py` không chạy được (thiếu catalog.json) — xem §5.
- Codex ghi `ralo_board_pin_toggle_test.cjs` là 165 dòng / 6 test (chạy 6/6 trên
  nhánh của họ); bản trong patch là 120 dòng / 4 test (chạy 4/4 ở đây). Nhánh của
  họ rẽ từ dòng khác; chưa đối chiếu chéo.
- Kiểm sống trên tài khoản TEST / máy Mac thật / CI macOS vẫn chưa làm cho các
  phiếu đã gộp (2-15, 2-17, 2-10, -1-7/-1-14...); các test UDP sandbox fail theo
  mẫu nền, chỉ kiểm được trên CI có UDP thật.

## 7. Nhật ký gộp

Chi tiết từng lần gộp, xung đột và bài học: `~/workspace/nha-muse/gop2-tien-do.md`.
Log kiểm: `gop2-node-full2.log` (Node toàn bộ), `gop2-node-nen.log` (nền),
`gop2-cargo-full.log` (Rust toàn bộ), `gop2-rest-2-4.log`, `gop2-calls-2-7.log`,
`gop2-calls-nen.log`, `gop2-board-2-8b.log`, `gop2-tin-ghim-2-8.log`.
