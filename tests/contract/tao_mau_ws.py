#!/usr/bin/env python3
"""Sinh vector cố định từ AES-GCM Python tham khảo; chỉ dữ liệu giả, không mạng.

Chạy từ gốc repo: python3 -B tests/contract/tao_mau_ws.py
In JSON; không sửa nguồn tham khảo và không nạp __init__ của app Python.
"""
import base64
import gzip
import importlib
import json
import sys
import types
import urllib.parse
import zlib

package = types.ModuleType("zalo_pc_app")
package.__path__ = ["tham-khao/python-app/zalo_pc_app"]
sys.modules[package.__name__] = package
gcm = importlib.import_module("zalo_pc_app.aesgcm_pure")
value = {"data": {"pageMsgs": [{"msgId": "fake-python-vector", "content": "Trang giả"}]}}
plain = json.dumps(value, separators=(",", ":"), ensure_ascii=False).encode()
vectors = []
for mode in range(4):
    for size in ([16, 24, 32] if mode >= 2 else [32]):
        for compression in (["zlib", "gzip", "deflate"] if mode in (1, 2) else ["none"]):
            key = bytes(range(size))
            raw = plain
            if compression == "zlib":
                raw = zlib.compress(raw)
            elif compression == "gzip":
                raw = gzip.compress(raw, mtime=0)
            elif compression == "deflate":
                raw = zlib.compress(raw)[2:-4]
            if mode >= 2:
                iv, aad = bytes(range(16)), bytes(range(16, 32))
                raw = iv + aad + gcm.encrypt(key, iv, aad, raw)
            data = raw.decode() if mode == 0 else base64.b64encode(raw).decode()
            if mode >= 2:
                data = urllib.parse.quote(data, safe="")
            vectors.append({"key": base64.b64encode(key).decode(), "compression": compression,
                            "body": {"encrypt": mode, "data": data}, "expected": value})
print(json.dumps(vectors, ensure_ascii=False, separators=(",", ":")))
