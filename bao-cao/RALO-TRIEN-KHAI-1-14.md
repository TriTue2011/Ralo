# Báo cáo RALO-TRIEN-KHAI-1-14 — macOS P3-2 / P3-4 / P3-5 / P3-6 / P3-7

- **Phiếu:** RALO-TRIEN-KHAI-1-14 (GM giao 20:32:37+07 ngày 2026-12-01 qua `msg-20261201-gm-giao-RALO-TRIEN-KHAI-1-14-muse3`)
- **Nhánh:** `muse/muse3-tho-rust/RALO-TRIEN-KHAI-1-14`, nền `nguon/ralo-ralo-tich-hop-b145 @ 8e62a49d6`
- **Người làm:** muse3-tho-rust (Thợ Rust)
- **Hoàn thành:** 22:19+07 ngày 2026-12-01 (chờ Kiểm Định)
- **Commit:** 8 commit, đầu nhánh `b3e4011c4` (xem mục 2)

## 1. Tóm tắt

| Mục | Nội dung | Commit | Trạng thái |
|---|---|---|---|
| P3-1 (nền, cherry-pick từ -1-7) | Nâng tao 0.31→0.37.3, wry 0.47→0.57.4; sửa `with_new_window_req_handler` theo API mới | `5f9af6308`, `3304eb7c9` | Xong |
| P3-2 | Quyền camera/mic luôn hỏi người dùng (Prompt), không tự cấp | `0ff20f41f` | Xong |
| P3-4 | Single-instance + menu bar + tray macOS | `cefee3145` | Xong |
| P3-5 | Thông báo hệ thống + badge Dock + tự khởi động macOS | `4dddf6e29` | Xong (có sửa hồi quy, mục 5) |
| P3-6 | Chế độ Nâng cao cho tab Dịch vụ (ẩn mặc định 196 dịch vụ nâng cao) | `9d8a02d7a` | Xong |
| P3-7 | Cửa sổ video: kẹp bounds theo màn hình thật, chặn drop, ghi rõ sleep/lock | `4cde896e4` | Xong, có lệch kế hoạch (mục 4) |
| Sửa hồi quy P3-5 | typeof-guard + cập nhật test setUi Notification | `b3e4011c4` | Xong |

Kiểm chứng tổng hợp (mục 6): Rust bin 31/31, Node macOS 83/83, full Node 469 test 423/46 (khớp tập fail nền, không hồi quy), contract `MAC_RALO_CHECK_OK=1` (9 check), `cargo check --all-targets` không thêm warning, `git diff --check` sạch, rustfmt sạch code mới, OCR delegate 0 critical/high/medium.

## 2. Chi tiết từng mục

### P3-1 — Nâng cấp tao/wry (cherry-pick từ -1-7, nền tảng cho cả phiếu)

- `5f9af6308`: tao 0.31→0.37.3, wry 0.47→0.57.4; sửa `with_new_window_req_handler` theo API mới (`NewWindowResponse::Deny`).
- `3304eb7c9`: sửa test Node theo API wry 0.57; ngắt dòng `macos.yml` ≤160 ký tự theo `kiem_addon_ci`.
- Lý do có trong nhánh này: toàn bộ P3-2/P3-4/P3-5/P3-7 dùng API wry 0.57 (drag-drop handler, permission handler, `ipc.postMessage`); không nâng thì không làm được các mục sau.

### P3-2 — Quyền camera/mic luôn hỏi người dùng (`0ff20f41f`)

- Rust: `with_permission_handler(permission_response_for)` — camera/mic trả `Prompt`, không tự cấp; quyền bị từ chối ở tầng WKWebView được báo về native chỉ để ghi log (`reportMacPermissionDenied`, không tự cấp lại).
- Kiểm chứng: test Rust bin (nền 12 test, xem mục 6).

### P3-4 — Single-instance + menu bar + tray (`cefee3145`, 21:29:59+07)

- Single-instance: khóa `fs2` flock + `POST /__mac/focus` để cửa sổ cũ hiện lên khi mở bản thứ hai.
- Menu bar: menu macOS native; tray: `AppIcon.png`.
- Kiểm chứng lúc commit: `cargo test --bin` 22/22 (7 test mới), camera 10/10, contract `MAC_RALO_CHECK_OK=1`.

