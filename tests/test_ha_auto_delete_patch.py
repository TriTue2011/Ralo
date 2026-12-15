"""Tests for the Home Assistant auto-delete patch (auto_delete_services, services, api, YAML/translations)."""
from __future__ import annotations

import asyncio
import importlib
import json
import sys
import types
from pathlib import Path

import pytest
import voluptuous as vol
import yaml

ROOT = Path(__file__).resolve().parents[1]
PATCH = ROOT / "ha-patch/custom_components/ralo"

EXPECTED_SEND_TTL_SERVICES = frozenset({
    "send_message", "send_link", "send_file",
    "send_image", "send_image_to_user", "send_images_to_user",
    "send_image_to_group", "send_images_to_group",
    "send_voice", "send_video", "send_sticker", "quote_message",
})

EXCLUDED_SEND_SERVICES = (
    "send_friend_request", "send_typing_event", "send_bank_card",
    "send_delivered_event", "send_report", "send_seen_event",
    "send_request_group_call", "send_request_voice_call",
    "send_voice_call", "send_card",
)

NEW_AUTO_DELETE_SERVICES = (
    "hen_xoa_tin", "quy_tac_tu_xoa", "tu_xoa_hoi_thoai",
    "tu_xoa_lua_chon", "danh_sach_tu_xoa", "huy_hen_xoa_tin",
)


def _install_ha_shims(monkeypatch):
    import homeassistant.exceptions as exceptions
    if not hasattr(exceptions, "ServiceValidationError"):
        class ServiceValidationError(Exception):
            def __init__(self, msg: str = "", **kwargs):
                super().__init__(msg or kwargs.get("translation_key", ""))
        monkeypatch.setattr(exceptions, "ServiceValidationError", ServiceValidationError, raising=False)
    if not hasattr(asyncio, "timeout"):
        import async_timeout
        monkeypatch.setattr(asyncio, "timeout", async_timeout.timeout, raising=False)
    return exceptions


def _install_pkg_stubs(monkeypatch, pkg_name: str, unknown_keys_log: list | None = None):
    pkg = types.ModuleType(pkg_name)
    pkg.__path__ = [str(PATCH)]
    monkeypatch.setitem(sys.modules, pkg_name, pkg)

    const = types.ModuleType(f"{pkg_name}.const")
    const.DOMAIN = "ralo"
    const.CONF_TEXT_AI_SMART = "text_ai_smart"
    const.CONF_TEXT_AUTO_EMOJI = "text_auto_emoji"
    const.ECHO_MODES = ("off", "auto")
    const.TEXT_STYLE_KEYS = {
        f"text_{n}": (n, ("off", "on", "auto", "small", "big", "red"), f)
        for n, f in (
            ("size", "font_size"), ("color", "text_color"), ("bold", "bold"),
            ("italic", "italic"), ("underline", "underline"), ("heading", "heading"),
        )
    }
    monkeypatch.setitem(sys.modules, const.__name__, const)

    def normalize_thread_type(value):
        s = str(value).strip().lower()
        if s in ("user", "0"):
            return "user"
        if s in ("group", "1"):
            return "group"
        raise ValueError(f"Invalid thread type: {value!r}")

    def unknown_keys(d, known):
        if unknown_keys_log is not None:
            unknown_keys_log.append(set(known))
        return [k for k in d if k not in known and k not in ("thread_id", "type")]

    compat = types.ModuleType(f"{pkg_name}.compat")
    compat.normalize_thread_type = normalize_thread_type
    compat.rename_aliases = lambda _name, data, _known: dict(data)
    compat.unknown_keys = unknown_keys
    monkeypatch.setitem(sys.modules, compat.__name__, compat)

    for sub, attrs in {
        "bridge_core": {"entity_of_label": lambda x: x},
        "call_voice": {
            "DEFAULT_GREETING": "",
            "HELD_DEVICES": {},
            "Claim": object,
            "Plan": object,
            "async_accept_video": None,
            "async_apply_claim": None,
            "explicit_devices": lambda *_: {},
            "async_say": None,
            "async_take_over": None,
            "devices_for_mode": lambda *_: {},
            "plan_from_service": lambda *_: None,
            "async_tts_audio": None,
        },
        "rules": {
            "MAX_NOTE_LEN": 100,
            "parse_tags": lambda x: x,
            "CALL_TYPES": ("audio", "video"),
            "CONNECT": ("speaker", "mic", "camera"),
            "CONNECT_PARTS": ("speaker", "mic", "camera"),
            "MAX_ANNOUNCE_REPEAT": 3,
            "VIDEO_REQUEST": ("ask", "accept", "reject"),
            "ECHO": ("off", "auto"),
            "parse_connect": lambda x: x,
            "RULES_KEY": "rules",
            "RuleError": ValueError,
            "SCOPES": ("thread", "tag", "groups", "contacts", "strangers"),
            "get_rules": lambda *_: {},
            "normalize": lambda d, *_: d,
            "resolve": lambda *_: None,
            "validate_scope": lambda *_: "",
        },
        "styler": {"async_markup_for": lambda *_: None},
        "album": {"album_plan": lambda *_: [], "is_album_photo": lambda *_: False},
        "app_settings": {},
        "qr_login": {},
    }.items():
        mod = types.ModuleType(f"{pkg_name}.{sub}")
        for k, v in attrs.items():
            setattr(mod, k, v)
        monkeypatch.setitem(sys.modules, mod.__name__, mod)

    pkg.app_settings = sys.modules[f"{pkg_name}.app_settings"]
    pkg.qr_login = sys.modules[f"{pkg_name}.qr_login"]

    for name in ("api", "auto_delete_services", "services"):
        monkeypatch.delitem(sys.modules, f"{pkg_name}.{name}", raising=False)


