#!/usr/bin/env python3
"""Kiểm hộp đen HTTP cookie app, QR, API M2/M3/M4a/M10, chỉ dùng thư viện chuẩn.

Dùng: python3 tests/contract/kiem_hop_dong.py BASE_URL USER PASSWORD
Chạy với tài khoản thử; không in mật khẩu, cookie hoặc nội dung lỗi máy chủ.
Chỉ dùng --start-qr với máy chủ Zalo giả hoặc khi đã chặn kết nối Zalo.
"""
import argparse
import http.cookiejar
import json
from pathlib import Path
from urllib.error import HTTPError
from urllib.request import HTTPCookieProcessor, Request, build_opener


def require(condition, message):
    if not condition:
        raise AssertionError(message)


def shape(body, fields, label, optional=None):
    optional = optional or {}
    require(type(body) is dict, f"{label}: phải là object JSON")
    require(set(fields) <= set(body) <= set(fields) | set(optional),
            f"{label}: sai tập khóa JSON")
    for key, expected in (fields | optional).items():
        if key in body:
            require(type(body[key]) in (expected if type(expected) is tuple else (expected,)),
                    f"{label}.{key}: sai kiểu JSON")


class Client:
    def __init__(self, base):
        self.base = base.rstrip("/")
        self.cookies = http.cookiejar.CookieJar()
        self.opener = build_opener(HTTPCookieProcessor(self.cookies))

    def request(self, method, path, body=None):
        headers = {}
        if body is not None:
            headers["Content-Type"] = "application/json"
        data = None if body is None else json.dumps(body).encode("utf-8")
        request = Request(self.base + path, data=data, method=method, headers=headers)
        try:
            response = self.opener.open(request, timeout=10)
        except HTTPError as error:
            response = error
        with response:
            status = response.status
            headers = response.headers
            try:
                result = json.loads(response.read())
            except (ValueError, UnicodeDecodeError) as error:
                raise AssertionError(f"{path}: JSON hỏng") from error
        return status, headers, result

    def sse(self):
        request = Request(self.base + "/api/events")
        with self.opener.open(request, timeout=10) as response:
            require(response.status == 200, "events có cookie: phải 200")
            require(response.headers.get_content_type() == "text/event-stream", "events: sai Content-Type")
            require(response.headers.get("Cache-Control") == "no-cache", "events: thiếu no-cache")
            require(response.headers.get("X-Accel-Buffering") == "no", "events: thiếu X-Accel-Buffering")
            require(response.readline() == b"retry: 2000\n", "events: thiếu retry 2000")


RECEIVE_ROUTES = (
    ("GET", "/api/contacts"),
    ("GET", "/api/thread/fake-peer/history?count=50"),
    ("GET", "/api/thread/fake-peer/updates?after=0"),
    ("GET", "/api/conversations"),
    ("GET", "/api/watch"),
    ("GET", "/api/inbox/summary"),
    ("GET", "/api/webhooks"),
    ("POST", "/api/webhooks"),
    ("POST", "/api/webhooks/test"),
    ("GET", "/api/retention"),
    ("POST", "/api/retention"),
    ("POST", "/api/retention/run"),
    ("GET", "/api/history-sync/status"),
    ("GET", "/api/history/search?q=test"),
)

SEND_ROUTES = tuple(("POST", f"/api/thread/fake-peer/{action}")
                    for action in ("send", "sendlink", "sendfile", "sendvoice")) + tuple(
    ("POST", f"/api/svc/{action}") for action in (
        "add_reaction", "undo_message", "delete_message", "forward_message", "mark_seen",
        "send_typing_event", "quote_message", "parse_link", "get_auto_delete_chat", "search_sticker"))


CALL_ROUTES = (("GET", "/api/calls"), ("GET", "/api/settings/devices"), ("GET", "/api/settings/ha_devices")) + tuple(
    ("POST", f"/api/call/{action}") for action in
    ("request", "answer", "reject", "end", "media", "upgrade_video", "video", "say")) + (
        ("POST", "/api/settings/devices"), ("POST", "/api/settings/ha_devices"))
