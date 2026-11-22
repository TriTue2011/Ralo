#!/usr/bin/env python3
"""Hộp đen M6, chỉ tài khoản và dữ liệu giả; không gọi QR hoặc Zalo thật."""
import argparse
import base64
import hashlib
import http.client
import json
import time
from urllib.parse import urlsplit
from kiem_hop_dong import Client, app_shapes, check_error, require, shape

PASSWORD = "mat-khau-gia-de-thu"
NEW_PASSWORD = "new-fake-password-m6"
LAUNCHER = "fake-launcher-token-m6"
PIN = "fake-pin-m6"


def raw(base, path, cookie=""):
    url = urlsplit(base)
    connection = http.client.HTTPConnection(url.hostname, url.port, timeout=10)
    connection.request("GET", path, headers={"Cookie": cookie})
    response = connection.getresponse()
    result = response.status, {key.lower(): value for key, value in response.getheaders()}, response.read()
    connection.close()
    return result


def login(base, password=PASSWORD):
    client = Client(base)
    status, _, body = client.request("POST", "/api/app/login", {"username": "nguoi-thu", "password": password})
    require(status == 200 and body["ok"], "login thử thất bại")
    return client


def cookie(client):
    return "; ".join(c.name + "=" + c.value for c in client.cookies)


def assets(base, client):
    for path in ("/", "/classic", "/call"):
        status, headers, _ = raw(base, path)
        require(status == 302 and headers["location"] == "/login", "page cần redirect login")
    files = {"/login": ("static/login.html", "text/html"), "/": ("static/zalo/index.html", "text/html"),
             "/classic": ("static/app.html", "text/html"), "/call": ("static/zalo/call.html", "text/html"),
             "/app.js": ("static/app.js", "text/javascript"), "/style.css": ("static/style.css", "text/css"),
             "/ui/app.js": ("static/zalo/app.js", "text/javascript"), "/ui/app.css": ("static/zalo/app.css", "text/css"),
             "/ui/call.js": ("static/zalo/call.js", "text/javascript"), "/ui/call.css": ("static/zalo/call.css", "text/css")}
    from pathlib import Path
    import re
    files.update({"/fonts/" + p.name: (str(p), "font/woff2") for p in Path("static/fonts").glob("*.woff2")})
    for path, (source, mime) in files.items():
        status, headers, body = raw(base, path, "" if path == "/login" else cookie(client))
        require(status == 200 and headers["content-type"].split(";")[0] == mime, "asset sai HTTP/MIME")
        require(body == Path(source).read_bytes(), "asset khác tài nguyên nguồn")
        for key, value in {"cache-control": "no-cache", "x-content-type-options": "nosniff",
                           "referrer-policy": "no-referrer", "x-frame-options": "SAMEORIGIN"}.items():
            require(headers.get(key) == value, "asset thiếu header an toàn/cache")
        if path == "/login":
            script = re.search(rb"<script>(.*?)</script>", body, re.S)[1]
            digest = base64.b64encode(hashlib.sha256(script).digest()).decode()
            require("'sha256-" + digest + "'" in headers["content-security-policy"], "CSP không cho script login chạy")
    for path in ("/ui/../app_auth.json", "/ui/%2e%2e/app_auth.json", "/fonts/%252e%252e/session.json",
                 "/fonts/%2fetc/passwd", "/fonts/%00.woff2", "/ui/not-real.js", "/static/app_auth.json"):
        status, _, body = raw(base, path, cookie(client))
        require(status == 404 and json.loads(body) == {"error": "not_found"}, "đường lạ phải 404 chung chung")
    for path in ("/app.js", "/ui/app.js", "/ui/call.js"):
        check_error(Client(base), "GET", path, 401, "chua_dang_nhap_app")
    print(f"M6_ASSETS_OK={len(files)}; TRAVERSAL_OK=7; CSP_LOGIN_OK=1")