@pytest.fixture
def env(monkeypatch):
    exceptions = _install_ha_shims(monkeypatch)
    known_log: list[set[str]] = []
    _install_pkg_stubs(monkeypatch, "_auto_patch", unknown_keys_log=known_log)
    api_mod = importlib.import_module("_auto_patch.api")
    auto_mod = importlib.import_module("_auto_patch.auto_delete_services")
    services_mod = importlib.import_module("_auto_patch.services")
    return types.SimpleNamespace(
        api=api_mod,
        auto=auto_mod,
        services=services_mod,
        exceptions=exceptions,
        known_log=known_log,
    )


def test_seconds_and_timestamp_validation(env):
    assert env.auto.seconds("90s") == 90
    assert env.auto.seconds("90S") == 90
    assert env.auto.seconds("15m") == 900
    assert env.auto.seconds("15M") == 900
    assert env.auto.seconds("2h") == 7200
    assert env.auto.seconds("2H") == 7200
    assert env.auto.seconds("3d") == 259200
    assert env.auto.seconds("3D") == 259200
    assert env.auto.seconds(0) == 0
    assert env.auto.seconds("0") == 0
    assert env.auto.seconds(" 45 ") == 45

    for bad in [True, False, None, "", "   ", -1, "-5s", 1.5, "1.5h", "10w", "abc", "999999999999999999999d"]:
        with pytest.raises(vol.Invalid):
            env.auto.seconds(bad)

    assert env.auto.timestamp(0) == 0.0
    assert env.auto.timestamp("1700000000.5") == 1700000000.5
    for bad in [True, False, None, "", -1, "-0.1", "nan", float("nan"), "inf", float("inf"), float("-inf"), "abc"]:
        with pytest.raises(vol.Invalid):
            env.auto.timestamp(bad)


