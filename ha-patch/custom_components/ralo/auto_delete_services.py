"""Account-scoped Ralo deletion services; all decisions run in the Rust server."""
from __future__ import annotations

import math
import re
import time
from typing import Any, Callable

import voluptuous as vol
from homeassistant.core import SupportsResponse
from homeassistant.exceptions import HomeAssistantError, ServiceValidationError
from homeassistant.helpers import config_validation as cv

from .api import ZaloCallError, ttl_ms
from .compat import normalize_thread_type
from .const import DOMAIN

__all__ = [
    "AUTO_DELETE_SERVICES",
    "async_register_auto_delete_services",
    "seconds",
    "timestamp",
    "ttl_ms",
]

_MAX_SECONDS = (2**64 - 1) // 1000
_UNIT_MULTIPLIERS = {"": 1, "s": 1, "m": 60, "h": 3600, "d": 86400}
_MODES = ("auto", "hai_phia", "phia_toi", "thu_hoi")
_CONVERSATION_DAYS = (0, 1, 7, 14)


def _is_absent(value: Any) -> bool:
    return value is None or (isinstance(value, str) and not value.strip())


def seconds(value: Any) -> int:
    """Parse non-negative seconds or integer+unit (s/m/h/d, case-insensitive)."""
    if isinstance(value, bool) or value is None:
        raise vol.Invalid("Duration must be seconds or 90s/15m/2h/3d")
    raw = str(value).strip()
    if not raw:
        raise vol.Invalid("Duration must be seconds or 90s/15m/2h/3d")
    match = re.fullmatch(r"([0-9]+)([sSmMhHdD]?)", raw)
    if not match:
        raise vol.Invalid("Duration must be seconds or 90s/15m/2h/3d")
    result = int(match[1]) * _UNIT_MULTIPLIERS[match[2].lower()]
    if result > _MAX_SECONDS:
        raise vol.Invalid("Duration overflow")
    return result


def timestamp(value: Any) -> float:
    """Parse a finite, non-negative Unix timestamp in seconds."""
    if isinstance(value, bool) or value is None:
        raise vol.Invalid("Timestamp must be a finite non-negative number")
    try:
        val = float(value)
    except (TypeError, ValueError) as err:
        raise vol.Invalid("Timestamp must be a finite non-negative number") from err
    if not math.isfinite(val) or val < 0:
        raise vol.Invalid("Timestamp must be a finite non-negative number")
    return val


def _optional(validator: Callable[[Any], Any]) -> Callable[[Any], Any]:
    return lambda value: None if _is_absent(value) else validator(value)


def _thread_type(value: Any) -> str:
    try:
        return normalize_thread_type(value)
    except ValueError as err:
        raise vol.Invalid(str(err)) from err


def _non_bool_int(validator: Any) -> Callable[[Any], int]:
    def check(value: Any) -> int:
        if isinstance(value, (bool, float)):
            raise vol.Invalid("Value must be an integer")
        return validator(value)
    return check


def _non_empty_str(value: Any) -> str:
    s = cv.string(value).strip()
    if not s:
        raise vol.Invalid("Value must not be empty")
    return s


def _annotate_remaining_seconds(res: Any, now: float | None = None) -> Any:
    if not isinstance(res, dict) or not isinstance(res.get("jobs"), list):
        return res
    now_ts = time.time() if now is None else float(now)
    jobs: list[Any] = []
    for item in res["jobs"]:
        if not isinstance(item, dict):
            jobs.append(item)
            continue
        job = dict(item)
        if job.get("status") == "pending":
            at = job.get("at")
            if isinstance(at, (int, float)) and not isinstance(at, bool) and math.isfinite(at):
                rem = max(0, int(math.ceil(at - now_ts)))
            else:
                rem = 0
        else:
            rem = 0
        job["con_lai_giay"] = rem
        jobs.append(job)
    return {**res, "jobs": jobs}


def async_register_auto_delete_services(hass, api_for_call, register_fn=None):
    """Register all Ralo auto-delete services."""
    register = register_fn or hass.services.async_register
    account = {vol.Optional("entry_id"): cv.string}
    thread = {
        **account,
        vol.Required("thread_id"): _non_empty_str,
        vol.Optional("type", default="user"): _thread_type,
    }

    def handler(action: str):
        async def run(call):
            api = api_for_call(hass, call)[1]
            data = {k: v for k, v in call.data.items() if k != "entry_id"}
            if action == "hen":
                for opt_key in ("luc", "sau"):
                    if _is_absent(data.get(opt_key)):
                        data.pop(opt_key, None)
                if ("luc" in data) == ("sau" in data):
                    raise ServiceValidationError("Chỉ chọn một trong luc hoặc sau")
            elif action == "list":
                tid = None if _is_absent(data.get("thread_id")) else data.get("thread_id")
                ttype = None if _is_absent(data.get("type")) else data.get("type")
                if tid is None and ttype is not None:
                    raise ServiceValidationError("Cần nhập thread_id khi lọc theo type")
            try:
                if action == "options":
                    res = await api.auto_delete_options()
                elif action == "list":
                    if tid is not None:
                        res = await api.auto_delete_list(thread_id=tid, thread_type=ttype or "user")
                    else:
                        res = await api.auto_delete_list()
                    res = _annotate_remaining_seconds(res)
                elif action == "conversation":
                    days = data.pop("ngay")
                    res = await api.svc(
                        "update_auto_delete_chat",
                        {**data, "ttl": days * 86400000},
                    )
                elif action == "huy":
                    res = await api.auto_delete_action("huy", {"id": data["id"]})
                else:
                    res = await api.auto_delete_action(action, data)
                return res if isinstance(res, dict) else {"result": res}
            except ZaloCallError as err:
                raise HomeAssistantError(str(err)) from err
        return run

    specs = {
        "hen_xoa_tin": (
            "hen",
            {
                **thread,
                vol.Required("message_id"): _non_empty_str,
                vol.Optional("luc"): _optional(timestamp),
                vol.Optional("sau"): _optional(seconds),
                vol.Optional("che_do", default="auto"): vol.In(list(_MODES)),
            },
            SupportsResponse.OPTIONAL,
        ),
        "quy_tac_tu_xoa": (
            "quy_tac",
            {
                **thread,
                vol.Required("giu_toi_da"): seconds,
                vol.Optional("che_do", default="phia_toi"): vol.In(list(_MODES)),
            },
            SupportsResponse.OPTIONAL,
        ),
        "tu_xoa_hoi_thoai": (
            "conversation",
            {
                **thread,
                vol.Required("ngay"): _non_bool_int(
                    vol.All(vol.Coerce(int), vol.In(list(_CONVERSATION_DAYS)))
                ),
            },
            SupportsResponse.OPTIONAL,
        ),
        "tu_xoa_lua_chon": ("options", account, SupportsResponse.ONLY),
        "danh_sach_tu_xoa": (
            "list",
            {
                **account,
                vol.Optional("thread_id"): _optional(_non_empty_str),
                vol.Optional("type"): _optional(_thread_type),
            },
            SupportsResponse.ONLY,
        ),
        "huy_hen_xoa_tin": (
            "huy",
            {
                **account,
                vol.Required("id"): _non_bool_int(
                    vol.All(vol.Coerce(int), vol.Range(min=1))
                ),
            },
            SupportsResponse.OPTIONAL,
        ),
    }
    for name, (action, schema, supports_response) in specs.items():
        register(
            DOMAIN,
            name,
            handler(action),
            schema=vol.Schema(schema),
            supports_response=supports_response,
        )