def normal(base):
    client = login(base)
    assets(base, client)
    app_shapes(client)
    status, _, body = client.request("POST", "/api/privacy/unlock", {"pin": PIN})
    require(status == 400 and body == {"error": "chua_bat"}, "PIN tắt cần chua_bat")
    status, _, body = client.request("POST", "/api/privacy/lock", {})
    require(status == 200 and body == {"ok": True, "enabled": False, "unlocked": True, "seconds_left": 0}, "PIN tắt lock sai")
    for query, location in (("wrong", "/login"), (LAUNCHER, "/"), (LAUNCHER, "/login")):
        status, headers, _ = raw(base, "/api/app/autologin?t=" + query)
        require(status == 302 and headers["location"] == location, "autologin redirect sai")
        require(("set-cookie" in headers) == (location == "/"), "autologin cookie sai")
        require(headers.get("referrer-policy") == "no-referrer", "autologin phải che referrer")
    print("M6_AUTOLOGIN_ONCE_OK=1")
    url = "http://fake-proxy-user:fake-proxy-secret-m6@127.0.0.1:9"
    status, _, body = client.request("POST", "/api/proxy", {"action": "add", "url": url, "name": "Proxy thử"})
    require(status == 200, "proxy add thất bại")
    item = body["items"][0]
    shape(item, {"id": str, "name": str, "display": str, "has_auth": bool}, "proxy item")
    require(item["has_auth"] and "fake-proxy" not in json.dumps(body), "proxy lộ thông tin xác thực")
    pid = item["id"]
    for action, active in (("activate", pid), ("deactivate", ""), ("activate", pid)):
        status, _, body = client.request("POST", "/api/proxy", {"action": action, "id": pid})
        require(status == 200 and body["active"] == active, "proxy active sai")
    status, _, result = client.request("POST", "/api/proxy", {"action": "test", "id": pid})
    shape(result, {"ok": bool, "error": str}, "proxy test thất bại")
    require(status == 200 and not result["ok"] and "fake-proxy" not in json.dumps(result), "proxy test lộ bí mật/sai mã")
    status, _, body = client.request("POST", "/api/proxy", {"action": "remove", "id": pid})
    require(status == 200 and body == {"active": "", "items": []}, "proxy remove sai")
    check_error(client, "POST", "/api/proxy", 400, "action khong hop le", {"action": "unknown"})
    print("M6_PROXY_OK=6; PROXY_JSON_SECRETS=0")
    other = login(base)
    status, _, body = client.request("POST", "/api/app/password", {"old_password": "wrong", "new_password": NEW_PASSWORD})
    require(status == 403 and body == {"ok": False, "error": "sai_mat_khau_cu"}, "password sai không đúng hợp đồng")
    for new, reason in (("short", "mat_khau_qua_ngan"), ("a" * 257, "mat_khau_qua_dai"), (PASSWORD, "mat_khau_trung")):
        status, _, body = client.request("POST", "/api/app/password", {"old_password": PASSWORD, "new_password": new})
        require(status == 400 and body == {"ok": False, "error": reason}, "password validate sai")
    status, _, body = client.request("POST", "/api/app/password", {"old_password": PASSWORD, "new_password": NEW_PASSWORD})
    shape(body, {"ok": bool, "other_sessions_revoked": int}, "password đúng")
    require(status == 200 and body["ok"] and body["other_sessions_revoked"] >= 1, "password không thu hồi phiên khác")
    check_error(other, "GET", "/api/security", 401, "chua_dang_nhap_app")
    check_error(Client(base), "POST", "/api/app/login", 401, "sai_tai_khoan", {"username": "nguoi-thu", "password": PASSWORD})
    other = login(base, NEW_PASSWORD)
    status, _, body = client.request("POST", "/api/security", {"action": "revoke_others"})
    require(status == 200 and body == {"ok": True, "revoked": 1}, "security revoke_others sai")
    check_error(other, "GET", "/api/security", 401, "chua_dang_nhap_app")
    status, _, body = client.request("POST", "/api/app/password", {"old_password": NEW_PASSWORD, "new_password": PASSWORD})
    require(status == 200 and body["ok"], "không khôi phục mật khẩu giả")
    status, headers, body = client.request("POST", "/api/security", {"action": "revoke_all"})
    require(status == 200 and body["revoked"] == 1 and "Max-Age=0" in headers["Set-Cookie"], "revoke_all sai")
    check_error(client, "GET", "/api/security", 401, "chua_dang_nhap_app")
    client = login(base)
    status, headers, body = client.request("POST", "/api/logout", {})
    require(status == 200 and body == {"ok": True} and "Max-Age=0" in headers["Set-Cookie"], "logout toàn bộ sai")
    check_error(client, "GET", "/api/status", 401, "chua_dang_nhap_app")
    print("M6_PASSWORD_SECURITY_LOGOUT_OK=1")


