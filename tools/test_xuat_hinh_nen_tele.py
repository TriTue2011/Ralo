"""Các ca kiểm thử cho tools/xuat_hinh_nen_tele.py bằng máy chủ HTTP giả lập (http.server)."""

import http.server
import json
import os
import socketserver
import tempfile
import threading
import pytest

from tools.xuat_hinh_nen_tele import (
    slugify,
    safe_id_string,
    detect_extension,
    is_eligible_background,
    read_token_from_file,
    main,
    MAX_IMAGE_BYTES,
)

# Ảnh JPEG tối thiểu (có SOF0 hợp lệ)
TINY_JPEG = (
    b"\xff\xd8\xff\xc0\x00\x11\x08\x00\x10\x00\x10\x03\x01\x22\x00\x02\x11\x01\x03\x11\x01\xff\xd9"
)
# Ảnh PNG 1x1 tối thiểu
TINY_PNG = (
    b"\x89PNG\r\n\x1a\n\x00\x00\x00\rIHDR\x00\x00\x00\x01\x00\x00\x00\x01\x08\x06\x00\x00\x00\x1f\x15c4\x00\x00\x00\nIDATx\x9cc\x00\x01\x00\x00\x05\x00\x01\r\n-\xb4\x00\x00\x00\x00IEND\xaeB`\x82"
)


class FakeTeleHandler(http.server.BaseHTTPRequestHandler):
    """Máy chủ HTTP giả lập Tele gateway."""

    def log_message(self, format, *args):
        # Tắt in log ra console khi chạy test
        pass

    def do_GET(self):
        auth = self.headers.get("Authorization", "")
        expected_token = getattr(self.server, "expected_token", "secret-test-token")
        if auth != f"Bearer {expected_token}":
            self.send_response(401)
            self.send_header("Content-Type", "application/json")
            self.end_headers()
            self.wfile.write(b'{"error":"UNAUTHORIZED"}')
            return

        if self.path == "/api/backgrounds":
            self.server.backgrounds_call_count += 1
            self.send_response(200)
            self.send_header("Content-Type", "application/json")
            self.end_headers()
            data = getattr(self.server, "backgrounds_data", {"backgrounds": []})
            self.wfile.write(json.dumps(data).encode("utf-8"))
            return

        if self.path.startswith("/api/file/"):
            file_id = self.path.split("/")[-1]
            self.server.file_requests.append(file_id)
            file_store = getattr(self.server, "file_store", {})
            if file_id in file_store:
                ctype, payload = file_store[file_id]
                self.send_response(200)
                self.send_header("Content-Type", ctype)
                self.send_header("Content-Length", str(len(payload)))
                self.end_headers()
                self.wfile.write(payload)
            else:
                self.send_response(404)
                self.end_headers()
            return

        self.send_response(404)
        self.end_headers()


class ThreadedTCPServer(socketserver.ThreadingMixIn, http.server.HTTPServer):
    daemon_threads = True
    allow_reuse_address = True


@pytest.fixture
def fake_tele_server():
    server = ThreadedTCPServer(("127.0.0.1", 0), FakeTeleHandler)
    server.expected_token = "valid-token-123"
    server.backgrounds_call_count = 0
    server.file_requests = []
    server.backgrounds_data = {"backgrounds": []}
    server.file_store = {}

    thread = threading.Thread(target=server.serve_forever)
    thread.daemon = True
    thread.start()

    host, port = server.server_address
    gateway_url = f"http://{host}:{port}"
    yield server, gateway_url

    server.shutdown()
    server.server_close()


def test_slugify_and_safe_id():
    assert slugify("Núi hoàng hôn") == "nui-hoang-hon"
    assert slugify("Đại dương xanh 2026") == "dai-duong-xanh-2026"
    assert safe_id_string("1234567890123456789") == "1234567890123456789"
    assert safe_id_string("a/b/c..-123") == "a_b_c__-123"


def test_detect_extension():
    assert detect_extension(TINY_JPEG) == "jpg"
    assert detect_extension(TINY_PNG) == "png"
    assert detect_extension(b"unknown", "image/png") == "png"
    assert detect_extension(b"unknown", "image/jpeg") == "jpg"
    assert detect_extension(b"unknown", "") == "jpg"


def test_is_eligible_background():
    assert is_eligible_background({"kind": "wallpaper", "file": 1})
    assert is_eligible_background({"kind": "pattern", "file": 2})
    assert is_eligible_background({"type": {"@type": "backgroundTypeWallpaper"}, "file": 3})
    assert not is_eligible_background({"kind": "fill", "fill": {}})
    assert not is_eligible_background({"kind": "gradient"})
    assert not is_eligible_background({"type": {"@type": "backgroundTypeFill"}})
    assert not is_eligible_background({"kind": "theme", "theme": "🐥"})