def test_six_auto_delete_services_and_errors(env):
    calls = []
    registered = {}

    class Api:
        async def auto_delete_options(self):
            calls.append(("options",))
            return {
                "don_vi": ["s", "m", "h", "d"],
                "che_do": ["auto", "hai_phia", "phia_toi", "thu_hoi"],
                "mo_ta_che_do": {
                    "auto": "Tự động",
                    "hai_phia": "Hai phía",
                    "phia_toi": "Chỉ phía tôi",
                    "thu_hoi": "Thu hồi",
                },
            }

        async def auto_delete_list(self):
            calls.append(("list",))
            return {"jobs": [], "rules": []}

        async def auto_delete_action(self, action, payload):
            calls.append(("action", action, payload))
            return {"ok": True}

        async def svc(self, action, body):
            calls.append(("svc", action, body))
            return {"ok": True}

    api = Api()
    hass = types.SimpleNamespace(
        services=types.SimpleNamespace(
            async_register=lambda d, n, f, **kw: registered.update({n: (f, kw)})
        )
    )

    def select(hass_arg, call):
        assert call.data.get("entry_id") == "acct-a"
        return None, api

    env.auto.async_register_auto_delete_services(hass, select)
    assert set(registered) == set(NEW_AUTO_DELETE_SERVICES)

    # Response support modes
    from homeassistant.core import SupportsResponse
    assert registered["tu_xoa_lua_chon"][1]["supports_response"] == SupportsResponse.ONLY
    assert registered["danh_sach_tu_xoa"][1]["supports_response"] == SupportsResponse.ONLY
    for opt_svc in ("hen_xoa_tin", "quy_tac_tu_xoa", "tu_xoa_hoi_thoai", "huy_hen_xoa_tin"):
        assert registered[opt_svc][1]["supports_response"] == SupportsResponse.OPTIONAL

    # 1. hen_xoa_tin with unquoted YAML numeric thread_id / message_id / type=1
    assert env.auto._MODES == ("auto", "hai_phia", "phia_toi", "thu_hoi")
    fn, meta = registered["hen_xoa_tin"]
    data = meta["schema"]({
        "entry_id": "acct-a", "thread_id": 12345, "type": 1,
        "message_id": 67890, "sau": "15M",
    })
    asyncio.run(fn(types.SimpleNamespace(data=data)))
    assert calls[-1] == ("action", "hen", {
        "thread_id": "12345", "type": "group", "message_id": "67890",
        "sau": 900, "che_do": "auto",
    })

    # che_do="thu_hoi" accepted; invalid che_do rejected
    data_thu_hoi = meta["schema"]({
        "entry_id": "acct-a", "thread_id": "12345",
        "message_id": "m2", "sau": "10s", "che_do": "thu_hoi",
    })
    asyncio.run(fn(types.SimpleNamespace(data=data_thu_hoi)))
    assert calls[-1] == ("action", "hen", {
        "thread_id": "12345", "type": "user", "message_id": "m2",
        "sau": 10, "che_do": "thu_hoi",
    })
    with pytest.raises(vol.Invalid):
        meta["schema"]({"entry_id": "acct-a", "thread_id": "12345", "message_id": "m2", "sau": "10s", "che_do": "invalid_mode"})

    # luc with blank sau treated as absent
    data = meta["schema"]({
        "entry_id": "acct-a", "thread_id": 12345, "message_id": "m1",
        "luc": 1700000000.5, "sau": "   ", "che_do": "hai_phia",
    })
    asyncio.run(fn(types.SimpleNamespace(data=data)))
    assert calls[-1] == ("action", "hen", {
        "thread_id": "12345", "type": "user", "message_id": "m1",
        "luc": 1700000000.5, "che_do": "hai_phia",
    })

    # Mutual exclusion errors -> ServiceValidationError
    for bad_data in (
        meta["schema"]({"entry_id": "acct-a", "thread_id": "t", "message_id": "m", "luc": 100, "sau": "10s"}),
        meta["schema"]({"entry_id": "acct-a", "thread_id": "t", "message_id": "m", "luc": None, "sau": ""}),
    ):
        with pytest.raises(env.exceptions.ServiceValidationError, match="Chỉ chọn một trong luc hoặc sau"):
            asyncio.run(fn(types.SimpleNamespace(data=bad_data)))

    # 2. quy_tac_tu_xoa including giu_toi_da=0 and optional che_do
    fn, meta = registered["quy_tac_tu_xoa"]
    data = meta["schema"]({"entry_id": "acct-a", "thread_id": 999, "giu_toi_da": 0, "che_do": "phia_toi"})
    asyncio.run(fn(types.SimpleNamespace(data=data)))
    assert calls[-1] == ("action", "quy_tac", {
        "thread_id": "999", "type": "user", "giu_toi_da": 0, "che_do": "phia_toi",
    })
    data_default = meta["schema"]({"entry_id": "acct-a", "thread_id": "t", "giu_toi_da": "7d"})
    assert data_default["che_do"] == "phia_toi"
    asyncio.run(fn(types.SimpleNamespace(data=data_default)))
    assert calls[-1] == ("action", "quy_tac", {
        "thread_id": "t", "type": "user", "giu_toi_da": 604800, "che_do": "phia_toi",
    })
    data_rule_thu_hoi = meta["schema"]({"entry_id": "acct-a", "thread_id": "t", "giu_toi_da": "1d", "che_do": "thu_hoi"})
    asyncio.run(fn(types.SimpleNamespace(data=data_rule_thu_hoi)))
    assert calls[-1] == ("action", "quy_tac", {
        "thread_id": "t", "type": "user", "giu_toi_da": 86400, "che_do": "thu_hoi",
    })
    with pytest.raises(vol.Invalid):
        meta["schema"]({"entry_id": "acct-a", "thread_id": "t", "giu_toi_da": "1d", "che_do": "invalid_mode"})

    # 3. tu_xoa_hoi_thoai (0, 1, 7, 14 + invalid)
    fn, meta = registered["tu_xoa_hoi_thoai"]
    for days in (0, 1, 7, 14):
        data = meta["schema"]({"entry_id": "acct-a", "thread_id": "t", "ngay": str(days)})
        asyncio.run(fn(types.SimpleNamespace(data=data)))
        assert calls[-1] == ("svc", "update_auto_delete_chat", {
            "thread_id": "t", "type": "user", "ttl": days * 86400000,
        })
    for bad_days in (2, 30, -1, True):
        with pytest.raises(vol.Invalid):
            meta["schema"]({"entry_id": "acct-a", "thread_id": "t", "ngay": bad_days})

    # 4. tu_xoa_lua_chon & 5. danh_sach_tu_xoa
    fn, meta = registered["tu_xoa_lua_chon"]
    res = asyncio.run(fn(types.SimpleNamespace(data=meta["schema"]({"entry_id": "acct-a"}))))
    assert res["don_vi"] == ["s", "m", "h", "d"]
    assert res["che_do"] == ["auto", "hai_phia", "phia_toi", "thu_hoi"]
    assert set(res["mo_ta_che_do"]) == {"auto", "hai_phia", "phia_toi", "thu_hoi"}
    assert calls[-1] == ("options",)

    fn, meta = registered["danh_sach_tu_xoa"]
    res = asyncio.run(fn(types.SimpleNamespace(data=meta["schema"]({"entry_id": "acct-a"}))))
    assert res == {"jobs": [], "rules": []}
    assert calls[-1] == ("list",)

    # 6. huy_hen_xoa_tin
    fn, meta = registered["huy_hen_xoa_tin"]
    data = meta["schema"]({"entry_id": "acct-a", "id": "42"})
    asyncio.run(fn(types.SimpleNamespace(data=data)))
    assert calls[-1] == ("action", "huy", {"id": 42})
    for bad_id in (0, -5, True, "abc"):
        with pytest.raises(vol.Invalid):
            meta["schema"]({"entry_id": "acct-a", "id": bad_id})

    # ZaloCallError -> HomeAssistantError
    class FailingApi(Api):
        async def auto_delete_list(self):
            raise env.api.ZaloCallError("server down", 502)

    failing_reg = {}
    env.auto.async_register_auto_delete_services(
        types.SimpleNamespace(services=types.SimpleNamespace(async_register=lambda d, n, f, **kw: failing_reg.update({n: (f, kw)}))),
        lambda *_: (None, FailingApi()),
    )
    with pytest.raises(env.exceptions.HomeAssistantError, match="server down"):
        asyncio.run(failing_reg["danh_sach_tu_xoa"][0](types.SimpleNamespace(data={})))


def test_non_dict_responses_wrapped_as_dict(env):
    for raw in ("", None, ["ok"]):
        class NonDictApi:
            async def auto_delete_options(self):
                return raw

            async def auto_delete_list(self):
                return raw

            async def auto_delete_action(self, action, payload):
                return raw

            async def svc(self, action, body):
                return raw

        reg = {}
        env.auto.async_register_auto_delete_services(
            types.SimpleNamespace(services=types.SimpleNamespace(async_register=lambda d, n, f, **kw: reg.update({n: (f, kw)}))),
            lambda *_: (None, NonDictApi()),
        )
        assert asyncio.run(reg["tu_xoa_hoi_thoai"][0](types.SimpleNamespace(data={"thread_id": "t", "ngay": 7}))) == {"result": raw}
        assert asyncio.run(reg["tu_xoa_lua_chon"][0](types.SimpleNamespace(data={}))) == {"result": raw}
        assert asyncio.run(reg["danh_sach_tu_xoa"][0](types.SimpleNamespace(data={}))) == {"result": raw}
        assert asyncio.run(reg["hen_xoa_tin"][0](types.SimpleNamespace(data={"thread_id": "t", "message_id": "m", "sau": 60}))) == {"result": raw}
        assert asyncio.run(reg["huy_hen_xoa_tin"][0](types.SimpleNamespace(data={"id": 1}))) == {"result": raw}


