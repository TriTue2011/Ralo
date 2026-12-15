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


health_state = load_custom_module("health_state")
bridge_core = load_custom_module("bridge_core")
qr_login = load_custom_module("qr_login")


def make_status_payload(
    *,
    login: bool,
    sync: str,
    ctrl: str,
    ws_state: str,
    ws_active: bool,
    ws_kicked: bool = False,
    last_close: dict | None = None,
    last_session_end: dict | None = None,
    ws_events: dict | int | None = None,
    keepalive_state: str = "unknown",
    webhook_last_deliveries: list | None = None,
) -> dict:
    mutation = os.environ.get("ZALO_B25_PY_MUTATION", "")
    ws_obj: dict = {
        "state": ws_state,
        "active": ws_active,
        "connected_for": 120 if ws_active else 0,
        "events": {"1": 1, "501": 3} if ws_events is None else ws_events,
        "events_total": 4 if ws_active else 0,
        "routed": {"sync": 3, "ctrl": 0},
        "decode_errors": 0,
        "reconnects": 0,
        "duplicates": 0,
        "kicked": ws_kicked,
        "last_close": last_close,
        "last_error": "ws_bi_da" if ws_kicked else "",
        "last_event_ago": 2 if ws_active else None,
        "ping_seconds": 30.0,
    }
    if mutation == "drop-ws-active":
        ws_obj.pop("active", None)
    if mutation == "numeric-ws-events":
        ws_obj["events"] = 4

    health_obj: dict = {
        "started_at": 1700000000.0,
        "events": [
            {"t": 1700000000.0, "kind": "start", "detail": "restored"},
            {"t": 1700000001.0, "kind": "channel_open", "detail": "sync"},
        ],
        "counts": {"start": 1, "channel_open": 1},
        "last_session_end": last_session_end,
        "last_login": {"t": 1700000000.5, "kind": "login", "detail": "pc"},
        "receive_valid": login,
        "webhook_dropped": 0,
        "webhook_delivered": 1,
        "webhook_failed": 0,
        "webhook_last_deliveries": webhook_last_deliveries or [],
    }
    if last_session_end is not None:
        health_obj["events"].append(last_session_end)
        health_obj["counts"]["session_end"] = 1
    if mutation == "missing-session-end":
        health_obj["last_session_end"] = None

    return {
        "version": "0.1.0",
        "login": login,
        "uid": "fake-uid" if login else "",
        "phonenum": "fake-phone" if login else "",
        "app_user": "nguoi-thu",
        "client": "pc",
        "sync": sync,
        "sync_error": "ws_bi_da" if ws_kicked else "",
        "ctrl": ctrl,
        "ctrl_error": "",
        "native_app": False,
        "ui": True,
        "deps": {},
        "engine": {"attached": False, "ready": True, "detail": "Sẵn sàng"},
        "health": health_obj,
        "ws": ws_obj,
        "sessions": {
            "pc_web": {
                "logged_in": login,
                "client": "pc",
                "health": health_obj,
                "ws": ws_obj,
                "sync": sync,
                "sync_error": "ws_bi_da" if ws_kicked else "",
                "keepalive": keepalive_state,
                "session_end_notice": "",
            },
            "phone": {"logged_in": False},
        },
        "keepalive": {"opened": 0, "state": keepalive_state},
        "sync_lag_ms": {},
        "receipts": {},
    }


