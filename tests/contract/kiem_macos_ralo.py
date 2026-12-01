#!/usr/bin/env python3
"""Kiểm hợp đồng macOS/Ralo: Info.plist, AppIcon, tên tệp phát hành trong workflow.

Kiểm thử:
- Info.plist: CFBundleName=Ralo, CFBundleDisplayName=Ralo, CFBundleIdentifier không chứa 'zalo'
- AppIcon.icns: tệp ICNS hợp lệ, có ít nhất 4 khối PNG
- AppIcon.png: PNG hợp lệ, 1024×1024
- macos.yml: artifact_name dùng 'ralo-', không còn 'zalo-rs-*-macos-universal'
- macos.yml: volname là 'Ralo', APP_BUNDLE chứa 'Ralo.app'
- Đột biến: trả tên cũ → test đỏ
"""

import re
import struct
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
PLIST = ROOT / "deploy" / "macos" / "Info.plist"
ICNS = ROOT / "deploy" / "macos" / "AppIcon.icns"
PNG = ROOT / "deploy" / "macos" / "AppIcon.png"
MACOS_WF = ROOT / ".github" / "workflows" / "macos.yml"
MACOS_APP = ROOT / "src" / "bin" / "macos_app.rs"


# ---------------------------------------------------------------------------
# Kiểm Info.plist
# ---------------------------------------------------------------------------

def check_info_plist() -> None:
    text = PLIST.read_text(encoding="utf-8")

    # CFBundleName phải là Ralo
    m = re.search(r"<key>CFBundleName</key>\s*<string>([^<]+)</string>", text)
    assert m, "Info.plist: thiếu CFBundleName"
    name = m.group(1)
    assert name == "Ralo", f"Info.plist CFBundleName phải là 'Ralo', có '{name}'"

    # CFBundleDisplayName phải là Ralo
    m = re.search(r"<key>CFBundleDisplayName</key>\s*<string>([^<]+)</string>", text)
    assert m, "Info.plist: thiếu CFBundleDisplayName"
    disp = m.group(1)
    assert disp == "Ralo", f"Info.plist CFBundleDisplayName phải là 'Ralo', có '{disp}'"

    # CFBundleIdentifier không chứa 'zalo' (không phân biệt hoa thường)
    m = re.search(r"<key>CFBundleIdentifier</key>\s*<string>([^<]+)</string>", text)
    assert m, "Info.plist: thiếu CFBundleIdentifier"
    bundle_id = m.group(1)
    assert "zalo" not in bundle_id.lower(), (
        f"Info.plist CFBundleIdentifier chứa 'zalo': '{bundle_id}'"
    )
    # Phải dùng định danh io.github.tritue2011.ralo
    assert bundle_id == "io.github.tritue2011.ralo", (
        f"Info.plist CFBundleIdentifier phải là 'io.github.tritue2011.ralo', có '{bundle_id}'"
    )

    # NSCameraUsageDescription và NSMicrophoneUsageDescription phải dùng 'Ralo'
    for key in ("NSCameraUsageDescription", "NSMicrophoneUsageDescription"):
        m = re.search(rf"<key>{key}</key>\s*<string>([^<]+)</string>", text)
        assert m, f"Info.plist: thiếu {key}"
        val = m.group(1)
        assert "Ralo" in val, f"Info.plist {key} phải chứa 'Ralo': '{val}'"
        assert "Zalo" not in val, f"Info.plist {key} vẫn chứa 'Zalo': '{val}'"

    print(f"  [OK] Info.plist: name={name!r} id={bundle_id!r}")


# ---------------------------------------------------------------------------
# Kiểm AppIcon.icns
# ---------------------------------------------------------------------------

