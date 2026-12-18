"""Timeline services: bounded media acquisition and account-scoped posting."""
from __future__ import annotations

import asyncio
from pathlib import Path
from urllib.parse import urlsplit

import aiohttp
import voluptuous as vol
from homeassistant.core import SupportsResponse
from homeassistant.exceptions import HomeAssistantError, ServiceValidationError
from homeassistant.helpers import config_validation as cv
from homeassistant.helpers.aiohttp_client import async_get_clientsession

from .api import ZaloCallError
from .const import DOMAIN

MAX_IMAGE = 15 * 1024 * 1024
MAX_VIDEO = 100 * 1024 * 1024
MAX_ALBUM_PHOTOS = 20
IMAGE_KEYS = ("image_path", "image_url", "image_entity", "media_content_id")
ALBUM_KEYS = ("image_paths", "image_urls")
VIDEO_KEYS = ("video_path", "video_url", "video_media_content_id")


def _invalid(key):
    return ServiceValidationError(translation_domain=DOMAIN, translation_key=key)


async def _download(
    hass,
    url,
    *,
    max_bytes=None,
    timeout_seconds=30,
    url_error="timeline_image_url",
    size_error="timeline_image_size",
):
    parsed = urlsplit(url)
    if parsed.scheme.lower() not in ("http", "https") or not parsed.netloc:
        raise _invalid(url_error)
    limit = MAX_IMAGE if max_bytes is None else max_bytes
    async with async_get_clientsession(hass).get(
        url, timeout=aiohttp.ClientTimeout(total=timeout_seconds)
    ) as response:
        response.raise_for_status()
        if response.content_length is not None and response.content_length > limit:
            raise _invalid(size_error)
        data = bytearray()
        async for chunk in response.content.iter_chunked(65536):
            data.extend(chunk)
            if len(data) > limit:
                raise _invalid(size_error)
        return bytes(data)


async def _read_local(hass, source, max_bytes, path_error, size_error):
    def read():
        # Resolve symlinks before checking HA's allowlist and opening.
        path = str(Path(source).resolve())
        if not hass.config.is_allowed_path(path):
            raise _invalid(path_error)
        with open(path, "rb") as stream:
            return stream.read(max_bytes + 1)

    blob = await hass.async_add_executor_job(read)
    if not blob or len(blob) > max_bytes:
        raise _invalid(size_error)
    return blob


async def _resolve_media_url(hass, source, media_error):
    from homeassistant.components import media_source
    from homeassistant.components.media_player import async_process_play_media_url

    if not source.startswith("media-source://"):
        raise _invalid(media_error)
    media = await media_source.async_resolve_media(hass, source, None)
    return async_process_play_media_url(hass, media.url)


async def _image(hass, data):
    keys = [key for key in IMAGE_KEYS if key in data]
    if len(keys) > 1:
        raise _invalid("timeline_image_conflict")
    if not keys:
        return None
    key = keys[0]
    source = data[key]
    async with asyncio.timeout(30):
        if key == "image_path":
            image = await _read_local(
                hass, source, MAX_IMAGE, "timeline_image_path", "timeline_image_size"
            )
        elif key == "image_entity":
            from homeassistant.components.camera import async_get_image

            if not source.startswith("camera."):
                raise _invalid("timeline_image_camera")
            image = (await async_get_image(hass, source, timeout=30)).content
        else:
            if key == "media_content_id":
                source = await _resolve_media_url(hass, source, "timeline_image_media")
            image = await _download(hass, source)
    if not image or len(image) > MAX_IMAGE:
        raise _invalid("timeline_image_size")
    return image


async def _album(hass, data):
    keys = [key for key in ALBUM_KEYS if key in data]
    if not keys:
        return None
    if len(keys) > 1:
        raise _invalid("timeline_media_conflict")
    key = keys[0]
    sources = data[key]
    if not (2 <= len(sources) <= MAX_ALBUM_PHOTOS):
        raise _invalid("timeline_album_count")
    files = []
    for index, source in enumerate(sources):
        async with asyncio.timeout(30):
            if key == "image_paths":
                blob = await _read_local(
                    hass, source, MAX_IMAGE, "timeline_image_path", "timeline_image_size"
                )
            else:
                blob = await _download(hass, source)
                if not blob or len(blob) > MAX_IMAGE:
                    raise _invalid("timeline_image_size")
        files.append((f"file_{index}", blob, f"photo_{index}.jpg", "application/octet-stream"))
    return files


async def _video(hass, data):
    keys = [key for key in VIDEO_KEYS if key in data]
    if not keys:
        return None
    if len(keys) > 1:
        raise _invalid("timeline_media_conflict")
    key = keys[0]
    source = data[key]
    async with asyncio.timeout(60):
        if key == "video_path":
            blob = await _read_local(
                hass, source, MAX_VIDEO, "timeline_video_path", "timeline_video_size"
            )
        else:
            if key == "video_media_content_id":
                source = await _resolve_media_url(hass, source, "timeline_video_media")
            blob = await _download(
                hass,
                source,
                max_bytes=MAX_VIDEO,
                timeout_seconds=60,
                url_error="timeline_video_url",
                size_error="timeline_video_size",
            )
            if not blob or len(blob) > MAX_VIDEO:
                raise _invalid("timeline_video_size")
    return [("video", blob, "timeline-video.mp4", "video/mp4")]