CALLTRACE_ROUTES = (("GET", "/api/calltrace"), ("GET", "/api/calltrace/1"))

APP_ROUTES = tuple(("GET", "/api/" + path) for path in (
    "proxy", "security", "privacy/status", "diagnostics", "engine/status", "svc/catalog", "svc/status", "svc/status/trace")) + tuple(
    ("POST", "/api/" + path) for path in ("proxy", "security", "app/password", "privacy/unlock", "privacy/lock", "logout"))

M7_ROUTES = (
    ("POST", "/api/call/answered"),
    ("POST", "/api/sync/retry"),
    ("GET", "/api/stickers/search?q=fake"),
    ("GET", "/api/stickers/recommended"),
    ("GET", "/api/stickers/category/3"),
    ("GET", "/api/reaction/list?thread_id=fake"),
    ("POST", "/api/voice2text"),
    ("GET", "/api/voice2text/fake-req"),
    ("GET", "/api/file/view?thread_id=fake&msg_id=fake"),
    ("GET", "/api/file/download?thread_id=fake&msg_id=fake"),
    ("GET", "/api/file/list?thread_id=fake"),
    ("POST", "/api/file/forward"),
    ("POST", "/api/file/redownload"),
    ("GET", "/api/group/123/polls"),
    ("GET", "/api/group/123/poll_non_voters"),
    ("POST", "/api/group/123/poll_non_voters"),
    ("POST", "/api/group/123/remove_members"),
)


def m7_errors(anonymous, client):
    for method, path in M7_ROUTES:
        body = {} if method == "POST" else None
        check_error(anonymous, method, path, 401, "chua_dang_nhap_app", body)
        check_error(client, method, path, 401, "chua_dang_nhap", body)
        separator = "&" if "?" in path else "?"
        check_error(client, method, path + separator + "account=unknown", 404, "khong_ro_tai_khoan", body)
    print(f"PASS M7: lỗi xác thực và tài khoản lạ của {len(M7_ROUTES)} đường")


def m7_file_shapes():
    fixture = Path(__file__).resolve().parents[2] / "target" / "m7-file-contract.json"
    require(fixture.is_file(), "M7: cần chạy cargo test để tạo mẫu tệp tổng hợp")
    sample = json.loads(fixture.read_text(encoding="utf-8"))
    shape(sample, {"redownload": dict, "list": dict, "forward": dict, "download": dict}, "M7 file fixture")
    shape(sample["redownload"], {"ok": bool, "file_name": str, "size_bytes": int, "status": str}, "file/redownload")
    shape(sample["forward"], {"ok": bool, "file_name": str, "size_bytes": int, "client_id": int,
                              "to_thread_id": str, "to_thread_type": str}, "file/forward")
    shape(sample["list"], {"files": list, "thread_id": str, "type": str}, "file/list")
    require(sample["list"]["files"], "file/list: thiếu mẫu có tệp")
    for item in sample["list"]["files"]:
        require("local_path" not in item, "file/list: lộ đường dẫn cục bộ")
        require(item["status"] in ("downloaded", "failed", "missing"), "file/list: sai trạng thái")
    download = sample["download"]
    require(download["status"] == 206 and download["content_range"] == "bytes 0-3/9", "file/download: sai Range")
    require("filename*=UTF-8''" in download["disposition"], "file/download: thiếu tên UTF-8")
    print("PASS M7: hình dạng tệp thực từ máy chủ Zalo giả và header tải Range")


MOBILE_ONLY_REASON = "Tính năng này chỉ có ở chế độ Điện thoại."


