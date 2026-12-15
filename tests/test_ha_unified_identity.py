"""Tests for unified PC/Mobile contact identity sync and notify entity migration."""
from __future__ import annotations

import asyncio
import importlib
import sys
import types
from pathlib import Path
from typing import Any

import pytest

from homeassistant.core import CoreState
from homeassistant.helpers import entity_registry as er

ROOT = Path(__file__).resolve().parents[1]
PATCH = ROOT / "ha-patch/custom_components/ralo"


class _FakeNotifyEntity:
    """Minimal NotifyEntity shim for HA 2023.7.3."""

    hass: Any = None

    @property
    def unique_id(self) -> str | None:
        return getattr(self, "_attr_unique_id", None)

    @property
    def name(self) -> str | None:
        return getattr(self, "_attr_name", None)

    @property
    def entity_registry_visible_default(self) -> bool:
        return getattr(self, "_attr_entity_registry_visible_default", True)

    @property
    def device_info(self) -> Any:
        return getattr(self, "_attr_device_info", None)


class _FakeConfigEntries:
    def __init__(self) -> None:
        self.updates: list[tuple[Any, dict[str, Any]]] = []

    def async_update_entry(self, entry: Any, *, options: dict[str, Any] | None = None, **kwargs: Any) -> bool:
        if options is not None:
            entry.options = dict(options)
        self.updates.append((entry, {"options": options, **kwargs}))
        return True


class _FakeEntry:
    def __init__(self, entry_id: str = "entry1", options: dict[str, Any] | None = None) -> None:
        self.entry_id = entry_id
        self.options = dict(options or {})
        self.pref_disable_new_entities = False
        self._unload_cbs: list[Any] = []

    def async_on_unload(self, cb: Any) -> None:
        self._unload_cbs.append(cb)


def _make_hass(tmp_path: Path, loop: asyncio.AbstractEventLoop) -> tuple[Any, er.EntityRegistry]:
    hass = types.SimpleNamespace(
        data={},
        state=CoreState.running,
        is_running=True,
        states=types.SimpleNamespace(async_available=lambda _eid: True),
        bus=types.SimpleNamespace(
            async_listen=lambda *a, **k: (lambda: None),
            async_listen_once=lambda *a, **k: (lambda: None),
            async_fire=lambda *a, **k: None,
        ),
        config=types.SimpleNamespace(path=lambda *parts: str(tmp_path.joinpath(*parts))),
        config_entries=_FakeConfigEntries(),
        services=None,
        loop=loop,
        async_create_task=lambda coro, name=None: asyncio.create_task(coro),
        async_add_executor_job=lambda func, *args: loop.run_in_executor(None, func, *args),
    )
    registry = er.EntityRegistry(hass)
    hass.data[er.DATA_REGISTRY] = registry
    return hass, registry


@pytest.fixture
def env(monkeypatch, tmp_path):
    import homeassistant.components.notify as ha_notify

    if not hasattr(ha_notify, "NotifyEntity"):
        monkeypatch.setattr(ha_notify, "NotifyEntity", _FakeNotifyEntity, raising=False)

    pkg_name = "_ralo_unified_identity_patch"
    pkg = types.ModuleType(pkg_name)
    pkg.__path__ = [str(PATCH)]
    monkeypatch.setitem(sys.modules, pkg_name, pkg)

    const = types.ModuleType(f"{pkg_name}.const")
    const.DOMAIN = "ralo"
    monkeypatch.setitem(sys.modules, const.__name__, const)

    entity_mod = types.ModuleType(f"{pkg_name}.entity")
    entity_mod.device_info = lambda entry: {
        "identifiers": {("ralo", entry.entry_id)},
        "name": "Zalo Call",
    }
    monkeypatch.setitem(sys.modules, entity_mod.__name__, entity_mod)

    for mod in ("api", "identity_sync", "notify"):
        monkeypatch.delitem(sys.modules, f"{pkg_name}.{mod}", raising=False)

    api_mod = importlib.import_module(f"{pkg_name}.api")
    id_sync_mod = importlib.import_module(f"{pkg_name}.identity_sync")
    notify_mod = importlib.import_module(f"{pkg_name}.notify")

    tracked_intervals: list[tuple[Any, Any]] = []

    def fake_track_interval(_hass, action, interval):
        tracked_intervals.append((action, interval))
        return lambda: None

    monkeypatch.setattr(notify_mod, "async_track_time_interval", fake_track_interval)

    return types.SimpleNamespace(
        api_mod=api_mod,
        id_sync=id_sync_mod,
        notify=notify_mod,
        tracked_intervals=tracked_intervals,
        tmp_path=tmp_path,
    )