def pin(base):
    client = login(base)
    other = login(base)
    for path in ("/api/proxy", "/api/security", "/api/diagnostics", "/api/engine/status", "/api/svc/catalog",
                 "/api/contacts", "/api/thread/fake/history", "/api/events"):
        check_error(client, "GET", path, 423, "privacy_locked")
    check_error(client, "POST", "/api/logout", 423, "privacy_locked", {})
    for path in ("/api/status", "/api/privacy/status", "/api/app/status"):
        require(client.request("GET", path)[0] == 200, "PIN chặn đường cho phép")
    check_error(client, "POST", "/api/privacy/unlock", 401, "sai_pin", {})
    status, _, body = client.request("POST", "/api/privacy/unlock", {"pin": PIN})
    shape(body, {"ok": bool, "enabled": bool, "unlocked": bool, "seconds_left": int}, "PIN unlock")
    require(status == 200 and body["unlocked"] and 0 < body["seconds_left"] <= 60, "PIN unlock sai")
    app_shapes(client)
    check_error(other, "GET", "/api/contacts", 423, "privacy_locked")
    require(client.request("POST", "/api/privacy/lock", {})[2]["unlocked"] is False, "PIN lock sai")
    check_error(client, "GET", "/api/contacts", 423, "privacy_locked")
    for _ in range(5):
        check_error(client, "POST", "/api/privacy/unlock", 401, "sai_pin", {"pin": "wrong"})
    check_error(client, "POST", "/api/privacy/unlock", 429, "qua_nhieu_lan_sai", {"pin": PIN})
    status, _, body = client.request("GET", "/api/app/status")
    require(status == 200 and body["logged_in"], "PIN limiter ảnh hưởng cookie app")
    # Bộ đếm đăng nhập khác với PIN: vẫn đăng nhập được ngay khi PIN bị giới hạn.
    login(base)
    print("M6_PIN_GATING_SESSION_LIMITER_OK=1")


def run(base, mode):
    if mode == "normal":
        normal(base)
    elif mode == "pin":
        pin(base)
    elif mode == "hash":
        client = login(base)
        status, _, body = client.request("POST", "/api/app/password", {"old_password": PASSWORD, "new_password": NEW_PASSWORD})
        require(status == 409 and body == {"ok": False, "error": "managed_by_env"}, "hash managed sai")
        print("M6_HASH_MANAGED_OK=1")
    elif mode == "expired":
        time.sleep(61)
        status, headers, _ = raw(base, "/api/app/autologin?t=" + LAUNCHER)
        require(status == 302 and headers["location"] == "/login" and "set-cookie" not in headers, "autologin hết hạn vẫn dùng được")
        print("M6_AUTOLOGIN_EXPIRED_OK=1")
    elif mode == "noui":
        status, _, body = raw(base, "/")
        require(status == 200 and json.loads(body)["ui"] is False, "UI tắt sai phản hồi gốc")
        status, _, body = raw(base, "/ui/app.js")
        require(status == 404 and json.loads(body) == {"error": "khong_co_giao_dien", "ui": False}, "UI tắt vẫn phục vụ tài nguyên")
        print("M6_NOUI_OK=1")
    print("M6_BLACKBOX_MODE_OK=" + mode)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("base_url")
    parser.add_argument("mode", choices=("normal", "pin", "hash", "expired", "noui"))
    args = parser.parse_args()
    try:
        run(args.base_url, args.mode)
    except Exception as error:
        print("M6_BLACKBOX_FAIL=" + (str(error) if isinstance(error, AssertionError) else type(error).__name__))
        raise SystemExit(1)
