#!/usr/bin/env python3
"""Live verification script for safe read-only Ralo services (/api/svc/{action})."""

from __future__ import annotations

import argparse
from datetime import datetime, timezone
import http.client
import json
import os
from pathlib import Path
import re
import sys
import time
from typing import Any, Mapping, Sequence
import urllib.error
import urllib.parse
import urllib.request

DEFAULT_RALO_URL = "http://127.0.0.1:8095"
DEFAULT_DELAY = 0.25
DEFAULT_TIMEOUT = 15.0
DEFAULT_CATALOG_PATH = Path(__file__).resolve().parents[1] / "src" / "rest" / "svc_catalog.json"

# Explicit allowlist of read-only actions from the 325-service catalog.
# Note: `parse_link` is intentionally excluded because it triggers outbound URL fetching.
READ_ONLY_ACTIONS: frozenset[str] = frozenset(
    {
        "analyse_group",
        "check_quota_community_member",
        "convert_o_a_ids",
        "decrypt_gids",
        "encrypt_gids",
        "fetch_account_info",
        "fetch_important",
        "find_user",
        "find_user_by_username",
        "get_a_i_sticker_list",
        "get_alias_list",
        "get_alias_list_v2",
        "get_archived_chat_list",
        "get_auto_delete_chat",
        "get_auto_reply_list",
        "get_avatar_list",
        "get_avatar_url_profile",
        "get_backup_msg_info",
        "get_biz_account",
        "get_block_friends",
        "get_block_list",
        "get_block_sharing_conversations",
        "get_catalog_list",
        "get_close_friends",
        "get_cloud_download_urls",
        "get_cloud_info",
        "get_cloud_settings",
        "get_cloud_upload_url",
        "get_cloud_viewer_key",
        "get_context",
        "get_conv_offline_messages",
        "get_conversation_media",
        "get_cookie",
        "get_cross_db_info",
        "get_default_guggy_gifs",
        "get_direct_message_status",
        "get_e2ee_group_list",
        "get_emoji_status_config",
        "get_enterprise_profiles",
        "get_extra_friend_info",
        "get_extra_group_info",
        "get_family_profile",
        "get_family_usage",
        "get_family_viewer_key",
        "get_friend_board_list",
        "get_friend_onlines",
        "get_friend_recommendations",
        "get_friend_recommends",
        "get_friend_request_status",
        "get_friends_active_p_c_web",
        "get_friends_emoji_status",
        "get_full_avatar",
        "get_gif_categories",
        "get_gif_dictionaries",
        "get_gifs_by_category",
        "get_gifs_by_dictionary",
        "get_group_blocked_member",
        "get_group_blocked_members",
        "get_group_call_state",
        "get_group_chat_history",
        "get_group_cloud_message_jump",
        "get_group_cloud_message_path",
        "get_group_info",
        "get_group_info_v2",
        "get_group_invite_box_info",
        "get_group_invite_box_list",
        "get_group_link",
        "get_group_link_info",
        "get_group_list_v3",
        "get_group_members_info",
        "get_group_message_status",
        "get_hidden_conversations",
        "get_labels",
        "get_last_read_contact_tab",
        "get_last_seen",
        "get_last_seen_reaction",
        "get_list_bank",
        "get_list_bank_account",
        "get_list_board",
        "get_list_device",
        "get_list_pin_topics",
        "get_list_reminder",
        "get_media_store_preview",
        "get_message_effect_by_id",
        "get_message_effects",
        "get_mini_profile",
        "get_multi_group_cloud_messages",
        "get_multi_user_q_r_codes",
        "get_multi_users_by_phones",
        "get_mute",
        "get_my_profile",
        "get_noised_ids",
        "get_o_a_profile",
        "get_own_id",
        "get_pending_group_members",
        "get_personal_media",
        "get_personal_media_preview",
        "get_personalized_sticker_list",
        "get_phonebook_v2",
        "get_pin_conversations",
        "get_poll_detail",
        "get_product_catalog_list",
        "get_product_detail",
        "get_profile_extra",
        "get_profile_rank",
        "get_profile_verification_status",
        "get_q_r",
        "get_quick_message",
        "get_quota_community",
        "get_recent_search_list",
        "get_recommended_stickers",
        "get_related_friend_group",
        "get_reminder",
        "get_reminder_responses",
        "get_sent_friend_requests",
        "get_settings",
        "get_sticker_categories_v2",
        "get_sticker_category_detail",
        "get_sticker_hello",
        "get_sticker_suggest_keywords",
        "get_sticker_suggestion",
        "get_stickers",
        "get_stickers_detail",
        "get_suggested_conversations",
        "get_sync_data",
        "get_tenor_sticker_mapping",
        "get_todo_detail",
        "get_todo_list",
        "get_translate_setting",
        "get_trending_gifs",
        "get_unread_mark",
        "get_usage_my_cloud",
        "get_usage_z_cloud",
        "get_user_by_phone",
        "get_user_info",
        "last_online",
        "preload_conversations",
        "search_gifs",
        "search_guggy_gifs",
        "search_sticker",
        "verify_friend",
        "verify_todo",
    }
)

# Only these 4 reviewed 0-arg read-only actions are allowed to send {"confirm": True}.
SAFE_READONLY_CONFIRM_ALLOWLIST: frozenset[str] = frozenset(
    {
        "get_list_bank",
        "get_list_bank_account",
        "get_block_friends",
        "get_block_sharing_conversations",
    }
)

_ERROR_CODE_RE = re.compile(r"(?:outer|inner)\s+error_code=(-?\d+)")
_ZALO_HTTP_STATUS_RE = re.compile(r"zalo_http_status=(\d+)")


def _template_uses_thread(value: Any) -> bool:
    """Return True if a wire params template references thread or group."""
    if isinstance(value, dict):
        return any(_template_uses_thread(v) for v in value.values())
    if isinstance(value, list):
        if value and value[0] in ("thread", "group"):
            return True
        return any(_template_uses_thread(item) for item in value)
    return False


