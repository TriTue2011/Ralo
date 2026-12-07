import re
import subprocess
import unittest
from pathlib import Path


ROOT = Path(__file__).resolve().parents[1]

P2A_RUST_FILES = [
    "src/ai/kb.rs",
    "src/ai/autoreply.rs",
    "src/rest/ai_autoreply_api.rs",
    "src/rest/ai_autoreply_tests.rs",
    "src/rest/ai_api.rs",
    "src/ai/mod.rs",
    "src/ingress.rs",
    "src/rest/zalo_login.rs",
    "src/rest.rs",
    "src/rest/account_registry.rs",
    "src/rest/webui.rs",
]


def scan_rust_tokens(src: str):
    """Return (code_only_str, delimiter_errors) by lexing comments, strings, raw strings, and chars."""
    n = len(src)
    i = 0
    stack = []
    errors = []
    code_chars = []
    line = 1
    pairs = {"{": "}", "[": "]", "(": ")"}
    closing = {"}": "{", "]": "[", ")": "("}

    while i < n:
        ch = src[i]
        if ch == "\n":
            line += 1
            code_chars.append(ch)
            i += 1
            continue

        # Line comment
        if ch == "/" and i + 1 < n and src[i + 1] == "/":
            i += 2
            while i < n and src[i] != "\n":
                i += 1
            code_chars.append(" ")
            continue

        # Nested block comment
        if ch == "/" and i + 1 < n and src[i + 1] == "*":
            depth = 1
            start_line = line
            i += 2
            while i < n and depth > 0:
                if src[i] == "\n":
                    line += 1
                    i += 1
                elif src[i] == "/" and i + 1 < n and src[i + 1] == "*":
                    depth += 1
                    i += 2
                elif src[i] == "*" and i + 1 < n and src[i + 1] == "/":
                    depth -= 1
                    i += 2
                else:
                    i += 1
            if depth > 0:
                errors.append(f"Unclosed block comment starting at line {start_line}")
            code_chars.append(" ")
            continue

        # Raw string literal: r#"..."#, r"...", br#"..."#, cr#"..."#
        raw_match = None
        if ch == "r" and i + 1 < n and src[i + 1] in ('"', "#"):
            raw_match = i
        elif ch in ("b", "c") and i + 2 < n and src[i + 1] == "r" and src[i + 2] in ('"', "#"):
            raw_match = i + 1
        if raw_match is not None:
            prev_is_ident = i > 0 and (src[i - 1].isalnum() or src[i - 1] == "_")
            if not prev_is_ident:
                j = raw_match + 1
                hashes = 0
                while j < n and src[j] == "#":
                    hashes += 1
                    j += 1
                if j < n and src[j] == '"':
                    start_line = line
                    j += 1
                    end_seq = '"' + ("#" * hashes)
                    closed = False
                    while j < n:
                        if src[j] == "\n":
                            line += 1
                        if src.startswith(end_seq, j):
                            j += len(end_seq)
                            closed = True
                            break
                        j += 1
                    if not closed:
                        errors.append(f"Unclosed raw string starting at line {start_line}")
                    code_chars.append(" ")
                    i = j
                    continue

        # Byte/C string literal: "..." / b"..." / c"..."
        if ch == '"' or (ch in ("b", "c") and i + 1 < n and src[i + 1] == '"' and not (i > 0 and (src[i - 1].isalnum() or src[i - 1] == "_"))):
            start_line = line
            i += 2 if ch in ("b", "c") else 1
            closed = False
            while i < n:
                if src[i] == "\n":
                    line += 1
                if src[i] == "\\":
                    i += 2
                    continue
                if src[i] == '"':
                    i += 1
                    closed = True
                    break
                i += 1
            if not closed:
                errors.append(f"Unclosed string literal starting at line {start_line}")
            code_chars.append(" ")
            continue

        # Char / byte-char literal vs lifetime
        if ch == "'" or (ch == "b" and i + 1 < n and src[i + 1] == "'" and not (i > 0 and (src[i - 1].isalnum() or src[i - 1] == "_"))):
            q = i + 1 if ch == "b" else i
            if q + 1 < n:
                if src[q + 1] == "\\":
                    # Escaped char literal like '\n', '\'', '\x7f', '\u{1234}'
                    j = q + 2
                    if j < n:
                        j += 1
                    while j < n and src[j] != "'" and src[j] != "\n":
                        j += 1
                    if j < n and src[j] == "'":
                        i = j + 1
                        code_chars.append(" ")
                        continue
                elif q + 2 < n and src[q + 2] == "'" and src[q + 1] != "'":
                    # Single char literal like 'a'
                    i = q + 3
                    code_chars.append(" ")
                    continue
            # Otherwise lifetime token ('a, 'static, '_)
            code_chars.append(ch)
            i += 1
            continue

        if ch in pairs:
            stack.append((ch, line))
        elif ch in closing:
            if not stack:
                errors.append(f"Unexpected closing '{ch}' at line {line}")
            else:
                top, top_line = stack.pop()
                if pairs[top] != ch:
                    errors.append(f"Mismatched '{top}' (line {top_line}) closed by '{ch}' (line {line})")

        code_chars.append(ch)
        i += 1

    for top, top_line in stack:
        errors.append(f"Unclosed '{top}' opened at line {top_line}")
    return "".join(code_chars), errors


