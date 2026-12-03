"""Tests for live service verification script scripts/kiem_dich_vu.py."""

from __future__ import annotations

from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import importlib.util
import json
import os
from pathlib import Path
import subprocess
import sys
import threading
from typing import Any

import pytest

ROOT = Path(__file__).resolve().parents[1]
SCRIPT_PATH = ROOT / "scripts" / "kiem_dich_vu.py"
CATALOG_PATH = ROOT / "src" / "rest" / "svc_catalog.json"
ACTIONS_PATH = ROOT / "src" / "rest" / "svc_actions.txt"
STATUS_PATH = ROOT / "src" / "rest" / "svc_kiem_chung.json"

SENSITIVE_STRINGS = (
    "9999888877776666",
    "Nguyen Van Bi Mat",
    "0987654321",
    "SECRET_COOKIE_XYZ",
    "secret-leak-token",
)


def _load_script_module():
    spec = importlib.util.spec_from_file_location("kiem_dich_vu", SCRIPT_PATH)
    assert spec is not None and spec.loader is not None
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


def _assert_catalog_actions_status_sync(
    catalog: dict[str, Any],
    actions: list[str],
    status: dict[str, Any],
    mod: Any,
) -> None:
    assert len(actions) == len(set(actions)), "svc_actions.txt contains duplicate actions"
    catalog_keys = set(catalog.keys())
    assert catalog_keys == set(actions), f"catalog/actions mismatch: {catalog_keys ^ set(actions)}"
    assert catalog_keys == set(status.keys()), f"catalog/status mismatch: {catalog_keys ^ set(status.keys())}"
    assert mod.READ_ONLY_ACTIONS.issubset(catalog_keys), (
        f"orphan READ_ONLY_ACTIONS: {mod.READ_ONLY_ACTIONS - catalog_keys}"
    )
    assert mod.SAFE_READONLY_CONFIRM_ALLOWLIST.issubset(mod.READ_ONLY_ACTIONS)
    assert len(catalog_keys) >= 328


def test_catalog_safety_gate_excludes_all_side_effects_and_manual_actions():
    mod = _load_script_module()
    catalog = json.loads(CATALOG_PATH.read_text(encoding="utf-8"))
    actions = ACTIONS_PATH.read_text(encoding="utf-8").split()
    status = json.loads(STATUS_PATH.read_text(encoding="utf-8"))
    _assert_catalog_actions_status_sync(catalog, actions, status, mod)

    forbidden_actions = [
        "create_bank_account",
        "update_bank_account",
        "delete_bank_account",
        "send_bank_card",
        "send_sticker",
        "delete_chat",
        "leave_group",
        "disperse_group",
        "update_profile",
        "update_settings",
        "vote_poll",
        "add_reaction",
        "undo_message",
        "delete_message",
        "forward_message",
        "mark_seen",
        "quote_message",
        "lost_focus",
        "read_contact_tab",
        "renew_message_link",
        "translate_message",
        "parse_link",
        "get_cookie",
        "invite_members_v2",
    ]

    callable_actions: list[str] = []
    for action, entry in sorted(catalog.items()):
        should_call, skip_reason, payload = mod.classify_action(action, entry)
        if entry.get("manual"):
            assert not should_call, f"manual action {action} must never be called"
            assert skip_reason == "manual"
        if action not in mod.READ_ONLY_ACTIONS:
            assert not should_call, f"non-readonly action {action} must never be called"
        if should_call:
            callable_actions.append(action)
            assert action in mod.READ_ONLY_ACTIONS
            assert not entry.get("manual")
            zca = entry.get("zca") or {}
            assert zca.get("mode") != "raw"
            assert not any(f.get("required") for f in (entry.get("fields") or []))
            assert not any(a.get("required") for a in (zca.get("args") or []))
            is_danger = bool(entry.get("danger")) or bool(zca.get("danger"))
            if is_danger:
                assert action in mod.SAFE_READONLY_CONFIRM_ALLOWLIST
                assert payload == {"confirm": True}
            else:
                assert payload == {}

    for action in forbidden_actions:
        assert action in catalog
        assert action not in callable_actions

    # Expect the ~51-64 safe zero-arg read-only actions
    assert 45 <= len(callable_actions) <= 65


def test_danger_read_only_not_in_allowlist_is_rejected():
    mod = _load_script_module()
    fake_entry = {
        "thread": "none",
        "danger": True,
        "fields": [],
        "wire": {"endpoint": ["GET", "profile", "/api/fake"], "params": {}},
    }
    should_call, reason, payload = mod.classify_action("get_my_profile", fake_entry)
    assert not should_call
    assert reason == "danger_khong_allowlist"
    assert payload == {}