def _wire_needs_thread(entry: dict[str, Any]) -> bool:
    """Return True if a wire entry requires thread_id/type according to svc_wire.rs."""
    wire = entry.get("wire")
    if not isinstance(wire, dict) or entry.get("thread") == "none":
        return False
    if wire.get("builder") or wire.get("group") or wire.get("group_params"):
        return True
    params = wire.get("params")
    if _template_uses_thread(params):
        return True
    if params is not None and '"thread"' in json.dumps(params):
        return True
    return False


def _non_empty_str(value: Any) -> str | None:
    if value is None or isinstance(value, bool):
        return None
    text = str(value).strip()
    return text if text else None


def _as_int(value: Any) -> int | None:
    if isinstance(value, int) and not isinstance(value, bool):
        return value
    if isinstance(value, str):
        text = value.strip()
        if text.isascii() and text.isdigit():
            return int(text)
    return None


def _is_oa_entry(row: Mapping[str, Any]) -> bool:
    return (
        bool(row.get("is_oa"))
        or row.get("oa") is True
        or row.get("account_kind") == "oa"
        or row.get("special") == "oa"
    )


def _is_special_entry(row: Mapping[str, Any]) -> bool:
    return (
        bool(row.get("is_cloud"))
        or bool(row.get("is_bot"))
        or _is_oa_entry(row)
        or bool(row.get("special"))
        or row.get("account_kind") in ("cloud", "bot", "oa")
    )


def _unwrap_items(data: Any, keys: tuple[str, ...]) -> list[dict[str, Any]]:
    if isinstance(data, list):
        return [item for item in data if isinstance(item, dict)]
    if isinstance(data, dict):
        for key in keys:
            val = data.get(key)
            if isinstance(val, list):
                return [item for item in val if isinstance(item, dict)]
    return []


def _first_int_from_items(items: list[dict[str, Any]], keys: tuple[str, ...]) -> int | None:
    for item in items:
        for key in keys:
            num = _as_int(item.get(key))
            if num is not None:
                return num
    return None


def _first_str_from_items(items: list[dict[str, Any]], keys: tuple[str, ...]) -> str | None:
    for item in items:
        for key in keys:
            text = _non_empty_str(item.get(key))
            if text is not None:
                return text
    return None


def _get_json(
    opener: urllib.request.OpenerDirector,
    ralo_url: str,
    path: str,
    cookie: str,
    timeout: float,
) -> dict[str, Any] | None:
    """Best-effort GET request returning parsed JSON object or None."""
    url = f"{ralo_url.rstrip('/')}{path}"
    req = urllib.request.Request(
        url,
        method="GET",
        headers={
            "Cookie": cookie,
            "Accept": "application/json",
        },
    )
    try:
        with opener.open(req, timeout=timeout) as resp:
            if int(resp.getcode()) != 200:
                return None
            parsed = json.loads(resp.read().decode("utf-8", errors="replace"))
            return parsed if isinstance(parsed, dict) else None
    except Exception:
        return None


def _post_svc_json(
    opener: urllib.request.OpenerDirector,
    ralo_url: str,
    action: str,
    body: dict[str, Any],
    cookie: str,
    timeout: float,
) -> Any:
    """Best-effort read-only POST /api/svc/{action} helper returning response data or None."""
    if action not in READ_ONLY_ACTIONS:
        return None
    url = f"{ralo_url.rstrip('/')}/api/svc/{urllib.parse.quote(action, safe='')}"
    req = urllib.request.Request(
        url,
        data=json.dumps(body).encode("utf-8"),
        method="POST",
        headers={
            "Cookie": cookie,
            "Content-Type": "application/json",
            "Accept": "application/json",
        },
    )
    try:
        with opener.open(req, timeout=timeout) as resp:
            if int(resp.getcode()) != 200:
                return None
            parsed = json.loads(resp.read().decode("utf-8", errors="replace"))
            if isinstance(parsed, dict) and parsed.get("ok") is True:
                return parsed.get("data")
            return None
    except Exception:
        return None


def _pick_contact_ids(contacts: dict[str, Any]) -> tuple[str | None, str | None, str | None]:
    group_id: str | None = None
    groups = contacts.get("groups")
    if isinstance(groups, dict):
        for row in _unwrap_items(groups, ("rows",)):
            gid = _non_empty_str(row.get("id"))
            if gid is not None:
                group_id = gid
                break

    friend_id: str | None = None
    fallback_friend: str | None = None
    oa_id: str | None = None
    friends = contacts.get("friends")
    if isinstance(friends, dict):
        for row in _unwrap_items(friends, ("rows",)):
            fid = _non_empty_str(row.get("id"))
            if fid is None:
                continue
            if fallback_friend is None:
                fallback_friend = fid
            if oa_id is None and _is_oa_entry(row):
                oa_id = fid
            if friend_id is None and not _is_special_entry(row):
                friend_id = fid
    return group_id, friend_id or fallback_friend, oa_id


def _pick_conversation_ids(convs: dict[str, Any]) -> tuple[str | None, str | None, str | None]:
    group_id: str | None = None
    friend_id: str | None = None
    fallback_friend: str | None = None
    oa_id: str | None = None
    for row in _unwrap_items(convs, ("threads",)):
        tid = _non_empty_str(row.get("thread_id"))
        if tid is None:
            continue
        kind = row.get("thread_type")
        if kind == "group" and group_id is None:
            group_id = tid
        elif kind == "user":
            if fallback_friend is None:
                fallback_friend = tid
            if oa_id is None and _is_oa_entry(row):
                oa_id = tid
            if friend_id is None and not _is_special_entry(row):
                friend_id = tid
    return group_id, friend_id or fallback_friend, oa_id


