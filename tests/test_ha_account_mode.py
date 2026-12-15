"""Account-mode API and service regression tests, without a running HA instance."""
import ast
import importlib.util
from pathlib import Path
from types import SimpleNamespace
import unittest

import voluptuous as vol

PATCH = Path(__file__).resolve().parents[1] / "ha-patch/custom_components/ralo"
spec = importlib.util.spec_from_file_location("ralo_mode_api", PATCH / "api.py")
api_module = importlib.util.module_from_spec(spec)
spec.loader.exec_module(api_module)


class AccountModeTests(unittest.IsolatedAsyncioTestCase):
    async def asyncSetUp(self):
        self.calls = []
        self.api = api_module.ZaloCallApi(None, "http://example.invalid", "u", "p")

        async def request(*args, **kwargs):
            self.calls.append((args, kwargs))
            return {"ok": True}

        self.api._request = request

    async def test_api_accepts_all_three_modes_and_preserves_ack_and_uid(self):
        for mode in ("pc", "web", "mobile"):
            with self.subTest(mode=mode):
                self.assertEqual(await self.api.set_account_mode("a/b", mode, True), {"ok": True})
                self.assertEqual(self.calls[-1], (("POST", "/api/account/a%2Fb/mode"),
                                                 {"json": {"mode": mode, "risk_ack": True}}))

    async def test_api_rejects_legacy_and_unknown_modes_before_http(self):
        for mode in ("both", "", "WEB", "unknown"):
            with self.assertRaises(api_module.ZaloCallError) as caught:
                await self.api.set_account_mode("1", mode)
            self.assertEqual(caught.exception.status, 400)
        self.assertEqual(self.calls, [])

    async def test_web_service_reaches_http_through_real_api(self):
        # Execute the actual registration prefix, stopping before unrelated services
        # whose modules are supplied by the installed HA integration, not this patch.
        tree = ast.parse((PATCH / "services.py").read_text())
        register = next(n for n in tree.body if isinstance(n, ast.AsyncFunctionDef)
                        and n.name == "async_register_services")
        register.body = register.body[:next(i for i, n in enumerate(register.body)
                                            if isinstance(n, ast.ImportFrom))]
        registered = {}

        def capture(domain, name, handler, **kwargs):
            registered[name] = (handler, kwargs["schema"])

        ns = {"HomeAssistant": object, "ServiceCall": object, "Any": object,
              "Callable": object, "DOMAIN": "ralo", "vol": vol,
              "cv": SimpleNamespace(string=str, boolean=bool),
              "SupportsResponse": SimpleNamespace(OPTIONAL="optional"),
              "ZaloCallError": api_module.ZaloCallError, "HomeAssistantError": RuntimeError,
              "_api": lambda *_: (None, self.api)}
        exec(compile(ast.Module(body=[register], type_ignores=[]), "services.py", "exec"), ns)
        hass = SimpleNamespace(services=SimpleNamespace(async_register=capture))
        await ns["async_register_services"](hass)
        handler, schema = registered["dat_che_do_tai_khoan"]
        self.assertEqual(await handler(SimpleNamespace(data=schema({"uid": "123", "mode": "web"}))),
                         {"ok": True})
        self.assertEqual(self.calls, [(("POST", "/api/account/123/mode"),
                                      {"json": {"mode": "web", "risk_ack": False}})])


if __name__ == "__main__":
    unittest.main()
