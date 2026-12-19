"""Contract and static verification tests for Ralo audio, auto-answer, Android, and HA services."""

from __future__ import annotations

import ast
from pathlib import Path
import re
import unittest
import xml.etree.ElementTree as ET

import yaml

REPO_ROOT = Path(__file__).resolve().parent.parent

HA_SERVICES_PY = REPO_ROOT / "ha-patch" / "custom_components" / "ralo" / "services.py"
HA_SERVICES_YAML = REPO_ROOT / "ha-patch" / "custom_components" / "ralo" / "services.yaml"

ANDROID_MAIN_DIR = REPO_ROOT / "clients" / "android" / "app" / "src" / "main"
ANDROID_MANIFEST = ANDROID_MAIN_DIR / "AndroidManifest.xml"
ANDROID_JAVA_PKG = ANDROID_MAIN_DIR / "java" / "io" / "github" / "tritue2011" / "ralo"
CALL_KEEPALIVE_JAVA = ANDROID_JAVA_PKG / "CallKeepAliveService.java"
MAIN_ACTIVITY_JAVA = ANDROID_JAVA_PKG / "MainActivity.java"

RUST_FILES = [
    REPO_ROOT / "src" / "calls" / "media.rs",
    REPO_ROOT / "src" / "calls" / "udp.rs",
    REPO_ROOT / "src" / "calls" / "udp_tests.rs",
    REPO_ROOT / "src" / "calls" / "trace.rs",
    REPO_ROOT / "src" / "calls" / "devices.rs",
    REPO_ROOT / "src" / "calls" / "service.rs",
    REPO_ROOT / "src" / "rest" / "call_api.rs",
    REPO_ROOT / "src" / "rest" / "zalo_login.rs",
    REPO_ROOT / "src" / "rest" / "call_tests.rs",
]

JS_FILES = [
    REPO_ROOT / "static" / "zalo" / "app.js",
    REPO_ROOT / "static" / "zalo" / "lowlat.js",
    REPO_ROOT / "static" / "zalo" / "mic-worklet.js",
]

NEW_AUTO_ANSWER_KEYS = (
    "auto_answer",
    "auto_answer_delay",
    "auto_answer_scope",
    "auto_answer_allowlist",
)

EXPECTED_SCOPES = ("all", "contacts", "selected")

NEW_TRACE_REASONS = (
    "disabled",
    "not_in_contacts",
    "not_in_allowlist",
    "call_ended_before_delay",
    "invalid_scope",
)

NEW_AUDIO_METRIC_KEYS = (
    "mic_chunks_rx",
    "mic_late_60ms",
    "mic_gap_samples",
    "mic_queue_depth",
    "mic_dropped",
    "mic_skipped",
    "mic_recoveries",
    "mic_chunk_ms",
    "mic_chunks_sent",
    "mic_dropped_local",
    "mic_rtt_ms",
    "spk_buf_ms",
    "spk_target_ms",
    "spk_underruns",
    "spk_silence_ms",
    "spk_plc_ms",
    "spk_dropped_late",
    "spk_rate_milli",
)

SUMMARY_AUDIO_METRIC_KEYS = tuple(
    k for k in NEW_AUDIO_METRIC_KEYS if k != "mic_skipped"
)

RFC1918_RE = re.compile(
    r"\b(?:10\.(?:25[0-5]|2[0-4]\d|1?\d?\d)\.(?:25[0-5]|2[0-4]\d|1?\d?\d)\.(?:25[0-5]|2[0-4]\d|1?\d?\d)"
    r"|172\.(?:1[6-9]|2\d|3[01])\.(?:25[0-5]|2[0-4]\d|1?\d?\d)\.(?:25[0-5]|2[0-4]\d|1?\d?\d)"
    r"|192\.168\.(?:25[0-5]|2[0-4]\d|1?\d?\d)\.(?:25[0-5]|2[0-4]\d|1?\d?\d))\b"
)