def fetch_safe_context(
    opener: urllib.request.OpenerDirector,
    ralo_url: str,
    cookie: str,
    timeout: float,
) -> dict[str, Any]:
    """Discover safe read-only runtime context IDs without writing or logging values."""
    ctx: dict[str, Any] = {}

    status_data = _get_json(opener, ralo_url, "/api/status", cookie, timeout)
    if status_data:
        uid = _non_empty_str(status_data.get("uid"))
        if uid:
            ctx["own_uid"] = uid
        phone = _non_empty_str(status_data.get("phonenum"))
        if phone:
            ctx["own_phone"] = phone

    contacts_data = _get_json(opener, ralo_url, "/api/contacts", cookie, timeout)
    if contacts_data:
        group_id, friend_id, oa_id = _pick_contact_ids(contacts_data)
        if group_id:
            ctx["group_id"] = group_id
        if friend_id:
            ctx["friend_id"] = friend_id
        if oa_id:
            ctx["oa_id"] = oa_id

    if not ctx.get("group_id") or not ctx.get("friend_id"):
        convs_data = _get_json(opener, ralo_url, "/api/conversations", cookie, timeout)
        if convs_data:
            group_id, friend_id, oa_id = _pick_conversation_ids(convs_data)
            if group_id and not ctx.get("group_id"):
                ctx["group_id"] = group_id
            if friend_id and not ctx.get("friend_id"):
                ctx["friend_id"] = friend_id
            if oa_id and not ctx.get("oa_id"):
                ctx["oa_id"] = oa_id

    if ctx.get("group_id"):
        quoted_gid = urllib.parse.quote(ctx["group_id"], safe="")
        hist = _get_json(
            opener,
            ralo_url,
            f"/api/thread/{quoted_gid}/history?type=group&count=5&mark_read=0",
            cookie,
            timeout,
        )
        if hist:
            msgs = _unwrap_items(hist, ("messages",))
            if msgs:
                first_msg = msgs[0]
                raw = first_msg.get("raw") if isinstance(first_msg.get("raw"), dict) else {}
                msg_id = _non_empty_str(raw.get("msgId")) or _non_empty_str(first_msg.get("id"))
                if msg_id:
                    ctx["group_msg_id"] = msg_id
                cli_msg_id = _non_empty_str(raw.get("cliMsgId")) or _non_empty_str(first_msg.get("cli_msg_id"))
                if cli_msg_id:
                    ctx["group_cli_msg_id"] = cli_msg_id
                sender = _non_empty_str(raw.get("uidFrom")) or _non_empty_str(first_msg.get("sender_id"))
                if sender:
                    ctx["group_msg_sender"] = sender

    profile_data = _post_svc_json(opener, ralo_url, "get_my_profile", {}, cookie, timeout)
    if isinstance(profile_data, dict):
        profile_inner = profile_data.get("profile") if isinstance(profile_data.get("profile"), dict) else profile_data
        if not ctx.get("own_uid"):
            uid = (
                _non_empty_str(profile_inner.get("userId"))
                or _non_empty_str(profile_inner.get("uid"))
                or _non_empty_str(profile_inner.get("id"))
            )
            if uid:
                ctx["own_uid"] = uid
        username = _non_empty_str(profile_inner.get("username"))
        if username:
            ctx["own_username"] = username
        if not ctx.get("own_phone"):
            phone = _non_empty_str(profile_inner.get("phoneNumber")) or _non_empty_str(profile_inner.get("phone"))
            if phone:
                ctx["own_phone"] = phone

    gif_cates = _post_svc_json(opener, ralo_url, "get_gif_categories", {}, cookie, timeout)
    gif_cate_id = _first_int_from_items(
        _unwrap_items(gif_cates, ("cates", "categories", "items", "data")),
        ("cateId", "cate_id", "id"),
    )
    if gif_cate_id is not None:
        ctx["gif_cate_id"] = gif_cate_id

    gif_dics = _post_svc_json(opener, ralo_url, "get_gif_dictionaries", {}, cookie, timeout)
    gif_dic_id = _first_int_from_items(
        _unwrap_items(gif_dics, ("dics", "dictionaries", "items", "data")),
        ("dicId", "dic_id", "id"),
    )
    if gif_dic_id is not None:
        ctx["gif_dic_id"] = gif_dic_id

    rec_stickers = _post_svc_json(opener, ralo_url, "get_recommended_stickers", {}, cookie, timeout)
    sticker_cate_id = _first_int_from_items(
        _unwrap_items(rec_stickers, ("recomms", "items", "stickers", "categories", "data")),
        ("cateId", "cate_id", "id"),
    )
    if sticker_cate_id is not None:
        ctx["sticker_cate_id"] = sticker_cate_id

    if ctx.get("group_id"):
        gid = ctx["group_id"]
        link_data = _post_svc_json(
            opener, ralo_url, "get_group_link", {"thread_id": gid, "type": "group"}, cookie, timeout
        )
        if isinstance(link_data, dict):
            link = _non_empty_str(link_data.get("link")) or _non_empty_str(link_data.get("url"))
            if link:
                ctx["group_link"] = link

        board_data = _post_svc_json(
            opener, ralo_url, "get_list_board", {"thread_id": gid, "type": "group"}, cookie, timeout
        )
        for item in _unwrap_items(board_data, ("items", "data")):
            nested = item.get("data") if isinstance(item.get("data"), dict) else {}
            poll_id = _non_empty_str(nested.get("poll_id")) or _non_empty_str(item.get("pollId")) or _non_empty_str(item.get("poll_id"))
            if poll_id is None and item.get("boardType") == 3:
                poll_id = _non_empty_str(item.get("id"))
            if poll_id:
                ctx["poll_id"] = poll_id
                break

        rem_data = _post_svc_json(
            opener, ralo_url, "get_list_reminder", {"thread_id": gid, "type": "group"}, cookie, timeout
        )
        rem_id = _first_str_from_items(
            _unwrap_items(rem_data, ("items", "reminders", "data")),
            ("id", "eventId", "reminderId", "topicId"),
        )
        if rem_id:
            ctx["reminder_id"] = rem_id

    cat_data = _post_svc_json(
        opener,
        ralo_url,
        "get_catalog_list",
        {"params": {"version_list_catalog": 0, "limit": 5, "last_product_id": 0, "page": 0}},
        cookie,
        timeout,
    )
    catalog_id = _first_str_from_items(
        _unwrap_items(cat_data, ("items", "catalogs", "data")),
        ("id", "catalog_id", "catalogId"),
    )
    if catalog_id:
        ctx["catalog_id"] = catalog_id
        prod_data = _post_svc_json(
            opener,
            ralo_url,
            "get_product_catalog_list",
            {"catalogId": catalog_id, "limit": 5},
            cookie,
            timeout,
        )
        product_id = _first_str_from_items(
            _unwrap_items(prod_data, ("items", "products", "data")),
            ("id", "product_id", "productId"),
        )
        if product_id:
            ctx["product_id"] = product_id

    todo_data = _post_svc_json(
        opener,
        ralo_url,
        "get_todo_list",
        {"params": {"scrollId": "", "offset": 0, "limit": 5, "queries": "{}", "type": 1}},
        cookie,
        timeout,
    )
    todo_id = _first_str_from_items(
        _unwrap_items(todo_data, ("items", "todos", "data")),
        ("id", "todoId", "todo_id"),
    )
    if todo_id:
        ctx["todo_id"] = todo_id

    if ctx.get("own_uid"):
        enc_data = _post_svc_json(
            opener, ralo_url, "encrypt_gids", {"uids": [ctx["own_uid"]]}, cookie, timeout
        )
        enc_gid: str | None = None
        if isinstance(enc_data, list):
            for val in enc_data:
                enc_gid = _non_empty_str(val.get("gid") if isinstance(val, dict) else val)
                if enc_gid:
                    break
        elif isinstance(enc_data, dict):
            for key in ("noiseUids", "gids", "data"):
                arr = enc_data.get(key)
                if isinstance(arr, list) and arr:
                    enc_gid = _non_empty_str(arr[0])
                    if enc_gid:
                        break
            if enc_gid is None:
                enc_gid = _non_empty_str(enc_data.get(ctx["own_uid"]))
        if enc_gid:
            ctx["encrypted_gid"] = enc_gid

    return ctx