def catalog_shape(result, session_mode):
    """Kiểm hợp đồng /api/svc/catalog theo session_mode ('pc', 'web', 'mobile')."""
    require(session_mode in ("pc", "web", "mobile"), f"session_mode không hợp lệ: {session_mode!r}")
    is_mobile = session_mode == "mobile"
    services = result.get("services")
    require(type(services) is list, "catalog.services: phải là mảng")
    for item in services:
        shape(item, {"action": str, "addon": str, "addon_no": (int, type(None)), "group": str,
                     "label": str, "desc": str, "status": str, "fields": list, "thread": str,
                     "danger": bool, "body_unverified": bool, "pc": (str, type(None)),
                     "mobile_only": bool, "reason": str}, "catalog item")
        require(item["status"] in ("supported", "manual"), f"catalog.{item['action']}: sai status")
        if item["mobile_only"]:
            expected_status = "supported" if is_mobile else "manual"
            expected_reason = "" if is_mobile else MOBILE_ONLY_REASON
            require(item["status"] == expected_status and item["reason"] == expected_reason,
                    f"catalog.{item['action']}: sai trạng thái mobile_only ở chế độ {session_mode}")
    mobile_only_actions = sorted(s["action"] for s in services if s["mobile_only"])
    require(mobile_only_actions == ["send_location"], f"catalog: sai danh sách mobile_only {mobile_only_actions!r}")
    expected_supported = 10 if is_mobile else 9
    require(sum(s["status"] == "supported" for s in services) == expected_supported,
            f"catalog: cần {expected_supported} action đã triển khai ở chế độ {session_mode}")
    counts = result.get("counts")
    require(type(counts) is dict, "catalog.counts: phải là object JSON")
    require(type(counts.get("total")) is int and counts["total"] == len(services), "catalog.counts.total: sai")
    require(type(counts.get("supported")) is int and counts["supported"] == expected_supported,
            "catalog.counts.supported: sai")
    require(type(counts.get("manual")) is int and counts["manual"] == len(services) - expected_supported,
            "catalog.counts.manual: sai")


def app_shapes(client, session_mode=None):
    fields = {
        "/api/proxy": {"active": str, "items": list},
        "/api/security": {"app_user": str, "password_source": str, "session_hours": (int, float, type(None)),
                          "sessions": int, "blocked_ips": int, "login_max_fails": int},
        "/api/privacy/status": {"enabled": bool, "unlocked": bool, "seconds_left": int},
        "/api/diagnostics": {"text": str},
        "/api/engine/status": {"attached": bool, "detail": str},
        "/api/svc/catalog": {"services": list, "counts": dict, "groups": list, "zca": dict, "ui": dict},
    }
    for path, required in fields.items():
        status, _, result = client.request("GET", path)
        require(status == 200, f"{path}: cần 200")
        shape(result, required, path, {"ready": bool} if path == "/api/engine/status" else {})
        if path == "/api/proxy":
            for item in result["items"]:
                shape(item, {"id": str, "name": str, "display": str, "has_auth": bool}, "proxy item")
        if path == "/api/svc/catalog":
            mode = session_mode
            if mode is None:
                st_code, _, st_body = client.request("GET", "/api/status")
                require(st_code == 200 and type(st_body) is dict, "/api/status: cần 200")
                mode = st_body.get("session_mode")
            catalog_shape(result, mode)
    print(f"PASS M6: {len(fields)} JSON thành công đúng hình dạng")


def call_snapshot_shape(body):
    """Validate success responses captured from the fake signaling fixture."""
    shape(body, {"calls": list, "active": (dict, type(None))}, "calls")
    required = {"call_id": str, "peer": str, "thread_id": str, "type": str,
                "direction": str, "status": str, "started_at": (int, float),
                "ended_at": (int, float, type(None)), "detail": str,
                "request_sent": (bool, type(None)), "request_detail": str,
                "answered_at": (int, float, type(None)), "answer_source": str, "diag": dict}
    optional = {"media": dict, "answer_wait": (int, float), "error_kind": str}
    entries = list(body["calls"])
    if body["active"] is not None:
        require(body["active"] in entries, "calls.active: không có trong calls")
        entries.append(body["active"])
    for entry in entries:
        shape(entry, required, "call entry", optional)
        require(entry["status"] in {"sent", "incoming", "answered", "ended", "error"}, "call: sai trạng thái")
        require(entry["direction"] in {"in", "out"}, "call: sai hướng")
        require(entry["call_id"].isdigit() and 0 < int(entry["call_id"]) <= 2**32 - 1, "call: sai uint32")