async def _init_hass(tmp_path: Path) -> tuple[Any, er.EntityRegistry]:
    hass, registry = _make_hass(tmp_path, asyncio.get_running_loop())
    await registry.async_load()
    return hass, registry


def _cleanup_registry(registry: er.EntityRegistry) -> None:
    store = getattr(registry, "_store", None)
    handle = getattr(store, "_delay_handle", None) if store is not None else None
    if handle is not None:
        handle.cancel()


def test_no_duplicate_notify_entities_when_contacts_canonical_or_dual(env):
    async def scenario():
        hass, registry = await _init_hass(env.tmp_path)
        try:
            entry = _FakeEntry("entry1", options={"recipients": ["user:900008325", "user:7100000000000008601"]})

            class Api:
                async def mobile_id_map(self):
                    return {
                        "entries": [
                            {"kind": "user", "pc_id": "7100000000000008601", "mobile_id": "900008325"},
                            {"kind": "group", "pc_id": "888000111222", "mobile_id": "999111222"},
                        ],
                        "unmapped": [
                            {"kind": "user", "mobile_id": "777666555"},
                        ],
                    }

                async def contacts(self):
                    return {
                        "friends": {
                            "rows": [
                                {"id": "900008325", "name": "900008325"},
                                {"id": "7100000000000008601", "name": "Alice PC"},
                                {"id": "555444333", "name": "Bob"},
                            ]
                        },
                        "groups": {
                            "rows": [
                                {"id": "999111222", "name": "Family Group"},
                                {"id": "888000111222", "name": ""},
                            ]
                        },
                    }

            hass.data["ralo"] = {"entry1": types.SimpleNamespace(api=Api())}
            added: list[Any] = []
            await env.notify.async_setup_entry(hass, entry, added.extend)

            uids = [ent.unique_id for ent in added]
            assert uids == [
                "entry1_to_user_7100000000000008601",
                "entry1_to_user_555444333",
                "entry1_to_group_888000111222",
            ]
            assert added[0].name == "Alice PC"
            assert added[0].extra_state_attributes["thread_id"] == "7100000000000008601"
            assert added[0].entity_registry_visible_default is True
            assert added[2].name == "Family Group"
            assert added[2].extra_state_attributes == {
                "thread_id": "888000111222",
                "type": "group",
                "loai": "nhóm",
            }
            assert entry.options["recipients"] == ["user:7100000000000008601"]
        finally:
            _cleanup_registry(registry)

    asyncio.run(scenario())