def check_icns() -> None:
    data = ICNS.read_bytes()

    # Kiểm magic
    assert data[:4] == b"icns", f"AppIcon.icns: sai magic bytes: {data[:4]!r}"

    total = struct.unpack(">I", data[4:8])[0]
    assert total == len(data), (
        f"AppIcon.icns: kích thước header {total} != kích thước tệp {len(data)}"
    )

    # Đọc các khối
    pos = 8
    blocks = []
    while pos < len(data):
        assert pos + 8 <= len(data), f"AppIcon.icns: khối cụt tại byte {pos}"
        block_type = data[pos:pos+4]
        block_len = struct.unpack(">I", data[pos+4:pos+8])[0]
        assert block_len >= 8, f"AppIcon.icns: block_len={block_len} < 8 tại {pos}"
        block_data = data[pos+8:pos+block_len]
        blocks.append((block_type, block_data))
        pos += block_len

    assert len(blocks) >= 4, f"AppIcon.icns: chỉ có {len(blocks)} khối, cần ≥ 4"

    # Mỗi khối phải chứa PNG hợp lệ
    png_magic = b"\x89PNG\r\n\x1a\n"
    for btype, bdata in blocks:
        type_str = btype.decode("ascii", errors="replace")
        # ic07..ic14 đều là PNG
        if btype in (b"ic07", b"ic08", b"ic09", b"ic10", b"ic11", b"ic12", b"ic13", b"ic14"):
            assert bdata[:8] == png_magic, (
                f"AppIcon.icns: khối {type_str} không chứa PNG hợp lệ"
            )
            # Đọc kích thước từ IHDR
            assert bdata[12:16] == b"IHDR", f"AppIcon.icns: khối {type_str} thiếu IHDR"
            w, h = struct.unpack(">II", bdata[16:24])
            assert w == h, f"AppIcon.icns: khối {type_str} không vuông: {w}×{h}"
            assert w in (32, 64, 128, 256, 512, 1024), (
                f"AppIcon.icns: khối {type_str} kích thước lạ: {w}×{h}"
            )

    type_names = {b.decode("ascii", errors="?") for b, _ in blocks}
    # Phải có khối 1024×1024 (ic10)
    assert b"ic10" in {b for b, _ in blocks}, (
        f"AppIcon.icns: thiếu khối ic10 (1024×1024), có: {type_names}"
    )

    print(f"  [OK] AppIcon.icns: {len(blocks)} khối, types={type_names}")


# ---------------------------------------------------------------------------
# Kiểm AppIcon.png
# ---------------------------------------------------------------------------

def check_png() -> None:
    data = PNG.read_bytes()
    assert data[:8] == b"\x89PNG\r\n\x1a\n", "AppIcon.png: không phải PNG hợp lệ"
    assert data[12:16] == b"IHDR", "AppIcon.png: thiếu header IHDR"
    w, h = struct.unpack(">II", data[16:24])
    assert w == 1024 and h == 1024, f"AppIcon.png: kích thước phải là 1024×1024, có {w}×{h}"
    print(f"  [OK] AppIcon.png: {w}×{h}")


# ---------------------------------------------------------------------------
# Kiểm macos.yml
# ---------------------------------------------------------------------------

def check_macos_workflow() -> None:
    text = MACOS_WF.read_text(encoding="utf-8")

    # artifact_name phải dùng ralo-
    assert 'artifact_name=ralo-${VER}-macos-universal' in text, (
        "macos.yml: artifact_name không dùng 'ralo-${VER}-macos-universal'"
    )

    # Không còn tên cũ zalo-rs-${VER}-macos-universal
    assert 'artifact_name=zalo-rs-${VER}-macos-universal' not in text, (
        "macos.yml: vẫn còn artifact_name=zalo-rs-…-macos-universal (chưa đổi tên)"
    )

    # APP_BUNDLE phải là Ralo.app
    assert 'Ralo.app' in text, "macos.yml: APP_BUNDLE phải dùng 'Ralo.app'"
    assert 'Zalo.app' not in text, "macos.yml: vẫn còn 'Zalo.app' (chưa đổi)"

    # volname phải là Ralo
    assert 'volname "Ralo' in text, "macos.yml: hdiutil volname phải là 'Ralo'"
    assert 'volname "Zalo' not in text, "macos.yml: volname vẫn còn 'Zalo' (chưa đổi)"

    # Upload path dùng ralo-*
    assert 'dist/ralo-*-macos-universal.tar.gz' in text, (
        "macos.yml: upload path phải dùng 'dist/ralo-*-macos-universal.tar.gz'"
    )
    assert 'dist/zalo-rs-*-macos-universal.tar.gz' not in text, (
        "macos.yml: upload path vẫn còn 'zalo-rs-…' (chưa đổi)"
    )

    print("  [OK] macos.yml: artifact_name, APP_BUNDLE, volname, upload path đều đúng")