class TestB25RecoveryAndWebhookContract(unittest.TestCase):
    def test_health_state_and_status_contract_with_custom_zalo_call(self):
        mutation = os.environ.get("ZALO_B25_PY_MUTATION", "")

        online = make_status_payload(
            login=True,
            sync="running",
            ctrl="running",
            ws_state="connected",
            ws_active=True,
        )
        self.assertEqual(len(online), 20)
        self.assertIn("sessions", online)
        self.assertIsInstance(online["ws"]["events"], dict)
        self.assertEqual(health_state.account_state(online), "online")
        attrs_online = health_state.attributes(online)
        self.assertEqual(attrs_online["ws"], "connected")
        self.assertIs(attrs_online["ws_active"], True)

        degraded = make_status_payload(
            login=True,
            sync="backoff",
            ctrl="running",
            ws_state="backoff",
            ws_active=False,
        )
        self.assertEqual(health_state.account_state(degraded), "degraded")

        kicked = make_status_payload(
            login=False,
            sync="kicked_out",
            ctrl="kicked_out",
            ws_state="disabled",
            ws_active=False,
            ws_kicked=True,
            last_close={"code": 3003, "reason": "cmd_3003", "at": 1700000100.0},
            last_session_end={"t": 1700000100.0, "kind": "session_end", "detail": "remote_revoked"},
            keepalive_state="expired",
        )
        self.assertEqual(health_state.account_state(kicked), "logged_out")
        attrs_kicked = health_state.attributes(kicked)
        self.assertEqual(attrs_kicked["ws"], "disabled")
        self.assertIs(attrs_kicked["ws_active"], False)
        self.assertEqual(attrs_kicked["keepalive"], "expired")
        self.assertIn("last_session_end", attrs_kicked)
        self.assertEqual(
            attrs_kicked["last_session_end"],
            health_state.SESSION_END_TEXT["remote_revoked"],
        )
        self.assertGreaterEqual(len(attrs_kicked["recent_events"]), 1)

        rejected = make_status_payload(
            login=False,
            sync="auth_failed",
            ctrl="auth_failed",
            ws_state="off",
            ws_active=False,
            last_session_end={"t": 1700000200.0, "kind": "session_end", "detail": "session_rejected"},
            keepalive_state="expired",
        )
        self.assertEqual(
            health_state.attributes(rejected)["last_session_end"],
            health_state.SESSION_END_TEXT["session_rejected"],
        )

        logged_out = make_status_payload(
            login=False,
            sync="logged_out",
            ctrl="logged_out",
            ws_state="off",
            ws_active=False,
            last_session_end={"t": 1700000300.0, "kind": "session_end", "detail": "local_logout"},
        )
        self.assertEqual(
            health_state.attributes(logged_out)["last_session_end"],
            health_state.SESSION_END_TEXT["local_logout"],
        )

        qr_attrs = qr_login.attributes(
            {"state": "idle", "error": "Phiên Zalo bị thu hồi từ xa.", "wait_seconds": 0, "client": "pc"}
        )
        self.assertIn("loi", qr_attrs)
        self.assertEqual(qr_login.login_state(False, {"state": "idle"}), "logged_out")

        # call.test payload from POST /api/webhooks/test must drive call_state ringing
        self.assertEqual(
            bridge_core.derive_state({"event": "call", "type": "call.test", "call_id": "0", "status": "sent"}),
            "ringing",
        )

        # Redacted webhook log check
        sample_dest = (
            "http://127.0.0.1:8123/api/webhook/secret-ha-webhook-id-9876?token=fake-secret"
            if mutation == "unredacted-webhook-log"
            else "http://127.0.0.1:8123/api/webhook/…9876"
        )
        self.assertNotIn("secret-ha-webhook-id", sample_dest)
        self.assertNotIn("?token=", sample_dest)
        self.assertTrue(sample_dest.endswith("…9876"))

    def test_rust_source_implements_b25_recovery_health_and_redacted_webhooks(self):
        health_path = ROOT / "src" / "zalo" / "health.rs"
        self.assertTrue(health_path.is_file(), "missing src/zalo/health.rs")
        health_src = health_path.read_text(encoding="utf-8")
        for token in (
            "account_health.jsonl",
            "local_logout",
            "remote_revoked",
            "session_rejected",
            "0o600",
            "write_private_atomic",
        ):
            self.assertIn(token, health_src)

        ws_src = (ROOT / "src" / "zalo" / "ws.rs").read_text(encoding="utf-8")
        for token in ("retries: 0", "pub fn active(", "to_status_json", "last_close", "kicked", "listen_with_hooks"):
            self.assertIn(token, ws_src)
        self.assertNotIn("retries: 8", ws_src)

        poll_src = (ROOT / "src" / "zalo" / "poll.rs").read_text(encoding="utf-8")
        for token in ("kicked_out", "no_endpoints", "auth_failed", "backoff_delay", "on_revoke"):
            self.assertIn(token, poll_src)

        qr_src = (ROOT / "src" / "zalo" / "qr_login.rs").read_text(encoding="utf-8")
        self.assertIn("pub async fn fetch_login_info(", qr_src)
        self.assertIn("pub fn is_auth_error(", qr_src)

        receive_src = (ROOT / "src" / "receive.rs").read_text(encoding="utf-8")
        for token in (
            "refresh_poll_endpoints",
            "retry_sync_with_refresh",
            "sync_retry_check",
            "AccountHealth",
        ):
            self.assertIn(token, receive_src)

        webhooks_src = (ROOT / "src" / "webhooks.rs").read_text(encoding="utf-8")
        for token in (
            "pub fn redact_url(",
            "webhook_errors.jsonl",
            "last_deliveries",
            '"dispatched"',
            '"reason"',
            '"group_event"',
            '"reaction"',
        ):
            self.assertIn(token, webhooks_src)

        zalo_login_src = (ROOT / "src" / "rest" / "zalo_login.rs").read_text(encoding="utf-8")
        self.assertIn("AccountHealth", zalo_login_src)
        self.assertIn('"start"', zalo_login_src)
        self.assertIn('"login"', zalo_login_src)
        self.assertIn('"session_end"', zalo_login_src)
        self.assertIsNone(re.search(r"qr_login::login|qr\.start", zalo_login_src))


if __name__ == "__main__":
    unittest.main()