def _start_mock_server(
    responses: dict[str, tuple[int, dict[str, Any]]],
    get_responses: dict[str, tuple[int, dict[str, Any]]] | None = None,
):
    recorded: list[dict[str, Any]] = []
    recorded_gets: list[dict[str, Any]] = []
    lock = threading.Lock()
    get_map = get_responses or {}

    class MockHandler(BaseHTTPRequestHandler):
        def do_GET(self) -> None:  # noqa: N802
            path_only, _, query = self.path.partition("?")
            with lock:
                recorded_gets.append(
                    {
                        "method": "GET",
                        "path": path_only,
                        "query": query,
                        "full_path": self.path,
                        "cookie": self.headers.get("Cookie"),
                    }
                )
            status, payload = get_map.get(path_only, (404, {"error": "not_found"}))
            raw_resp = json.dumps(payload).encode("utf-8")
            self.send_response(status)
            self.send_header("Content-Type", "application/json")
            self.send_header("Content-Length", str(len(raw_resp)))
            self.end_headers()
            self.wfile.write(raw_resp)

        def do_POST(self) -> None:  # noqa: N802
            length = int(self.headers.get("Content-Length", "0"))
            raw_body = self.rfile.read(length) if length > 0 else b"{}"
            parsed_body = json.loads(raw_body.decode("utf-8"))
            action = self.path.removeprefix("/api/svc/")
            with lock:
                recorded.append(
                    {
                        "path": self.path,
                        "action": action,
                        "cookie": self.headers.get("Cookie"),
                        "content_type": self.headers.get("Content-Type"),
                        "body": parsed_body,
                    }
                )
            status, payload = responses.get(action, (404, {"error": "not_found"}))
            raw_resp = json.dumps(payload).encode("utf-8")
            self.send_response(status)
            self.send_header("Content-Type", "application/json")
            self.send_header("Content-Length", str(len(raw_resp)))
            self.end_headers()
            self.wfile.write(raw_resp)

        def log_message(self, format: str, *args: Any) -> None:
            return

    server = ThreadingHTTPServer(("127.0.0.1", 0), MockHandler)
    thread = threading.Thread(target=server.serve_forever, daemon=True)
    thread.start()
    return server, thread, recorded, recorded_gets


def test_cli_live_verification_safety_zero_leak_and_status_update(tmp_path: Path):
    responses: dict[str, tuple[int, dict[str, Any]]] = {
        "get_list_bank": (
            200,
            {
                "ok": True,
                "action": "get_list_bank",
                "data": {
                    "banks": ["9999888877776666"],
                    "holder": "Nguyen Van Bi Mat",
                },
            },
        ),
        "get_list_bank_account": (
            200,
            {
                "ok": True,
                "action": "get_list_bank_account",
                "data": [
                    {"acc": "9999888877776666", "phone": "0987654321"},
                    {"owner": "Nguyen Van Bi Mat"},
                    {"cookie": "SECRET_COOKIE_XYZ"},
                ],
            },
        ),
        "get_my_profile": (
            200,
            {
                "ok": True,
                "action": "get_my_profile",
                "data": {
                    "displayName": "Nguyen Van Bi Mat",
                    "phoneNumber": "0987654321",
                    "bankCard": "9999888877776666",
                    "cookie": "SECRET_COOKIE_XYZ",
                },
            },
        ),
        "get_block_list": (
            502,
            {"error": "outer error_code=114 secret-leak-token"},
        ),
        "get_settings": (
            502,
            {"error": "inner error_code=801"},
        ),
    }

    server, thread, recorded, _ = _start_mock_server(responses)
    try:
        port = server.server_address[1]
        output_file = tmp_path / "ket_qua.json"
        status_file = tmp_path / "svc_kiem_chung.json"
        status_file.write_text(
            json.dumps(
                {
                    "get_labels": "da_kiem_chung",
                    "get_my_profile": "chua_kiem_chung",
                    "get_block_list": "chua_kiem_chung",
                },
                indent=2,
            ),
            encoding="utf-8",
        )

        env = os.environ.copy()
        env["RALO_URL"] = f"http://127.0.0.1:{port}"
        env["RALO_COOKIE"] = "SECRET_COOKIE_XYZ"

        only_arg = ",".join(
            [
                "delete_bank_account",
                "send_bank_card",
                "get_cookie",
                "get_list_bank",
                "get_list_bank_account",
                "get_my_profile",
                "get_block_list",
                "get_settings",
            ]
        )

        proc = subprocess.run(
            [
                sys.executable,
                str(SCRIPT_PATH),
                "--catalog",
                str(CATALOG_PATH),
                "--output",
                str(output_file),
                "--update-status",
                str(status_file),
                "--delay",
                "0",
                "--only",
                only_arg,
            ],
            env=env,
            capture_output=True,
            text=True,
            check=False,
        )
        assert proc.returncode == 0, f"stderr={proc.stderr}"

        # Assert forbidden actions never hit the mock server
        called_by_action = {req["action"]: req for req in recorded}
        assert "delete_bank_account" not in called_by_action
        assert "send_bank_card" not in called_by_action
        assert "get_cookie" not in called_by_action
        assert set(called_by_action.keys()) == {
            "get_list_bank",
            "get_list_bank_account",
            "get_my_profile",
            "get_block_list",
            "get_settings",
        }

        # Assert exact payloads & cookie header
        assert called_by_action["get_list_bank"]["body"] == {"confirm": True}
        assert called_by_action["get_list_bank_account"]["body"] == {"confirm": True}
        assert called_by_action["get_my_profile"]["body"] == {}
        assert called_by_action["get_block_list"]["body"] == {}
        assert called_by_action["get_settings"]["body"] == {}
        for req in recorded:
            assert req["cookie"] == "SECRET_COOKIE_XYZ"
            assert req["content_type"] == "application/json"

        # Assert zero sensitive data in stdout, stderr, output JSON, status JSON
        output_text = output_file.read_text(encoding="utf-8")
        status_text = status_file.read_text(encoding="utf-8")
        for secret in SENSITIVE_STRINGS:
            assert secret not in proc.stdout
            assert secret not in proc.stderr
            assert secret not in output_text
            assert secret not in status_text

        # Assert output JSON structure and parsed metadata
        report = json.loads(output_text)
        assert report["meta"]["tong_dich_vu"] == 8
        assert report["meta"]["so_da_goi"] == 5
        assert report["meta"]["so_ok"] == 3
        assert report["meta"]["so_loi"] == 2
        assert report["meta"]["so_bo_qua"] == 3

        by_key = {item["khoa"]: item for item in report["ket_qua"]}
        assert list(by_key.keys()) == sorted(by_key.keys())

        assert by_key["delete_bank_account"]["ket_qua"] == "bo_qua"
        assert by_key["delete_bank_account"]["ly_do_bo_qua"] == "co_tac_dung"
        assert by_key["delete_bank_account"]["http"] is None

        assert by_key["send_bank_card"]["ket_qua"] == "bo_qua"
        assert by_key["send_bank_card"]["ly_do_bo_qua"] == "co_tac_dung"

        assert by_key["get_cookie"]["ket_qua"] == "bo_qua"
        assert by_key["get_cookie"]["ly_do_bo_qua"] == "manual"

        assert by_key["get_list_bank"] == {
            "khoa": "get_list_bank",
            "http": 200,
            "error_code": 0,
            "so_truong_tra_ve": 2,
            "ket_qua": "ok",
            "ly_do_bo_qua": None,
        }
        assert by_key["get_list_bank_account"] == {
            "khoa": "get_list_bank_account",
            "http": 200,
            "error_code": 0,
            "so_truong_tra_ve": 3,
            "ket_qua": "ok",
            "ly_do_bo_qua": None,
        }
        assert by_key["get_my_profile"] == {
            "khoa": "get_my_profile",
            "http": 200,
            "error_code": 0,
            "so_truong_tra_ve": 4,
            "ket_qua": "ok",
            "ly_do_bo_qua": None,
        }
        assert by_key["get_block_list"] == {
            "khoa": "get_block_list",
            "http": 502,
            "error_code": 114,
            "so_truong_tra_ve": 0,
            "ket_qua": "loi",
            "ly_do_bo_qua": None,
        }
        assert by_key["get_settings"] == {
            "khoa": "get_settings",
            "http": 502,
            "error_code": 801,
            "so_truong_tra_ve": 0,
            "ket_qua": "loi",
            "ly_do_bo_qua": None,
        }

        # Assert table printed to stdout when --output is given
        assert "khoa | http | error_code Zalo | so_truong_tra_ve" in proc.stdout
        assert "get_my_profile | 200 | 0 | 4" in proc.stdout
        assert "get_block_list | 502 | 114 | 0" in proc.stdout

        # Assert --update-status updated only ok -> da_kiem_chung and preserved existing da_kiem_chung
        updated_status = json.loads(status_text)
        catalog_keys = set(json.loads(CATALOG_PATH.read_text(encoding="utf-8")).keys())
        assert set(updated_status.keys()) == catalog_keys
        assert updated_status["invite_members_v2"] == "chua_kiem_chung"
        assert updated_status["get_list_bank"] == "da_kiem_chung"
        assert updated_status["get_list_bank_account"] == "da_kiem_chung"
        assert updated_status["get_my_profile"] == "da_kiem_chung"
        assert updated_status["get_labels"] == "da_kiem_chung"
        assert updated_status["get_block_list"] == "chua_kiem_chung"
        assert updated_status["get_settings"] == "chua_kiem_chung"
        assert updated_status["delete_bank_account"] == "chua_kiem_chung"
    finally:
        server.shutdown()
        thread.join(timeout=2)
        server.server_close()