### P3-5 — Thông báo hệ thống + badge Dock + tự khởi động (`4dddf6e29`, 21:51+07)

- **Thông báo hệ thống:** `UNUserNotificationCenter` qua `objc2-user-notifications 0.3.2` (KHÔNG dùng `NSUserNotification` đã lỗi thời, không dùng `mac-notification-sys`). IPC mới `notify_message` / `request_notification_permission`. Web: `notifyIncoming` gửi IPC trên macOS thay vì `Notification` của trình duyệt; `notifyOn` trên macOS chỉ cần cờ người dùng đã bật (quyền hệ thống do Rust xin).
- **Badge Dock:** `NSDockTile.setBadgeLabel` qua IPC `set_notification_badge`; `renderBadges` chỉ gửi khi số chưa đọc đổi (tránh spam IPC mỗi lần vẽ lại).
- **Tự khởi động:** LaunchAgent `io.github.tritue2011.ralo` (RunAtLoad), IPC `set_autostart`; checkbox trong Cài đặt (chỉ macOS). Trạng thái checkbox = lần yêu cầu cuối (localStorage); phía Rust không trả trạng thái plist về — ghi rõ trong báo cáo và trong comment code.
- Phụ thuộc thêm vào `Cargo.toml` với `default-features = false` + feature tối thiểu (default đầy đủ kéo `objc2-core-video`, không có trong cache).
- Kiểm chứng lúc commit: Rust bin 30/30 (8 test mới), Node macOS 83/83 (9 test mới trong `tests/macos_notification_test.cjs`), contract `MAC_RALO_CHECK_OK=1` (thêm check P3-5).

### P3-6 — Chế độ Nâng cao cho tab Dịch vụ (`9d8a02d7a`)

- Thêm cờ `S.svcAdvanced` (mặc định tắt): ẩn 196 dịch vụ nâng cao (`_pg === "doanh_nghiep"` hoặc `svcHasSideEffect(s)`); có toggle "Nâng cao" + đếm số đang ẩn.
- **CHƯA làm:** chuyển test-hook sang SvcAdvanced — cố tình hoãn, quyết sau P3-4/P3-5/P3-7 (đổi 38 file test), đã ghi trong commit. Không phải thiếu sót quên làm.

### P3-7 — Cửa sổ video (`4cde896e4`, 22:01+07)

- **Clamp bounds theo màn hình thật:** hàm thuần `clamp_bounds_to_work_areas` (đã có sẵn từ trước, không viết lại) được nối runtime vào `build_video_window`: `clamp_bounds_to_work_areas(bounds, &current_work_areas())`. `current_work_areas()` mới (macOS-only): `NSScreen::screens` + `visibleFrame`/`frame`, đổi gốc Cocoa (dưới-trái) sang gốc trên-trái; danh sách rỗng thì giữ nguyên bounds. Bounds đã lưu từ lần trước cũng được kẹp ở đây vì chỉ dùng qua hàm này.
- **Drop:** cửa sổ video gắn `with_drag_drop_handler` — Enter/Over/Leave → `false`, Drop → `sanitize_dropped_paths` (chỉ file thật còn tồn tại, tối đa 64, giữ thứ tự, khử trùng) + ghi log + `true` (chặn để WebKit khỏi điều hướng cửa sổ khỏi cuộc gọi).
- **Paste ảnh screenshot:** ĐÃ CÓ từ trước, không sửa — handler paste nhận `clipboardData.items` → `stageFiles` (`static/zalo/app.js:11002`, test `tests/zalo_audit_fixes_test.cjs:1177`).
- **Sleep/lock:** chỉ thêm comment trên `connectSse` — SSE tự nối lại qua `ZaloSse.createSseRecovery` (onRecover catch-up); không đổi logic reconnect. Cuộc gọi video có thể mất hình tạm thời khi máy ngủ, webui tự nối lại khi mở máy.
- **`#vidwin` (web):** KHÔNG thêm `clampVideoWindowRect` — CSS đã kẹp (`static/zalo/app.css:672`: `position: fixed`, width theo viewport, max-height 100vh); kéo PiP đã kẹp trong box (`app.js:7720`). Thêm code JS sẽ là code chết.
- Kiểm chứng lúc commit: đỏ-trước-xanh (1 test Rust mới `sanitize_dropped_paths`); Rust bin 31/31, Node macOS 83/83, contract `MAC_RALO_CHECK_OK=1` (thêm check P3-7 + 2 mutation guard).