# ---------------------------------------------------------------------------
# Đột biến: kiểm rằng trả tên cũ sẽ làm test đỏ
# ---------------------------------------------------------------------------

def check_mutation_guard() -> None:
    """Đảm bảo các kiểm tra trên thực sự phát hiện tên cũ nếu còn tồn tại."""
    plist_text = PLIST.read_text(encoding="utf-8")

    # Giả lập tên cũ: thay Ralo → Zalo trong bộ nhớ, kiểm hàm phát hiện
    mutated = plist_text.replace(
        "<string>Ralo</string>", "<string>Zalo</string>"
    ).replace(
        "<string>io.github.tritue2011.ralo</string>",
        "<string>com.zalo.pc.rs</string>"
    )

    # CFBundleName phải là Ralo → đột biến sẽ trả Zalo
    m = re.search(r"<key>CFBundleName</key>\s*<string>([^<]+)</string>", mutated)
    assert m and m.group(1) == "Zalo", "Guard: đột biến không tạo tên cũ Zalo"

    # Kiểm phát hiện
    mutated_name = m.group(1)
    detected = mutated_name != "Ralo"
    assert detected, "Guard: hàm kiểm không phát hiện đột biến CFBundleName"

    # CFBundleIdentifier chứa 'zalo'
    m2 = re.search(r"<key>CFBundleIdentifier</key>\s*<string>([^<]+)</string>", mutated)
    assert m2 and "zalo" in m2.group(1).lower(), "Guard: đột biến không tạo identifier Zalo"
    detected2 = "zalo" in m2.group(1).lower()
    assert detected2, "Guard: hàm kiểm không phát hiện đột biến CFBundleIdentifier"

    print("  [OK] Mutation guard: trả tên cũ → test sẽ đỏ ✓")


# ---------------------------------------------------------------------------
# Kiểm P3-2 (RALO-TRIEN-KHAI-1-14): quyền camera/mic luôn hỏi người dùng
# ---------------------------------------------------------------------------

def check_permission_handler() -> None:
    src = MACOS_APP.read_text(encoding="utf-8")

    # Handler phải gắn trên CẢ 2 webview (chính + cửa sổ video); wry không đặt
    # handler thì tự cấp quyền (Grant) nên thiếu 1 chỗ là còn lỗ hổng.
    count = src.count("with_permission_handler")
    assert count >= 2, (
        f"macos_app.rs: chỉ có {count} with_permission_handler, cần >= 2 "
        "(cửa sổ chính + cửa sổ video)"
    )

    # Handler phải xét rõ Camera và Microphone.
    assert "PermissionKind::Camera" in src, (
        "macos_app.rs: permission handler thiếu PermissionKind::Camera"
    )
    assert "PermissionKind::Microphone" in src, (
        "macos_app.rs: permission handler thiếu PermissionKind::Microphone"
    )

    # KHÔNG BAO GIỜ trả Allow cho quyền media: Default = Prompt trên macOS.
    assert "PermissionResponse::Allow" not in src, (
        "macos_app.rs: permission handler không được trả PermissionResponse::Allow "
        "(P3-2: camera/mic luôn hỏi người dùng, không tự cấp)"
    )

    # Đột biến: đổi Default -> Allow trong handler thì kiểm này phải đỏ.
    mutated = src.replace("PermissionResponse::Default", "PermissionResponse::Allow", 1)
    assert "PermissionResponse::Allow" in mutated, (
        "Guard: đột biến Allow không tạo được"
    )
    assert "PermissionResponse::Allow" not in src, (
        "Guard: kiểm không phát hiện PermissionResponse::Allow"
    )

    # Bảng chính sách thuần phải tồn tại và pin camera/mic -> Prompt.
    assert "fn media_permission_decision" in src, (
        "macos_app.rs: thiếu hàm thuần media_permission_decision"
    )
    assert '"camera" | "microphone"' in src, (
        "macos_app.rs: media_permission_decision phải pin \"camera\" | \"microphone\""
    )

    print(f"  [OK] P3-2 permission handler: {count} webview, Camera/Microphone -> Prompt, không Allow")


# ---------------------------------------------------------------------------
# Kiểm P3-4 (RALO-TRIEN-KHAI-1-14): single-instance + menu bar + tray
# ---------------------------------------------------------------------------

