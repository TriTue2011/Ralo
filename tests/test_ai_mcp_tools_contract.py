import re
import subprocess
import unittest
from pathlib import Path


ROOT = Path(__file__).resolve().parents[1]

MCP_RUST_FILES = [
    "src/net_guard.rs",
    "src/ai/mcp.rs",
    "src/ai/mod.rs",
    "src/ai/autoreply.rs",
    "src/rest/ai_autoreply_api.rs",
    "src/rest/ai_autoreply_tests.rs",
    "src/rest.rs",
]

FORBIDDEN_HOST_PATHS = (
    "/opt/" + "claude-c2a",
    "/Users" + "/",
    "/home" + "/",
)


def strip_rust_comments_and_tests(src: str) -> str:
    main_part = src.split("#[cfg(test)]", 1)[0]
    no_block = re.sub(r"/\*[\s\S]*?\*/", " ", main_part)
    return re.sub(r"//.*", "", no_block)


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
        if ch == '"' or (
            ch in ("b", "c")
            and i + 1 < n
            and src[i + 1] == '"'
            and not (i > 0 and (src[i - 1].isalnum() or src[i - 1] == "_"))
        ):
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
        if ch == "'" or (
            ch == "b"
            and i + 1 < n
            and src[i + 1] == "'"
            and not (i > 0 and (src[i - 1].isalnum() or src[i - 1] == "_"))
        ):
            q = i + 1 if ch == "b" else i
            if q + 1 < n:
                if src[q + 1] == "\\":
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
                    i = q + 3
                    code_chars.append(" ")
                    continue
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


class TestAiMcpToolsContract(unittest.TestCase):
    def test_mcp_backend_and_frontend_tokens(self):
        combined_backend = "\n".join(
            (ROOT / rel).read_text(encoding="utf-8")
            for rel in (
                "src/net_guard.rs",
                "src/ai/mcp.rs",
                "src/ai/mod.rs",
                "src/ai/autoreply.rs",
                "src/rest/ai_autoreply_api.rs",
                "src/rest.rs",
            )
        )
        for token in (
            "validate_mcp_url",
            "McpSafeDns",
            "list_tools",
            "call_tool",
            "chat_with_tools",
            "MAX_TOOL_ROUNDS",
            "dung_kb",
            "dung_cong_cu",
            "phai_chon_it_nhat_mot_nguon",
            "mcp_server_ids",
            "ai_mcp_secrets.json",
            "doi_url_can_nhap_lai_khoa",
            "het_vong_cong_cu",
            "/api/ai/autoreply/mcp/test",
        ):
            if token not in combined_backend:
                self.fail(f"Thiếu mốc MCP backend: {token}")

        ui_src = (ROOT / "static" / "zalo" / "ai-autoreply.js").read_text(encoding="utf-8")
        for token in (
            "ai-ar-mcp-servers",
            "dung_kb",
            "dung_cong_cu",
            "phai_chon_it_nhat_mot_nguon",
            "mcp_server_ids",
            "https://mcp.example.com/mcp",
        ):
            if token not in ui_src:
                self.fail(f"static/zalo/ai-autoreply.js thiếu {token}")

        for bad_path in FORBIDDEN_HOST_PATHS:
            self.assertNotIn(bad_path, ui_src, f"static/zalo/ai-autoreply.js chứa đường dẫn máy chủ: {bad_path}")

    def test_openai_rs_keeps_no_tools_policy(self):
        openai_path = ROOT / "src" / "ai" / "openai.rs"
        self.assertTrue(openai_path.is_file(), "Thiếu src/ai/openai.rs")
        openai_prod = strip_rust_comments_and_tests(openai_path.read_text(encoding="utf-8"))
        self.assertIsNone(
            re.search(r'"(?:tools|tool_choice|functions)"', openai_prod),
            "src/ai/openai.rs production code không được gửi tools/tool_choice/functions",
        )

    def test_rust_static_sanity_linter(self):
        for rel in MCP_RUST_FILES:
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
            for forbidden_path in FORBIDDEN_HOST_PATHS:
                self.assertNotIn(forbidden_path, raw, f"{rel} chứa đường dẫn tuyệt đối của máy chủ: {forbidden_path}")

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


if __name__ == "__main__":
    unittest.main()
