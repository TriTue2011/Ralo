"""Execute HA service handlers with the same HA shim as the timeline tests."""
import importlib
import types
import pytest
from test_ha_timeline_patch import module, run, FakeHass


def load(module):
    return importlib.import_module(module.__package__ + ".backup_services")


def test_drive_handlers_schema_and_account(module):
    patch = load(module)
    class Api:
        account = "111"
        calls = []
        async def backup_now(self, drive):
            self.calls.append(("backup", drive))
            return {"ok": True}
        async def drive_config(self, body):
            self.calls.append(("config", body))
        async def drive_sync(self):
            self.calls.append(("sync",))
            return {"ok": True}
        async def drive_status(self):
            return {"last_status": "ok"}
    api = Api()
    hass = FakeHass(api)
    patch.async_register_backup_services(hass, lambda h, c: ("entry-one", api))
    sync_now, now_opts = hass.registered["dong_bo_drive_ngay"]
    assert run(sync_now(types.SimpleNamespace(data=now_opts["schema"]({})))) == {"ok": True}
    assert api.calls[-1] == ("sync",)
    backup, opts = hass.registered["sao_luu_ngay"]
    assert run(backup(types.SimpleNamespace(data=opts["schema"]({"drive": True})))) == {"ok": True}
    sync, opts = hass.registered["dong_bo_drive"]
    run(sync(types.SimpleNamespace(data=opts["schema"]({"enabled": False, "interval_minutes": 30}))))
    assert api.calls[-1] == ("config", {"enabled": False, "interval_minutes": 30})
    assert run(sync(types.SimpleNamespace(data={"run_now": False}))) == {"last_status": "ok"}
    with pytest.raises(Exception):
        opts["schema"]({"interval_minutes": 0})
    with pytest.raises(patch.HomeAssistantError):
        run(sync(types.SimpleNamespace(data={"account": "222"})))


def test_restore_requires_confirmation_and_routes_account(module):
    patch = load(module)
    class Api:
        account = "111"
        calls = []
        async def drive_restore(self, backup_id, password):
            self.calls.append((backup_id, password))
            return {"ok": True}
    api = Api()
    hass = FakeHass(api)
    patch.async_register_backup_services(hass, lambda h, c: ("entry-one", api))
    restore, opts = hass.registered["khoi_phuc_drive"]
    with pytest.raises(patch.HomeAssistantError):
        run(restore(types.SimpleNamespace(data={"backup_id": "f1", "confirm": False})))
    assert not api.calls
    body = opts["schema"]({"backup_id": "f1", "password": "fixture", "confirm": True})
    assert run(restore(types.SimpleNamespace(data=body))) == {"ok": True}
    assert api.calls == [("f1", "fixture")]
    with pytest.raises(Exception):
        opts["schema"]({"backup_id": "f1"})
    with pytest.raises(patch.HomeAssistantError):
        run(restore(types.SimpleNamespace(data={**body, "account": "222"})))


def test_drive_api_allows_long_operations_and_pins_restore(module, monkeypatch):
    api_module = importlib.import_module(module.__package__ + ".api")
    api = api_module.ZaloCallApi.__new__(api_module.ZaloCallApi)
    calls = []
    async def request(method, path, **kwargs):
        calls.append((method, path, kwargs))
        return {"ok": True}
    monkeypatch.setattr(api, "_request", request)
    run(api.backup_now(True))
    run(api.drive_sync())
    run(api.drive_restore("f1", "fixture"))
    assert all(c[2]["timeout"].total == 7200 for c in calls)
    assert calls[-1][1] == "/api/backup/drive/restore"
    assert calls[-1][2]["json"] == {"id": "f1", "password": "fixture", "confirm": True}
    run(api.backup_now(False))
    assert calls[-1][2]["timeout"].total == 60