def test_recipient_resolution_via_services_with_recipient(env):
    registered = {}
    calls = []

    class Api:
        async def auto_delete_action(self, action, payload):
            calls.append((action, payload))
            return {"ok": True}

        async def auto_delete_options(self):
            return {}

        async def auto_delete_list(self):
            return {}

        async def svc(self, action, body):
            return {}

    hass = types.SimpleNamespace(
        states=types.SimpleNamespace(
            get=lambda eid: types.SimpleNamespace(
                attributes={"thread_id": "888888", "type": "group"}
            ) if eid == "notify.ralo_team" else None
        ),
        services=types.SimpleNamespace(
            async_register=lambda d, n, f, **kw: registered.update({n: (f, kw)})
        ),
    )

    def register_with_recipient(domain, name, handler, schema=None, **kw):
        wrapped = env.services._with_recipient(hass, schema) if schema is not None else None
        hass.services.async_register(domain, name, handler, schema=wrapped, **kw)

    env.auto.async_register_auto_delete_services(hass, lambda *_: (None, Api()), register_with_recipient)
    fn, meta = registered["hen_xoa_tin"]
    data = meta["schema"]({"recipient": "notify.ralo_team", "message_id": "m99", "sau": "30s"})
    asyncio.run(fn(types.SimpleNamespace(data=data)))
    assert calls[-1] == ("hen", {
        "thread_id": "888888", "type": "group", "message_id": "m99",
        "sau": 30, "che_do": "auto",
    })


def test_services_py_whitelist_schema_and_handler(env):
    assert env.services._SEND_TTL_SERVICES == EXPECTED_SEND_TTL_SERVICES

    calls = []

    class Api:
        async def thread_sendvoice(self, ttype, tid, fn, data, mime, recall_after, ttl):
            calls.append(("voice", ttl))
            return {"ok": True}

        async def svc(self, action, body):
            calls.append(("svc", action, body))
            return {"ok": True}

        async def thread_send(self, *args, **kwargs):
            calls.append(("send", args, kwargs))
            return {"ok": True}

    api = Api()
    rt = types.SimpleNamespace(api=api, defaults={})
    hass = types.SimpleNamespace(data={"ralo": {"e1": rt}})

    def entry(name, kind="svc", fields=()):
        return {
            "name": name,
            "kind": kind,
            "action": name,
            "thread": "both",
            "fields": [{"key": k, "required": False} for k in fields],
        }

    # Whitelisted services accept tu_xoa_sau in schema and populate ttl without unknown_keys warning
    for svc_name in ("send_voice", "send_sticker", "quote_message"):
        e = entry(svc_name, kind="chat" if svc_name == "send_voice" else "svc", fields=("message",) if svc_name != "send_sticker" else ("sticker_id",))
        schema = env.services._schema(e)
        assert "tu_xoa_sau" in env.services._schema_keys(schema)
        validated = schema({"thread_id": "123", "tu_xoa_sau": "15m", **({"sticker_id": "1"} if svc_name == "send_sticker" else {"message": "hi"})})
        assert validated["tu_xoa_sau"] == "15m"

    # Non-whitelisted send_typing_event must NOT expose tu_xoa_sau in schema
    typing_entry = entry("send_typing_event", kind="svc")
    assert "tu_xoa_sau" not in env.services._schema_keys(env.services._schema(typing_entry))

    # Handler tests: valid, empty no-op, invalid raises ServiceValidationError, unknown_keys includes ttl & tu_xoa_sau
    env.known_log.clear()
    quote_handler = env.services._make_handler(hass, entry("quote_message", kind="svc", fields=("msg_id", "text", "ttl")))
    asyncio.run(quote_handler(types.SimpleNamespace(data={"thread_id": "123", "msg_id": "1", "text": "yo", "tu_xoa_sau": "2m"})))
    assert calls[-1] == ("svc", "quote_message", {"thread_id": "123", "msg_id": "1", "text": "yo", "tu_xoa_sau": 120})
    assert "ttl" not in calls[-1][2]
    assert {"ttl", "tu_xoa_sau"}.issubset(env.known_log[-1])

    asyncio.run(quote_handler(types.SimpleNamespace(data={"thread_id": "123", "msg_id": "1", "text": "yo", "ttl": 60000, "tu_xoa_sau": "2m"})))
    assert calls[-1] == ("svc", "quote_message", {"thread_id": "123", "msg_id": "1", "text": "yo", "ttl": 60000, "tu_xoa_sau": 120})

    sticker_handler = env.services._make_handler(hass, entry("send_sticker", kind="svc", fields=("sticker_id",)))
    asyncio.run(sticker_handler(types.SimpleNamespace(data={"thread_id": "123", "sticker_id": "42", "tu_xoa_sau": "   "})))
    assert calls[-1] == ("svc", "send_sticker", {"thread_id": "123", "sticker_id": "42"})
    assert "ttl" in env.known_log[-1]

    with pytest.raises(env.exceptions.ServiceValidationError):
        asyncio.run(sticker_handler(types.SimpleNamespace(data={"thread_id": "123", "sticker_id": "42", "tu_xoa_sau": "bad"})))

    # Non-whitelisted handler ignores tu_xoa_sau conversion and does not add ttl to known
    typing_handler = env.services._make_handler(hass, typing_entry)
    asyncio.run(typing_handler(types.SimpleNamespace(data={"thread_id": "123"})))
    assert "ttl" not in env.known_log[-1]


