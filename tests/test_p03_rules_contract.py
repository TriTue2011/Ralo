import importlib.util
import os
import re
import sys
import types
import unittest
from pathlib import Path


ROOT = Path(__file__).resolve().parents[1]
CUSTOM_DIR = ROOT / "tham-khao-py" / "custom_zalo_call"


def load_custom_module(name: str):
    pkg = types.ModuleType("custom_zalo_call")
    pkg.__path__ = [str(CUSTOM_DIR)]
    sys.modules.setdefault("custom_zalo_call", pkg)
    spec = importlib.util.spec_from_file_location(f"custom_zalo_call.{name}", CUSTOM_DIR / f"{name}.py")
    assert spec is not None and spec.loader is not None
    mod = importlib.util.module_from_spec(spec)
    sys.modules[spec.name] = mod
    spec.loader.exec_module(mod)
    return mod


rules = load_custom_module("rules")
caller_name = load_custom_module("caller_name")


class TestP03RulesAndSourceContract(unittest.TestCase):
    def test_rules_resolve_non_none_for_friend_stranger_group_message_and_call(self):
        mutation = os.environ.get("ZALO_P03_PY_MUTATION", "")
        ruleset = rules.empty_rules()
        ruleset["contacts"] = rules.normalize({"answer": True, "reply_ai": False, "announce": True, "announce_to": "media_player.fake_speaker"})
        ruleset["strangers"] = rules.normalize({"answer": False, "reply_ai": False, "announce": True, "announce_to": "media_player.fake_speaker"})
        ruleset["groups"] = rules.normalize({"answer": False, "reply_ai": False})

        def contact_status_for(val: str) -> str:
            return "unknown" if mutation == "force-unknown" else val

        msg_friend = {
            "event": "message",
            "type": "message.received",
            "thread_id": "10001",
            "thread_type": 0,
            "contact_status": contact_status_for("friend"),
        }
        msg_stranger = {
            "event": "message",
            "type": "message.received",
            "thread_id": "20002",
            "thread_type": 0,
            "contact_status": contact_status_for("stranger"),
        }
        msg_group = {
            "event": "message",
            "type": "message.received",
            "thread_id": "30003",
            "thread_type": 1,
            "contact_status": contact_status_for("group"),
        }
        msg_unknown = {
            "event": "message",
            "type": "message.received",
            "thread_id": "40004",
            "thread_type": 0,
            "contact_status": "unknown",
        }

        self.assertIsNotNone(rules.resolve(ruleset, msg_friend["thread_id"], msg_friend["thread_type"], msg_friend["contact_status"]))
        self.assertEqual(rules.resolve(ruleset, msg_friend["thread_id"], msg_friend["thread_type"], msg_friend["contact_status"]), ruleset["contacts"])
        self.assertIsNotNone(rules.resolve(ruleset, msg_stranger["thread_id"], msg_stranger["thread_type"], msg_stranger["contact_status"]))
        self.assertEqual(rules.resolve(ruleset, msg_stranger["thread_id"], msg_stranger["thread_type"], msg_stranger["contact_status"]), ruleset["strangers"])
        self.assertIsNotNone(rules.resolve(ruleset, msg_group["thread_id"], msg_group["thread_type"], msg_group["contact_status"]))
        self.assertIsNone(rules.resolve(ruleset, msg_unknown["thread_id"], msg_unknown["thread_type"], msg_unknown["contact_status"]))

        call_friend = {
            "event": "call",
            "type": "call.incoming",
            "thread_id": "10001",
            "peer": "999888777" if mutation == "raw-id-peer" else "Ban Mau",
            "contact_status": contact_status_for("friend"),
        }
        call_stranger = {
            "event": "call",
            "type": "call.incoming",
            "thread_id": "20002",
            "peer": "999888777" if mutation == "raw-id-peer" else "Người lạ",
            "contact_status": contact_status_for("stranger"),
        }
        video_req_friend = {
            "event": "call",
            "type": "call.answered",
            "status": "video_request",
            "thread_id": "10001",
            "peer": "999888777" if mutation == "raw-id-peer" else "Ban Mau",
            "contact_status": contact_status_for("friend"),
        }
        for payload, expected in (
            (call_friend, ruleset["contacts"]),
            (call_stranger, ruleset["strangers"]),
            (video_req_friend, ruleset["contacts"]),
        ):
            resolved = rules.resolve(ruleset, payload["thread_id"], "user", payload["contact_status"])
            self.assertIsNotNone(resolved)
            self.assertEqual(resolved, expected)
            self.assertFalse(str(payload["peer"]).isdigit(), "peer must not be raw numeric threadID")
            spoken = caller_name.spoken_name(resolved, payload)
            self.assertFalse(spoken.isdigit(), "spoken_name must never return raw numeric ID")

    def test_rust_source_implements_profile_names_warm_loop_and_no_raw_id_fallbacks(self):
        pn_path = ROOT / "src" / "zalo" / "contacts" / "profile_names.rs"
        self.assertTrue(pn_path.is_file(), "missing src/zalo/contacts/profile_names.rs")
        pn_src = pn_path.read_text(encoding="utf-8")
        self.assertIn("profile_names.json", pn_src)
        self.assertIn("write_private_atomic", pn_src)
        self.assertIn("\"names\"", pn_src)

        contacts_src = (ROOT / "src" / "zalo" / "contacts.rs").read_text(encoding="utf-8")
        self.assertIn("/api/social/friend/getprofiles/v2", contacts_src)
        self.assertIn("pub fn display_name(", contacts_src)

        receive_src = (ROOT / "src" / "receive.rs").read_text(encoding="utf-8")
        self.assertIn("ProfileNames::open", receive_src)
        self.assertNotIn("if !msg_config.urls.is_empty()", receive_src, "warm contacts loop must run even when poll_msg_urls is empty")

        service_src = (ROOT / "src" / "calls" / "service.rs").read_text(encoding="utf-8")
        self.assertIsNone(re.search(r'"contact_status"\s*:\s*"unknown"', service_src))
        self.assertNotIn("else { thread_id.to_owned() }", service_src, "resolve_peer must not return raw thread_id")

        store_src = (ROOT / "src" / "store.rs").read_text(encoding="utf-8")
        self.assertNotIn(".unwrap_or_else(|| thread.clone())", store_src, "Store::threads must not fall back to raw thread_id")

        ingress_src = (ROOT / "src" / "ingress.rs").read_text(encoding="utf-8")
        self.assertIn("\"contact_status\"", ingress_src)


if __name__ == "__main__":
    unittest.main()