def test_missing_cookie_fails_without_dry_run(tmp_path: Path):
    env = os.environ.copy()
    env.pop("RALO_COOKIE", None)
    proc = subprocess.run(
        [
            sys.executable,
            str(SCRIPT_PATH),
            "--catalog",
            str(CATALOG_PATH),
            "--only",
            "get_my_profile",
        ],
        env=env,
        capture_output=True,
        text=True,
        check=False,
    )
    assert proc.returncode != 0
    assert "RALO_COOKIE" in proc.stderr


def test_dry_run_works_without_cookie_and_stdout_json(tmp_path: Path):
    env = os.environ.copy()
    env.pop("RALO_COOKIE", None)
    proc = subprocess.run(
        [
            sys.executable,
            str(SCRIPT_PATH),
            "--catalog",
            str(CATALOG_PATH),
            "--dry-run",
            "--only",
            "get_my_profile,delete_bank_account",
        ],
        env=env,
        capture_output=True,
        text=True,
        check=False,
    )
    assert proc.returncode == 0, proc.stderr
    report = json.loads(proc.stdout)
    assert report["meta"]["so_da_goi"] == 0
    assert report["meta"]["so_bo_qua"] == 2
    assert "khoa | http | error_code Zalo | so_truong_tra_ve" in proc.stderr


def test_inner_data_error_code_and_zalo_http_status_extraction():
    mod = _load_script_module()

    ec, fields, status = mod.extract_response_metadata(
        200,
        json.dumps({"ok": True, "data": {"error_code": 205, "secret": "Nguyen Van Bi Mat"}}).encode("utf-8"),
    )
    assert (ec, fields, status) == (205, 2, "loi")

    ec2, fields2, status2 = mod.extract_response_metadata(
        502,
        json.dumps({"error": "zalo_http_status=503 secret-leak-token"}).encode("utf-8"),
    )
    assert (ec2, fields2, status2) == (503, 0, "loi")