def test_api_py_auto_delete_and_sendvoice_ttl(env, monkeypatch):
    api = env.api.ZaloCallApi(None, "http://ralo.invalid", "u", "p")
    requests = []
    multiparts = []

    async def fake_request(method, path, **kwargs):
        requests.append((method, path, kwargs))
        return {"ok": True}

    async def fake_multipart(action, ttype, thread_id, filename, data, mime, kind, recall_after=None, fields=None, extra_files=None):
        multiparts.append((action, fields))
        return {"ok": True}

    monkeypatch.setattr(api, "_request", fake_request)
    monkeypatch.setattr(api, "_multipart", fake_multipart)

    asyncio.run(api.auto_delete_options())
    asyncio.run(api.auto_delete_list())
    asyncio.run(api.auto_delete_list(thread_id="   ", thread_type="group"))
    asyncio.run(api.auto_delete_list(thread_id="123"))
    asyncio.run(api.auto_delete_list(thread_id="123", thread_type="group"))
    asyncio.run(api.auto_delete_action("hen", {"thread_id": "1"}))
    assert requests == [
        ("GET", "/api/auto-delete/options", {}),
        ("GET", "/api/auto-delete", {}),
        ("GET", "/api/auto-delete", {}),
        ("GET", "/api/auto-delete", {"params": {"thread_id": "123"}}),
        ("GET", "/api/auto-delete", {"params": {"thread_id": "123", "type": "group"}}),
        ("POST", "/api/auto-delete/hen", {"json": {"thread_id": "1"}}),
    ]

    for empty_ttl in (None, "", 0, 0.0, "0"):
        asyncio.run(api.thread_sendvoice("user", "1", "a.mp3", b"x", "audio/mpeg", ttl=empty_ttl))
        assert multiparts[-1] == ("sendvoice", None)
    for numeric_ttl in (60000, 60000.0, "60000.0"):
        asyncio.run(api.thread_sendvoice("user", "1", "a.mp3", b"x", "audio/mpeg", ttl=numeric_ttl))
        assert multiparts[-1] == ("sendvoice", {"ttl": 60000})
        assert type(multiparts[-1][1]["ttl"]) is int

    # Also verify real _multipart FormData serialization sends "60000" (not "60000.0") and omits ttl for 0/None
    monkeypatch.undo()
    form_requests = []

    async def capture_request(method, path, **kwargs):
        form = kwargs["data"]
        fields = {opts.get("name"): val for opts, _headers, val in form._fields}
        form_requests.append((method, path, fields))
        return {"ok": True}

    monkeypatch.setattr(api, "_request", capture_request)
    asyncio.run(api.thread_sendvoice("user", "1", "a.mp3", b"x", "audio/mpeg", ttl=60000.0))
    assert form_requests[-1][2]["ttl"] == "60000"
    for empty_ttl in (0, None):
        asyncio.run(api.thread_sendvoice("user", "1", "a.mp3", b"x", "audio/mpeg", ttl=empty_ttl))
        assert "ttl" not in form_requests[-1][2]


def test_services_yaml_and_translations_parity():
    services = yaml.safe_load((PATCH / "services.yaml").read_text(encoding="utf-8"))
    en = json.loads((PATCH / "translations/en.json").read_text(encoding="utf-8"))
    vi = json.loads((PATCH / "translations/vi.json").read_text(encoding="utf-8"))

    with_ttl = {
        k for k, v in services.items()
        if isinstance(v, dict) and "tu_xoa_sau" in (v.get("fields") or {})
    }
    assert with_ttl == EXPECTED_SEND_TTL_SERVICES
    for excluded in EXCLUDED_SEND_SERVICES:
        assert "tu_xoa_sau" not in services[excluded]["fields"]

    chat_opts = services["update_auto_delete_chat"]["fields"]["ttl"]["selector"]["select"]["options"]
    assert any(opt.get("value") == "1209600000" for opt in chat_opts)

    for svc in NEW_AUTO_DELETE_SERVICES:
        assert svc in services
        assert services[svc]["name"]
        assert services[svc]["description"]
        assert set(en["services"][svc]["fields"]) == set(services[svc]["fields"])
        assert set(vi["services"][svc]["fields"]) == set(services[svc]["fields"])
        for lang_data in (en, vi):
            assert lang_data["services"][svc]["name"]
            assert lang_data["services"][svc]["description"]
            for fkey, fval in lang_data["services"][svc]["fields"].items():
                assert fval["name"] and fval["name"] != fkey
                assert fval["description"] and fval["description"] != fkey

    for thread_svc in ("hen_xoa_tin", "quy_tac_tu_xoa", "tu_xoa_hoi_thoai"):
        fields = services[thread_svc]["fields"]
        assert "recipient" in fields
        assert fields["type"]["default"] == "user"

    assert "recipient" in services["danh_sach_tu_xoa"]["fields"]
    assert "recipient" in en["services"]["danh_sach_tu_xoa"]["fields"]
    assert "recipient" in vi["services"]["danh_sach_tu_xoa"]["fields"]

    hen_che_do = services["hen_xoa_tin"]["fields"]["che_do"]
    assert hen_che_do["default"] == "auto"
    assert [opt["value"] for opt in hen_che_do["selector"]["select"]["options"]] == [
        "auto", "hai_phia", "phia_toi", "thu_hoi",
    ]
    quy_tac_che_do = services["quy_tac_tu_xoa"]["fields"]["che_do"]
    assert quy_tac_che_do["default"] == "phia_toi"
    assert [opt["value"] for opt in quy_tac_che_do["selector"]["select"]["options"]] == [
        "phia_toi", "auto", "hai_phia", "thu_hoi",
    ]
    assert "phia_toi" in quy_tac_che_do["description"]
    assert "mặc định" in quy_tac_che_do["description"].lower()
    assert "mặc định" in vi["services"]["quy_tac_tu_xoa"]["fields"]["che_do"]["description"].lower()
    assert "Defaults to self-only" in en["services"]["quy_tac_tu_xoa"]["fields"]["che_do"]["description"]

    for ttl_svc in EXPECTED_SEND_TTL_SERVICES:
        for lang_data in (en, vi):
            assert "name" not in lang_data["services"][ttl_svc]
            assert set(lang_data["services"][ttl_svc]["fields"]) == {"tu_xoa_sau"}

    # Language hygiene checks
    en_blob = json.dumps({k: en["services"][k] for k in NEW_AUTO_DELETE_SERVICES}, ensure_ascii=False)
    vi_blob = json.dumps({k: vi["services"][k] for k in NEW_AUTO_DELETE_SERVICES}, ensure_ascii=False)
    for leaked_vi in ("giây", "hoặc", "thử hai phía", "để tắt"):
        assert leaked_vi not in en_blob
    assert "Ralo account-scoped deletion" not in vi_blob