def strip_java_comments_and_strings(src: str) -> str:
    """Return Java source with comments and string/char literal bodies stripped."""
    out: list[str] = []
    i = 0
    n = len(src)
    while i < n:
        ch = src[i]
        nxt = src[i + 1] if i + 1 < n else ""
        if ch == "/" and nxt == "/":
            i += 2
            while i < n and src[i] != "\n":
                i += 1
            continue
        if ch == "/" and nxt == "*":
            i += 2
            while i + 1 < n and not (src[i] == "*" and src[i + 1] == "/"):
                if src[i] == "\n":
                    out.append("\n")
                i += 1
            i += 2
            continue
        if ch == '"':
            # Java text block """..."""
            if src[i : i + 3] == '"""':
                i += 3
                while i < n and src[i : i + 3] != '"""':
                    if src[i] == "\\" and i + 1 < n:
                        i += 2
                        continue
                    if src[i] == "\n":
                        out.append("\n")
                    i += 1
                i += 3
                out.append('""')
                continue
            i += 1
            while i < n and src[i] != '"':
                if src[i] == "\\" and i + 1 < n:
                    i += 2
                    continue
                i += 1
            i += 1
            out.append('""')
            continue
        if ch == "'":
            i += 1
            while i < n and src[i] != "'":
                if src[i] == "\\" and i + 1 < n:
                    i += 2
                    continue
                i += 1
            i += 1
            out.append("''")
            continue
        out.append(ch)
        i += 1
    return "".join(out)


def check_delims(stripped: str, label: str) -> list[str]:
    """Return list of delimiter mismatch descriptions for (), [], {}."""
    pairs = {")": "(", "]": "[", "}": "{"}
    opens = set(pairs.values())
    stack: list[tuple[str, int]] = []
    errors: list[str] = []
    line = 1
    for ch in stripped:
        if ch == "\n":
            line += 1
            continue
        if ch in opens:
            stack.append((ch, line))
        elif ch in pairs:
            if not stack:
                errors.append(f"{label}: unexpected closing {ch!r} at line {line}")
            else:
                top, top_line = stack.pop()
                if top != pairs[ch]:
                    errors.append(
                        f"{label}: mismatched {top!r} (line {top_line}) closed by {ch!r} (line {line})"
                    )
    for top, top_line in stack:
        errors.append(f"{label}: unclosed {top!r} opened at line {top_line}")
    return errors


def _is_ident_char(ch: str) -> bool:
    return ch.isalnum() or ch == "_"


def scan_rust(src: str, label: str) -> tuple[str, list[str], list[tuple[int, int, str]]]:
    """Lex Rust source, returning (code_without_comments_and_strings, errors, single_hash_raw_strings)."""
    out: list[str] = []
    errors: list[str] = []
    raw_strings_1hash: list[tuple[int, int, str]] = []
    i = 0
    n = len(src)
    line = 1

    while i < n:
        ch = src[i]
        nxt = src[i + 1] if i + 1 < n else ""

        if ch == "\n":
            line += 1
            out.append("\n")
            i += 1
            continue

        # Line comment
        if ch == "/" and nxt == "/":
            i += 2
            while i < n and src[i] != "\n":
                i += 1
            continue

        # Nested block comment
        if ch == "/" and nxt == "*":
            start_line = line
            depth = 1
            i += 2
            while i < n and depth > 0:
                if src[i] == "\n":
                    line += 1
                    out.append("\n")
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
                errors.append(f"{label}: unclosed block comment starting at line {start_line}")
            continue

        # Raw string: r#*"..."#* or br#*"..."#* or cr#*"..."#*
        raw_prefix = False
        prefix_len = 0
        if ch == "r" and (i == 0 or not _is_ident_char(src[i - 1])):
            raw_prefix = True
            prefix_len = 1
        elif ch in ("b", "c") and nxt == "r" and (i == 0 or not _is_ident_char(src[i - 1])):
            raw_prefix = True
            prefix_len = 2

        if raw_prefix:
            j = i + prefix_len
            hashes = 0
            while j < n and src[j] == "#":
                hashes += 1
                j += 1
            if j < n and src[j] == '"':
                start_line = line
                content_start = j + 1
                terminator = '"' + ("#" * hashes)
                end_idx = src.find(terminator, content_start)
                if end_idx == -1:
                    errors.append(
                        f"{label}: unterminated raw string ({hashes}#) starting at line {start_line}"
                    )
                    out.append('""')
                    break
                content = src[content_start:end_idx]
                if hashes == 1:
                    raw_strings_1hash.append((start_line, end_idx + len(terminator), content))
                for _ in range(content.count("\n")):
                    line += 1
                    out.append("\n")
                out.append('""')
                i = end_idx + len(terminator)
                continue

        # Normal string (including b"..." and c"...")
        if ch == '"' or (ch in ("b", "c") and nxt == '"' and (i == 0 or not _is_ident_char(src[i - 1]))):
            start_line = line
            i += 2 if ch in ("b", "c") else 1
            closed = False
            while i < n:
                sc = src[i]
                if sc == "\\":
                    if i + 1 < n and src[i + 1] == "\n":
                        line += 1
                        out.append("\n")
                    i += 2
                    continue
                if sc == "\n":
                    line += 1
                    out.append("\n")
                    i += 1
                    continue
                if sc == '"':
                    i += 1
                    closed = True
                    break
                i += 1
            if not closed:
                errors.append(f"{label}: unterminated string literal starting at line {start_line}")
            out.append('""')
            continue

        # Byte char literal b'x' or normal char literal 'x' (avoid Rust lifetimes like 'a / 'static)
        is_byte_char = (
            ch == "b" and nxt == "'" and (i == 0 or not _is_ident_char(src[i - 1]))
        )
        if is_byte_char or ch == "'":
            quote_pos = i + 1 if is_byte_char else i
            if quote_pos + 1 < n:
                if src[quote_pos + 1] == "\\":
                    # Escaped char literal like '\n', '\x41', '\u{1234}'
                    close_pos = src.find("'", quote_pos + 2)
                    if close_pos != -1 and close_pos - quote_pos <= 12 and "\n" not in src[quote_pos:close_pos]:
                        out.append("''")
                        i = close_pos + 1
                        continue
                elif quote_pos + 2 < n and src[quote_pos + 2] == "'":
                    # Single-char literal like 'a', '"', '{', '}'
                    out.append("''")
                    i = quote_pos + 3
                    continue

        out.append(ch)
        i += 1

    stripped = "".join(out)
    errors.extend(check_delims(stripped, label))
    return stripped, errors, raw_strings_1hash