def test_ralo_output_env_table_only_and_preserve_da_kiem_chung(tmp_path: Path):
    mod = _load_script_module()
    catalog = json.loads(CATALOG_PATH.read_text(encoding="utf-8"))
    status_file = tmp_path / "svc_kiem_chung.json"
    status_file.write_text(
        json.dumps({"get_my_profile": "da_kiem_chung", "get_settings": "chua_kiem_chung"}),
        encoding="utf-8",
    )
    # Even if get_my_profile returned "loi", existing "da_kiem_chung" must be preserved
    mod.update_status_file(
        status_file,
        catalog,
        [
            {"khoa": "get_my_profile", "ket_qua": "loi"},
            {"khoa": "get_settings", "ket_qua": "ok"},
        ],
    )
    updated = json.loads(status_file.read_text(encoding="utf-8"))
    assert updated["get_my_profile"] == "da_kiem_chung"
    assert updated["get_settings"] == "da_kiem_chung"
    assert updated["get_block_list"] == "chua_kiem_chung"

    # --table-only prints table to stdout without JSON
    env = os.environ.copy()
    env.pop("RALO_COOKIE", None)
    proc_table = subprocess.run(
        [
            sys.executable,
            str(SCRIPT_PATH),
            "--catalog",
            str(CATALOG_PATH),
            "--dry-run",
            "--table-only",
            "--only",
            "get_my_profile",
        ],
        env=env,
        capture_output=True,
        text=True,
        check=False,
    )
    assert proc_table.returncode == 0
    assert "get_my_profile | - | - | 0" in proc_table.stdout
    assert "{" not in proc_table.stdout

    # RALO_OUTPUT env writes JSON file and prints table to stdout
    env_out = tmp_path / "env_out.json"
    env["RALO_OUTPUT"] = str(env_out)
    proc_env = subprocess.run(
        [
            sys.executable,
            str(SCRIPT_PATH),
            "--catalog",
            str(CATALOG_PATH),
            "--dry-run",
            "--only",
            "get_my_profile",
        ],
        env=env,
        capture_output=True,
        text=True,
        check=False,
    )
    assert proc_env.returncode == 0
    assert env_out.is_file()
    assert json.loads(env_out.read_text(encoding="utf-8"))["meta"]["tong_dich_vu"] == 1
    assert "get_my_profile | - | - | 0" in proc_env.stdout


def test_classify_action_with_sample_ctx_unlocks_safe_param_and_raw_actions():
    mod = _load_script_module()
    catalog = json.loads(CATALOG_PATH.read_text(encoding="utf-8"))

    sample_ctx = {
        "own_uid": "fake_uid_1001",
        "own_phone": "0900000001",
        "own_username": "fake_user_name",
        "group_id": "fake_group_2002",
        "friend_id": "fake_friend_3003",
        "oa_id": "fake_oa_4004",
        "group_msg_id": "fake_msg_5005",
        "group_cli_msg_id": "fake_cli_6006",
        "group_msg_sender": "fake_sender_7007",
        "gif_cate_id": 12,
        "gif_dic_id": 34,
        "sticker_cate_id": 56,
        "group_link": "https://zalo.me/g/fakegroup",
        "poll_id": "99",
        "reminder_id": "101",
        "catalog_id": "fake_cat_1",
        "product_id": "fake_prod_1",
        "todo_id": "fake_todo_1",
        "encrypted_gid": "fake_enc_gid",
    }

    expected_unlocked = {
        "get_group_info": {"thread_id": "fake_group_2002", "type": "group"},
        "get_user_info": {"user_id": "fake_friend_3003"},
        "get_conversation_media": {"groupId": "fake_group_2002", "limit": 20},
        "get_group_cloud_message_jump": {
            "params": {
                "groupId": "fake_group_2002",
                "globalMsgId": "fake_msg_5005",
                "count": 10,
                "msgJump": 1,
                "msgIds": [],
                "src": 3,
            }
        },
        "get_profile_extra": {"params": {"profile_id": "fake_uid_1001"}},
        "search_gifs": {"keyword": "hello", "offset": 0, "limit": 5},
        "get_todo_list": {
            "params": {"scrollId": "", "offset": 0, "limit": 5, "queries": "{}", "type": 1}
        },
        "get_group_list_v3": {
            "params": {
                "page": 1,
                "count": 20,
                "avatar_size": 120,
                "member_avatar_size": 120,
            }
        },
    }
    for action, expected_payload in expected_unlocked.items():
        ok, reason, payload = mod.classify_action(action, catalog[action], sample_ctx=sample_ctx)
        assert ok, f"expected {action} unlocked, got reason={reason}"
        assert reason is None
        assert payload == expected_payload

    unlocked_count = 0
    for action, entry in sorted(catalog.items()):
        ok, reason, payload = mod.classify_action(action, entry, sample_ctx=sample_ctx)
        if entry.get("manual"):
            assert not ok, f"manual action {action} must never be called"
            assert reason == "manual"
        elif action not in mod.READ_ONLY_ACTIONS:
            assert not ok, f"side-effect action {action} must never be called"
            assert reason == "co_tac_dung"
        elif action == "get_group_blocked_member":
            assert not ok
            assert reason == "danger_khong_allowlist"
        if ok:
            unlocked_count += 1
            assert action in mod.READ_ONLY_ACTIONS
            assert not entry.get("manual")
            zca = entry.get("zca") or {}
            if zca.get("mode") == "raw":
                assert isinstance(payload.get("params"), dict) and len(payload["params"]) > 0

    # All 64 zero-arg + 70 parameterized/raw safe read-only actions = 134
    assert unlocked_count == 134

    # Missing context must fail closed for context-dependent actions
    ok_missing_grp, reason_grp, payload_grp = mod.classify_action(
        "get_group_info", catalog["get_group_info"], sample_ctx={}
    )
    assert (ok_missing_grp, reason_grp, payload_grp) == (False, "thieu_tham_so", {})

    ok_missing_raw, reason_raw, payload_raw = mod.classify_action(
        "get_group_cloud_message_jump", catalog["get_group_cloud_message_jump"], sample_ctx={"group_id": "g1"}
    )
    assert (ok_missing_raw, reason_raw, payload_raw) == (False, "can_tham_so_raw", {})

    # get_conversation_media falls back to 0-arg {} when group_id is missing
    ok_media_empty, reason_media, payload_media = mod.classify_action(
        "get_conversation_media", catalog["get_conversation_media"], sample_ctx={}
    )
    assert (ok_media_empty, reason_media, payload_media) == (True, None, {})


