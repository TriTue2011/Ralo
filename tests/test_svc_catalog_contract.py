#!/usr/bin/env python3
"""Contract tests for mode-aware /api/svc/catalog and svc_catalog.json handler modes."""

from collections import Counter
import importlib.util
import json
from pathlib import Path
import sys

import pytest

ROOT = Path(__file__).resolve().parents[1]


def _load_contract_module(name: str):
    path = ROOT / "tests" / "contract" / f"{name}.py"
    spec = importlib.util.spec_from_file_location(name, path)
    assert spec is not None and spec.loader is not None
    module = importlib.util.module_from_spec(spec)
    sys.modules[name] = module
    spec.loader.exec_module(module)
    return module


kiem_hop_dong = _load_contract_module("kiem_hop_dong")
kiem_svc_catalog = _load_contract_module("kiem_svc_catalog")


def _make_item(action: str, status: str, mobile_only: bool = False, reason: str = "") -> dict:
    return {
        "action": action,
        "addon": action,
        "addon_no": None,
        "group": "chat",
        "label": action,
        "desc": "",
        "status": status,
        "fields": [],
        "thread": "both",
        "danger": False,
        "body_unverified": False,
        "pc": None,
        "mobile_only": mobile_only,
        "reason": reason,
    }


def _make_catalog(mode: str, total: int = 12) -> dict:
    supported_actions = [f"svc_ok_{i}" for i in range(9)]
    services = [_make_item(a, "supported") for a in supported_actions]
    if mode == "mobile":
        services.append(_make_item("send_location", "supported", mobile_only=True, reason=""))
    else:
        services.append(
            _make_item(
                "send_location",
                "manual",
                mobile_only=True,
                reason="Tính năng này chỉ có ở chế độ Điện thoại.",
            )
        )
    while len(services) < total:
        idx = len(services)
        services.append(
            _make_item(
                f"svc_manual_{idx}",
                "manual",
                mobile_only=False,
                reason="Chưa triển khai trong Rust; thao tác này trả HTTP 501.",
            )
        )
    supported_count = sum(s["status"] == "supported" for s in services)
    return {
        "services": services,
        "counts": {
            "total": len(services),
            "supported": supported_count,
            "manual": len(services) - supported_count,
            "total_96": 0,
        },
        "groups": [],
        "zca": {"apis": []},
        "ui": {},
    }


class _FakeClient:
    def __init__(self, responses: dict[str, tuple[int, dict, dict]]):
        self._responses = responses

    def request(self, method: str, path: str, body=None):
        assert method == "GET"
        return self._responses[path]


def _base_app_responses(catalog_body: dict, status_body: dict | None = None) -> dict[str, tuple[int, dict, dict]]:
    responses = {
        "/api/proxy": (200, {}, {"active": "", "items": []}),
        "/api/security": (
            200,
            {},
            {
                "app_user": "nguoi-thu",
                "password_source": "config",
                "session_hours": 24,
                "sessions": 1,
                "blocked_ips": 0,
                "login_max_fails": 5,
            },
        ),
        "/api/privacy/status": (200, {}, {"enabled": False, "unlocked": True, "seconds_left": 0}),
        "/api/diagnostics": (200, {}, {"text": "ok"}),
        "/api/engine/status": (200, {}, {"attached": False, "detail": "off"}),
        "/api/svc/catalog": (200, {}, catalog_body),
    }
    if status_body is not None:
        responses["/api/status"] = (200, {}, status_body)
    return responses


@pytest.mark.parametrize("mode", ["pc", "web"])
def test_catalog_shape_accepts_pc_and_web_with_mobile_only(mode: str):
    catalog = _make_catalog(mode)
    kiem_hop_dong.catalog_shape(catalog, mode)


def test_catalog_shape_accepts_mobile_with_10_supported():
    catalog = _make_catalog("mobile")
    kiem_hop_dong.catalog_shape(catalog, "mobile")


def test_catalog_shape_rejects_missing_or_bad_mobile_only():
    missing_key = _make_catalog("pc")
    del missing_key["services"][0]["mobile_only"]
    with pytest.raises(AssertionError):
        kiem_hop_dong.catalog_shape(missing_key, "pc")

    for bad_val in (1, "true"):
        bad_type = _make_catalog("pc")
        bad_type["services"][0]["mobile_only"] = bad_val
        with pytest.raises(AssertionError):
            kiem_hop_dong.catalog_shape(bad_type, "pc")

    extra_key = _make_catalog("pc")
    extra_key["services"][0]["extra_field"] = 1
    with pytest.raises(AssertionError):
        kiem_hop_dong.catalog_shape(extra_key, "pc")