def _with_pversion(uid: str) -> str:
    return uid if uid.endswith("_0") else f"{uid}_0"


def build_sample_payload(
    action: str,
    entry: dict[str, Any],
    ctx: Mapping[str, Any],
) -> tuple[bool, str | None, dict[str, Any]]:
    """Build a read-only sample payload from runtime context, failing closed if missing."""
    if not isinstance(entry, dict):
        return False, "khong_trong_catalog", {}
    manual = entry.get("manual")
    if manual is not None and str(manual).strip() != "":
        return False, "manual", {}
    if action not in READ_ONLY_ACTIONS:
        return False, "co_tac_dung", {}

    zca = entry.get("zca")
    is_danger = bool(entry.get("danger")) or (isinstance(zca, dict) and bool(zca.get("danger")))
    if is_danger and action not in SAFE_READONLY_CONFIRM_ALLOWLIST:
        return False, "danger_khong_allowlist", {}

    is_raw = isinstance(zca, dict) and zca.get("mode") == "raw"
    fail_reason = "can_tham_so_raw" if is_raw else "thieu_tham_so"

    group_id = _non_empty_str(ctx.get("group_id"))
    friend_id = _non_empty_str(ctx.get("friend_id"))
    own_uid = _non_empty_str(ctx.get("own_uid"))
    own_phone = _non_empty_str(ctx.get("own_phone"))
    own_username = _non_empty_str(ctx.get("own_username"))
    oa_id = _non_empty_str(ctx.get("oa_id"))
    group_msg_id = _non_empty_str(ctx.get("group_msg_id"))
    group_msg_sender = _non_empty_str(ctx.get("group_msg_sender"))
    group_link = _non_empty_str(ctx.get("group_link"))
    poll_id = _non_empty_str(ctx.get("poll_id"))
    reminder_id = _non_empty_str(ctx.get("reminder_id"))
    catalog_id = _non_empty_str(ctx.get("catalog_id"))
    product_id = _non_empty_str(ctx.get("product_id"))
    todo_id = _non_empty_str(ctx.get("todo_id"))
    encrypted_gid = _non_empty_str(ctx.get("encrypted_gid"))
    gif_cate_id = _as_int(ctx.get("gif_cate_id"))
    gif_dic_id = _as_int(ctx.get("gif_dic_id"))
    sticker_cate_id = _as_int(ctx.get("sticker_cate_id"))
    raw_effect_id = _as_int(ctx.get("effect_id"))
    effect_id = 1 if raw_effect_id is None else raw_effect_id
    keyword = _non_empty_str(ctx.get("keyword")) or "hello"

    user_uid = friend_id or own_uid
    profile_uid = own_uid or friend_id
    member_uid = group_msg_sender or friend_id or own_uid

    # Fixed non-PII / 0-arg parameterized & raw read-only actions
    static_payloads: dict[str, dict[str, Any]] = {
        "get_catalog_list": {
            "params": {"version_list_catalog": 0, "limit": 5, "last_product_id": 0, "page": 0}
        },
        "get_conv_offline_messages": {"queueInfo": {}, "lastActId": "0", "lastMsgId": "0"},
        "get_group_invite_box_list": {
            "params": {
                "mpage": 1,
                "page": 0,
                "invPerPage": 12,
                "mcount": 10,
                "avatar_size": 120,
                "member_avatar_size": 120,
            }
        },
        "get_group_list_v3": {
            "params": {
                "page": 1,
                "count": 20,
                "avatar_size": 120,
                "member_avatar_size": 120,
            }
        },
        "get_message_effect_by_id": {"id": effect_id, "size": 130},
        "get_message_effects": {"params": {"effect_ids": [effect_id]}},
        "get_sticker_suggestion": {"params": {"keyword": keyword, "gif": 1, "guggy": 0}},
        "get_suggested_conversations": {"params": {"language": "vi"}},
        "get_todo_list": {
            "params": {"scrollId": "", "offset": 0, "limit": 5, "queries": "{}", "type": 1}
        },
        "preload_conversations": {"params": {"threadIdLocalMsgId": "{}"}},
        "search_gifs": {"keyword": keyword, "offset": 0, "limit": 5},
        "search_guggy_gifs": {"keyword": keyword, "limit": 5},
        "search_sticker": {"keyword": keyword, "limit": 5},
    }
    if action in static_payloads:
        return True, None, static_payloads[action]

    if action == "get_conversation_media":
        return True, None, ({"groupId": group_id, "limit": 20} if group_id else {})

    if action == "get_quota_community":
        params: dict[str, Any] = {"language": "vi"}
        if group_id:
            params["grId"] = group_id
        return True, None, {"params": params}

    if action in ("get_last_seen", "get_last_seen_reaction"):
        if not group_id and not user_uid:
            return False, fail_reason, {}
        last_seen_obj = {
            "group": [group_id] if group_id else [],
            "oneone": [user_uid] if user_uid else [],
        }
        return True, None, {"params": {"param": json.dumps(last_seen_obj)}}

    if action == "get_list_reminder":
        if group_id:
            return True, None, {"thread_id": group_id, "type": "group"}
        if friend_id:
            return True, None, {"thread_id": friend_id, "type": "user"}
        return False, fail_reason, {}

    # Context-dependent actions mapped cleanly to exact wire/zca keys
    payload: dict[str, Any] | None = None
    if action == "analyse_group" and group_id:
        payload = {"params": {"grid": group_id}}
    elif action == "check_quota_community_member" and group_id and user_uid:
        payload = {"params": {"language": "vi", "grId": group_id, "uid": user_uid}}
    elif action == "convert_o_a_ids" and oa_id:
        payload = {"params": {"oa_ids": [oa_id]}}
    elif action == "decrypt_gids" and encrypted_gid:
        payload = {"gids": [encrypted_gid]}
    elif action == "encrypt_gids" and own_uid:
        payload = {"uids": [own_uid]}
    elif action == "fetch_important" and friend_id:
        payload = {"thread_id": friend_id, "type": "user"}
    elif action == "find_user" and own_phone:
        payload = {"phone": own_phone}
    elif action == "get_user_by_phone" and own_phone:
        payload = {"phone": own_phone}
    elif action == "find_user_by_username" and own_username:
        payload = {"username": own_username}
    elif action == "get_avatar_url_profile" and user_uid:
        payload = {"friendIds": [user_uid]}
    elif action == "get_biz_account" and friend_id:
        payload = {"friendId": friend_id}
    elif action == "get_direct_message_status" and friend_id:
        payload = {"params": {"param": json.dumps({"data": [{"tId": friend_id}]})}}
    elif action == "get_enterprise_profiles" and user_uid:
        payload = {"params": {"uids": [user_uid]}}
    elif action == "get_extra_friend_info" and friend_id:
        payload = {"friendIds": [friend_id]}
    elif action == "get_extra_group_info" and group_id:
        payload = {"params": {"grids": [group_id]}}
    elif action == "get_friend_board_list" and friend_id:
        payload = {"conversationId": friend_id}
    elif action == "get_friend_request_status" and friend_id:
        payload = {"friendId": friend_id}
    elif action == "get_full_avatar" and user_uid:
        payload = {"friendId": user_uid}
    elif action == "get_gifs_by_category" and gif_cate_id is not None:
        payload = {"cateId": gif_cate_id, "offset": 0, "limit": 5}
    elif action == "get_gifs_by_dictionary" and gif_dic_id is not None:
        payload = {"dicId": gif_dic_id, "offset": 0, "limit": 5}
    elif action in ("get_group_blocked_members", "get_group_chat_history", "get_group_info", "get_group_link", "get_list_board") and group_id:
        payload = {"thread_id": group_id, "type": "group"}
    elif action == "get_group_cloud_message_jump" and group_id and group_msg_id:
        payload = {
            "params": {
                "groupId": group_id,
                "globalMsgId": group_msg_id,
                "count": 10,
                "msgJump": 1,
                "msgIds": [],
                "src": 3,
            }
        }
    elif action == "get_group_cloud_message_path" and group_id and group_msg_id:
        payload = {
            "params": {
                "groupId": group_id,
                "globalMsgId": group_msg_id,
                "count": 10,
                "reverse": 0,
            }
        }
    elif action in ("get_group_invite_box_info", "get_pending_group_members") and group_id:
        payload = {"groupId": group_id}
    elif action == "get_group_link_info" and group_link:
        payload = {"link": group_link}
    elif action == "get_group_members_info" and member_uid:
        payload = {"params": {"friend_pversion_map": [_with_pversion(member_uid)]}}
    elif action == "get_group_message_status" and group_id:
        ids = [member_uid] if member_uid else []
        payload = {"params": {"param": json.dumps({"data": [{"tId": group_id, "ids": ids}]})}}
    elif action == "get_list_pin_topics" and group_id:
        payload = {"groupId": group_id, "boardVersion": 0}
    elif action == "get_media_store_preview" and group_id:
        payload = {"params": {"group_id": group_id, "limit": 20}}
    elif action == "get_mini_profile" and user_uid:
        payload = {"friendIds": [user_uid]}
    elif action == "get_multi_group_cloud_messages" and group_id:
        payload = {"params": {"groupIds": [group_id]}}
    elif action == "get_multi_user_q_r_codes" and user_uid:
        payload = {"params": {"fids": [user_uid]}}
    elif action == "get_multi_users_by_phones" and own_phone:
        payload = {"phoneNumbers": [own_phone]}
    elif action == "get_poll_detail" and poll_id:
        payload = {"poll_id": poll_id}
    elif action == "get_product_catalog_list" and catalog_id:
        payload = {"catalogId": catalog_id, "limit": 5}
    elif action == "get_product_detail" and product_id:
        payload = {"productId": product_id}
    elif action in ("get_profile_extra", "get_profile_rank") and profile_uid:
        payload = {"params": {"profile_id": profile_uid}}
    elif action == "get_q_r" and user_uid:
        payload = {"userId": [user_uid]}
    elif action == "get_related_friend_group" and friend_id:
        payload = {"params": {"friend_ids": json.dumps([friend_id])}}
    elif action in ("get_reminder", "get_reminder_responses") and reminder_id:
        payload = {"reminder_id": reminder_id}
    elif action == "get_sticker_category_detail" and sticker_cate_id is not None:
        payload = {"cateId": sticker_cate_id}
    elif action == "get_stickers_detail" and sticker_cate_id is not None:
        payload = {"sticker_album": str(sticker_cate_id)}
    elif action == "get_todo_detail" and todo_id:
        payload = {"todoId": todo_id}
    elif action in ("get_user_info", "last_online") and user_uid:
        payload = {"user_id": user_uid}
    elif action == "verify_friend" and friend_id:
        payload = {
            "params": {
                "phonebook_version": 0,
                "friend_pversion_map": [_with_pversion(friend_id)],
                "avatar_size": 120,
                "language": "vi",
            }
        }

    if payload is not None:
        return True, None, payload
    return False, fail_reason, {}