def test_auto_discovery_mock_server_mark_read_zero_and_zero_leak(tmp_path: Path):
    fake_uid = "991100223344"
    fake_phone = "0911222333"
    fake_group_id = "882200334455"
    fake_friend_id = "773300445566"
    fake_cloud_id = "664400556677"
    fake_oa_id = "555500667788"
    fake_msg_id = "446600778899"
    fake_cli_msg_id = "337700889900"
    fake_sender_id = "228800990011"
    fake_secret_name = "Tran Van Bi Mat"

    extra_secrets = SENSITIVE_STRINGS + (
        fake_uid,
        fake_phone,
        fake_group_id,
        fake_friend_id,
        fake_cloud_id,
        fake_oa_id,
        fake_msg_id,
        fake_cli_msg_id,
        fake_sender_id,
        fake_secret_name,
    )

    get_responses: dict[str, tuple[int, dict[str, Any]]] = {
        "/api/status": (
            200,
            {"uid": fake_uid, "phonenum": fake_phone, "login": True},
        ),
        "/api/contacts": (
            200,
            {
                # Leave groups empty here to verify /api/conversations fallback for group_id
                "groups": {"rows": []},
                "friends": {
                    "rows": [
                        {"id": fake_cloud_id, "name": "My Documents", "is_cloud": True, "account_kind": "cloud"},
                        {"id": fake_oa_id, "name": "Official OA", "is_oa": True, "account_kind": "oa"},
                        {"id": fake_friend_id, "name": fake_secret_name},
                    ]
                },
            },
        ),
        "/api/conversations": (
            200,
            {
                "threads": [
                    {"thread_type": "group", "thread_id": fake_group_id, "name": fake_secret_name},
                    {"thread_type": "user", "thread_id": fake_friend_id, "name": fake_secret_name},
                ]
            },
        ),
        f"/api/thread/{fake_group_id}/history": (
            200,
            {
                "messages": [
                    {
                        "id": fake_msg_id,
                        "sender_id": fake_sender_id,
                        "raw": {
                            "msgId": fake_msg_id,
                            "cliMsgId": fake_cli_msg_id,
                            "uidFrom": fake_sender_id,
                        },
                    }
                ]
            },
        ),
    }

    post_responses: dict[str, tuple[int, dict[str, Any]]] = {
        "get_my_profile": (200, {"ok": True, "data": {"userId": fake_uid, "username": "fakeuser_secret"}}),
        "get_gif_categories": (200, {"ok": True, "data": [{"cateId": 7}]}),
        "get_gif_dictionaries": (200, {"ok": True, "data": [{"dicId": 8}]}),
        "get_recommended_stickers": (200, {"ok": True, "data": [{"cateId": 9}]}),
        "get_group_link": (200, {"ok": True, "data": {"link": "https://zalo.me/g/faketest"}}),
        "get_list_board": (200, {"ok": True, "data": {"items": [{"boardType": 3, "data": {"poll_id": "42"}}]}}),
        "get_list_reminder": (200, {"ok": True, "data": {"items": [{"id": "52"}]}}),
        "get_catalog_list": (200, {"ok": True, "data": {"items": [{"id": "cat_1"}]}}),
        "get_product_catalog_list": (200, {"ok": True, "data": {"items": [{"id": "prod_1"}]}}),
        "get_todo_list": (200, {"ok": True, "data": {"items": [{"id": "todo_1"}]}}),
        "encrypt_gids": (200, {"ok": True, "data": ["enc_gid_1"]}),
        "get_group_info": (200, {"ok": True, "data": {"grid": fake_group_id, "name": fake_secret_name}}),
        "get_user_info": (200, {"ok": True, "data": {"uid": fake_friend_id, "displayName": fake_secret_name}}),
        "get_conversation_media": (200, {"ok": True, "data": {"items": []}}),
        "get_group_cloud_message_jump": (200, {"ok": True, "data": {"msgs": []}}),
        "get_profile_extra": (200, {"ok": True, "data": {"uid": fake_uid}}),
        "search_gifs": (200, {"ok": True, "data": {"gifs": []}}),
        "get_group_list_v3": (200, {"ok": True, "data": {"groups": []}}),
    }

    server, thread, recorded_posts, recorded_gets = _start_mock_server(post_responses, get_responses)
    try:
        port = server.server_address[1]
        output_file = tmp_path / "auto_out.json"
        status_file = tmp_path / "svc_kiem_chung.json"

        env = os.environ.copy()
        env["RALO_URL"] = f"http://127.0.0.1:{port}"
        env["RALO_COOKIE"] = "SECRET_COOKIE_XYZ"

        only_arg = ",".join(
            [
                "send_sticker",
                "delete_message",
                "get_cookie",
                "get_group_blocked_member",
                "get_group_info",
                "get_user_info",
                "get_conversation_media",
                "get_group_cloud_message_jump",
                "get_profile_extra",
                "search_gifs",
                "get_todo_list",
                "get_group_list_v3",
            ]
        )

        proc = subprocess.run(
            [
                sys.executable,
                str(SCRIPT_PATH),
                "--catalog",
                str(CATALOG_PATH),
                "--output",
                str(output_file),
                "--update-status",
                str(status_file),
                "--delay",
                "0",
                "--only",
                only_arg,
            ],
            env=env,
            capture_output=True,
            text=True,
            check=False,
        )
        assert proc.returncode == 0, f"stderr={proc.stderr}"

        # Assert GET endpoints were called and history used mark_read=0
        get_paths = {req["path"]: req for req in recorded_gets}
        assert "/api/status" in get_paths
        assert "/api/contacts" in get_paths
        assert "/api/conversations" in get_paths
        hist_path = f"/api/thread/{fake_group_id}/history"
        assert hist_path in get_paths
        assert "mark_read=0" in get_paths[hist_path]["query"]
        assert "type=group" in get_paths[hist_path]["query"]

        # Assert side-effect / manual / non-allowlist danger actions were NEVER called
        post_by_action: dict[str, list[dict[str, Any]]] = {}
        for req in recorded_posts:
            post_by_action.setdefault(req["action"], []).append(req)

        assert "send_sticker" not in post_by_action
        assert "delete_message" not in post_by_action
        assert "get_cookie" not in post_by_action
        assert "get_group_blocked_member" not in post_by_action

        # Verify discovered IDs were wired cleanly into read-only service payloads
        assert post_by_action["get_group_info"][-1]["body"] == {"thread_id": fake_group_id, "type": "group"}
        assert post_by_action["get_user_info"][-1]["body"] == {"user_id": fake_friend_id}
        assert post_by_action["get_conversation_media"][-1]["body"] == {"groupId": fake_group_id, "limit": 20}
        assert post_by_action["get_group_cloud_message_jump"][-1]["body"] == {
            "params": {
                "groupId": fake_group_id,
                "globalMsgId": fake_msg_id,
                "count": 10,
                "msgJump": 1,
                "msgIds": [],
                "src": 3,
            }
        }
        assert post_by_action["get_profile_extra"][-1]["body"] == {"params": {"profile_id": fake_uid}}
        assert post_by_action["search_gifs"][-1]["body"] == {"keyword": "hello", "offset": 0, "limit": 5}
        assert post_by_action["get_todo_list"][-1]["body"] == {
            "params": {"scrollId": "", "offset": 0, "limit": 5, "queries": "{}", "type": 1}
        }
        assert post_by_action["get_group_list_v3"][-1]["body"] == {
            "params": {"page": 1, "count": 20, "avatar_size": 120, "member_avatar_size": 120}
        }

        # Zero leaks in stdout, stderr, output JSON, status JSON
        output_text = output_file.read_text(encoding="utf-8")
        status_text = status_file.read_text(encoding="utf-8")
        for secret in extra_secrets:
            assert secret not in proc.stdout
            assert secret not in proc.stderr
            assert secret not in output_text
            assert secret not in status_text

        report = json.loads(output_text)
        assert report["meta"]["tong_dich_vu"] == 12
        assert report["meta"]["so_da_goi"] == 8
        assert report["meta"]["so_ok"] == 8
        assert report["meta"]["so_bo_qua"] == 4

        # Verify --no-auto-params skips GET discovery and parameterized actions
        recorded_gets.clear()
        recorded_posts.clear()
        proc_no_auto = subprocess.run(
            [
                sys.executable,
                str(SCRIPT_PATH),
                "--catalog",
                str(CATALOG_PATH),
                "--no-auto-params",
                "--delay",
                "0",
                "--only",
                "get_group_info,get_profile_extra,get_conversation_media",
            ],
            env=env,
            capture_output=True,
            text=True,
            check=False,
        )
        assert proc_no_auto.returncode == 0
        assert recorded_gets == []
        assert [r["action"] for r in recorded_posts] == ["get_conversation_media"]
        assert recorded_posts[0]["body"] == {}
    finally:
        server.shutdown()
        thread.join(timeout=2)
        server.server_close()