## 3. Lệch kế hoạch P3-7 (có căn cứ, báo cáo thẳng)

Kế hoạch viết: Drop → IPC → `stageFiles()` trên cửa sổ chính. **Không làm theo**, vì làm theo sẽ hỏng:

1. `stageFiles` cần File thật (`URL.createObjectURL(f)`, `f.name.slice`); chuỗi đường dẫn từ IPC không tạo được File → `renderTray` crash.
2. Ngữ nghĩa wry 0.57 đã kiểm trực tiếp trong `~/.cargo/registry/src/*/wry-0.57.4/src/wkwebview/drag_drop.rs`: handler trả `true` ở Drop sẽ nuốt mất DOM drop (phá luồng staging đang chạy tốt qua mainpane); trả `false` thì wry ép `Copy` ở vị trí bất kỳ (nguy cơ điều hướng).
3. Quyết định: **cửa sổ chính KHÔNG gắn handler** (DOM drop đã stage File thật qua mainpane); **chỉ cửa sổ video gắn handler** (nơi không có chỗ thả tệp). Ghi rõ lý do trong comment code tại `build_video_window`.

## 4. Hồi quy P3-5 phát hiện ở vòng kiểm cuối — đã sửa (`b3e4011c4`)

Khi chạy full Node suite để đối chiếu nền (469 test), phát hiện 9 fail do P3-5 gây ra (không phải do nền):

1. **`macVideoWinSupported is not defined` (8 test):** `renderBadges`/`notifyIncoming` gọi `macVideoWinSupported()` trực tiếp. Một số test (`sse_recovery_test.cjs`, `zalo_cam_xuc_test.cjs`) eval riêng các hàm này tách rời khỏi app.js nên tên hàm không tồn tại trong scope → `ReferenceError`. Sửa: `typeof macVideoWinSupported === "function" && macVideoWinSupported()` (short-circuit, an toàn với tên chưa khai báo).
2. **Test (n) `zalo_audit_fixes_test.cjs`:** assertion cũ "ẩn `#set-notify` khi không có Notification" không còn đúng trên macOS — P3-5 cố tình hiện checkbox trên app macOS (thông báo qua trung tâm native, không cần API Notification). Cập nhật test theo hành vi đúng: macOS phải HIỆN `#set-notify` (nhãn "hệ thống macOS") + `#set-autostart`; thêm ca web (không Notification, không macOS) phải ẨN cả hai.
   - Hiệu ứng phụ khi assertion cũ đỏ: test abort giữa chừng, vòng lặp nền trong mock (fetch mock trả ngay + timer mock không chạy) quay không giới hạn → OOM sau ~20s. Sửa assertion thì hết (test (n) chạy 0,6s). Đây là đặc tính của harness mock, không phải lỗi production.
3. Đối chiếu sau sửa: full Node **469 test 423/46** — nền 457/411/46: +12 test mới đều xanh, 46 fail giữ nguyên = **45 thiếu Chrome + 1 lỗi JS cũ** (`syncMacVideoWindow is not defined` ở `zalo_dong_bo_trang_thai_test.cjs` — kiểm trực tiếp trên worktree nền: fail y hệt 3/4, có sẵn từ trước, không sửa trong phiếu này vì ngoài phạm vi).

## 5. Kiểm chứng tổng hợp (chạy lại toàn bộ sau commit cuối)