def find_enclosing_fn_body(src: str, fn_pattern: str) -> str:
    """Extract the brace-delimited body of the Rust/Java function matching fn_pattern."""
    match = re.search(fn_pattern, src)
    if not match:
        raise AssertionError(f"Function pattern not found: {fn_pattern}")
    brace_start = src.find("{", match.end())
    if brace_start == -1:
        raise AssertionError(f"Opening brace not found for pattern: {fn_pattern}")
    depth = 0
    i = brace_start
    n = len(src)
    while i < n:
        ch = src[i]
        if ch == "{":
            depth += 1
        elif ch == "}":
            depth -= 1
            if depth == 0:
                return src[brace_start : i + 1]
        i += 1
    raise AssertionError(f"Unclosed brace for pattern: {fn_pattern}")


def _extract_dict_keys_from_ast(node: ast.AST) -> set[str]:
    keys: set[str] = set()
    if isinstance(node, ast.Dict):
        for k in node.keys:
            if isinstance(k, ast.Constant) and isinstance(k.value, str):
                keys.add(k.value)
    return keys


class TestHaServicesContract(unittest.TestCase):
    @classmethod
    def setUpClass(cls) -> None:
        cls.services_py_src = HA_SERVICES_PY.read_text(encoding="utf-8")
        cls.services_ast = ast.parse(cls.services_py_src, filename=str(HA_SERVICES_PY))
        cls.services_yaml = yaml.safe_load(HA_SERVICES_YAML.read_text(encoding="utf-8"))

    def test_services_py_parses_and_compiles(self) -> None:
        code = compile(self.services_py_src, str(HA_SERVICES_PY), "exec")
        self.assertIsNotNone(code)

    def test_services_py_defines_auto_answer_constants(self) -> None:
        constants: dict[str, object] = {}
        for node in self.services_ast.body:
            if isinstance(node, ast.Assign):
                for target in node.targets:
                    if isinstance(target, ast.Name) and target.id in (
                        "_APP_AUTO_ANSWER_KEYS",
                        "_AUTO_ANSWER_SCOPES",
                    ):
                        constants[target.id] = ast.literal_eval(node.value)
        self.assertEqual(constants.get("_APP_AUTO_ANSWER_KEYS"), NEW_AUTO_ANSWER_KEYS)
        self.assertEqual(constants.get("_AUTO_ANSWER_SCOPES"), EXPECTED_SCOPES)

    def test_services_py_registers_auto_answer_services(self) -> None:
        registrations: dict[str, dict[str, str]] = {}
        for node in ast.walk(self.services_ast):
            if not isinstance(node, ast.Call):
                continue
            if not (isinstance(node.func, ast.Name) and node.func.id == "_register"):
                continue
            if len(node.args) < 3 or not isinstance(node.args[1], ast.Constant):
                continue
            svc_name = node.args[1].value
            if svc_name in ("get_auto_answer", "set_auto_answer", "set_default_devices"):
                kw_map = {
                    kw.arg: ast.unparse(kw.value)
                    for kw in node.keywords
                    if kw.arg is not None
                }
                registrations[svc_name] = kw_map

        self.assertIn("get_auto_answer", registrations)
        self.assertEqual(
            registrations["get_auto_answer"].get("supports_response"),
            "SupportsResponse.ONLY",
        )
        self.assertIn("set_auto_answer", registrations)
        self.assertEqual(
            registrations["set_auto_answer"].get("supports_response"),
            "SupportsResponse.OPTIONAL",
        )
        self.assertIn("set_default_devices", registrations)
        for key in NEW_AUTO_ANSWER_KEYS:
            self.assertIn(key, registrations["set_default_devices"].get("schema", ""))

    def test_services_py_updates_default_devices_handlers(self) -> None:
        fn_nodes: dict[str, ast.AsyncFunctionDef] = {}
        for node in ast.walk(self.services_ast):
            if isinstance(node, ast.AsyncFunctionDef) and node.name in (
                "get_default_devices",
                "set_default_devices",
                "get_auto_answer",
                "set_auto_answer",
            ):
                fn_nodes[node.name] = node

        for name in ("get_default_devices", "set_default_devices", "get_auto_answer", "set_auto_answer"):
            self.assertIn(name, fn_nodes)

        self.assertIn("_APP_AUTO_ANSWER_KEYS", ast.unparse(fn_nodes["get_default_devices"]))
        self.assertIn("_APP_AUTO_ANSWER_KEYS", ast.unparse(fn_nodes["set_default_devices"]))
        self.assertIn("devices_state", ast.unparse(fn_nodes["get_auto_answer"]))
        self.assertIn("devices_set", ast.unparse(fn_nodes["set_auto_answer"]))

        # Ensure get_default_devices is registered with SupportsResponse.ONLY.
        self.assertRegex(
            self.services_py_src,
            r'for\s+_name,\s*_fn\s+in\s+\(\("list_rules",\s*list_rules\),\s*\("list_contacts",\s*list_contacts\),\s*\("get_default_devices",\s*get_default_devices\)\):\s*\n\s*_register\(DOMAIN,\s*_name,\s*_fn,[\s\S]*?supports_response=SupportsResponse\.ONLY\)',
        )

    def test_services_yaml_schema_and_auto_answer_fields(self) -> None:
        self.assertIsInstance(self.services_yaml, dict)
        for svc in ("get_auto_answer", "set_auto_answer", "set_default_devices"):
            self.assertIn(svc, self.services_yaml)

        def _extract_scope_values(field_def: dict) -> list[str]:
            options = field_def["selector"]["select"]["options"]
            return [
                opt["value"] if isinstance(opt, dict) else opt
                for opt in options
            ]

        set_defaults_fields = self.services_yaml["set_default_devices"]["fields"]
        for key in NEW_AUTO_ANSWER_KEYS:
            self.assertIn(key, set_defaults_fields, f"missing {key} in set_default_devices")
        self.assertEqual(
            set(_extract_scope_values(set_defaults_fields["auto_answer_scope"])),
            set(EXPECTED_SCOPES),
        )

        get_aa_fields = self.services_yaml["get_auto_answer"]["fields"]
        self.assertIn("client", get_aa_fields)

        set_aa_fields = self.services_yaml["set_auto_answer"]["fields"]
        for key in (*NEW_AUTO_ANSWER_KEYS, "auto_mic"):
            self.assertIn(key, set_aa_fields, f"missing {key} in set_auto_answer")
        self.assertEqual(
            set(_extract_scope_values(set_aa_fields["auto_answer_scope"])),
            set(EXPECTED_SCOPES),
        )