def test_update_status_file_preserves_object_and_special_statuses(tmp_path: Path):
    mod = _load_script_module()
    catalog = json.loads(CATALOG_PATH.read_text(encoding="utf-8"))
    status_file = tmp_path / "svc_kiem_chung.json"

    initial = {
        "get_my_profile": {"status": "da_kiem_chung", "ngay": "2026-01-01", "nguon": "live"},
        "get_settings": {"status": "chua_kiem_chung", "ngay": "2026-01-01", "nguon": "seed"},
        "get_conversation_media": {"status": "loi_111", "ngay": "2026-01-01", "nguon": ":8095", "ly_do": "Mã 111: thiếu groupId"},
        "get_labels": "zalo_404_bo",
        "get_block_list": {"status": "loi_114", "ngay": "2026-01-01"},
        "get_cookie": "manual",
        "delete_bank_account": "co_tac_dung_chua_kiem",
        "get_mute": "da_kiem_chung",
        "get_pin_conversations": "chua_kiem_chung",
    }
    status_file.write_text(json.dumps(initial, indent=2), encoding="utf-8")

    mod.update_status_file(
        status_file,
        catalog,
        [
            {"khoa": "get_my_profile", "ket_qua": "loi"},
            {"khoa": "get_settings", "ket_qua": "ok"},
            {"khoa": "get_conversation_media", "ket_qua": "ok"},
            {"khoa": "get_labels", "ket_qua": "bo_qua"},
            {"khoa": "get_block_list", "ket_qua": "loi"},
            {"khoa": "get_pin_conversations", "ket_qua": "ok"},
        ],
    )

    updated = json.loads(status_file.read_text(encoding="utf-8"))
    assert updated["get_my_profile"] == {"status": "da_kiem_chung", "ngay": "2026-01-01", "nguon": "live"}
    assert updated["get_settings"]["status"] == "da_kiem_chung"
    assert updated["get_settings"]["nguon"] == "seed"
    assert updated["get_conversation_media"]["status"] == "da_kiem_chung"
    assert "ly_do" not in updated["get_conversation_media"]
    assert updated["get_labels"] == "zalo_404_bo"
    assert updated["get_block_list"] == {"status": "loi_114", "ngay": "2026-01-01"}
    assert updated["get_cookie"] == "manual"
    assert updated["delete_bank_account"] == "co_tac_dung_chua_kiem"
    assert updated["get_mute"] == "da_kiem_chung"
    assert updated["get_pin_conversations"] == "da_kiem_chung"