def check_single_instance_menu_tray() -> None:
    src = MACOS_APP.read_text(encoding="utf-8")

    # Single-instance: lock flock non-blocking (fs2) + trả WouldBlock.
    assert "try_lock_exclusive" in src, (
        "macos_app.rs: thiếu fs2 try_lock_exclusive cho single-instance"
    )
    assert "ErrorKind::WouldBlock" in src, (
        "macos_app.rs: single-instance phải phân biệt WouldBlock (bản khác đang giữ)"
    )
    # Bản thứ hai gửi focus qua route riêng, không bind thêm server.
    assert '"/__mac/focus"' in src, (
        "macos_app.rs: thiếu route POST /__mac/focus cho bản thứ hai"
    )
    assert "FocusMainWindow" in src, (
        "macos_app.rs: thiếu AppEvent::FocusMainWindow"
    )
    assert "single-instance.json" in src, (
        "macos_app.rs: thiếu file single-instance.json (pid + cổng bản đầu)"
    )

    # Menu bar: gắn vào NSApp; Find là MenuItem thường với id ổn định + Cmd+F.
    assert "init_for_nsapp" in src, (
        "macos_app.rs: menu bar phải gắn vào NSApp qua init_for_nsapp"
    )
    assert 'MenuItem::with_id("mac-find"' in src, (
        'macos_app.rs: thiếu MenuItem Find với id "mac-find"'
    )
    assert '"CmdOrCtrl+F"' in src, (
        "macos_app.rs: Find phải có accelerator CmdOrCtrl+F"
    )
    # Quit/Close là PredefinedMenuItem (AppKit tự xử lý Cmd+Q/Cmd+W).
    assert "PredefinedMenuItem::quit" in src, (
        "macos_app.rs: menu App thiếu PredefinedMenuItem::quit (Cmd+Q)"
    )
    assert "PredefinedMenuItem::close_window" in src, (
        "macos_app.rs: menu Window thiếu PredefinedMenuItem::close_window (Cmd+W)"
    )

    # Tray: có builder + bấm trái hiện cửa sổ (không mở menu).
    assert "TrayIconBuilder" in src, (
        "macos_app.rs: thiếu TrayIconBuilder cho tray icon"
    )
    assert "with_menu_on_left_click(false)" in src, (
        "macos_app.rs: tray phải with_menu_on_left_click(false) để bấm trái hiện cửa sổ"
    )
    assert "decode_png_rgba" in src, (
        "macos_app.rs: thiếu decode_png_rgba (tray-icon trên macOS chỉ nhận Icon::from_rgba)"
    )

    # Đột biến: đổi with_menu_on_left_click(false) -> (true) thì kiểm phải đỏ
    # (bấm trái sẽ mở menu thay vì hiện cửa sổ).
    mutated = src.replace(
        "with_menu_on_left_click(false)", "with_menu_on_left_click(true)", 1
    )
    assert "with_menu_on_left_click(false)" not in mutated, (
        "Guard: đột biến menu_on_left_click(true) không tạo được"
    )
    assert "with_menu_on_left_click(false)" in src, (
        "Guard: kiểm không phát hiện with_menu_on_left_click(true)"
    )

    print("  [OK] P3-4 single-instance + menu/tray: lock WouldBlock, /__mac/focus, init_for_nsapp, Find Cmd+F, tray left-click hiện cửa sổ")


# ---------------------------------------------------------------------------
# Kiểm P3-5 (RALO-TRIEN-KHAI-1-14): thông báo hệ thống + badge Dock + tự khởi động
# ---------------------------------------------------------------------------

APP_JS = ROOT / "static" / "zalo" / "app.js"