class TestAiP2aContract(unittest.TestCase):
    def test_p2a_files_exist(self):
        required = [
            "src/ai/kb.rs",
            "src/ai/autoreply.rs",
            "src/rest/ai_autoreply_api.rs",
            "src/rest/ai_autoreply_tests.rs",
            "static/zalo/ai-autoreply.js",
        ]
        for rel in required:
            self.assertTrue((ROOT / rel).is_file(), f"Thiếu tệp P2a bắt buộc: {rel}")

    def test_p2a_backend_wiring(self):
        ai_mod = (ROOT / "src" / "ai" / "mod.rs").read_text(encoding="utf-8")
        self.assertIn("pub mod kb;", ai_mod)
        self.assertIn("pub mod autoreply;", ai_mod)

        rest_src = (ROOT / "src" / "rest.rs").read_text(encoding="utf-8")
        for token in (
            "mod ai_autoreply_api;",
            "mod ai_autoreply_tests;",
            "/api/ai/autoreply",
            "/api/ai/autoreply/logs",
            "/api/ai/autoreply/test",
            "/api/ai/kb/categories",
        ):
            self.assertIn(token, rest_src, f"src/rest.rs thiếu đấu nối {token}")

        reg_src = (ROOT / "src" / "rest" / "account_registry.rs").read_text(encoding="utf-8")
        m_scoped = re.search(r"let\s+scoped\s*=([\s\S]*?);", reg_src)
        self.assertIsNotNone(m_scoped)
        self.assertIn("/api/ai/autoreply", m_scoped.group(1))
        self.assertIn("/api/ai/kb", m_scoped.group(1))
        self.assertIn("/docs", reg_src)
        self.assertRegex(reg_src, r'"POST"\s*\|\s*"PUT"\s*\|\s*"DELETE"')

        webui_src = (ROOT / "src" / "rest" / "webui.rs").read_text(encoding="utf-8")
        self.assertIn("/ui/ai-autoreply.js", webui_src)

        html_src = (ROOT / "static" / "zalo" / "index.html").read_text(encoding="utf-8")
        scripts = re.findall(r"<script\b([^>]*)>([\s\S]*?)</script>", html_src, flags=re.IGNORECASE)
        self.assertTrue(any("/ui/ai-autoreply.js" in attrs for attrs, _ in scripts), "index.html thiếu /ui/ai-autoreply.js")
        for attrs, body in scripts:
            self.assertRegex(attrs, r"\bsrc\s*=", f"Không được dùng inline <script> trong index.html: {attrs!r}")
            self.assertEqual(body.strip(), "", f"Thẻ <script src=...> không được chứa mã inline: {attrs!r}")

        ingress_src = (ROOT / "src" / "ingress.rs").read_text(encoding="utf-8")
        for token in ("autoreply_tx", "set_autoreply", "IncomingMessage"):
            self.assertIn(token, ingress_src, f"src/ingress.rs thiếu {token}")

        login_src = (ROOT / "src" / "rest" / "zalo_login.rs").read_text(encoding="utf-8")
        for token in ("autoreply_worker", "AutoReplyService", "handle_incoming_with_receive"):
            self.assertIn(token, login_src, f"src/rest/zalo_login.rs thiếu {token}")

    def test_p2a_hard_rules_tokens(self):
        combined = "\n".join(
            (ROOT / rel).read_text(encoding="utf-8")
            for rel in ("src/ai/kb.rs", "src/ai/autoreply.rs", "src/rest/ai_autoreply_api.rs", "src/ai/mod.rs")
        )
        for token in (
            "bat_tong",
            "cong_khai",
            "KHONG_DU_DU_LIEU",
            "du_lieu_noi_dat",
            "tin_den",
            "nguoi_la_chi_duoc_pham_tru_cong_khai",
            "write_private_atomic",
            "KbSourceKind",
            "KbSourceAdapter",
            "UploadAdapter",
            "StubConnectorAdapter",
            "register_adapter",
            "nguon_can_p2b",
            "nguon_khong_ho_tro_tai_len",
            "validate_ai_url",
            "doi_url_can_nhap_lai_khoa",
            "secrets.json",
            "mask_key",
        ):
            self.assertIn(token, combined, f"Thiếu mốc an toàn/connector P2a: {token}")

        ui_src = (ROOT / "static" / "zalo" / "ai-autoreply.js").read_text(encoding="utf-8")
        for token in ("registerSourceAdapter", "listSourceTypes", "nguon_can_p2b", "ai-kb-cat-source-type"):
            self.assertIn(token, ui_src, f"static/zalo/ai-autoreply.js thiếu {token}")

    def test_no_changes_in_src_calls(self):
        if not (ROOT / ".git").exists():
            self.skipTest("Không có thư mục .git")
        status = subprocess.run(
            ["git", "-C", str(ROOT), "status", "--porcelain", "--", "src/calls/"],
            capture_output=True,
            text=True,
            check=True,
        )
        self.assertEqual(status.stdout.strip(), "", f"Không được thay đổi src/calls/: {status.stdout}")

        has_main = subprocess.run(
            ["git", "-C", str(ROOT), "rev-parse", "--verify", "ralo/main"],
            capture_output=True,
            text=True,
        )
        if has_main.returncode == 0:
            diff = subprocess.run(
                ["git", "-C", str(ROOT), "diff", "--name-only", "ralo/main", "--", "src/calls/"],
                capture_output=True,
                text=True,
                check=True,
            )
            self.assertEqual(diff.stdout.strip(), "", f"Không được có diff trong src/calls/ so với ralo/main: {diff.stdout}")

    def test_rust_static_sanity_linter(self):
        for rel in P2A_RUST_FILES:
            path = ROOT / rel
            self.assertTrue(path.is_file(), f"Thiếu {rel}")
            raw = path.read_text(encoding="utf-8")
            code_only, errors = scan_rust_tokens(raw)
            self.assertEqual(errors, [], f"Lỗi ngoặc/chuỗi Rust trong {rel}: {errors}")
            self.assertNotIn("Result::filter", code_only, f"{rel} không được dùng Result::filter")
            self.assertIsNone(
                re.search(r"\b(?:let\s+(?:mut\s+)?gen|fn\s+gen)\b", code_only),
                f"{rel} dùng từ khoá `gen` (cấm trong Rust edition 2024)",
            )
            for forbidden_path in ("/opt/claude-c2a", "/Users/", "/home/"):
                self.assertNotIn(forbidden_path, raw, f"{rel} chứa đường dẫn tuyệt đối của máy chủ: {forbidden_path}")


if __name__ == "__main__":
    unittest.main()