def call_response_shape(action, body):
    if body.get("ok") is False:
        shape(body, {"ok": bool, "error": str}, action, {"hint": str, "already": bool, "call_id": int})
        return
    fields = {
        "request": {"ok": bool, "call_id": int, "data_shape": str, "request_sent": bool, "request_error": str},
        "answer": {"ok": bool, "call_id": int, "status": str, "answered_at": (int, float, type(None)),
                   "answer_source": str, "connected": bool, "connect_wait_ms": int, "answer_mode": (int, str, type(None))},
        "reject": {"ok": bool, "ended_call_id": int, "zalo_ok": bool, "zalo_error": str},
        "end": {"ok": bool, "ended_call_id": (int, type(None)), "zalo_endcall_ok": bool, "zalo_error": str},
        "say": {"ok": bool, "call_id": int, "bytes": int},
    }
    extra = {"ended_reason": str, "warning": str, "already": bool, "zalo_signal": str, "data": dict}
    if action == "media" and "standby" in body:
        shape(body, {"ok": bool, "call_id": int, "standby": list}, action)
        return
    if action in {"media", "upgrade_video"}:
        shape(body, {"ok": bool, "call_id": int, "mic": (dict, type(None)), "speaker": (dict, type(None)),
                     "video": (dict, type(None))}, action,
              {"gain": dict, "standby": list, "video_viewers": int, "ffmpeg_missing": bool, "video_error": str})
        return
    shape(body, fields[action], action, extra)


def synthetic_call_shapes():
    fixture = Path(__file__).resolve().parents[2] / "target" / "m4a-contract.json"
    if not fixture.is_file():
        print("SKIP M4a success JSON samples: run cargo test to create the synthetic fixture")
        return
    try:
        sample = json.loads(fixture.read_text(encoding="utf-8"))
    except (OSError, ValueError) as error:
        raise AssertionError("M4a synthetic JSON fixture is invalid") from error
    shape(sample, {"snapshot": dict, "responses": list}, "M4a synthetic fixture")
    call_snapshot_shape(sample["snapshot"])
    for response in sample["responses"]:
        shape(response, {"action": str, "body": dict}, "M4a response sample")
        call_response_shape(response["action"], response["body"])
    print(f"PASS M4a success JSON shapes: {len(sample['responses'])} synthetic responses + calls snapshot")


def account_list_shape(body):
    shape(body, {"accounts": list, "default": str}, "accounts")
    uids = []
    defaults = []
    for account in body["accounts"]:
        shape(account, {"uid": str, "phonenum": str, "login": bool, "default": bool, "label": str},
              "account", {"client": str, "send2me_id": str, "unread": int, "display_name": str, "avatar": str})
        require(account["uid"] and len(account["uid"]) <= 64, "account: sai UID")
        uids.append(account["uid"])
        if account["default"]:
            defaults.append(account["uid"])
    require(len(uids) == len(set(uids)), "accounts: trùng UID")
    require(defaults == ([body["default"]] if uids else []) and (bool(uids) or body["default"] == ""),
            "accounts: default không khớp")


def synthetic_account_shapes():
    fixture = Path(__file__).resolve().parents[2] / "target" / "m10-contract.json"
    require(fixture.is_file(), "M10: cần chạy cargo test để tạo mẫu JSON tổng hợp")
    sample = json.loads(fixture.read_text(encoding="utf-8"))
    shape(sample, {"listed": dict, "labeled": dict, "after_logout": dict,
                   "set_default": dict, "set_label": dict, "logout": dict}, "M10 synthetic fixture")
    for name in ("listed", "labeled", "after_logout"):
        account_list_shape(sample[name])
    for name in ("set_default", "set_label", "logout"):
        shape(sample[name], {"ok": bool}, name)
        require(sample[name]["ok"], f"{name}: thiếu ok=true")
    print("PASS M10 success JSON shapes: 3 account lists + default/label/logout responses")
    contacts_file = fixture.with_name("m10-multi-contract.json")
    require(contacts_file.is_file(), "M10: cần mẫu danh bạ từ kiểm HTTP hai tài khoản")
    contacts = json.loads(contacts_file.read_text(encoding="utf-8"))
    require(type(contacts) is list and len(contacts) == 2, "M10: thiếu hai mẫu danh bạ")
    for uid, body in zip(("one", "two"), contacts):
        shape(body, {"friends": dict, "groups": dict, "cached": bool, "source": str, "rate_limited": bool,
                     "stale": bool, "fetched_at": int, "age_seconds": int, "retry_after_seconds": int}, "contacts")
        require(body["friends"]["rows"][0]["id"] == f"friend-{uid}", "M10: danh bạ lẫn tài khoản")
    print("M10_FAKE_UPSTREAM_ISOLATION_OK=1; LEGACY_CONTACTS_SHAPE_OK=2")