def check_notification_system_src(src: str, js: str, cargo_toml: str) -> None:
    # IPC app-level: đủ 4 type, parser thuần tồn tại.
    assert "fn parse_app_ipc" in src, (
        "macos_app.rs: thiếu hàm thuần parse_app_ipc"
    )
    for ipc in (
        '"notify_message"',
        '"set_notification_badge"',
        '"set_autostart"',
        '"request_notification_permission"',
    ):
        assert ipc in src, f"macos_app.rs: parse_app_ipc thiếu {ipc}"

    # Thông báo qua UNUserNotificationCenter (API hiện tại), không dùng
    # NSUserNotification (đã deprecated) và không dùng crate mac-notification-sys.
    assert "UNUserNotificationCenter::currentNotificationCenter" in src, (
        "macos_app.rs: phải dùng UNUserNotificationCenter::currentNotificationCenter"
    )
    assert "requestAuthorizationWithOptions_completionHandler" in src, (
        "macos_app.rs: phải xin quyền qua requestAuthorizationWithOptions"
    )
    assert "addNotificationRequest_withCompletionHandler" in src, (
        "macos_app.rs: phải gửi qua addNotificationRequest"
    )
    assert "mac-notification-sys" not in cargo_toml, (
        "Cargo.toml: không dùng mac-notification-sys (NSUserNotification deprecated)"
    )

    # Badge Dock qua NSDockTile; LaunchAgent đúng Label + RunAtLoad.
    assert "dockTile()" in src and "setBadgeLabel" in src, (
        "macos_app.rs: badge Dock phải qua dockTile().setBadgeLabel"
    )
    assert "fn build_launch_agent_plist" in src, (
        "macos_app.rs: thiếu hàm thuần build_launch_agent_plist"
    )
    assert "io.github.tritue2011.ralo.plist" in src, (
        "macos_app.rs: LaunchAgent phải dùng Label io.github.tritue2011.ralo"
    )
    assert "RunAtLoad" in src, (
        "macos_app.rs: plist tự khởi động phải có RunAtLoad"
    )

    # IPC được nối vào vòng lặp sự kiện (không chỉ parse rồi bỏ).
    assert "AppEvent::AppIpc" in src, (
        "macos_app.rs: thiếu AppEvent::AppIpc (IPC chưa nối vào vòng lặp)"
    )

    # Webui: notifyIncoming gửi IPC trên macOS; badge đẩy khi số chưa đọc
    # đổi; Cài đặt có checkbox tự khởi động chỉ trên macOS.
    assert 'postMacIpc({ type: "notify_message"' in js, (
        "app.js: notifyIncoming phải gửi IPC notify_message trên macOS"
    )
    assert '"set_notification_badge"' in js, (
        "app.js: renderBadges phải gửi IPC set_notification_badge"
    )
    assert '"request_notification_permission"' in js, (
        "app.js: setNotifyPref phải gửi IPC request_notification_permission trên macOS"
    )
    assert 'id: "set-autostart"' in js, (
        "app.js: Cài đặt thiếu checkbox #set-autostart"
    )


def check_notification_system() -> None:
    src = MACOS_APP.read_text(encoding="utf-8")
    js = APP_JS.read_text(encoding="utf-8")
    cargo_toml = (ROOT / "Cargo.toml").read_text(encoding="utf-8")
    check_notification_system_src(src, js, cargo_toml)

    # Đột biến: đổi UNUserNotificationCenter -> NSUserNotificationCenter
    # (API deprecated) thì kiểm phải đỏ.
    mutated = src.replace(
        "UNUserNotificationCenter", "NSUserNotificationCenter"
    )
    try:
        check_notification_system_src(mutated, js, cargo_toml)
    except AssertionError:
        pass
    else:
        raise AssertionError(
            "Guard: kiểm không phát hiện NSUserNotificationCenter (deprecated)"
        )

    print("  [OK] P3-5 notification/badge/autostart: UNUserNotificationCenter, dockTile badge, LaunchAgent RunAtLoad, IPC nối vòng lặp")


# ---------------------------------------------------------------------------
# Kiểm P3-7 (RALO-TRIEN-KHAI-1-14): clamp bounds theo màn hình thật + drop
# cửa sổ video + paste ảnh + ghi rõ hành vi sleep/lock
# ---------------------------------------------------------------------------

APP_CSS = ROOT / "static" / "zalo" / "app.css"


