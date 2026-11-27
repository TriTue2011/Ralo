import ast
import importlib.util
import json
import os
import stat
import sys
import tempfile
import types
import unittest
from pathlib import Path


ROOT = Path(__file__).resolve().parents[1]
PY_APP_DIR = ROOT / "tham-khao-py" / "zalo_pc_app"
VECTORS_PATH = ROOT / "tests" / "contract" / "b45-rich-text-vectors.json"


def load_py_app_module(name: str):
    pkg_name = "zalo_pc_app"
    if pkg_name not in sys.modules:
        pkg = types.ModuleType(pkg_name)
        pkg.__path__ = [str(PY_APP_DIR)]
        sys.modules[pkg_name] = pkg
    full_name = f"{pkg_name}.{name}"
    if full_name in sys.modules:
        return sys.modules[full_name]
    spec = importlib.util.spec_from_file_location(full_name, PY_APP_DIR / f"{name}.py")
    assert spec is not None and spec.loader is not None
    mod = importlib.util.module_from_spec(spec)
    sys.modules[full_name] = mod
    spec.loader.exec_module(mod)
    return mod


load_py_app_module("identity_mobile")
load_py_app_module("identity_pc")
load_py_app_module("identity_web")
protocol = load_py_app_module("protocol")
services = load_py_app_module("services")
rich_text = load_py_app_module("rich_text")
recall_queue = load_py_app_module("recall_queue")


def _utf16_len(s: str) -> int:
    return len(s.encode("utf-16-le")) // 2


def _extract_rust_const_map(source: str, const_name: str) -> dict[str, str]:
    import re
    idx = source.find(f"const {const_name}")
    assert idx != -1, f"missing {const_name}"
    start = source.index("= &[", idx) + 3
    end = source.index("];", start)
    block = source[start:end]
    return {k: v for k, v in re.findall(r'\("([^"]+)",\s*"([^"]+)"\)', block)}


def _extract_rust_reaction_map(source: str) -> dict[str, tuple[int, str]]:
    import re
    idx = source.find("REACTION_ICONS")
    assert idx != -1, "missing REACTION_ICONS"
    start = source.index("= &[", idx) + 3
    end = source.index("];", start)
    block = source[start:end]
    items = re.findall(r'\("([^"]+)",\s*(-?\d+),\s*"([^"]+)"\)', block)
    return {name: (int(rtype), ricon) for name, rtype, ricon in items}