def classify_action(
    action: str,
    entry: Any,
    sample_ctx: Mapping[str, Any] | None = None,
) -> tuple[bool, str | None, dict[str, Any]]:
    """Fail-closed safety gate: decide whether an action may be called automatically."""
    if not isinstance(entry, dict):
        return False, "khong_trong_catalog", {}

    manual = entry.get("manual")
    if manual is not None and str(manual).strip() != "":
        return False, "manual", {}

    if action not in READ_ONLY_ACTIONS:
        return False, "co_tac_dung", {}

    zca = entry.get("zca")
    is_danger = bool(entry.get("danger")) or (isinstance(zca, dict) and bool(zca.get("danger")))
    if is_danger and action not in SAFE_READONLY_CONFIRM_ALLOWLIST:
        return False, "danger_khong_allowlist", {}

    is_raw = isinstance(zca, dict) and zca.get("mode") == "raw"
    fields = entry.get("fields") or []
    args = (zca.get("args") or []) if isinstance(zca, dict) else []
    has_required_field = any(isinstance(f, dict) and bool(f.get("required")) for f in fields)
    has_required_arg = any(isinstance(a, dict) and bool(a.get("required")) for a in args)
    needs_builder_or_legacy = entry.get("legacy") is True or (
        isinstance(zca, dict) and bool(zca.get("builder"))
    )

    if is_raw or _wire_needs_thread(entry) or has_required_field or has_required_arg or needs_builder_or_legacy:
        if sample_ctx is not None:
            return build_sample_payload(action, entry, sample_ctx)
        return False, ("can_tham_so_raw" if is_raw else "thieu_tham_so"), {}

    if sample_ctx is not None and action == "get_conversation_media" and _non_empty_str(sample_ctx.get("group_id")):
        return build_sample_payload(action, entry, sample_ctx)

    payload = {"confirm": True} if action in SAFE_READONLY_CONFIRM_ALLOWLIST else {}
    return True, None, payload