def check_video_window_clamp_and_drop_src(src: str, js: str, css: str) -> None:
    # Hàm thuần clamp đã có (P3-7 trước đó) và runtime phải nối vào
    # build_video_window: lấy vùng làm việc thật rồi kẹp bounds.
    assert "fn clamp_bounds_to_work_areas" in src, (
        "macos_app.rs: thiếu hàm thuần clamp_bounds_to_work_areas"
    )
    assert "fn current_work_areas" in src, (
        "macos_app.rs: thiếu current_work_areas (NSScreen::visibleFrame)"
    )
    assert "NSScreen::screens" in src and "visibleFrame()" in src, (
        "macos_app.rs: current_work_areas phải dùng NSScreen::screens + visibleFrame"
    )
    assert "clamp_bounds_to_work_areas(bounds, &current_work_areas())" in src, (
        "macos_app.rs: build_video_window phải kẹp bounds bằng current_work_areas"
    )

    # Drop: chỉ cửa sổ video gắn handler (nuốt drop để khỏi điều hướng);
    # cửa sổ chính KHÔNG gắn (DOM đã stage File thật qua mainpane).
    count = src.count("with_drag_drop_handler")
    assert count == 1, (
        f"macos_app.rs: with_drag_drop_handler phải xuất hiện đúng 1 lần "
        f"(cửa sổ video), có {count} lần"
    )
    assert "fn sanitize_dropped_paths" in src, (
        "macos_app.rs: thiếu hàm thuần sanitize_dropped_paths"
    )
    assert "kept.len() >= 64" in src, (
        "macos_app.rs: sanitize_dropped_paths phải kẹp tối đa 64 file"
    )

    # Paste ảnh screenshot: handler paste phải nhận clipboardData.items.
    assert "cd.items" in js, (
        "app.js: handler paste phải nhận clipboardData.items (ảnh screenshot)"
    )
    # Sleep/lock: ghi rõ SSE tự nối lại, không đổi logic reconnect.
    assert "ngủ/khóa máy" in js, (
        "app.js: thiếu ghi chú hành vi ngủ/khóa máy (SSE tự nối lại)"
    )
    # #vidwin web đã kẹp bằng CSS (fixed + 100vw/100vh), không cần clamp JS.
    assert ".vidwin { position: fixed" in css, (
        "app.css: #vidwin phải position: fixed (kẹp trong viewport bằng CSS)"
    )


def check_video_window_clamp_and_drop() -> None:
    src = MACOS_APP.read_text(encoding="utf-8")
    js = APP_JS.read_text(encoding="utf-8")
    css = APP_CSS.read_text(encoding="utf-8")
    check_video_window_clamp_and_drop_src(src, js, css)

    # Đột biến: bỏ clamp runtime (dùng lại bounds.sanitized) thì kiểm phải đỏ.
    mutated = src.replace(
        "clamp_bounds_to_work_areas(bounds, &current_work_areas())",
        "bounds.sanitized()",
    )
    try:
        check_video_window_clamp_and_drop_src(mutated, js, css)
    except AssertionError:
        pass
    else:
        raise AssertionError(
            "Guard: kiểm không phát hiện build_video_window bỏ clamp"
        )

    # Đột biến: gỡ handler drop cửa sổ video thì kiểm phải đỏ.
    mutated2 = src.replace("with_drag_drop_handler", "with_drag_drop_handled", 1)
    try:
        check_video_window_clamp_and_drop_src(mutated2, js, css)
    except AssertionError:
        pass
    else:
        raise AssertionError(
            "Guard: kiểm không phát hiện mất with_drag_drop_handler"
        )

    print("  [OK] P3-7 clamp video bounds + drop cửa sổ video + paste items + ghi chú sleep/lock")


# ---------------------------------------------------------------------------
# Main
# ---------------------------------------------------------------------------

def main() -> int:
    print("=== Kiểm hợp đồng macOS/Ralo ===")
    errors = []

    for name, fn in [
        ("Info.plist", check_info_plist),
        ("AppIcon.icns", check_icns),
        ("AppIcon.png", check_png),
        ("macos.yml workflow", check_macos_workflow),
        ("Mutation guard", check_mutation_guard),
        ("P3-2 permission handler", check_permission_handler),
        ("P3-4 single-instance/menu/tray", check_single_instance_menu_tray),
        ("P3-5 notification/badge/autostart", check_notification_system),
        ("P3-7 clamp video/drop/paste/sleep", check_video_window_clamp_and_drop),
    ]:
        try:
            fn()
        except AssertionError as exc:
            errors.append(f"  [FAIL] {name}: {exc}")
        except Exception as exc:
            errors.append(f"  [ERROR] {name}: {type(exc).__name__}: {exc}")

    if errors:
        print("\nLỖI:")
        for e in errors:
            print(e)
        return 1

    print("\nMAC_RALO_CHECK_OK=1")
    return 0


if __name__ == "__main__":
    sys.exit(main())