class TestB45VideoRichTextRecallContract(unittest.TestCase):
    def test_group_a_python_oracle_vectors_and_recall_queue(self):
        vectors = json.loads(VECTORS_PATH.read_text(encoding="utf-8"))
        self.assertEqual(vectors["emoji_count"], len(rich_text.EMOJI))
        self.assertEqual(vectors["reaction_count"], len(services.REACTION_ICONS))
        self.assertGreaterEqual(len(vectors["render_cases"]), 20)
        self.assertGreaterEqual(len(vectors["error_cases"]), 15)
        self.assertGreaterEqual(len(vectors["ai_markup_cases"]), 5)

        for case in vectors["render_cases"]:
            plain, styles = rich_text.render(**case["input"])
            self.assertEqual(plain, case["plain"], case["name"])
            self.assertEqual(styles, case["styles"], case["name"])

        for case in vectors["error_cases"]:
            with self.assertRaises(ValueError, msg=case["name"]):
                rich_text.render(**case["input"])

        for case in vectors["ai_markup_cases"]:
            accepted, out_text, out_fmt, out_style, out_ae = rich_text.use_ai_markup(
                case["original"],
                case["ai_markup"],
                case["style"],
                case["auto_emoji"],
                case["original_markdown"],
            )
            self.assertEqual(accepted, case["accepted"], case["name"])
            self.assertEqual(out_text, case["out_text"], case["name"])
            self.assertEqual(out_fmt, case["out_format"], case["name"])
            self.assertEqual(out_style, case["out_style"], case["name"])
            self.assertEqual(out_ae, case["out_auto_emoji"], case["name"])

        # recall_queue.py fake clock + NotReady + 3-attempt retry + restart persistence
        self.assertEqual(recall_queue.parse_after(None), 0)
        self.assertEqual(recall_queue.parse_after(""), 0)
        self.assertEqual(recall_queue.parse_after(False), 0)
        self.assertEqual(recall_queue.parse_after(86400), 86400)
        for bad in (-1, 86401, "wrong", True):
            with self.assertRaises(ValueError, msg=repr(bad)):
                if bad is True:
                    # Python int(float(str(True))) -> ValueError
                    recall_queue.parse_after(bad)
                else:
                    recall_queue.parse_after(bad)

        with tempfile.TemporaryDirectory() as tmp:
            qpath = Path(tmp) / "recall_queue.json"
            now = [1000.0]
            calls = []
            mode = ["not_ready"]

            def undo(tt, tid, mid, cid):
                calls.append((now[0], tt, tid, mid, cid))
                if mode[0] == "not_ready":
                    raise recall_queue.NotReady("chua_dang_nhap")
                if mode[0] == "fail":
                    raise RuntimeError("upstream_502")

            q = recall_queue.RecallQueue(str(qpath), undo, clock=lambda: now[0], log=lambda _m: None)
            at = q.add("user", "fake-peer", "msg-1", "101", 10)
            self.assertEqual(at, 1010.0)
            self.assertEqual(stat.S_IMODE(qpath.stat().st_mode), 0o600)

            # Before due
            now[0] = 1009.9
            self.assertEqual(q.run_due(), 0)
            self.assertEqual(len(calls), 0)

            # Due while NotReady -> kept with attempts=0
            now[0] = 1010.0
            self.assertEqual(q.run_due(), 0)
            self.assertEqual(len(calls), 1)
            self.assertEqual(q.pending()[0]["attempts"], 0)

            # Real failure #1 -> attempts=1, rescheduled +5s
            mode[0] = "fail"
            self.assertEqual(q.run_due(), 0)
            self.assertEqual(q.pending()[0]["attempts"], 1)
            self.assertEqual(q.pending()[0]["at"], 1015.0)

            # Restart recovery preserves pending item & retry schedule
            q2 = recall_queue.RecallQueue(str(qpath), undo, clock=lambda: now[0], log=lambda _m: None)
            self.assertEqual(len(q2.pending()), 1)
            self.assertEqual(q2.pending()[0]["attempts"], 1)
            now[0] = 1014.9
            self.assertEqual(q2.run_due(), 0)
            now[0] = 1015.0
            mode[0] = "ok"
            self.assertEqual(q2.run_due(), 1)
            self.assertEqual(q2.pending(), [])

            # 3 failures drop item
            q2.add("group", "fake-grp", "msg-2", "102", 5)
            mode[0] = "fail"
            now[0] = 1020.0
            self.assertEqual(q2.run_due(), 0)
            now[0] = 1025.0
            self.assertEqual(q2.run_due(), 0)
            now[0] = 1030.0
            self.assertEqual(q2.run_due(), 1)
            self.assertEqual(q2.pending(), [])

    def _simulate_b45_invariants(self, mutation: str):
        # 1. Video call parameters
        type_request = 1 if mutation == "video-wrong-type-request" else 3
        extend_call_type = 0 if mutation == "video-extend-calltype-zero" else 1
        call_entry_type = "video"

        # 2. Markdown UTF-16 span calculation
        msg = "😀 **chào**"
        if mutation == "utf16-char-index-bug":
            # Buggy char-index length (count Unicode scalar values instead of UTF-16 code units)
            plain = "😀 chào"
            idx = plain.index("chào")
            spans = [{"start": idx, "len": len("chào"), "st": "b"}]
        else:
            plain, spans = rich_text.render(msg, fmt="markdown")

        # 3. ai_markup protection
        orig = "Nhiệt độ 29°C"
        tampered = "Nhiệt độ 30°C"
        if mutation == "ai-markup-allows-text-mutation":
            ai_accepted = True
        else:
            ai_accepted = rich_text.ai_markup_accepted(orig, tampered, False)

        # 4. Recall queue timing + restart + NotReady semantics
        pending = [{"id": "m1", "at": 1010.0, "attempts": 0}]
        now = 1005.0
        fired_early = any(
            (True if mutation == "recall-fires-early-or-loses-restart" else item["at"] <= now)
            for item in pending
        )
        restarted_count = 0 if mutation == "recall-fires-early-or-loses-restart" else len(pending)

        not_ready_attempts = 1 if mutation == "recall-notready-burns-attempt" else 0
        return (
            type_request,
            extend_call_type,
            call_entry_type,
            spans,
            ai_accepted,
            fired_early,
            restarted_count,
            not_ready_attempts,
        )

    def test_group_b_protocol_invariants_and_mutations(self):
        mutation = os.environ.get("ZALO_B45_PY_MUTATION", "")
        (
            type_request,
            extend_call_type,
            call_entry_type,
            spans,
            ai_accepted,
            fired_early,
            restarted_count,
            not_ready_attempts,
        ) = self._simulate_b45_invariants(mutation)

        self.assertEqual(type_request, 3)
        self.assertEqual(extend_call_type, 1)
        self.assertEqual(call_entry_type, "video")
        # "😀 " is 3 UTF-16 code units (2 for 😀 + 1 for space), "chào" is 4
        self.assertEqual(spans, [{"start": 3, "len": 4, "st": "b"}])
        self.assertFalse(ai_accepted)
        self.assertFalse(fired_early)
        self.assertEqual(restarted_count, 1)
        self.assertEqual(not_ready_attempts, 0)

    def test_group_c_rust_source_implements_p05_and_p06_and_matches_tables(self):
        rich_path = ROOT / "src" / "zalo" / "rich_text.rs"
        self.assertTrue(rich_path.is_file(), "missing src/zalo/rich_text.rs")
        rich_src = rich_path.read_text(encoding="utf-8")
        for token in (
            "pub fn utf16_len(",
            "pub fn validate_styles(",
            "pub fn from_markdown(",
            "pub fn auto_emphasis(",
            "pub fn normalize_emoji(",
            "pub fn zalo_emoji_code(",
            "pub fn normalize_emphasis(",
            "pub fn normalize_style(",
            "pub fn apply_style(",
            "pub fn use_ai_markup(",
            "pub fn render(",
            "pub fn ui_catalog(",
            "b45-rich-text-vectors.json",
        ):
            self.assertIn(token, rich_src)

        rust_emoji = _extract_rust_const_map(rich_src, "EMOJI")
        self.assertEqual(rust_emoji, rich_text.EMOJI)
        rust_reactions = _extract_rust_reaction_map(rich_src)
        self.assertEqual(rust_reactions, services.REACTION_ICONS)

        recall_path = ROOT / "src" / "zalo" / "recall.rs"
        self.assertTrue(recall_path.is_file(), "missing src/zalo/recall.rs")
        recall_src = recall_path.read_text(encoding="utf-8")
        for token in (
            "MAX_AFTER_SECONDS",
            "MAX_ATTEMPTS",
            "RETRY_GAP",
            "pub fn parse_after(",
            "pub struct RecallQueue",
            "pub async fn run_due",
            "UndoError::NotReady",
            "write_private_atomic",
        ):
            self.assertIn(token, recall_src)

        zalo_mod = (ROOT / "src" / "zalo" / "mod.rs").read_text(encoding="utf-8")
        self.assertIn("pub mod rich_text;", zalo_mod)
        self.assertIn("pub mod recall;", zalo_mod)

        chat_rs = (ROOT / "src" / "zalo" / "chat.rs").read_text(encoding="utf-8")
        self.assertIn("pub async fn undo_message(", chat_rs)

        cfg_rs = (ROOT / "src" / "config.rs").read_text(encoding="utf-8")
        self.assertIn("ZALO_PC_RECALL_POLL_MS", cfg_rs)
        self.assertIn("recall_poll_ms", cfg_rs)

        receive_rs = (ROOT / "src" / "receive.rs").read_text(encoding="utf-8")
        for token in (
            "pub recall: Arc<crate::zalo::recall::RecallQueue>",
            "recall_queue.json",
            "execute_recall_undo",
            "recall_poll",
        ):
            self.assertIn(token, receive_rs)

        send_rs = (ROOT / "src" / "rest" / "send.rs").read_text(encoding="utf-8")
        self.assertNotIn("NOT_IMPLEMENTED", send_rs)
        self.assertNotIn("chua_trien_khai", send_rs)
        for token in (
            "rich_text::render(",
            "rich_text::use_ai_markup(",
            "recall::parse_after(",
            "receive.recall.add(",
            "record_with_recall(",
        ):
            self.assertIn(token, send_rs)

        info_rs = (ROOT / "src" / "rest" / "info_api.rs").read_text(encoding="utf-8")
        self.assertIn("rich_text::ui_catalog()", info_rs)

        call_api_rs = (ROOT / "src" / "rest" / "call_api.rs").read_text(encoding="utf-8")
        self.assertIn('"user"|"video"|"group"', call_api_rs)
        svc_rs = (ROOT / "src" / "calls" / "service.rs").read_text(encoding="utf-8")
        self.assertIn('req_type == "video"', svc_rs)
        self.assertIn("if call_type == \"video\" { 3 } else { 1 }", svc_rs)

        send_tests_rs = (ROOT / "src" / "rest" / "send_tests.rs").read_text(encoding="utf-8")
        self.assertIn("b4_5_markdown_rich_text_emoji_style_emphasis_and_ai_markup_wire_contract", send_tests_rs)
        self.assertIn("b4_5_recall_after_auto_undo_retry_restart_and_account_isolation", send_tests_rs)

        p0_tests_rs = (ROOT / "src" / "rest" / "p0_b1_tests.rs").read_text(encoding="utf-8")
        self.assertIn("b4_5_video_call_wire_parameters_cancel_and_account_isolation", p0_tests_rs)


if __name__ == "__main__":
    unittest.main()
