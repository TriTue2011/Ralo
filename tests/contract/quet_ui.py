#!/usr/bin/env python3
"""Quét tài nguyên nhúng; chỉ xuất loại/vị trí, không xuất giá trị nghi nhạy cảm."""
from collections import Counter
from pathlib import Path
import re

root = Path("static")
files = sorted(p for p in root.rglob("*") if p.suffix in (".html", ".js", ".css"))
patterns = {
    # Loopback 127.x KHÔNG lộ mạng nhà (placeholder chuẩn: Ollama, localhost) ⇒ bỏ; chỉ bắt dải RFC1918 thật.
    "IP LAN": r"\b(?:10\.\d{1,3}|172\.(?:1[6-9]|2\d|3[01])|192\.168)\.\d{1,3}\.\d{1,3}\b",
    "điện thoại": r"(?<![\w\d])(?:\+?84|0)[35789]\d{8}\b",
    "bí mật literal": r"(?i)(?:token|password|secret|api[_-]?key)\s*[:=]\s*['\"][^'\"\s]{8,}",
    "tên người": r"\b(?:Nguyễn|Trần|Phạm|Huỳnh|Hoàng|Phan|Vũ|Đặng|Bùi|Đỗ) [A-ZÀ-Ỹ][^\s<]+(?: [A-ZÀ-Ỹ][^\s<]+)?",
}
hits = 0
hosts = Counter()
for path in files:
    text = path.read_text()
    for kind, pattern in patterns.items():
        for line, content in enumerate(text.splitlines(), 1):
            if re.search(pattern, content):
                print(f"REVIEW {kind}: {path}:{line}")
                hits += 1
    hosts.update(re.findall(r"https?://([a-zA-Z0-9.-]+)", text))
# Host placeholder HA/IP/user và namespace SVG không phải URL riêng.
# stc-chat.zdn.vn: CDN công khai của Zalo cho bộ sticker mặc định (logic Zalo PC, app.js builtInStickerSpec) — 28/11.
# Nhà cung cấp AI (tính năng cấu hình AI, ai-settings.js): endpoint/trang lấy khoá CÔNG KHAI, placeholder HA — 07/12.
allowed = {"HA", "IP", "user", "www.w3.org", "github.com", "stc-chat.zdn.vn",
           "api.openai.com", "platform.openai.com",
           "generativelanguage.googleapis.com", "aistudio.google.com",
           "homeassistant.local", "127.0.0.1", "c2a",
           "example.com", "mcp.example.com"}
# 127.0.0.1: loopback (Ollama mặc định). c2a: tên service docker cổng gateway của chủ máy — placeholder tích hợp cố ý.
# example.com/mcp.example.com: domain ví dụ RFC2606 làm placeholder ô nhập connector KB (P2a) — không phải host thật.
for host in hosts:
    if host not in allowed:
        print("REVIEW: host ngoài danh sách công khai/placeholder")
        hits += 1
assert files, "không thấy tệp giao diện nào trong static/"   # không ghim số tệp: thêm tệp (sse.js, hình nền…) không phải lỗi
print(f"UI_SCAN_FILES={len(files)}; UI_BYTES={sum(p.stat().st_size for p in root.rglob('*') if p.is_file())}; REVIEW_HITS={hits}")
raise SystemExit(bool(hits))