def _is_int(value: Any) -> bool:
    return isinstance(value, int) and not isinstance(value, bool)


def _count_fields(data: Any) -> int:
    if isinstance(data, (dict, list)):
        return len(data)
    if data is None:
        return 0
    return 1


def _parse_error_code_from_text(text: str) -> int | None:
    match = _ERROR_CODE_RE.search(text)
    if match:
        return int(match.group(1))
    match = _ZALO_HTTP_STATUS_RE.search(text)
    if match:
        return int(match.group(1))
    return None


def _extract_error_code(payload: Any, raw_text: str) -> int | None:
    if isinstance(payload, dict):
        if _is_int(payload.get("error_code")):
            return int(payload["error_code"])
        data = payload.get("data")
        if isinstance(data, dict) and _is_int(data.get("error_code")):
            return int(data["error_code"])
        for key in ("error", "error_message", "message"):
            val = payload.get(key)
            if isinstance(val, str):
                parsed = _parse_error_code_from_text(val)
                if parsed is not None:
                    return parsed
    return _parse_error_code_from_text(raw_text)


def extract_response_metadata(http_status: int, raw_bytes: bytes) -> tuple[int | None, int, str]:
    """Extract only numeric metadata and status without retaining response text/values."""
    raw_text = raw_bytes.decode("utf-8", errors="replace")
    payload: Any = None
    if raw_text.strip():
        try:
            payload = json.loads(raw_text)
        except json.JSONDecodeError:
            payload = None

    if http_status == 200:
        if isinstance(payload, dict) and payload.get("ok") is True:
            has_data = "data" in payload
            data = payload.get("data")
            field_count = _count_fields(data) if has_data else 0
            if isinstance(data, dict) and _is_int(data.get("error_code")) and data["error_code"] != 0:
                return int(data["error_code"]), field_count, "loi"
            return 0, field_count, "ok"

        field_count = _count_fields(payload.get("data")) if isinstance(payload, dict) and "data" in payload else 0
        return _extract_error_code(payload, raw_text), field_count, "loi"

    return _extract_error_code(payload, raw_text), 0, "loi"


def _build_opener(ralo_url: str) -> urllib.request.OpenerDirector:
    host = (urllib.parse.urlparse(ralo_url).hostname or "").lower()
    if host in ("127.0.0.1", "localhost", "::1"):
        return urllib.request.build_opener(urllib.request.ProxyHandler({}))
    return urllib.request.build_opener()


