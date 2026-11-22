#!/usr/bin/env python3
"""HTTP production binary with synthetic saved sessions, no upstream requests."""
import sys
from urllib.parse import quote

from kiem_hop_dong import Client, check_error, require, account_list_shape


def run(base, username, password):
    client = Client(base)
    require(client.request("POST", "/api/app/login", {"username": username, "password": password})[0] == 200,
            "M10: login app")
    code, _, listed = client.request("GET", "/api/accounts")
    require(code == 200, "M10: accounts HTTP")
    account_list_shape(listed)
    require(listed["default"] == "one" and {a["uid"] for a in listed["accounts"]} == {"one", "two"},
            "M10: restore two accounts")
    require({a["uid"]: a["phonenum"] for a in listed["accounts"]} == {"one": "+84900000000", "two": "+84900000001"},
            "M10: cross-account phone data")
    for kind in ("out", "tap"):
        for selector in ("", "?account=one", "?account=unknown"):
            check_error(client, "GET", f"/api/call/audio/{kind}/fake-invalid{selector}", 404, "token_khong_hop_le")
    for uid, selector in (("one", ""), ("one", "?account=one"), ("two", "?account=two")):
        code, _, status = client.request("GET", "/api/status" + selector)
        require(code == 200 and status["login"] and status["uid"] == uid and len(status) == 19,
                "M10: status route/schema")
        code, _, calls = client.request("GET", "/api/calls" + selector)
        require(code == 200 and calls == {"calls": [], "active": None}, "M10: calls route/schema")
        code, _, history = client.request("GET", "/api/thread/shared-peer/history" + selector)
        require(code == 200 and history["messages"] == [], "M10: separate empty DBs")
    for uid in ("", "..", "/", "unknown", "x" * 65):
        check_error(client, "GET", "/api/status?account=" + quote(uid, safe=""), 404, "khong_ro_tai_khoan")
        check_error(client, "POST", "/api/thread/fake/send", 404, "khong_ro_tai_khoan", {"account": uid, "message": "fake"})
    for method, path in (("GET", "/api/contacts"), ("GET", "/api/calls"),
                         ("GET", "/api/thread/shared-peer/history"), ("GET", "/api/calltrace"),
                         ("GET", "/api/events"), ("POST", "/api/call/end"),
                         ("POST", "/api/settings/devices"), ("POST", "/api/webhooks")):
        check_error(client, method, path + "?account=unknown", 404, "khong_ro_tai_khoan",
                    {} if method == "POST" else None)
    check_error(client, "POST", "/api/settings/devices?account=two", 400, "account_khong_khop", {"account": "one"})
    code, _, value = client.request("POST", "/api/settings/devices", {"account": "two", "mic_url": "test"})
    require(code == 200 and value["devices"]["mic_url"] == "test", "M10: JSON account selector")
    require(client.request("GET", "/api/settings/devices?account=one")[2]["devices"]["mic_url"] == "",
            "M10: device config leaked")
    for path, body in (("/api/accounts/default", {"uid": "two"}),
                       ("/api/accounts/label", {"uid": "two", "label": "  Work\n\u202e  "})):
        code, _, value = client.request("POST", path, body)
        require(code == 200 and value == {"ok": True}, "M10: metadata update")
    require(client.request("GET", "/api/status")[2]["uid"] == "two", "M10: switched default")
    listed = client.request("GET", "/api/accounts")[2]
    account_list_shape(listed)
    require(next(a for a in listed["accounts"] if a["uid"] == "two")["label"] == "Work", "M10: label filtering")
    code, headers, value = client.request("POST", "/api/zalo/logout", {"account": "one"})
    require(code == 200 and value == {"ok": True} and "Set-Cookie" not in headers, "M10: logout response/cookie")
    require(client.request("GET", "/api/status")[2]["uid"] == "two", "M10: logout affected another account")
    require(client.request("GET", "/api/app/status")[2]["logged_in"], "M10: app cookie revoked")
    check_error(client, "GET", "/api/calls?account=one", 401, "chua_dang_nhap")
    after = client.request("GET", "/api/accounts")[2]
    account_list_shape(after)
    require(not next(a for a in after["accounts"] if a["uid"] == "one")["login"], "M10: logged out UID disappeared")
    print("M10_BINARY_TWO_ACCOUNTS_OK=1; ACCOUNT_ISOLATION_OK=1; LEGACY_JSON_KEYS_OK=1")


if __name__ == "__main__":
    run(*sys.argv[1:])