def test_migrate_removes_duplicate_mobile_entity_when_confirmed_by_ralo(env):
    async def scenario():
        hass, registry = await _init_hass(env.tmp_path)
        try:
            entry = _FakeEntry("entry1", options={"recipients": ["user:900008325"]})
            pc_ent = registry.async_get_or_create(
                "notify",
                "ralo",
                "entry1_to_user_7100000000000008601",
                config_entry=entry,
                hidden_by=er.RegistryEntryHider.INTEGRATION,
                suggested_object_id="ralo_alice",
            )
            mob_ent = registry.async_get_or_create(
                "notify",
                "ralo",
                "entry1_to_user_900008325",
                config_entry=entry,
                hidden_by=None,
                suggested_object_id="ralo_alice",
            )
            assert pc_ent.entity_id == "notify.ralo_alice"
            assert mob_ent.entity_id == "notify.ralo_alice_2"

            class Api:
                async def mobile_id_map(self):
                    return {
                        "entries": [
                            {"kind": "user", "pc_id": "7100000000000008601", "mobile_id": "900008325"},
                        ]
                    }

            res = await env.id_sync.async_cleanup_duplicate_notify_entities(hass, entry, Api())
            assert res == {
                "removed": ["notify.ralo_alice_2"],
                "migrated": [],
                "options_updated": True,
            }
            assert registry.async_get("notify.ralo_alice_2") is None
            kept = registry.async_get("notify.ralo_alice")
            assert kept is not None
            assert kept.unique_id == "entry1_to_user_7100000000000008601"
            assert kept.hidden_by is None
            assert entry.options["recipients"] == ["user:7100000000000008601"]
        finally:
            _cleanup_registry(registry)

    asyncio.run(scenario())


def test_unmapped_mobile_entity_is_preserved(env):
    async def scenario():
        hass, registry = await _init_hass(env.tmp_path)
        try:
            entry = _FakeEntry("entry1", options={"recipients": ["user:999888777"]})
            unmapped_ent = registry.async_get_or_create(
                "notify",
                "ralo",
                "entry1_to_user_999888777",
                config_entry=entry,
                suggested_object_id="ralo_stranger",
            )

            class Api:
                async def mobile_id_map(self):
                    return {
                        "entries": [
                            {"kind": "user", "pc_id": "7100000000000008601", "mobile_id": "900008325"},
                        ],
                        "unmapped": [
                            {"kind": "user", "pc_id": "111222333444", "mobile_id": "999888777"},
                        ],
                    }

            res = await env.id_sync.async_cleanup_duplicate_notify_entities(hass, entry, Api())
            assert res == {"removed": [], "migrated": [], "options_updated": False}
            kept = registry.async_get(unmapped_ent.entity_id)
            assert kept is not None
            assert kept.unique_id == "entry1_to_user_999888777"
            assert entry.options["recipients"] == ["user:999888777"]
        finally:
            _cleanup_registry(registry)

    asyncio.run(scenario())


def test_late_merge_updates_unique_id_in_place(env):
    async def scenario():
        hass, registry = await _init_hass(env.tmp_path)
        try:
            entry = _FakeEntry("entry1", options={"recipients": ["user:900008325"]})
            mob_ent = registry.async_get_or_create(
                "notify",
                "ralo",
                "entry1_to_user_900008325",
                config_entry=entry,
                suggested_object_id="ralo_alice",
            )
            original_entity_id = mob_ent.entity_id

            id_map_payload: dict[str, Any] = {"entries": []}

            class Api:
                async def mobile_id_map(self):
                    return id_map_payload

                async def contacts(self):
                    if id_map_payload["entries"]:
                        return {"friends": {"rows": [{"id": "7100000000000008601", "name": "Alice"}]}}
                    return {"friends": {"rows": [{"id": "900008325", "name": "Alice"}]}}

            hass.data["ralo"] = {"entry1": types.SimpleNamespace(api=Api())}
            added: list[Any] = []
            await env.notify.async_setup_entry(hass, entry, added.extend)
            assert [e.unique_id for e in added] == ["entry1_to_user_900008325"]

            # Later, Ralo confirms the merge and periodic refresh runs.
            id_map_payload["entries"] = [
                {"kind": "user", "pc_id": "7100000000000008601", "mobile_id": "900008325"},
            ]
            refresh_cb, _ = env.tracked_intervals[0]
            await refresh_cb(None)

            updated = registry.async_get(original_entity_id)
            assert updated is not None
            assert updated.entity_id == original_entity_id
            assert updated.unique_id == "entry1_to_user_7100000000000008601"
            assert entry.options["recipients"] == ["user:7100000000000008601"]
            assert len(added) == 1
            assert added[0].unique_id == "entry1_to_user_7100000000000008601"
            assert added[0].extra_state_attributes["thread_id"] == "7100000000000008601"
        finally:
            _cleanup_registry(registry)

    asyncio.run(scenario())