def test_catalog_shape_rejects_wrong_mode_counts_and_send_location_state():
    pc_ten = _make_catalog("mobile")
    with pytest.raises(AssertionError):
        kiem_hop_dong.catalog_shape(pc_ten, "pc")

    mob_nine = _make_catalog("pc")
    with pytest.raises(AssertionError):
        kiem_hop_dong.catalog_shape(mob_nine, "mobile")

    wrong_send_loc_pc = _make_catalog("pc")
    loc_pc = next(s for s in wrong_send_loc_pc["services"] if s["action"] == "send_location")
    loc_pc["status"] = "supported"
    loc_pc["reason"] = ""
    wrong_send_loc_pc["services"][0]["status"] = "manual"
    with pytest.raises(AssertionError):
        kiem_hop_dong.catalog_shape(wrong_send_loc_pc, "pc")

    wrong_send_loc_mob = _make_catalog("mobile")
    loc_mob = next(s for s in wrong_send_loc_mob["services"] if s["action"] == "send_location")
    loc_mob["status"] = "manual"
    loc_mob["reason"] = "Tính năng này chỉ có ở chế độ Điện thoại."
    wrong_send_loc_mob["services"].append(_make_item("extra_supported", "supported"))
    wrong_send_loc_mob["counts"]["total"] += 1
    with pytest.raises(AssertionError):
        kiem_hop_dong.catalog_shape(wrong_send_loc_mob, "mobile")

    bad_reason_pc = _make_catalog("pc")
    loc = next(s for s in bad_reason_pc["services"] if s["action"] == "send_location")
    loc["reason"] = "wrong reason"
    with pytest.raises(AssertionError):
        kiem_hop_dong.catalog_shape(bad_reason_pc, "pc")

    bad_reason_mob = _make_catalog("mobile")
    loc_m = next(s for s in bad_reason_mob["services"] if s["action"] == "send_location")
    loc_m["reason"] = "non-empty"
    with pytest.raises(AssertionError):
        kiem_hop_dong.catalog_shape(bad_reason_mob, "mobile")


def test_catalog_shape_rejects_bad_counts_mobile_only_set_and_session_mode():
    for field in ("total", "supported", "manual"):
        bad_bool = _make_catalog("pc")
        bad_bool["counts"][field] = True
        with pytest.raises(AssertionError):
            kiem_hop_dong.catalog_shape(bad_bool, "pc")

        bad_num = _make_catalog("pc")
        bad_num["counts"][field] = 999
        with pytest.raises(AssertionError):
            kiem_hop_dong.catalog_shape(bad_num, "pc")

    extra_mob_only = _make_catalog("pc")
    extra_mob_only["services"][-1]["mobile_only"] = True
    extra_mob_only["services"][-1]["reason"] = "Tính năng này chỉ có ở chế độ Điện thoại."
    with pytest.raises(AssertionError):
        kiem_hop_dong.catalog_shape(extra_mob_only, "pc")

    no_send_loc = _make_catalog("pc")
    no_send_loc["services"] = [s for s in no_send_loc["services"] if s["action"] != "send_location"]
    no_send_loc["counts"]["total"] = len(no_send_loc["services"])
    no_send_loc["counts"]["manual"] = len(no_send_loc["services"]) - 9
    with pytest.raises(AssertionError):
        kiem_hop_dong.catalog_shape(no_send_loc, "pc")

    for bad_mode in ("desktop", None):
        with pytest.raises(AssertionError):
            kiem_hop_dong.catalog_shape(_make_catalog("pc"), bad_mode)


def test_app_shapes_reads_session_mode_from_status():
    for mode in ("pc", "mobile"):
        client = _FakeClient(_base_app_responses(_make_catalog(mode), {"session_mode": mode}))
        kiem_hop_dong.app_shapes(client)

    missing_mode_client = _FakeClient(_base_app_responses(_make_catalog("pc"), {}))
    with pytest.raises(AssertionError):
        kiem_hop_dong.app_shapes(missing_mode_client)


def test_svc_catalog_json_real_entries_and_send_location_mode():
    actions = (ROOT / "src" / "rest" / "svc_actions.txt").read_text(encoding="utf-8").split()
    assert len(actions) == len(set(actions))
    assert len(actions) == 329

    table = json.loads((ROOT / "src" / "rest" / "svc_catalog.json").read_text(encoding="utf-8"))
    assert set(table) == set(actions)

    counts = Counter(kiem_svc_catalog.entry_handler_mode(name, entry) for name, entry in table.items())
    assert dict(counts) == {
        "wire": 82,
        "zca": 169,
        "native": 48,
        "multistep": 15,
        "legacy": 6,
        "upload": 5,
        "manual": 3,
        "mobile_only": 1,
    }
    assert kiem_svc_catalog.entry_handler_mode("send_location", table["send_location"]) == "mobile_only"


def test_entry_handler_mode_rejects_invalid_entries():
    with pytest.raises(AssertionError):
        kiem_svc_catalog.entry_handler_mode("empty", {"kind": "svc"})

    with pytest.raises(AssertionError):
        kiem_svc_catalog.entry_handler_mode("false_mob", {"mobile_only": False})

    with pytest.raises(AssertionError):
        kiem_svc_catalog.entry_handler_mode("double", {"mobile_only": True, "native": True})

    for key in ("mobile_only", "upload"):
        for bad_val in (1, "true"):
            with pytest.raises(AssertionError):
                kiem_svc_catalog.entry_handler_mode("bad_bool", {key: bad_val})

    for bad_manual in ("", 123):
        with pytest.raises(AssertionError):
            kiem_svc_catalog.entry_handler_mode("bad_manual", {"manual": bad_manual})