def async_register_timeline_services(hass, api_for_call):
    account_schema = {
        vol.Optional("account"): cv.string,
        vol.Optional("entry_id"): cv.string,
    }

    def api(call):
        wanted = call.data.get("account")
        if not wanted:
            return api_for_call(hass, call)[1]
        for entry_id, runtime in hass.data.get(DOMAIN, {}).items():
            candidate = getattr(runtime, "api", None)
            if candidate is not None and wanted in (entry_id, candidate.account):
                if call.data.get("entry_id") and call.data["entry_id"] != entry_id:
                    raise _invalid("timeline_account")
                return candidate
        raise _invalid("timeline_account")

    async def options(call):
        try:
            return await api(call).timeline_post_options()
        except ZaloCallError as err:
            raise HomeAssistantError(str(err)) from err

    async def post(call):
        client = api(call)
        data = call.data
        body = {"text": data.get("message", ""), "privacy": data["privacy"]}
        for key in ("typo_preset", "tags", "location", "checkin"):
            if key in data:
                body[key] = data[key]

        has_image = any(key in data for key in IMAGE_KEYS)
        has_album = any(key in data for key in ALBUM_KEYS)
        has_video = any(key in data for key in VIDEO_KEYS)
        has_sticker = "sticker_id" in data
        has_link = "link_url" in data
        if sum((has_image, has_album, has_video, has_sticker, has_link)) > 1:
            raise _invalid("timeline_media_conflict")

        image = None
        files = None
        try:
            if has_album:
                files = await _album(hass, data)
                body["type"] = "album"
            elif has_video:
                files = await _video(hass, data)
                body["type"] = "video"
            elif has_sticker:
                body["type"] = "sticker"
                body["sticker_id"] = int(data["sticker_id"])
            elif has_link:
                link_url = data["link_url"].strip()
                parsed = urlsplit(link_url)
                if parsed.scheme.lower() not in ("http", "https") or not parsed.netloc:
                    raise _invalid("timeline_link_url")
                body["type"] = "link"
                body["link_url"] = link_url
            else:
                image = await _image(hass, data)
                if image is not None:
                    body["type"] = "photo"

            if body.get("type") in ("photo", "album", "video", "sticker", "link") and (
                "typo_preset" in body or body.get("checkin")
            ):
                raise _invalid("timeline_photo_options")

            if "song_id" in data:
                song_id = data["song_id"].strip()
                if not song_id:
                    raise _invalid("timeline_song_id")
                if body.get("type") not in ("photo", "album"):
                    raise _invalid("timeline_song_requires_photo")
                body["song"] = {
                    "id": song_id,
                    "enable_lyric": bool(data.get("song_enable_lyric", False)),
                }

            if files is not None:
                result = await client.timeline_post(body, files=files)
            else:
                result = await client.timeline_post(body, image)
        except (ZaloCallError, aiohttp.ClientError, OSError, TimeoutError) as err:
            raise HomeAssistantError(str(err)) from err
        return {**result, "fid": result.get("feed_id")}

    schema = {
        **account_schema,
        vol.Optional("message", default=""): cv.string,
        vol.Optional("privacy", default="only_me"): vol.In(("only_me", "friends")),
        vol.Optional("typo_preset"): cv.string,
        vol.Optional("tags"): [vol.All(vol.Coerce(int), vol.Range(min=1, max=2147483647))],
        vol.Optional("location"): vol.Schema({
            vol.Required("latitude"): vol.All(vol.Coerce(float), vol.Range(min=-90, max=90)),
            vol.Required("longitude"): vol.All(vol.Coerce(float), vol.Range(min=-180, max=180)),
            vol.Required("name"): cv.string,
        }),
        vol.Optional("checkin"): cv.boolean,
        **{vol.Optional(key): cv.string for key in IMAGE_KEYS},
        vol.Optional("image_paths"): [cv.string],
        vol.Optional("image_urls"): [cv.string],
        **{vol.Optional(key): cv.string for key in VIDEO_KEYS},
        vol.Optional("sticker_id"): vol.All(vol.Coerce(int), vol.Range(min=1, max=2147483647)),
        vol.Optional("link_url"): cv.string,
        vol.Optional("song_id"): cv.string,
        vol.Optional("song_enable_lyric"): cv.boolean,
    }
    hass.services.async_register(
        DOMAIN,
        "timeline_post",
        post,
        schema=vol.Schema(schema),
        supports_response=SupportsResponse.OPTIONAL,
    )
    hass.services.async_register(
        DOMAIN,
        "timeline_post_options",
        options,
        schema=vol.Schema(account_schema),
        supports_response=SupportsResponse.ONLY,
    )