def test_update_status_file_preserves_and_upgrades_noi_san_and_moi_lam(tmp_path: Path):
    mod = _load_script_module()
    catalog = json.loads(CATALOG_PATH.read_text(encoding="utf-8"))
    status_file = tmp_path / "svc_kiem_chung.json"
    status_file.write_text(
        json.dumps(
            {
                "undo": "noi_san",
                "get_own_id": "noi_san",
                "answer_voice_call": "moi_lam",
                "get_cloud_viewer_key": "moi_lam",
                "get_labels": "da_kiem_chung",
            }
        ),
        encoding="utf-8",
    )
    mod.update_status_file(
        status_file,
        catalog,
        [
            {"khoa": "undo", "ket_qua": "bo_qua"},
            {"khoa": "answer_voice_call", "ket_qua": "loi"},
            {"khoa": "get_own_id", "ket_qua": "ok"},
            {"khoa": "get_cloud_viewer_key", "ket_qua": "ok"},
            {"khoa": "get_labels", "ket_qua": "loi"},
        ],
    )
    updated = json.loads(status_file.read_text(encoding="utf-8"))
    assert updated["undo"] == "noi_san"
    assert updated["answer_voice_call"] == "moi_lam"
    assert updated["get_own_id"] == "da_kiem_chung"
    assert updated["get_cloud_viewer_key"] == "da_kiem_chung"
    assert updated["get_labels"] == "da_kiem_chung"


def test_40_side_effect_native_actions_and_4_param_readonly_actions_rejected():
    mod = _load_script_module()
    catalog = json.loads(CATALOG_PATH.read_text(encoding="utf-8"))

    side_effect_native_actions = [
        "add_user_group_call",
        "answer_ack_voice_call",
        "answer_group_call",
        "answer_voice_call",
        "broadcast_group_call_state",
        "cancel_group_call",
        "cancel_pull_mobile",
        "cancel_voice_call",
        "create_controller",
        "create_rtc_session",
        "download_transfer_sync",
        "end_group_call",
        "end_voice_call",
        "finish_group_call",
        "hold_voice_call",
        "join_group_call",
        "log_end_voice_call",
        "notify_group_call",
        "ping_group_call",
        "pull_mobile",
        "request_audio_to_video_call",
        "request_group_call",
        "request_share_screen_call",
        "request_sync_from_phone",
        "request_voice_call",
        "ring_ring_group_call",
        "ring_ring_voice_call",
        "send_delivered_event",
        "send_report",
        "send_request_group_call",
        "send_request_voice_call",
        "send_seen_event",
        "send_voice_call",
        "share_screen_group_call",
        "undo",
        "undo_multi_message",
        "unhold_voice_call",
        "update_active_status",
        "update_call_media_state",
        "update_pin_conversations",
    ]
    assert len(side_effect_native_actions) == 40
    for action in side_effect_native_actions:
        assert action in catalog
        should_call, reason, payload = mod.classify_action(action, catalog[action])
        assert not should_call, f"{action} must be rejected"
        assert reason == "co_tac_dung", f"{action} expected co_tac_dung, got {reason}"
        assert payload == {}

    param_readonly_actions = [
        "get_group_info_v2",
        "get_o_a_profile",
        "get_group_call_state",
        "get_sync_data",
    ]
    for action in param_readonly_actions:
        assert action in catalog
        should_call, reason, payload = mod.classify_action(action, catalog[action])
        assert not should_call, f"{action} must be rejected"
        assert reason == "thieu_tham_so", f"{action} expected thieu_tham_so, got {reason}"
        assert payload == {}