def test_pc_rule_matches_canonical_incoming_call_in_mobile_mode(env):
    async def scenario():
        hass, registry = await _init_hass(env.tmp_path)
        try:
            service_calls: list[tuple[str, str, dict[str, Any], bool]] = []

            async def async_call(domain: str, service: str, data: dict[str, Any], blocking: bool = False):
                service_calls.append((domain, service, data, blocking))

            hass.services = types.SimpleNamespace(async_call=async_call)
            entry = _FakeEntry("entry_mob", options={"recipients": ["user:900008325"]})

            class Api:
                async def mobile_id_map(self):
                    return {
                        "entries": [
                            {"kind": "user", "pc_id": "7100000000000008601", "mobile_id": "900008325"},
                        ]
                    }

                async def contacts(self):
                    return {
                        "friends": {"rows": [{"id": "900008325", "name": "Alice"}]},
                        "groups": {"rows": []},
                    }

            hass.data["ralo"] = {"entry_mob": types.SimpleNamespace(api=Api())}
            added: list[Any] = []
            await env.notify.async_setup_entry(hass, entry, added.extend)
            assert len(added) == 1
            recipient = added[0]
            recipient.hass = hass

            incoming_call_event = {
                "event": "call.incoming",
                "thread_id": "7100000000000008601",
                "caller_id": "7100000000000008601",
            }
            assert recipient.extra_state_attributes["thread_id"] == incoming_call_event["thread_id"]

            await recipient.async_send_message("Xin chao", title="Thong bao")
            assert service_calls == [
                (
                    "ralo",
                    "send_message",
                    {
                        "entry_id": "entry_mob",
                        "thread_id": "7100000000000008601",
                        "type": "user",
                        "message": "Thong bao\nXin chao",
                    },
                    True,
                )
            ]
        finally:
            _cleanup_registry(registry)

    asyncio.run(scenario())


def test_pc_mode_501_degrades_gracefully(env):
    async def scenario():
        hass, registry = await _init_hass(env.tmp_path)
        try:
            entry = _FakeEntry("entry_pc", options={"recipients": ["user:7100000000000008601"]})
            pc_ent = registry.async_get_or_create(
                "notify",
                "ralo",
                "entry_pc_to_user_7100000000000008601",
                config_entry=entry,
                suggested_object_id="ralo_alice",
            )

            api = env.api_mod.ZaloCallApi(None, "http://ralo.invalid", "u", "p")
            seen_requests: list[tuple[str, str]] = []

            async def fake_request(method: str, path: str, **_kw):
                seen_requests.append((method, path))
                raise env.api_mod.ZaloCallError("chi_che_do_dien_thoai", 501)

            api._request = fake_request

            res = await env.id_sync.async_cleanup_duplicate_notify_entities(hass, entry, api)
            assert seen_requests == [("GET", "/api/mobile/id-map")]
            assert res == {"removed": [], "migrated": [], "options_updated": False}
            kept = registry.async_get(pc_ent.entity_id)
            assert kept is not None
            assert kept.unique_id == "entry_pc_to_user_7100000000000008601"

            # Verify api.mobile_id_map() delegates cleanly to _request("GET", "/api/mobile/id-map")
            async def fake_ok(method: str, path: str, **_kw):
                seen_requests.append((method, path))
                return {"entries": []}

            api._request = fake_ok
            assert await api.mobile_id_map() == {"entries": []}
            assert seen_requests[-1] == ("GET", "/api/mobile/id-map")
        finally:
            _cleanup_registry(registry)

    asyncio.run(scenario())