def test_send_message_quote_tu_xoa_sau_no_ttl_pollution(env):
    calls = []

    class Api:
        async def svc(self, action, body):
            calls.append((action, body))
            return {"ok": True}

        async def thread_send(self, *args, **kwargs):
            raise AssertionError("quote path should call svc('quote_message'), not thread_send")

    defaults = {k: "off" for k in env.services.TEXT_STYLE_KEYS}
    hass = types.SimpleNamespace(data={"ralo": {"e1": types.SimpleNamespace(api=Api(), defaults=defaults)}})
    entry = {
        "name": "send_message",
        "kind": "chat",
        "action": "send_message",
        "thread": "both",
        "fields": [
            {"key": "message", "required": True},
            {"key": "quote", "required": False},
            {"key": "ttl", "required": False},
        ],
    }
    handler = env.services._make_handler(hass, entry)
    quote = {"uidFrom": "u1", "msgId": "m1", "cliMsgId": "c1", "msgType": "webchat", "ts": 1000, "content": "orig"}

    # Without ttl: tu_xoa_sau reaches svc/quote_message without setting ttl (which would pollute qmsgTTL in 1-1)
    asyncio.run(handler(types.SimpleNamespace(data={
        "thread_id": "123", "type": "user", "message": "reply", "quote": quote, "tu_xoa_sau": "2m",
    })))
    assert calls[-1][0] == "quote_message"
    assert calls[-1][1]["tu_xoa_sau"] == 120
    assert "ttl" not in calls[-1][1]

    # With HA UI default ttl=0: still does NOT send ttl
    asyncio.run(handler(types.SimpleNamespace(data={
        "thread_id": "123", "type": "user", "message": "reply", "quote": quote, "ttl": 0, "tu_xoa_sau": "2m",
    })))
    assert calls[-1][1]["tu_xoa_sau"] == 120
    assert "ttl" not in calls[-1][1]

    # With explicit ttl: keeps explicit ttl AND passes tu_xoa_sau separately
    asyncio.run(handler(types.SimpleNamespace(data={
        "thread_id": "123", "type": "user", "message": "reply", "quote": quote, "ttl": 60000, "tu_xoa_sau": "2m",
    })))
    assert calls[-1][1]["tu_xoa_sau"] == 120
    assert calls[-1][1]["ttl"] == 60000

    # Direct _do_chat with string tu_xoa_sau
    asyncio.run(env.services._do_chat(hass, Api(), entry, {
        "thread_id": "123", "type": "user", "message": "direct", "quote": quote, "tu_xoa_sau": "45s",
    }))
    assert calls[-1][1]["tu_xoa_sau"] == 45
    assert "ttl" not in calls[-1][1]

    # Invalid tu_xoa_sau or ttl raises ServiceValidationError
    for bad in ({"tu_xoa_sau": "bad"}, {"ttl": "bad"}, {"ttl": True}, {"ttl": -1}):
        with pytest.raises(env.exceptions.ServiceValidationError):
            asyncio.run(env.services._do_chat(hass, Api(), entry, {
                "thread_id": "123", "type": "user", "message": "x", "quote": quote, **bad,
            }))


def test_do_chat_send_paths_with_tu_xoa_sau(env, monkeypatch):
    calls = []

    class Api:
        async def thread_send(self, ttype, tid, msg, *args, **kwargs):
            ttl = kwargs["ttl"] if "ttl" in kwargs else args[-1]
            calls.append(("send", ttype, tid, msg, ttl))
            return {"ok": True}

        async def thread_sendlink(self, ttype, tid, link, msg, recall_after, thumb, ttl):
            calls.append(("sendlink", ttype, tid, link, ttl))
            return {"ok": True}

        async def thread_sendfile(self, ttype, tid, fn, data, mime, kind, recall_after, fields=None, extra_files=None):
            calls.append(("sendfile", ttype, tid, fn, kind, fields))
            return {"ok": True}

    api = Api()
    defaults = {k: "off" for k in env.services.TEXT_STYLE_KEYS}
    hass = types.SimpleNamespace(data={"ralo": {"e1": types.SimpleNamespace(api=api, defaults=defaults)}})

    async def fake_read_source(_hass, src):
        if src.endswith(".mp4"):
            return ("clip.mp4", b"vid", "video/mp4")
        if src.endswith(".pdf"):
            return ("doc.pdf", b"pdf", "application/pdf")
        return ("pic.jpg", b"jpg", "image/jpeg")

    monkeypatch.setattr(env.services, "_read_source", fake_read_source)
    monkeypatch.setattr(env.services, "album_plan", lambda items, _ts: [None for _ in items])

    def make_entry(name, fields):
        return {
            "name": name,
            "kind": "chat",
            "action": name,
            "thread": "both",
            "fields": [{"key": k, "required": False} for k in fields],
        }

    # 1. send_message (no quote)
    h = env.services._make_handler(hass, make_entry("send_message", ("message",)))
    asyncio.run(h(types.SimpleNamespace(data={"thread_id": "10", "message": "hello", "tu_xoa_sau": "2m"})))
    assert calls[-1] == ("send", "user", "10", "hello", 120000)

    # 2. send_link
    h = env.services._make_handler(hass, make_entry("send_link", ("link", "message")))
    asyncio.run(h(types.SimpleNamespace(data={"thread_id": "10", "link": "https://example.com", "tu_xoa_sau": "90s"})))
    assert calls[-1] == ("sendlink", "user", "10", "https://example.com", 90000)

    # 3. send_file (with caption -> sends caption text first AND file, both with ttl)
    h = env.services._make_handler(hass, make_entry("send_file", ("file", "message")))
    asyncio.run(h(types.SimpleNamespace(data={"thread_id": "10", "file": "/tmp/doc.pdf", "message": "cap", "tu_xoa_sau": "1m"})))
    assert calls[-2] == ("send", "user", "10", "cap", 60000)
    assert calls[-1] == ("sendfile", "user", "10", "doc.pdf", "file", {"ttl": 60000})

    # 4. send_image & send_image_to_user & send_images_to_group
    for img_svc in ("send_image", "send_image_to_user"):
        h = env.services._make_handler(hass, make_entry(img_svc, ("file",)))
        asyncio.run(h(types.SimpleNamespace(data={"thread_id": "10", "file": "/tmp/pic.jpg", "tu_xoa_sau": "30s"})))
        assert calls[-1] == ("sendfile", "user", "10", "pic.jpg", "photo", {"ttl": 30000})

    h = env.services._make_handler(hass, make_entry("send_images_to_group", ("files",)))
    asyncio.run(h(types.SimpleNamespace(data={"thread_id": "99", "files": "/tmp/a.jpg,/tmp/b.jpg", "tu_xoa_sau": "45s"})))
    assert calls[-2] == ("sendfile", "group", "99", "pic.jpg", "photo", {"ttl": 45000})
    assert calls[-1] == ("sendfile", "group", "99", "pic.jpg", "photo", {"ttl": 45000})

    # 5. send_video
    h = env.services._make_handler(hass, make_entry("send_video", ("file", "message")))
    asyncio.run(h(types.SimpleNamespace(data={"thread_id": "10", "file": "/tmp/clip.mp4", "message": "watch", "tu_xoa_sau": "5m"})))
    assert calls[-1] == ("sendfile", "user", "10", "clip.mp4", "file", {"ttl": 300000, "desc": "watch"})


