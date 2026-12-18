"""Account-scoped backup services; app API owns scheduling and secrets."""
import voluptuous as vol
from homeassistant.core import SupportsResponse
from homeassistant.exceptions import HomeAssistantError
from homeassistant.helpers import config_validation as cv
from .api import ZaloCallError
from .const import DOMAIN


def async_register_backup_services(hass, api_for_call):
    common = {vol.Optional("entry_id"): cv.string, vol.Optional("account"): cv.string}

    def client(call):
        api = api_for_call(hass, call)[1]
        if call.data.get("account") and call.data["account"] != api.account:
            raise HomeAssistantError("backup_account")
        return api

    async def backup(call):
        try:
            return await client(call).backup_now(call.data.get("drive", False))
        except ZaloCallError as err:
            raise HomeAssistantError(str(err)) from err

    async def sync(call):
        try:
            body = {k: call.data[k] for k in ("enabled", "interval_minutes") if k in call.data}
            api = client(call)
            if body:
                await api.drive_config(body)
            if call.data.get("run_now", not body):
                return await api.drive_sync()
            return await api.drive_status()
        except ZaloCallError as err:
            raise HomeAssistantError(str(err)) from err

    async def restore(call):
        if not call.data.get("confirm"):
            raise HomeAssistantError("drive_restore_confirm")
        try:
            return await client(call).drive_restore(call.data["backup_id"], call.data.get("password", ""))
        except ZaloCallError as err:
            raise HomeAssistantError(str(err)) from err

    async def sync_now(call):
        try:
            return await client(call).drive_sync()
        except ZaloCallError as err:
            raise HomeAssistantError(str(err)) from err

    hass.services.async_register(DOMAIN, "dong_bo_drive_ngay", sync_now,
        schema=vol.Schema(common), supports_response=SupportsResponse.OPTIONAL)
    hass.services.async_register(DOMAIN, "khoi_phuc_drive", restore,
        schema=vol.Schema({**common, vol.Required("backup_id"): cv.string,
            vol.Required("confirm"): cv.boolean, vol.Optional("password"): cv.string}),
        supports_response=SupportsResponse.OPTIONAL)
    hass.services.async_register(DOMAIN, "sao_luu_ngay", backup,
        schema=vol.Schema({**common, vol.Optional("drive", default=False): cv.boolean}), supports_response=SupportsResponse.OPTIONAL)
    hass.services.async_register(DOMAIN, "dong_bo_drive", sync,
        schema=vol.Schema({**common, vol.Optional("enabled"): cv.boolean,
            vol.Optional("interval_minutes"): vol.All(vol.Coerce(int), vol.Range(min=1, max=1440)),
            vol.Optional("run_now"): cv.boolean}), supports_response=SupportsResponse.OPTIONAL)