class TestAndroidClientContract(unittest.TestCase):
    @classmethod
    def setUpClass(cls) -> None:
        cls.manifest_root = ET.parse(ANDROID_MANIFEST).getroot()
        cls.keepalive_src = CALL_KEEPALIVE_JAVA.read_text(encoding="utf-8")
        cls.main_activity_src = MAIN_ACTIVITY_JAVA.read_text(encoding="utf-8")

    def test_android_manifest_permissions_and_service_types(self) -> None:
        ns = "{http://schemas.android.com/apk/res/android}"
        perms = {
            elem.attrib.get(f"{ns}name")
            for elem in self.manifest_root.findall("uses-permission")
        }
        for required in (
            "android.permission.WAKE_LOCK",
            "android.permission.BLUETOOTH_CONNECT",
            "android.permission.FOREGROUND_SERVICE_MEDIA_PLAYBACK",
        ):
            self.assertIn(required, perms)

        services = self.manifest_root.findall("./application/service")
        keepalive = next(
            (s for s in services if s.attrib.get(f"{ns}name") == ".CallKeepAliveService"),
            None,
        )
        self.assertIsNotNone(keepalive, "CallKeepAliveService not declared in AndroidManifest.xml")
        fg_types = set((keepalive.attrib.get(f"{ns}foregroundServiceType") or "").split("|"))
        for required_type in ("microphone", "camera", "mediaPlayback"):
            self.assertIn(required_type, fg_types)

    def test_call_keepalive_service_locks_and_api29_handling(self) -> None:
        src = self.keepalive_src
        self.assertIn("Build.VERSION_CODES.Q", src)
        self.assertIn("FOREGROUND_SERVICE_TYPE_MEDIA_PLAYBACK", src)
        self.assertIn("PARTIAL_WAKE_LOCK", src)
        self.assertIn("WifiLock", src)
        self.assertIn("WIFI_MODE_FULL_LOW_LATENCY", src)
        self.assertIn("WIFI_MODE_FULL_HIGH_PERF", src)
        self.assertIn("acquireLocks()", src)
        self.assertIn("releaseLocks()", src)

        on_destroy = find_enclosing_fn_body(src, r"public\s+void\s+onDestroy\s*\(\s*\)")
        self.assertIn("releaseLocks();", on_destroy)

    def test_main_activity_audio_mode_and_bridge_guards(self) -> None:
        src = self.main_activity_src
        self.assertIn("MODE_IN_COMMUNICATION", src)
        self.assertIn("AudioFocusRequest", src)
        self.assertIn("Build.VERSION_CODES.S", src)
        self.assertIn("setCommunicationDevice(", src)
        self.assertIn("setSpeakerphoneOn(", src)
        self.assertIn('addJavascriptInterface(new RaloAndroidBridge(), "RaloAndroid")', src)

        bridge_class = find_enclosing_fn_body(src, r"class\s+RaloAndroidBridge\b")
        methods = re.findall(r"@JavascriptInterface\s+public\s+[\w<>]+\s+(\w+)\s*\(", bridge_class)
        self.assertGreaterEqual(len(methods), 3, f"expected >= 3 bridge methods, got {methods}")
        for method_name in methods:
            body = find_enclosing_fn_body(
                bridge_class, rf"public\s+[\w<>]+\s+{re.escape(method_name)}\s*\("
            )
            self.assertIn(
                "isWebViewOnSavedOrigin()",
                body,
                f"bridge method {method_name} must verify isWebViewOnSavedOrigin()",
            )

        connect_body = find_enclosing_fn_body(src, r"private\s+void\s+connectToServer\s*\(")
        self.assertIn("exitCallAudioMode();", connect_body)

        on_destroy_body = find_enclosing_fn_body(src, r"protected\s+void\s+onDestroy\s*\(")
        self.assertIn("exitCallAudioMode();", on_destroy_body)

    def test_main_activity_bluetooth_permission_and_audio_device_callback(self) -> None:
        src = self.main_activity_src
        self.assertIn("REQ_BLUETOOTH_CONNECT", src)
        self.assertRegex(
            src,
            r"ActivityCompat\.requestPermissions\([^;]*Manifest\.permission\.BLUETOOTH_CONNECT",
        )

        on_perm_body = find_enclosing_fn_body(
            src, r"public\s+void\s+onRequestPermissionsResult\s*\("
        )
        self.assertRegex(
            on_perm_body,
            r"if\s*\(\s*requestCode\s*==\s*REQ_BLUETOOTH_CONNECT\s*\)\s*\{[\s\S]*?applyAudioRoute\(preferSpeakerRoute\);",
        )

        self.assertIn("AudioDeviceCallback", src)
        self.assertIn("onAudioDevicesAdded", src)
        self.assertIn("onAudioDevicesRemoved", src)
        self.assertIn("registerAudioDeviceCallback(", src)
        self.assertIn("unregisterAudioDeviceCallback(", src)

        exit_body = find_enclosing_fn_body(src, r"private\s+void\s+exitCallAudioMode\s*\(")
        self.assertIn("unregisterCallAudioDeviceCallback();", exit_body)

    def test_java_brace_and_delimiter_balance(self) -> None:
        for path in (CALL_KEEPALIVE_JAVA, MAIN_ACTIVITY_JAVA):
            stripped = strip_java_comments_and_strings(path.read_text(encoding="utf-8"))
            errors = check_delims(stripped, path.name)
            self.assertEqual(errors, [], f"Delimiter mismatch in {path}: {errors}")