def test_large_ttl_precision_and_ttl_ms_validation(env, monkeypatch):
    max_secs = env.auto._MAX_SECONDS
    expected_ms = max_secs * 1000
    # Confirm float would have corrupted this value
    assert int(float(expected_ms)) != expected_ms

    assert env.api.ttl_ms(expected_ms) == expected_ms
    assert type(env.api.ttl_ms(expected_ms)) is int
    assert env.api.ttl_ms(str(expected_ms)) == expected_ms
    assert env.auto.ttl_ms is env.api.ttl_ms

    for empty in (None, "", "   ", 0, 0.0, "0", "0.0"):
        assert env.api.ttl_ms(empty) is None

    for bad in (True, False, -1, -0.5, "-1", "-0.1", float("nan"), float("inf"), float("-inf"), "nan", "inf", "abc", "1_000", []):
        with pytest.raises(ValueError):
            env.api.ttl_ms(bad)

    api = env.api.ZaloCallApi(None, "http://ralo.invalid", "u", "p")
    requests = []

    async def fake_request(method, path, **kwargs):
        requests.append((method, path, kwargs))
        return {"ok": True}

    monkeypatch.setattr(api, "_request", fake_request)

    asyncio.run(api.thread_send("user", "1", "hi", ttl=expected_ms))
    assert requests[-1][2]["json"]["ttl"] == expected_ms
    assert type(requests[-1][2]["json"]["ttl"]) is int

    asyncio.run(api.thread_sendlink("user", "1", "https://example.com", ttl=str(expected_ms)))
    assert requests[-1][2]["json"]["ttl"] == expected_ms
    assert type(requests[-1][2]["json"]["ttl"]) is int

    asyncio.run(api.thread_sendvoice("user", "1", "a.mp3", b"x", "audio/mpeg", ttl=expected_ms))
    voice_fields = {opts.get("name"): val for opts, _headers, val in requests[-1][2]["data"]._fields}
    assert voice_fields["ttl"] == str(expected_ms)

    # Full handler path for send_message with large tu_xoa_sau near _MAX_SECONDS
    defaults = {k: "off" for k in env.services.TEXT_STYLE_KEYS}
    hass = types.SimpleNamespace(data={"ralo": {"e1": types.SimpleNamespace(api=api, defaults=defaults)}})
    entry = {
        "name": "send_message",
        "kind": "chat",
        "action": "send_message",
        "thread": "both",
        "fields": [{"key": "message", "required": True}],
    }
    handler = env.services._make_handler(hass, entry)
    asyncio.run(handler(types.SimpleNamespace(data={"thread_id": "1", "message": "hi", "tu_xoa_sau": max_secs})))
    assert requests[-1][2]["json"]["ttl"] == expected_ms

    # Invalid ttl in services.py maps ValueError -> ServiceValidationError
    for bad in (True, -5, "nan", "invalid"):
        with pytest.raises(env.exceptions.ServiceValidationError):
            asyncio.run(env.services._do_chat(hass, api, entry, {"thread_id": "1", "message": "hi", "ttl": bad}))