def call_service(
    opener: urllib.request.OpenerDirector,
    ralo_url: str,
    action: str,
    body: dict[str, Any],
    cookie: str,
    timeout: float,
) -> tuple[int, int | None, int, str]:
    """Send a single POST /api/svc/{action} request and return metadata only."""
    url = f"{ralo_url.rstrip('/')}/api/svc/{urllib.parse.quote(action, safe='')}"
    req = urllib.request.Request(
        url,
        data=json.dumps(body).encode("utf-8"),
        method="POST",
        headers={
            "Cookie": cookie,
            "Content-Type": "application/json",
            "Accept": "application/json",
        },
    )
    try:
        with opener.open(req, timeout=timeout) as resp:
            status = int(resp.getcode())
            raw_bytes = resp.read()
        error_code, field_count, ket_qua = extract_response_metadata(status, raw_bytes)
        return status, error_code, field_count, ket_qua
    except urllib.error.HTTPError as err:
        try:
            raw_bytes = err.read()
        except Exception:
            raw_bytes = b""
        finally:
            err.close()
        status = int(err.code)
        error_code, field_count, ket_qua = extract_response_metadata(status, raw_bytes)
        return status, error_code, field_count, ket_qua
    except (urllib.error.URLError, TimeoutError, OSError, http.client.HTTPException):
        return 0, None, 0, "loi"


_PRESERVED_STATUSES: frozenset[str] = frozenset(
    {
        "da_kiem_chung",
        "noi_san",
        "moi_lam",
        "zalo_404_bo",
        "co_tac_dung_chua_kiem",
        "manual",
    }
)


def _status_str(val: Any) -> str:
    if isinstance(val, dict):
        status = val.get("status")
        return str(status).strip() if status is not None else ""
    if isinstance(val, str):
        return val.strip()
    return ""


def _is_preserved_status(status: str) -> bool:
    return status in _PRESERVED_STATUSES or status.startswith("loi_")


def update_status_file(
    status_path: Path,
    catalog: dict[str, Any],
    results: list[dict[str, Any]],
) -> None:
    """Update svc_kiem_chung.json preserving verified, manual, error, and object entries."""
    existing: dict[str, Any] = {}
    if status_path.exists():
        loaded = json.loads(status_path.read_text(encoding="utf-8"))
        if not isinstance(loaded, dict):
            raise ValueError(f"Tệp trạng thái không phải JSON object: {status_path}")
        existing = loaded

    result_map = {item["khoa"]: item["ket_qua"] for item in results}
    all_actions = sorted(set(catalog.keys()) | set(existing.keys()))
    updated: dict[str, Any] = {}
    today_utc = datetime.now(timezone.utc).strftime("%Y-%m-%d")

    for action in all_actions:
        old_val = existing.get(action)
        old_status = _status_str(old_val)
        new_result = result_map.get(action)

        if old_status == "da_kiem_chung":
            updated[action] = old_val
        elif new_result == "ok":
            if isinstance(old_val, dict):
                entry_obj = dict(old_val)
                entry_obj["status"] = "da_kiem_chung"
                entry_obj.pop("ly_do", None)
                if "ngay" in entry_obj:
                    entry_obj["ngay"] = today_utc
                updated[action] = entry_obj
            else:
                updated[action] = "da_kiem_chung"
        elif _is_preserved_status(old_status):
            updated[action] = old_val
        elif isinstance(old_val, dict):
            entry_obj = dict(old_val)
            if not old_status:
                entry_obj["status"] = "chua_kiem_chung"
            updated[action] = entry_obj
        else:
            updated[action] = "chua_kiem_chung"

    status_path.parent.mkdir(parents=True, exist_ok=True)
    status_path.write_text(json.dumps(updated, indent=2, ensure_ascii=False) + "\n", encoding="utf-8")


def format_table(results: list[dict[str, Any]]) -> str:
    """Format compact metadata-only table lines."""
    lines = ["khoa | http | error_code Zalo | so_truong_tra_ve"]
    for row in results:
        http_str = "-" if row["http"] is None else str(row["http"])
        ec_str = "-" if row["error_code"] is None else str(row["error_code"])
        lines.append(f"{row['khoa']} | {http_str} | {ec_str} | {row['so_truong_tra_ve']}")
    return "\n".join(lines)


def _needs_safe_context(catalog: dict[str, Any], selected_actions: list[str]) -> bool:
    for action in selected_actions:
        if action not in READ_ONLY_ACTIONS:
            continue
        if action == "get_conversation_media":
            return True
        ok_zero, reason_zero, _ = classify_action(action, catalog.get(action))
        if not ok_zero and reason_zero in ("thieu_tham_so", "can_tham_so_raw"):
            return True
    return False