def check_error(client, method, path, code, error, body=None):
    status, _, result = client.request(method, path, body)
    require(status == code, f"{method} {path}: HTTP {status}, cần {code}")
    shape(result, {"error": str}, path)
    require(result["error"] == error, f"{path}: sai mã lỗi")


def qr_status(client):
    status, _, result = client.request("GET", "/api/qr/status")
    require(status == 200, f"qr/status có cookie: HTTP {status}, cần 200")
    shape(result, {"state": str, "error": str, "wait_seconds": int, "client": str},
          "qr/status", {"server_flags": dict, "warning": str, "qr_image": str,
                        "uid": str, "phonenum": str, "countdown": int})
    require(result["state"] in {"idle", "waiting", "scanned", "done", "expired", "error"},
            "qr/status sai trạng thái")
    require(result["client"] in {"web", "pc"}, "qr/status sai kiểu client")
    if "qr_image" in result:
        require(result["qr_image"].startswith("data:image/png;base64,") and "countdown" in result,
                "qr/status sai hình dạng ảnh hoặc thiếu countdown")
    return result


def run(base, username, password, start_qr=False):
    synthetic_call_shapes()
    synthetic_account_shapes()
    anonymous = Client(base)
    status, headers, result = anonymous.request("GET", "/api/app/status")
    require(status == 200, "app/status công khai phải trả 200")
    shape(result, {"logged_in": bool, "username": str}, "app/status chưa đăng nhập",
          {"personal_mode": bool})
    require(result["logged_in"] is False and result["username"] == "", "app/status rò tên tài khoản")
    require("Set-Cookie" not in headers, "app/status không được đặt cookie")
    print("PASS app/status công khai: 200, đúng khóa/kiểu")

    for path in ("/api/status", "/api/calls", "/api/contacts"):
        check_error(anonymous, "GET", path, 401, "chua_dang_nhap_app")
    print("PASS status/calls/contacts thiếu cookie: 401, đúng khóa/kiểu")
    check_error(anonymous, "GET", "/api/qr/status", 401, "chua_dang_nhap_app")
    for path in ("/api/qr/new", "/api/zalo/logout"):
        check_error(anonymous, "POST", path, 401, "chua_dang_nhap_app", {})
    print("PASS các đường QR và logout Zalo yêu cầu cookie app")
    for method, path in (("GET", "/api/accounts"), ("POST", "/api/accounts/default"), ("POST", "/api/accounts/label")):
        check_error(anonymous, method, path, 401, "chua_dang_nhap_app", {} if method == "POST" else None)
    print("PASS M10 accounts/default/label yêu cầu cookie app")
    for method, path in RECEIVE_ROUTES:
        check_error(anonymous, method, path, 401, "chua_dang_nhap_app",
                    {} if method == "POST" else None)
    check_error(anonymous, "GET", "/api/events", 401, "chua_dang_nhap_app")
    print(f"PASS M2: {len(RECEIVE_ROUTES) + 1} đường thiếu cookie, đúng HTTP/khóa/kiểu lỗi")
    for method, path in SEND_ROUTES:
        check_error(anonymous, method, path, 401, "chua_dang_nhap_app",
                    {"message": "FAKE-CONTENT-MUST-NOT-BE-LOGGED", "phone": "FAKE-PHONE-MUST-NOT-BE-LOGGED"})
    print(f"PASS M3: {len(SEND_ROUTES)} đường thiếu cookie, đúng HTTP/khóa/kiểu lỗi")
    for method, path in CALL_ROUTES:
        check_error(anonymous, method, path, 401, "chua_dang_nhap_app", {} if method == "POST" else None)
    for method, path in CALLTRACE_ROUTES:
        check_error(anonymous, method, path, 401, "chua_dang_nhap_app")
    print(f"PASS M4a: {len(CALL_ROUTES)} đường gọi/thiết bị và {len(CALLTRACE_ROUTES)} đường calltrace thiếu cookie, đúng HTTP/khóa/kiểu lỗi")
    for method, path in APP_ROUTES:
        check_error(anonymous, method, path, 401, "chua_dang_nhap_app", {} if method == "POST" else None)
    print(f"PASS M6: {len(APP_ROUTES)} đường thiếu cookie đúng 401")

    client = Client(base)
    check_error(client, "POST", "/api/app/login", 401, "sai_tai_khoan",
                {"username": username, "password": password + "-sai-m0"})
    print("PASS login sai: 401, đúng khóa/kiểu")

    status, headers, result = client.request("POST", "/api/app/login",
                                              {"username": username, "password": password})
    require(status == 200, f"login đúng: HTTP {status}, cần 200")
    shape(result, {"ok": bool, "username": str}, "login")
    require(result == {"ok": True, "username": username}, "login sai nội dung")
    cookie = headers.get("Set-Cookie", "")
    for required in ("zalo_pc_app=", "HttpOnly", "SameSite=Lax", "Path=/", "Max-Age="):
        require(required in cookie, "login thiếu thuộc tính cookie bắt buộc")
    require(any(c.name == "zalo_pc_app" for c in client.cookies), "cookie jar không nhận cookie")
    print("PASS login đúng: 200, đúng khóa/kiểu và cookie")

    status, headers, result = client.request("GET", "/api/app/status")
    require(status == 200, "app/status có cookie phải trả 200")
    shape(result, {"logged_in": bool, "username": str}, "app/status đã đăng nhập",
          {"can_change_password": bool, "personal_mode": bool})
    require(result["logged_in"] and result["username"] == username, "cookie không xác thực được")
    require("Set-Cookie" not in headers, "app/status không được gia hạn cookie")
    print("PASS app/status có cookie: 200, đúng khóa/kiểu")
    app_shapes(client)
    status, _, listed = client.request("GET", "/api/accounts")
    require(status == 200, "accounts có cookie phải 200")
    account_list_shape(listed)
    require(listed == {"accounts": [], "default": ""}, "cần dữ liệu tài khoản trống cho kiểm hợp đồng")
    for path in ("/api/accounts/default", "/api/accounts/label"):
        check_error(client, "POST", path, 404, "khong_ro_tai_khoan", {"uid": "unknown", "label": "Fake"})
    print("PASS M10 accounts rỗng đúng schema; default/label UID lạ trả 404")
    status, _, trace = client.request("GET", "/api/calltrace")
    shape(trace, {"ok": bool, "enabled": bool, "keep": int, "calls": list}, "calltrace")
    require(status == 200 and trace["ok"], "calltrace cần cookie app và phải trả 200")
    check_error(client, "GET", "/api/calltrace/1", 404, "khong_co_nhat_ky")
    print("PASS calltrace: cookie app, schema danh sách và 404 ID chưa có")

    status, _, result = client.request("GET", "/api/status")
    require(status == 200, f"status có cookie: HTTP {status}, cần 200")
    fields = {key: str for key in ("version", "uid", "phonenum", "app_user", "client",
                                  "sync", "sync_error", "ctrl", "ctrl_error")}
    fields.update({key: bool for key in ("login", "native_app", "ui")})
    fields.update({key: dict for key in ("deps", "engine", "health", "ws", "keepalive",
                                       "sync_lag_ms", "receipts")})
    shape(result, fields, "status", {"sync_debug": dict})
    require(result["app_user"] == username, "status sai app_user")
    print("PASS status có cookie: 200, đúng bộ khóa/kiểu hợp đồng")

    require(not result["login"], "cần tiến trình thử khởi động với thư mục phiên trống")
    m7_errors(anonymous, client)
    m7_file_shapes()
    for path in ("/api/calls", "/api/contacts"):
        check_error(client, "GET", path, 401, "chua_dang_nhap")
    print("PASS calls/contacts thiếu phiên Zalo: 401, đúng khóa/kiểu")
    for method, path in RECEIVE_ROUTES:
        check_error(client, method, path, 401, "chua_dang_nhap",
                    {} if method == "POST" else None)
    print(f"PASS M2: {len(RECEIVE_ROUTES)} đường có cookie nhưng thiếu phiên Zalo, đúng HTTP/khóa/kiểu lỗi")
    for method, path in SEND_ROUTES:
        check_error(client, method, path, 401, "chua_dang_nhap",
                    {"message": "FAKE-CONTENT-MUST-NOT-BE-LOGGED", "phone": "FAKE-PHONE-MUST-NOT-BE-LOGGED"})
    print(f"PASS M3: {len(SEND_ROUTES)} đường có cookie nhưng thiếu phiên Zalo, đúng HTTP/khóa/kiểu lỗi")
    for method, path in CALL_ROUTES:
        check_error(client, method, path, 401, "chua_dang_nhap", {} if method == "POST" else None)
    print(f"PASS M4a: {len(CALL_ROUTES)} đường thiếu phiên Zalo, đúng HTTP/khóa/kiểu lỗi")
    client.sse()
    print("PASS events: cookie app đủ mở SSE, đúng header và retry, không cần phiên Zalo")

    require(qr_status(client)["state"] == "idle", "qr/status ban đầu phải idle")
    print("PASS qr/status có cookie: 200, đúng khóa/kiểu và idle")
    if start_qr:
        status, _, body = client.request("POST", "/api/qr/new", {"client": "pc"})
        shape(body, {"ok": bool}, "qr/new")
        require(status == 200 and body["ok"], "qr/new phải trả 200 ok=true")
        require(qr_status(client)["state"] != "idle", "qr/new chưa khởi công việc")
        print("PASS qr/new có cookie: 200, đúng khóa/kiểu")

    status, headers, body = client.request("POST", "/api/zalo/logout", {})
    shape(body, {"ok": bool}, "zalo/logout")
    require(status == 200 and body["ok"], "zalo/logout phải trả 200 ok=true")
    require("Set-Cookie" not in headers, "zalo/logout thay cookie app")
    require(qr_status(client)["state"] == "idle", "zalo/logout không đặt lại trạng thái QR")
    status, _, body = client.request("GET", "/api/app/status")
    require(status == 200 and body["logged_in"], "zalo/logout làm mất phiên app")
    print("PASS zalo/logout: 200, QR idle và cookie app còn hiệu lực")

    status, headers, result = client.request("POST", "/api/app/logout", {})
    require(status == 200 and result == {"ok": True}, "logout phải trả 200 ok=true")
    require("Max-Age=0" in headers.get("Set-Cookie", ""), "logout không xóa cookie")
    check_error(client, "GET", "/api/status", 401, "chua_dang_nhap_app")
    print("PASS logout xóa phiên và cookie")
    print(f"CONTRACT_OK={27 + int(start_qr)} nhóm kiểm, mã thoát 0")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("base_url")
    parser.add_argument("username")
    parser.add_argument("password")
    parser.add_argument("--start-qr", action="store_true", help="gọi QR/new khi upstream đã được cô lập")
    args = parser.parse_args()
    try:
        run(args.base_url, args.username, args.password, args.start_qr)
    except Exception as error:
        # Không xuất response/URL có khả năng chứa thông tin xác thực.
        detail = str(error) if isinstance(error, AssertionError) else type(error).__name__
        print(f"CONTRACT_FAIL: {detail}")
        return 1
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