def test_auto_delete_float_and_empty_str_rejection(env):
    registered = {}
    hass = types.SimpleNamespace(
        services=types.SimpleNamespace(
            async_register=lambda d, n, f, **kw: registered.update({n: (f, kw)})
        )
    )
    env.auto.async_register_auto_delete_services(hass, lambda *_: (None, None))

    # Float rejection on ngay
    ngay_schema = registered["tu_xoa_hoi_thoai"][1]["schema"]
    for bad_ngay in (1.9, 0.9, 7.0, "1.9", True, False):
        with pytest.raises(vol.Invalid):
            ngay_schema({"thread_id": "123", "ngay": bad_ngay})

    # Float rejection on id
    id_schema = registered["huy_hen_xoa_tin"][1]["schema"]
    for bad_id in (1.9, 0.9, 1.0, "1.9", True, False):
        with pytest.raises(vol.Invalid):
            id_schema({"id": bad_id})

    # Empty/whitespace rejection on thread_id across all thread services
    for svc_name, extra in (
        ("hen_xoa_tin", {"message_id": "m1", "sau": "10s"}),
        ("quy_tac_tu_xoa", {"giu_toi_da": "1d"}),
        ("tu_xoa_hoi_thoai", {"ngay": 7}),
    ):
        schema = registered[svc_name][1]["schema"]
        for bad_tid in ("", "   ", None):
            with pytest.raises(vol.Invalid):
                schema({"thread_id": bad_tid, **extra})
        validated = schema({"thread_id": "  12345  ", **extra})
        assert validated["thread_id"] == "12345"

    # Empty/whitespace rejection on message_id
    hen_schema = registered["hen_xoa_tin"][1]["schema"]
    for bad_mid in ("", "   ", None):
        with pytest.raises(vol.Invalid):
            hen_schema({"thread_id": "123", "message_id": bad_mid, "sau": "10s"})
    assert hen_schema({"thread_id": "123", "message_id": "  m9  ", "sau": "10s"})["message_id"] == "m9"


def test_danh_sach_tu_xoa_filtering_recipient_and_remaining_seconds(env, monkeypatch):
    registered = {}
    calls = []
    raw_response = {
        "jobs": [
            {"id": 1, "status": "pending", "at": 1025.2},
            {"id": 2, "status": "pending", "at": 990.0},
            {"id": 3, "status": "done", "at": 1500.0},
            {"id": 4, "status": "cancelled", "at": 1500.0},
            {"id": 5, "status": "pending", "at": None},
        ],
        "rules": [{"thread_id": "123"}],
    }

    class Api:
        async def auto_delete_options(self):
            return {}

        async def auto_delete_list(self, thread_id=None, thread_type=None):
            calls.append((thread_id, thread_type))
            return raw_response

        async def auto_delete_action(self, action, payload):
            return {}

        async def svc(self, action, body):
            return {}

    hass = types.SimpleNamespace(
        states=types.SimpleNamespace(
            get=lambda eid: types.SimpleNamespace(
                attributes={"thread_id": "888888", "type": "group"}
            ) if eid == "notify.ralo_team" else None
        ),
        services=types.SimpleNamespace(
            async_register=lambda d, n, f, **kw: registered.update({n: (f, kw)})
        ),
    )

    def register_with_recipient(domain, name, handler, schema=None, **kw):
        wrapped = env.services._with_recipient(hass, schema) if schema is not None else None
        hass.services.async_register(domain, name, handler, schema=wrapped, **kw)

    monkeypatch.setattr(env.auto.time, "time", lambda: 1000.0)
    env.auto.async_register_auto_delete_services(hass, lambda *_: (None, Api()), register_with_recipient)

    fn, meta = registered["danh_sach_tu_xoa"]
    schema = meta["schema"]

    # Numeric thread_id + type=1 -> ("12345", "group")
    res = asyncio.run(fn(types.SimpleNamespace(data=schema({"thread_id": 12345, "type": 1}))))
    assert calls[-1] == ("12345", "group")

    # String thread_id + omitted type -> ("67890", "user")
    asyncio.run(fn(types.SimpleNamespace(data=schema({"thread_id": " 67890 "}))))
    assert calls[-1] == ("67890", "user")

    # Blank thread_id & blank type treated as unfiltered 0-arg call
    asyncio.run(fn(types.SimpleNamespace(data=schema({"thread_id": "   ", "type": ""}))))
    assert calls[-1] == (None, None)

    # Recipient resolution via _with_recipient (omitted, blank, and whitespace-only thread_id/type)
    asyncio.run(fn(types.SimpleNamespace(data=schema({"recipient": "notify.ralo_team"}))))
    assert calls[-1] == ("888888", "group")
    asyncio.run(fn(types.SimpleNamespace(data=schema({"recipient": "notify.ralo_team", "thread_id": "", "type": ""}))))
    assert calls[-1] == ("888888", "group")

    # Blank or whitespace-only recipient + blank thread_id/type -> unfiltered (None, None)
    asyncio.run(fn(types.SimpleNamespace(data=schema({"recipient": "", "thread_id": "", "type": ""}))))
    assert calls[-1] == (None, None)
    asyncio.run(fn(types.SimpleNamespace(data=schema({"recipient": "   ", "thread_id": "  ", "type": None}))))
    assert calls[-1] == (None, None)

    # Explicit non-empty thread_id / type takes precedence over recipient
    asyncio.run(fn(types.SimpleNamespace(data=schema({"recipient": "notify.ralo_team", "thread_id": "111222", "type": "user"}))))
    assert calls[-1] == ("111222", "user")
    asyncio.run(fn(types.SimpleNamespace(data=schema({"recipient": "notify.ralo_team", "thread_id": "111222", "type": ""}))))
    assert calls[-1] == ("111222", "group")
    asyncio.run(fn(types.SimpleNamespace(data=schema({"recipient": "notify.ralo_team", "thread_id": "", "type": "user"}))))
    assert calls[-1] == ("888888", "user")

    # Error when type is provided without thread_id
    with pytest.raises(env.exceptions.ServiceValidationError, match="Cần nhập thread_id khi lọc theo type"):
        asyncio.run(fn(types.SimpleNamespace(data=schema({"type": "group"}))))
    with pytest.raises(env.exceptions.ServiceValidationError, match="Cần nhập thread_id khi lọc theo type"):
        asyncio.run(fn(types.SimpleNamespace(data=schema({"thread_id": "  ", "type": 0}))))

    # con_lai_giay values and input immutability
    assert [j["con_lai_giay"] for j in res["jobs"]] == [26, 0, 0, 0, 0]
    assert res["jobs"][0]["con_lai_giay"] > 0
    assert res is not raw_response
    assert res["jobs"] is not raw_response["jobs"]
    assert all("con_lai_giay" not in job for job in raw_response["jobs"])