def run_verification(
    catalog: dict[str, Any],
    *,
    ralo_url: str,
    cookie: str,
    dry_run: bool = False,
    delay: float = DEFAULT_DELAY,
    timeout: float = DEFAULT_TIMEOUT,
    only: list[str] | None = None,
    auto_params: bool = True,
    sample_ctx: Mapping[str, Any] | None = None,
) -> dict[str, Any]:
    """Evaluate catalog actions and optionally execute safe read-only HTTP checks."""
    if only is not None:
        seen: set[str] = set()
        for name in only:
            cleaned = name.strip()
            if cleaned:
                seen.add(cleaned)
        selected_actions = sorted(seen)
    else:
        selected_actions = sorted(catalog.keys())

    opener = _build_opener(ralo_url) if not dry_run else None
    effective_ctx: Mapping[str, Any] | None = sample_ctx
    if not dry_run and auto_params and effective_ctx is None and _needs_safe_context(catalog, selected_actions):
        assert opener is not None
        effective_ctx = fetch_safe_context(opener, ralo_url, cookie, timeout)

    results: list[dict[str, Any]] = []
    sent_count = 0

    for action in selected_actions:
        entry = catalog.get(action)
        should_call, skip_reason, payload = classify_action(action, entry, sample_ctx=effective_ctx)
        if not should_call:
            results.append(
                {
                    "khoa": action,
                    "http": None,
                    "error_code": None,
                    "so_truong_tra_ve": 0,
                    "ket_qua": "bo_qua",
                    "ly_do_bo_qua": skip_reason,
                }
            )
            continue

        if dry_run:
            results.append(
                {
                    "khoa": action,
                    "http": None,
                    "error_code": None,
                    "so_truong_tra_ve": 0,
                    "ket_qua": "bo_qua",
                    "ly_do_bo_qua": "dry_run",
                }
            )
            continue

        if sent_count > 0 and delay > 0:
            time.sleep(delay)

        assert opener is not None
        http_status, error_code, field_count, ket_qua = call_service(
            opener,
            ralo_url,
            action,
            payload,
            cookie,
            timeout,
        )
        sent_count += 1
        results.append(
            {
                "khoa": action,
                "http": http_status,
                "error_code": error_code,
                "so_truong_tra_ve": field_count,
                "ket_qua": ket_qua,
                "ly_do_bo_qua": None,
            }
        )

    meta = {
        "thoi_diem_utc": datetime.now(timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ"),
        "tong_dich_vu": len(results),
        "so_da_goi": sum(1 for r in results if r["ket_qua"] in ("ok", "loi")),
        "so_ok": sum(1 for r in results if r["ket_qua"] == "ok"),
        "so_loi": sum(1 for r in results if r["ket_qua"] == "loi"),
        "so_bo_qua": sum(1 for r in results if r["ket_qua"] == "bo_qua"),
    }
    return {"meta": meta, "ket_qua": results}


def build_parser(env: Mapping[str, str]) -> argparse.ArgumentParser:
    parser = argparse.ArgumentParser(
        description="Kiểm chứng sống các dịch vụ Ralo chỉ đọc 0 tham số an toàn."
    )
    parser.add_argument(
        "--url",
        default=env.get("RALO_URL") or DEFAULT_RALO_URL,
        help=f"URL máy chủ Ralo (mặc định từ RALO_URL hoặc {DEFAULT_RALO_URL})",
    )
    parser.add_argument(
        "--catalog",
        default=str(DEFAULT_CATALOG_PATH),
        help="Đường dẫn tới svc_catalog.json",
    )
    parser.add_argument(
        "--output",
        default=env.get("RALO_OUTPUT") or None,
        help="Đường dẫn tệp JSON đầu ra (hoặc dùng biến môi trường RALO_OUTPUT)",
    )
    parser.add_argument(
        "--table-only",
        action="store_true",
        help="Chỉ in bảng tóm tắt, không in JSON ra stdout",
    )
    parser.add_argument(
        "--update-status",
        default=None,
        help="Đường dẫn tùy chọn tới svc_kiem_chung.json để cập nhật trạng thái đã kiểm chứng",
    )
    parser.add_argument(
        "--dry-run",
        action="store_true",
        help="Tính toán kế hoạch và xuất báo cáo/JSON mà không gửi HTTP request",
    )
    parser.add_argument(
        "--delay",
        type=float,
        default=DEFAULT_DELAY,
        help=f"Thời gian trễ giữa các request tính bằng giây (mặc định {DEFAULT_DELAY})",
    )
    parser.add_argument(
        "--timeout",
        type=float,
        default=DEFAULT_TIMEOUT,
        help=f"Timeout mỗi request tính bằng giây (mặc định {DEFAULT_TIMEOUT})",
    )
    parser.add_argument(
        "--only",
        default=None,
        help="Danh sách action cần kiểm tra cách nhau bởi dấu phẩy (vẫn áp dụng lọc an toàn)",
    )
    parser.add_argument(
        "--no-auto-params",
        action="store_true",
        help="Tắt tự động khám phá tham số an toàn (chỉ gọi các dịch vụ chỉ đọc 0 tham số)",
    )
    return parser


def main(argv: Sequence[str] | None = None, env: Mapping[str, str] | None = None) -> int:
    active_env = os.environ if env is None else env
    parser = build_parser(active_env)
    args = parser.parse_args(list(argv) if argv is not None else None)

    if args.delay < 0:
        print("Lỗi: --delay không được âm.", file=sys.stderr)
        return 2
    if args.timeout <= 0:
        print("Lỗi: --timeout phải lớn hơn 0.", file=sys.stderr)
        return 2

    cookie = active_env.get("RALO_COOKIE", "")
    if not args.dry_run and not cookie.strip():
        print("Lỗi: thiếu biến môi trường RALO_COOKIE (hoặc chạy với --dry-run).", file=sys.stderr)
        return 2

    catalog_path = Path(args.catalog)
    if not catalog_path.is_file():
        print(f"Lỗi: không tìm thấy tệp catalog: {catalog_path}", file=sys.stderr)
        return 2

    catalog = json.loads(catalog_path.read_text(encoding="utf-8"))
    if not isinstance(catalog, dict):
        print("Lỗi: svc_catalog.json phải là JSON object.", file=sys.stderr)
        return 2

    only_list = [item.strip() for item in args.only.split(",") if item.strip()] if args.only else None

    report = run_verification(
        catalog,
        ralo_url=args.url,
        cookie=cookie,
        dry_run=args.dry_run,
        delay=args.delay,
        timeout=args.timeout,
        only=only_list,
        auto_params=not args.no_auto_params,
    )

    json_text = json.dumps(report, indent=2, ensure_ascii=False) + "\n"
    table_text = format_table(report["ket_qua"]) + "\n"

    if args.output:
        output_path = Path(args.output)
        output_path.parent.mkdir(parents=True, exist_ok=True)
        output_path.write_text(json_text, encoding="utf-8")
        sys.stdout.write(table_text)
    elif args.table_only:
        sys.stdout.write(table_text)
    else:
        sys.stderr.write(table_text)
        sys.stdout.write(json_text)

    if args.update_status and not args.dry_run:
        update_status_file(Path(args.update_status), catalog, report["ket_qua"])

    return 0


if __name__ == "__main__":
    raise SystemExit(main())