def test_update_status_file_preserves_moi_lam_and_noi_san_and_upgrades_ok(tmp_path: Path):
    mod = _load_script_module()
    catalog = json.loads(CATALOG_PATH.read_text(encoding="utf-8"))
    status_file = tmp_path / "svc_kiem_chung.json"
    status_file.write_text(
        json.dumps(
            {
                "get_cloud_info": "moi_lam",
                "get_cloud_settings": "moi_lam",
                "get_noised_ids": "noi_san",
                "get_stickers": "noi_san",
                "get_my_profile": "da_kiem_chung",
                "get_block_list": "chua_kiem_chung",
            }
        ),
        encoding="utf-8",
    )
    mod.update_status_file(
        status_file,
        catalog,
        [
            {"khoa": "get_cloud_info", "ket_qua": "ok"},
            {"khoa": "get_cloud_settings", "ket_qua": "loi"},
            {"khoa": "get_noised_ids", "ket_qua": "bo_qua"},
            {"khoa": "get_stickers", "ket_qua": "ok"},
            {"khoa": "get_my_profile", "ket_qua": "bo_qua"},
            {"khoa": "get_block_list", "ket_qua": "loi"},
        ],
    )
    updated = json.loads(status_file.read_text(encoding="utf-8"))
    assert updated["get_cloud_info"] == "da_kiem_chung"
    assert updated["get_cloud_settings"] == "moi_lam"
    assert updated["get_noised_ids"] == "noi_san"
    assert updated["get_stickers"] == "da_kiem_chung"
    assert updated["get_my_profile"] == "da_kiem_chung"
    assert updated["get_block_list"] == "chua_kiem_chung"


def test_classify_action_for_18_new_multistep_services():
    mod = _load_script_module()
    catalog = json.loads(CATALOG_PATH.read_text(encoding="utf-8"))
    readonly_zero_arg = [
        "get_stickers",
        "get_sticker_categories_v2",
        "get_noised_ids",
        "get_cloud_info",
        "get_cloud_settings",
        "get_cloud_upload_url",
        "get_usage_my_cloud",
        "get_usage_z_cloud",
        "get_family_profile",
        "get_family_usage",
    ]
    side_effect_actions = [
        "ack_cloud_onboarding",
        "migrate_cloud_recent",
        "reset_cloud_queue",
        "submit_cloud_media_ext_info",
        "submit_cloud_verify_action",
        "verify_cloud_media",
        "update_translate_setting",
    ]

    for action in readonly_zero_arg:
        fields = (
            [{"key": "fids", "label": "UIDs", "required": False}]
            if action == "get_noised_ids"
            else []
        )
        entry = {
            "kind": "multistep",
            "thread": "none",
            "fields": fields,
            "danger": False,
        }
        assert mod.classify_action(action, entry) == (True, None, {}), f"{action} must be auto-callable"
        assert action in catalog
        assert mod.classify_action(action, catalog[action]) == (True, None, {}), (
            f"catalog[{action}] must be auto-callable"
        )

    dl_entry = {
        "kind": "multistep",
        "thread": "none",
        "fields": [{"key": "listNoiseIds", "label": "listNoiseIds", "required": True}],
        "danger": False,
    }
    assert mod.classify_action("get_cloud_download_urls", dl_entry) == (
        False,
        "thieu_tham_so",
        {},
    )
    assert mod.classify_action("get_cloud_download_urls", catalog["get_cloud_download_urls"]) == (
        False,
        "thieu_tham_so",
        {},
    )

    for action in side_effect_actions:
        entry = {
            "kind": "multistep",
            "thread": "none",
            "fields": [],
            "danger": action == "reset_cloud_queue",
        }
        assert mod.classify_action(action, entry) == (
            False,
            "co_tac_dung",
            {},
        ), f"{action} must be blocked as co_tac_dung"
        assert action in catalog
        assert mod.classify_action(action, catalog[action]) == (
            False,
            "co_tac_dung",
            {},
        ), f"catalog[{action}] must be blocked as co_tac_dung"


def test_catalog_actions_status_key_sync_and_missing_key_detection(tmp_path: Path):
    mod = _load_script_module()
    catalog = json.loads(CATALOG_PATH.read_text(encoding="utf-8"))
    actions = ACTIONS_PATH.read_text(encoding="utf-8").split()
    status = json.loads(STATUS_PATH.read_text(encoding="utf-8"))

    _assert_catalog_actions_status_sync(catalog, actions, status, mod)
    assert mod.classify_action("invite_members_v2", catalog["invite_members_v2"]) == (
        False,
        "co_tac_dung",
        {},
    )

    missing_status = dict(status)
    missing_status.pop("invite_members_v2")
    with pytest.raises(AssertionError, match="catalog/status mismatch"):
        _assert_catalog_actions_status_sync(catalog, actions, missing_status, mod)

    missing_actions = [a for a in actions if a != "invite_members_v2"]
    with pytest.raises(AssertionError, match="catalog/actions mismatch"):
        _assert_catalog_actions_status_sync(catalog, missing_actions, status, mod)

    duplicate_actions = [*actions, actions[0]]
    with pytest.raises(AssertionError, match="duplicate actions"):
        _assert_catalog_actions_status_sync(catalog, duplicate_actions, status, mod)

    partial_status_path = tmp_path / "svc_kiem_chung.json"
    partial_status_path.write_text(
        json.dumps(missing_status, ensure_ascii=False, indent=2) + "\n",
        encoding="utf-8",
    )
    mod.update_status_file(partial_status_path, catalog, [])
    repaired_status = json.loads(partial_status_path.read_text(encoding="utf-8"))
    assert set(repaired_status.keys()) == set(catalog.keys())
    assert repaired_status["invite_members_v2"] == "chua_kiem_chung"