| Kiểm chứng | Kết quả |
|---|---|
| Rust bin (`cargo test --features macos-app --bin zalo-rs-macos`) | **31/31** (nền 12 → +7 P3-4 → +8 P3-5 → +1 P3-7; đỏ-trước-xanh cho mỗi hàm thuần mới) |
| Node macOS (9 file) | **83/83** (72 nền + 9 mới P3-5 + camera 10/10) |
| Full Node (`node --test --test-concurrency=1 tests/*.cjs`) | **469 test, 423 pass, 46 fail** = 45 thiếu Chrome + 1 lỗi JS cũ có sẵn trên nền; không hồi quy (mục 4) |
| Contract (`tests/contract/kiem_macos_ralo.py`) | **MAC_RALO_CHECK_OK=1** (9 check: plist, icns, png, workflow, mutation guard, P3-2, P3-4, P3-5, P3-7; mỗi check P3-5/P3-7 có mutation guard riêng) |
| `cargo check --all-targets` | exit 0, không thêm warning |
| `git diff --check` | sạch |
| rustfmt (code mới P3-5/P3-7) | sạch (file có fmt diff cũ ở chỗ khác, không đụng tới) |
| OCR delegate (`ocr delegate preview/rule --from 8e62a49d6`) | 9/10 file reviewable (Cargo.lock excluded); tự soát theo rule: **0 critical/high/medium**. Ghi chú không chặn: badge Dock hiện số thô (không cắt 99+ như title web — hành vi native cố tình); checkbox autostart phản ánh lần yêu cầu cuối, không phải trạng thái plist thật. |

Lưu ý chạy test: full Node suite phải chạy `--test-concurrency=1` (chạy mặc định song song bị OOM-killer giết trên máy con, dù tóm tắt vẫn in đủ); OOM này là giới hạn máy con, không phải lỗi test.

## 6. CHƯA KIỂM (cần GM / Kiểm Định / CI macOS / Mac thật)

- **Biên dịch nhị phân macOS thật:** không làm được trên máy con (Linux). `cargo check --target aarch64-apple-darwin` dừng ở build script `objc2-exception-helper` (cc Linux không hiểu cờ `-arch`) — cùng giới hạn đã gặp ở -1-7. Toàn bộ code macOS mới chỉ được kiểm bằng `cargo test`/`cargo check` trên Linux (code macOS-only biên dịch qua `#[cfg(test)]`/`#[cfg(any(target_os = "macos", test))]`).
- **Chạy thật trên Mac:** thông báo hệ thống thật (bấm vào thông báo chỉ kích hoạt lại app — chưa có `UNUserNotificationCenterDelegate`, cần `define_class!`, ngoài phạm vi phiếu), badge Dock thật, LaunchAgent thật (đăng nhập lại), single-instance thật, menu/tray thật, rút màn phụ, kéo file từ Finder vào cửa sổ video, ngủ/mở máy trong cuộc gọi.
- **Kiểm sống Ralo:** P3-5/P3-7 chưa kiểm trên tài khoản/nhóm thử (con không có tài khoản thử, không dùng tài khoản thật) — cần GM cung cấp hoặc chạy kiểm giúp.
- **Quy trình kiểm sống gợi ý cho Kiểm Định:** (1) mở app macOS lần 2 → cửa sổ cũ focus, không mở bản mới; (2) bật thông báo trong Cài đặt → nhận tin khi cửa sổ ẩn → thông báo hệ thống hiện + bấm vào quay lại app; (3) có tin chưa đọc → badge Dock hiện số, đọc hết → badge mất; (4) bật tự khởi động → đăng xuất/đăng nhập lại macOS → app tự mở; (5) kéo cửa sổ video sang màn phụ rồi rút màn → cửa sổ về màn chính, không mất; (6) kéo file từ Finder vào cửa sổ video → không điều hướng, cuộc gọi tiếp tục; kéo file vào cửa sổ chính → stage như thường.

## 7. Ghi chú cho Kiểm Định / GM

- P3-6: test-hook chưa chuyển sang SvcAdvanced là quyết định có chủ ý (đổi 38 file test), không phải sót — quyết sau P3-4/P3-5/P3-7.
- P3-7 lệch kế hoạch Drop→IPC→`stageFiles` là có căn cứ (mục 3) — nhờ Kiểm Định xác nhận hướng này thay vì làm theo kế hoạch cũ.
- Hồi quy P3-5 (mục 4) đã sửa xong trong cùng phiếu, full suite đối chiếu nền sạch.
- Báo cáo này được commit riêng sau các commit code (xem `git log`).