def test_read_token_rejects_missing_and_empty():
    with tempfile.NamedTemporaryFile("w", delete=False) as f:
        f.write("   \n")
        empty_path = f.name
    try:
        with pytest.raises(ValueError, match="rỗng"):
            read_token_from_file(empty_path)
    finally:
        os.remove(empty_path)

    with pytest.raises(FileNotFoundError):
        read_token_from_file("/tmp/duong_dan_khong_ton_tai_12345.txt")


def test_cli_rejects_direct_token_flag():
    code = main(["http://127.0.0.1:8090", "--token", "secret"])
    assert code == 2


def test_export_success_and_idempotency(fake_tele_server, tmp_path):
    server, gateway_url = fake_tele_server

    token_file = tmp_path / "token.txt"
    token_file.write_text("valid-token-123", encoding="utf-8")
    dest_dir = tmp_path / "wallpapers"

    server.backgrounds_data = {
        "backgrounds": [
            {
                "id": "1001",
                "name": "Núi hoàng hôn",
                "kind": "wallpaper",
                "file": 501,
            },
            {
                "id": "1002",
                "name": "Hoạ tiết sao",
                "kind": "pattern",
                "file": 502,
            },
            {
                "id": "1003",
                "name": "Màu phẳng bỏ qua",
                "kind": "fill",
                "fill": {"kind": "solid"},
            },
            {
                "id": "1004",
                "name": "Chuyển màu bỏ qua",
                "type": {"@type": "backgroundTypeFill"},
            },
        ]
    }
    server.file_store = {
        "501": ("image/jpeg", TINY_JPEG),
        "502": ("image/png", TINY_PNG),
    }

    # Lần 1: Xuất ảnh lần đầu
    code1 = main([gateway_url, str(token_file), "--dest", str(dest_dir)])
    assert code1 == 0

    assert (dest_dir / "tg_1001.jpg").is_file()
    assert (dest_dir / "tg_1002.png").is_file()
    assert not (dest_dir / "tg_1003.jpg").exists()

    index_file = dest_dir / "index.json"
    assert index_file.is_file()
    index_data = json.loads(index_file.read_text(encoding="utf-8"))
    assert len(index_data) == 2

    e1 = next(item for item in index_data if item["id"] == "1001")
    assert e1["name"] == "Núi hoàng hôn"
    assert e1["slug"] == "nui-hoang-hon"
    assert e1["kind"] == "wallpaper"
    assert e1["file"] == "tg_1001.jpg"

    e2 = next(item for item in index_data if item["id"] == "1002")
    assert e2["kind"] == "pattern"
    assert e2["file"] == "tg_1002.png"

    assert server.file_requests == ["501", "502"]

    # Lần 2: Chạy lại -> Đã có ảnh trên đĩa nên KHÔNG gọi tải lại file từ server
    server.file_requests.clear()
    code2 = main([gateway_url, str(token_file), "--dest", str(dest_dir)])
    assert code2 == 0
    assert len(server.file_requests) == 0, "Chạy lại không được tải lại ảnh đã có"


def test_export_skips_file_over_5mb(fake_tele_server, tmp_path):
    server, gateway_url = fake_tele_server

    token_file = tmp_path / "token.txt"
    token_file.write_text("valid-token-123", encoding="utf-8")
    dest_dir = tmp_path / "wallpapers"

    huge_payload = b"\xff\xd8\xff" + b"X" * (5 * 1024 * 1024 + 10)
    server.backgrounds_data = {
        "backgrounds": [
            {
                "id": "huge_bg",
                "name": "Ảnh quá lớn",
                "kind": "wallpaper",
                "file": 999,
            }
        ]
    }
    server.file_store = {
        "999": ("image/jpeg", huge_payload),
    }

    code = main([gateway_url, str(token_file), "--dest", str(dest_dir)])
    assert code == 0
    index_data = json.loads((dest_dir / "index.json").read_text(encoding="utf-8"))
    assert len(index_data) == 0, "Ảnh > 5MB phải bị bỏ qua"


def test_export_unauthorized_token(fake_tele_server, tmp_path):
    server, gateway_url = fake_tele_server
    token_file = tmp_path / "token_bad.txt"
    token_file.write_text("wrong-token", encoding="utf-8")

    code = main([gateway_url, str(token_file), "--dest", str(tmp_path / "wp")])
    assert code == 1, "Token sai phải báo lỗi thoát mã 1"