class TestRustBackendStaticContract(unittest.TestCase):
    @classmethod
    def setUpClass(cls) -> None:
        cls.raw_sources: dict[str, str] = {}
        cls.code_sources: dict[str, str] = {}
        cls.lex_errors: dict[str, list[str]] = {}
        cls.raw_1hash: dict[str, list[tuple[int, int, str]]] = {}
        for path in RUST_FILES:
            text = path.read_text(encoding="utf-8")
            cls.raw_sources[path.name] = text
            stripped, errors, raw1 = scan_rust(text, path.name)
            cls.code_sources[path.name] = stripped
            cls.lex_errors[path.name] = errors
            cls.raw_1hash[path.name] = raw1

    def test_rust_delimiters_and_strings_balanced(self) -> None:
        all_errors: list[str] = []
        for name, errs in self.lex_errors.items():
            all_errors.extend(errs)
        self.assertEqual(all_errors, [], f"Rust delimiter/lexer issues: {all_errors}")

    def test_no_broken_single_hash_raw_strings(self) -> None:
        suspicious: list[str] = []
        valid_after = re.compile(r'^\s*(?:[,)\]};.:]|$|\+|\.as_bytes\(|\.to_string\(|\.trim\(|\.contains\()')
        for name, raw_list in self.raw_1hash.items():
            src = self.raw_sources[name]
            for start_line, end_pos, _content in raw_list:
                # If a single-hash r#"..."# contained an unescaped "# inside, the lexer
                # closes it early and the immediately following characters are part of
                # the rest of the intended string rather than a valid Rust separator/method.
                tail = src[end_pos : end_pos + 32]
                if not valid_after.match(tail):
                    suspicious.append(
                        f"{name}:{start_line}: unexpected text after r#\"...\"# close: {tail!r}"
                    )
        self.assertEqual(suspicious, [], f"Possible premature r#\"...\"# close: {suspicious}")

    def test_no_filter_directly_on_parse_result(self) -> None:
        bad: list[str] = []
        pattern = re.compile(r"\.parse::<\s*[^>]+>\s*\(\s*\)\s*\.filter\s*\(")
        for name, code in self.code_sources.items():
            for m in pattern.finditer(code):
                line = code.count("\n", 0, m.start()) + 1
                bad.append(f"{name}:{line}: {m.group(0)}")
        self.assertEqual(bad, [], f"Found .filter() directly on parse::<...>() Result: {bad}")

    def test_media_event_audio_stats_end_to_end(self) -> None:
        self.assertRegex(self.code_sources["media.rs"], r"enum\s+MediaEvent\b[\s\S]*\bAudioStats\s*\{")
        self.assertIn("MediaEvent::AudioStats", self.code_sources["udp.rs"])
        self.assertIn("MediaEvent::AudioStats", self.code_sources["service.rs"])

    def test_trace_whitelists_stages_reasons_and_metrics(self) -> None:
        trace_src = self.raw_sources["trace.rs"]
        safe_stage_body = find_enclosing_fn_body(trace_src, r"fn\s+safe_stage\s*\(")
        self.assertIn('"audio_stats"', safe_stage_body)
        self.assertIn('"client_audio"', safe_stage_body)

        safe_reason_body = find_enclosing_fn_body(trace_src, r"pub\s+fn\s+safe_reason\s*\(")
        for reason in NEW_TRACE_REASONS:
            self.assertIn(f'"{reason}"', safe_reason_body, f"missing reason {reason} in safe_reason")

        sanitize_body = find_enclosing_fn_body(trace_src, r"pub\s+fn\s+sanitize_detail\s*\(")
        self.assertEqual(len(NEW_AUDIO_METRIC_KEYS), 18)
        for metric in NEW_AUDIO_METRIC_KEYS:
            self.assertIn(
                f'"{metric}"',
                sanitize_body,
                f"missing metric {metric} in sanitize_detail",
            )

    def test_call_api_client_trace_authenticates_before_audio_branch(self) -> None:
        fn_body = find_enclosing_fn_body(
            self.raw_sources["call_api.rs"], r"async\s+fn\s+client_trace\s*\("
        )
        auth_idx = fn_body.find("super::authenticated(&app, request.headers())")
        unauth_idx = fn_body.find("StatusCode::UNAUTHORIZED")
        audio_idx = fn_body.find('body.get("kind")')
        audio_stage_idx = fn_body.find('body.get("audio_stage")')

        self.assertNotEqual(auth_idx, -1, "client_trace missing super::authenticated check")
        self.assertNotEqual(unauth_idx, -1, "client_trace missing StatusCode::UNAUTHORIZED return")
        self.assertNotEqual(audio_idx, -1, 'client_trace missing kind == "audio" branch')
        self.assertNotEqual(audio_stage_idx, -1, "client_trace missing audio_stage branch")
        self.assertLess(auth_idx, unauth_idx)
        self.assertLess(unauth_idx, audio_idx)
        self.assertLess(unauth_idx, audio_stage_idx)

    def test_devices_defaults_include_auto_answer_settings(self) -> None:
        src = self.raw_sources["devices.rs"]
        for fn_name in ("defaults", "defaults_personal"):
            body = find_enclosing_fn_body(src, rf"pub\s+fn\s+{fn_name}\s*\(\s*\)")
            self.assertRegex(body, r'"auto_answer"\s*:\s*false')
            self.assertRegex(body, r'"auto_answer_delay"\s*:\s*2\b')
            self.assertRegex(body, r'"auto_answer_scope"\s*:\s*"all"')
            self.assertRegex(body, r'"auto_answer_allowlist"\s*:\s*\[\s*\]')

    def test_service_auto_answer_and_audio_metrics(self) -> None:
        src = self.raw_sources["service.rs"]
        self.assertRegex(src, r"pub\s+fn\s+evaluate_auto_answer\s*\(")
        self.assertRegex(src, r"fn\s+maybe_schedule_auto_answer\s*\(")
        self.assertRegex(src, r"pub\s+struct\s+ClientAudioMetrics\b")

        eval_body = find_enclosing_fn_body(src, r"pub\s+fn\s+evaluate_auto_answer\s*\(")
        self.assertIn("group_call_unsupported", eval_body)

        sched_body = find_enclosing_fn_body(src, r"fn\s+maybe_schedule_auto_answer\s*\(")
        self.assertIn("call_cancel_rx", sched_body)
        self.assertIn("sleep_or_cancelled", sched_body)
        self.assertIn("answer_with", sched_body)
        self.assertIn('"auto_answer"', sched_body)

        # Both group incoming and 1-1 incoming call paths must invoke maybe_schedule_auto_answer.
        self.assertRegex(src, r'self\.maybe_schedule_auto_answer\([^)]*"group"')
        self.assertRegex(src, r"self\.maybe_schedule_auto_answer\(\s*event\.call_id\s*,\s*call_type\s*,")

        with_min_ring_body = find_enclosing_fn_body(src, r"pub\s+fn\s+with_min_ring\s*\(")
        self.assertIn("devices:", with_min_ring_body)
        self.assertIn("client_audio_metrics:", with_min_ring_body)
        self.assertIn("mic_owner:", with_min_ring_body)
        self.assertIn("ended_audio_summaries:", with_min_ring_body)

        summary_body = find_enclosing_fn_body(src, r"fn\s+media_summary_detail\s*\(")
        for key in SUMMARY_AUDIO_METRIC_KEYS:
            self.assertIn(f'"{key}"', summary_body, f"missing {key} in media_summary_detail")

    def test_mic_owner_and_late_final_audio_summary_wiring(self) -> None:
        service_src = self.raw_sources["service.rs"]
        call_api_src = self.raw_sources["call_api.rs"]
        trace_src = self.raw_sources["trace.rs"]

        self.assertIn("SendPcmError::MicInUse", service_src)
        self.assertIn("SendPcmError::MicInUse", call_api_src)
        self.assertIn('"mic_in_use"', call_api_src)

        safe_reason_body = find_enclosing_fn_body(trace_src, r"pub\s+fn\s+safe_reason\s*\(")
        self.assertIn('"mic_in_use"', safe_reason_body)

        self.assertIn("record_client_audio_metrics_stage", service_src)
        self.assertIn("ended_audio_summaries", service_src)
        client_trace_body = find_enclosing_fn_body(call_api_src, r"async\s+fn\s+client_trace\s*\(")
        self.assertRegex(
            client_trace_body,
            r'record_client_audio_metrics_stage\([\s\S]*?audio_stage\s*==\s*"final"\s*\)',
        )

    def test_udp_mic_gap_samples_counted_in_audio_not_run(self) -> None:
        udp_code = self.code_sources["udp.rs"]
        audio_body = find_enclosing_fn_body(udp_code, r"fn\s+audio\s*\(")
        run_body = find_enclosing_fn_body(udp_code, r"fn\s+run\s*\(")

        self.assertIn("stats.mic_gap_samples =", audio_body)
        self.assertIn("mic_gap_samples.saturating_add", audio_body)
        self.assertNotIn("mic_gap_samples", run_body)
        self.assertNotIn("Duration::from_millis(500)", audio_body)

    def test_rust_unit_tests_for_mic_owner_late_final_and_gap_samples_exist(self) -> None:
        expected_tests = (
            ("service.rs", "send_pcm_from_enforces_single_mic_owner_and_supports_takeover"),
            ("service.rs", "late_final_client_audio_metrics_merges_into_ended_media_summary"),
            ("udp_tests.rs", "mic_gap_samples_counts_only_actual_silence_frames_including_past_500ms"),
            ("call_tests.rs", "audio_in_rejects_second_client_with_mic_in_use_and_allows_takeover"),
            ("call_tests.rs", "client_trace_late_final_updates_ended_call_media_summary"),
        )
        for filename, fn_name in expected_tests:
            self.assertRegex(
                self.raw_sources[filename],
                rf"\bfn\s+{re.escape(fn_name)}\s*\(",
                f"missing Rust unit test {fn_name} in {filename}",
            )

    def test_zalo_login_wires_devices_without_summary_in_start_receiving(self) -> None:
        src = self.raw_sources["zalo_login.rs"]
        start_recv_body = find_enclosing_fn_body(src, r"fn\s+start_receiving\s*\(")
        self.assertIn("set_devices(", start_recv_body)
        self.assertNotIn("self.summary()", start_recv_body)

        call_svc_body = find_enclosing_fn_body(src, r"fn\s+call_service\s*\(")
        self.assertIn("set_devices(", call_svc_body)

    def test_call_tests_covers_client_trace_audio_auth(self) -> None:
        src = self.raw_sources["call_tests.rs"]
        test_body = find_enclosing_fn_body(
            src, r"async\s+fn\s+client_trace_audio_requires_auth_and_writes_calltrace_metrics\s*\("
        )
        self.assertIn('"/api/call/client_trace"', test_body)
        self.assertIn('"kind":"audio"', test_body)
        self.assertTrue("401" in test_body or "UNAUTHORIZED" in test_body)
        self.assertIn("200", test_body)
        self.assertIn("client_audio", test_body)


class TestStaticJsAudioContract(unittest.TestCase):
    def test_no_hardcoded_rfc1918_ips_in_js(self) -> None:
        hits: list[str] = []
        for path in JS_FILES:
            text = path.read_text(encoding="utf-8")
            for m in RFC1918_RE.finditer(text):
                line = text.count("\n", 0, m.start()) + 1
                hits.append(f"{path.name}:{line}: {m.group(0)}")
        self.assertEqual(hits, [], f"Hardcoded RFC1918 IP(s) found: {hits}")

    def test_audioworklet_addmodule_keeps_ingress_prefix(self) -> None:
        app_js = (REPO_ROOT / "static" / "zalo" / "app.js").read_text(encoding="utf-8")
        calls = re.findall(r"audioWorklet\.addModule\s*\(([^;\n]+)\)", app_js)
        self.assertGreaterEqual(len(calls), 1, "expected at least one audioWorklet.addModule call")
        for arg in calls:
            self.assertIn('(window.__zIng || "")', arg)


if __name__ == "__main__":
    unittest.main()
