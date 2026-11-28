#!/usr/bin/env python3
"""Đồng bộ tài nguyên emoji & cảm xúc từ tham-khao-zalo-pc vào static/zalo/ và sinh src/rest/zalo_pc_assets.rs.

Chỉ dùng thư viện chuẩn Python 3. Chạy:
    python3 tools/sync_zalo_pc_emoji.py
"""
from __future__ import annotations

import json
import shutil
import sys
from pathlib import Path

HIDDEN_KEYS = {":-|", ":+", ";8", "/-jj", "/-JJ"}

CATEGORIES = [
    (0, 86, "zalo", "Emoji Zalo", ":)"),
    (86, 290, "people", "Biểu cảm & Con người", "😀"),
    (290, 437, "nature", "Động vật & Thiên nhiên", "🐶"),
    (437, 504, "food", "Đồ ăn & Thức uống", "🍔"),
    (504, 561, "activity", "Hoạt động", "⚽"),
    (561, 676, "travel", "Du lịch & Địa điểm", "🚗"),
    (676, 854, "objects", "Đồ vật", "💡"),
    (854, 1124, "symbols", "Biểu tượng", "❤️"),
    (1124, 1381, "flags", "Cờ", "🏳️"),
]

REACTION_SVGS = [
    ("Heart_24_emoji.*.svg", "heart.svg"),
    ("Like_24_emoji.*.svg", "like.svg"),
    ("Smile_24_emoji.*.svg", "smile.svg"),
    ("Surprised_24_emoji.*.svg", "surprised.svg"),
    ("Cry_24_emoji.*.svg", "cry.svg"),
    ("Rage_24_emoji.*.svg", "rage.svg"),
]

REACTIONS_MAP = {
    "heart": "heart.svg",
    "like": "like.svg",
    "haha": "smile.svg",
    "wow": "surprised.svg",
    "cry": "cry.svg",
    "angry": "rage.svg",
    "/-heart": "heart.svg",
    "/-strong": "like.svg",
    ":>": "smile.svg",
    ":o": "surprised.svg",
    ":-((": "cry.svg",
    ":-h": "rage.svg",
}

ZALO_META: dict[str, tuple[str, str]] = {
    ":)": ("smile", "cười mỉm vui vẻ"),
    ":~": ("grimace", "nhăn mặt méo mặt"),
    ":b": ("drool", "chảy dãi thèm"),
    ":')": ("tears of joy", "cười ra nước mắt haha"),
    "8-)": ("nerd", "mọt sách đeo kính"),
    ":-((": ("cry", "khóc buồn hu hu"),
    ":$": ("blush", "ngại ngùng đỏ mặt thẹn"),
    ":3": ("cat face", "mặt mèo dễ thương"),
    ":z": ("sleepy", "ngủ buồn ngủ"),
    ":((": ("very sad", "rất buồn khóc"),
    "&-(": ("anguish", "đau khổ nhăn nhó"),
    ":-h": ("angry", "giận dữ phẫn nộ tức"),
    ":p": ("tongue", "lè lưỡi trêu"),
    ":d": ("grin", "cười toe toét"),
    ":o": ("surprised", "ngạc nhiên wow ồ"),
    ":(": ("frown", "buồn xịu mặt"),
    ";-)": ("wink", "nháy mắt"),
    "--b": ("sad", "buồn bã toát mồ hôi"),
    ":))": ("big laugh", "cười lớn haha sảng khoái"),
    ":-*": ("kiss", "hôn gió gửi nụ hôn"),
    ";p": ("cheeky", "nháy mắt lè lưỡi tinh nghịch"),
    ";-d": ("big smile", "cười tươi vui vẻ"),
    "/-showlove": ("show love", "yêu thương bày tỏ tim"),
    ";d": ("delighted", "hớn hở cười tươi"),
    ";o": ("yawn", "ngáp buồn ngủ"),
    ";g": ("scared", "hoảng hốt sợ hãi"),
    "|-)": ("sleepy", "buồn ngủ ngái ngủ"),
    ":!": ("shocked", "giật mình sững sờ"),
    ":l": ("sweat", "toát mồ hôi bối rối"),
    ":>": ("laugh", "haha cười khoái chí"),
    ":;": ("smug", "cười khẩy tự đắc"),
    ";f": ("hammer", "gõ búa đánh"),
    ":v": ("pac-man", "cười haha mặt vê"),
    ":wipe": ("wipe sweat", "lau mồ hôi phù"),
    ":-dig": ("pick nose", "ngoáy mũi"),
    ":handclap": ("handclap", "vỗ tay hoan hô"),
    "b-)": ("cool sunglasses", "ngầu đeo kính râm"),
    ":-r": ("look right", "nhìn phải liếc"),
    ":-<": ("worried", "lo lắng buồn rầu"),
    ":-o": ("astonished", "bất ngờ kinh ngạc"),
    ";-s": ("embarrassed", "ngượng ngùng xấu hổ"),
    ";?": ("confused", "thắc mắc hỏi chấm khó hiểu"),
    ";-x": ("silent", "im lặng bí mật khóa miệng"),
    ":-f": ("snicker", "cười thầm"),
    "8*)": ("dizzy", "chóng mặt hoa mắt"),
    ";!": ("annoyed", "bực bội cạn lời"),
    ";-!": ("tired", "mệt mỏi thở dài"),
    ";xx": ("love struck", "mê tít mắt tim yêu"),
    ":-bye": ("bye", "tạm biệt vẫy tay bye"),
    ">-|": ("angry glare", "giận hờn lườm"),
    "p-(": ("upset", "ủ rũ buồn bã"),
    ":--|": ("neutral", "bình thường im lặng đơ"),
    ":q": ("silly", "nhí nhố lêu lêu"),
    "x-)": ("cool smirk", "ngầu cười nhếch mép"),
    ":*": ("kiss", "hôn môi"),
    ";-a": ("afraid", "sợ hãi hoảng sợ"),
    "8*": ("starry eyed", "lấp lánh kinh ngạc"),
    ":|": ("speechless", "cạn lời mặt đơ"),
    ":x": ("shh", "suỵt im lặng"),
    ":t": ("vomit", "nôn ói buồn nôn"),
    ";-/": ("confused", "bối rối phân vân"),
    ":-l": ("look left", "nhìn trái liếc"),
    "$-)": ("rich", "giàu có tiền mắt đô la"),
    "/-beer": ("beer", "bia cụng ly nhậu"),
    "/-coffee": ("coffee", "cà phê trà nóng"),
    "/-rose": ("rose", "hoa hồng tặng hoa"),
    "/-fade": ("wilted rose", "hoa héo tàn úa lặng đi"),
    "/-bd": ("birthday", "sinh nhật bánh kem"),
    "/-bome": ("bomb", "bom nổ"),
    "/-cake": ("cake", "bánh ngọt bánh kem"),
    "/-heart": ("heart", "tim yêu thích trái tim đỏ"),
    "/-break": ("broken heart", "tan vỡ trái tim buồn"),
    "/-shit": ("poop", "phân cục ị"),
    "/-li": ("sun", "mặt trời nắng"),
    "/-flag": ("flag", "cờ lá cờ"),
    "/-strong": ("like", "thích like đồng ý tốt"),
    "/-weak": ("dislike", "không thích dislike chê"),
    "/-ok": ("ok", "ok được rồi đồng ý"),
    "/-v": ("peace", "hòa bình chiến thắng"),
    "/-thanks": ("thanks", "cảm ơn cúi đầu"),
    "/-punch": ("punch", "đấm nắm đấm"),
    "/-share": ("share", "bắt tay chia sẻ"),
    "_()_": ("pray", "cầu nguyện chắp tay xin"),
    "/-no": ("no", "không từ chối"),
    "/-bad": ("bad", "tệ dở xấu"),
    "/-loveu": ("love you", "yêu bạn bắn tim"),
}

MIME_BY_EXT = {
    ".png": "image/png",
    ".svg": "image/svg+xml",
    ".json": "application/json",
}


def rc_to_tile(rc_val: str) -> str:
    col, row = rc_val.split()
    return f"{row}-{col}"


def tile_to_filename(tile: str) -> str:
    row, col = tile.split("-")
    return f"row-{row}-column-{col}.png"


def dedup_words(seq: list[str]) -> str:
    seen: set[str] = set()
    out: list[str] = []
    for item in seq:
        cleaned = " ".join(item.strip().split())
        if not cleaned or cleaned in seen:
            continue
        seen.add(cleaned)
        out.append(cleaned)
    return " ".join(out)


def main() -> int:
    root = Path(__file__).resolve().parent.parent
    src_emoji_dir = root / "tham-khao-zalo-pc" / "pc-dist" / "emoji"
    src_emoji64_dir = src_emoji_dir / "emoji-64"
    src_assets_dir = root / "tham-khao-zalo-pc" / "pc-dist" / "assets"

    out_zalo_pc = root / "static" / "zalo" / "zalo-pc"
    out_emoji64_dir = out_zalo_pc / "emoji-64"
    out_reactions_dir = out_zalo_pc / "reactions"
    out_emoji_data_js = root / "static" / "zalo" / "emoji-data.js"
    out_rust_assets = root / "src" / "rest" / "zalo_pc_assets.rs"

    emoji_data: dict[str, str] = json.loads((src_emoji_dir / "emoji-data.json").read_text(encoding="utf-8"))
    emoji_pos: dict[str, str] = json.loads((src_emoji_dir / "emoji-pos.json").read_text(encoding="utf-8"))
    emoji_rc: dict[str, str] = json.loads((src_emoji_dir / "emoji-rc.json").read_text(encoding="utf-8"))
    sg_emo: dict[str, list[str]] = json.loads((src_emoji_dir / "sg_emo.json").read_text(encoding="utf-8"))

    def ensure(cond: bool, msg: str) -> None:
        if not cond:
            raise RuntimeError(msg)

    # 1. Kiểm tra toàn bộ tệp nguồn & chỉ mục trước khi xóa thư mục đích.
    unique_pngs: set[str] = set()
    for rc_val in emoji_rc.values():
        tile = rc_to_tile(rc_val)
        unique_pngs.add(tile_to_filename(tile))
    ensure(len(unique_pngs) == 1383, f"Kỳ vọng 1383 PNG duy nhất, thấy {len(unique_pngs)}")
    for fname in sorted(unique_pngs):
        src_png = src_emoji64_dir / fname
        ensure(src_png.is_file(), f"Thiếu tệp nguồn PNG: {src_png}")

    json_files = ("emoji-data.json", "emoji-pos.json", "emoji-rc.json", "sg_emo.json")
    for jname in json_files:
        ensure((src_emoji_dir / jname).is_file(), f"Thiếu tệp nguồn JSON: {src_emoji_dir / jname}")

    svg_sources: list[tuple[Path, str]] = []
    for pattern, dest_name in REACTION_SVGS:
        matches = sorted(src_assets_dir.glob(pattern))
        ensure(len(matches) == 1, f"Kỳ vọng đúng 1 tệp cho {pattern}, thấy {len(matches)}: {matches}")
        svg_sources.append((matches[0], dest_name))

    all_pos_keys = list(emoji_pos.keys())
    ensure(len(all_pos_keys) == 1440, f"Kỳ vọng 1440 khoá trong emoji-pos.json, thấy {len(all_pos_keys)}")

    visible_keys: list[str] = []
    for e_idx, key in enumerate(all_pos_keys, 1):
        if 87 <= e_idx <= 145:
            continue
        if key in HIDDEN_KEYS:
            continue
        visible_keys.append(key)
    ensure(len(visible_keys) == 1381, f"Kỳ vọng 1381 mục hiển thị, thấy {len(visible_keys)}")

    for key in visible_keys:
        ensure(key in emoji_data, f"Thiếu {key!r} trong emoji-data.json")
        ensure(key in emoji_rc, f"Thiếu {key!r} trong emoji-rc.json")
        fname = tile_to_filename(rc_to_tile(emoji_rc[key]))
        ensure((src_emoji64_dir / fname).is_file(), f"Thiếu PNG nguồn cho {key!r}: {fname}")

    for start, end, cat_id, _label, icon in CATEGORIES:
        icon_rc = emoji_rc.get(icon) or emoji_rc.get(icon.replace("\uFE0F", ""))
        ensure(icon_rc is not None, f"Thiếu iconTile trong emoji-rc.json cho {icon!r}")
        ensure((src_emoji64_dir / tile_to_filename(rc_to_tile(icon_rc))).is_file(), f"Thiếu PNG cho icon {icon!r}")
        if cat_id == "zalo":
            for code in visible_keys[start:end]:
                ensure(code in ZALO_META, f"Thiếu ZALO_META cho {code!r}")

    # 2. Làm sạch thư mục đích và chép 1.383 PNG + 4 JSON + 6 SVG.
    for d in (out_emoji64_dir, out_reactions_dir):
        if d.exists():
            shutil.rmtree(d)
        d.mkdir(parents=True, exist_ok=True)
    out_zalo_pc.mkdir(parents=True, exist_ok=True)

    for fname in sorted(unique_pngs):
        shutil.copy2(src_emoji64_dir / fname, out_emoji64_dir / fname)

    for jname in json_files:
        shutil.copy2(src_emoji_dir / jname, out_zalo_pc / jname)

    for src_svg, dest_name in svg_sources:
        shutil.copy2(src_svg, out_reactions_dir / dest_name)

    # Bảng đảo từ khoá sg_emo.json -> danh sách từ khoá giữ nguyên thứ tự.
    sg_rev: dict[str, list[str]] = {}
    for kw, chars in sg_emo.items():
        for ch_target in chars:
            sg_rev.setdefault(ch_target, []).append(kw)
            stripped_target = ch_target.replace("\uFE0F", "")
            if stripped_target != ch_target:
                sg_rev.setdefault(stripped_target, []).append(kw)

    categories_out = []
    for start, end, cat_id, label, icon in CATEGORIES:
        icon_rc = emoji_rc.get(icon) or emoji_rc.get(icon.replace("\uFE0F", ""))
        ensure(icon_rc is not None, f"Thiếu iconTile cho {icon!r}")
        icon_tile = rc_to_tile(icon_rc)

        items_out = []
        for code in visible_keys[start:end]:
            ch = emoji_data[code]
            tile = rc_to_tile(emoji_rc[code])
            if cat_id == "zalo":
                en_name, vi_raw = ZALO_META[code]
                name = f"{en_name} {code}"
                vi = dedup_words(vi_raw.split())
            else:
                name = code.strip(":").replace("_", " ").replace("-", " ")
                kws: list[str] = []
                kws.extend(sg_rev.get(ch, []))
                ch_no_fe0f = ch.replace("\uFE0F", "")
                if ch_no_fe0f != ch:
                    kws.extend(sg_rev.get(ch_no_fe0f, []))
                vi = dedup_words(kws)
            items_out.append([ch, name, vi, tile, code])

        categories_out.append({
            "id": cat_id,
            "label": label,
            "icon": icon,
            "iconTile": icon_tile,
            "items": items_out,
        })

    # Bản đồ rc đầy đủ (2.735 khoá gốc + bí danh bỏ \uFE0F nếu chưa có).
    rc_out: dict[str, str] = {}
    for k, v in emoji_rc.items():
        rc_out[k] = rc_to_tile(v)
    for k, v in list(rc_out.items()):
        if "\uFE0F" in k:
            stripped = k.replace("\uFE0F", "")
            rc_out.setdefault(stripped, v)

    payload = {
        "baseUrl": "/ui/zalo-pc/emoji-64/",
        "reactionBaseUrl": "/ui/zalo-pc/reactions/",
        "reactions": REACTIONS_MAP,
        "categories": categories_out,
        "rc": rc_out,
    }
    js_text = (
        f"/* SINH TỰ ĐỘNG bởi tools/sync_zalo_pc_emoji.py — đừng sửa tay. {len(visible_keys)} emoji. */\n"
        f"window.EmojiData = {json.dumps(payload, ensure_ascii=False, separators=(',', ':'))};\n"
    )
    out_emoji_data_js.write_text(js_text, encoding="utf-8")

    # 3. Sinh src/rest/zalo_pc_assets.rs sắp xếp tăng dần theo đường dẫn URL.
    entries: list[tuple[str, str, str]] = []
    for file_path in out_zalo_pc.rglob("*"):
        if not file_path.is_file():
            continue
        ext = file_path.suffix.lower()
        ensure(ext in MIME_BY_EXT, f"Phần mở rộng không hỗ trợ: {file_path}")
        rel = file_path.relative_to(out_zalo_pc).as_posix()
        url_path = f"/ui/zalo-pc/{rel}"
        include_rel = f"../../static/zalo/zalo-pc/{rel}"
        entries.append((url_path, MIME_BY_EXT[ext], include_rel))

    entries.sort(key=lambda e: e[0])
    for i in range(len(entries) - 1):
        ensure(entries[i][0] < entries[i + 1][0], f"Trùng hoặc sai thứ tự: {entries[i][0]} vs {entries[i + 1][0]}")

    lines = [
        "// SINH TỰ ĐỘNG bởi tools/sync_zalo_pc_emoji.py — đừng sửa tay.",
        "",
        "pub(super) const ZALO_PC_ASSETS: &[(&str, &str, &[u8])] = &[",
    ]
    for url_path, mime, include_rel in entries:
        lines.append(
            f'    ({json.dumps(url_path, ensure_ascii=False)}, '
            f'{json.dumps(mime, ensure_ascii=False)}, '
            f'include_bytes!({json.dumps(include_rel, ensure_ascii=False)})),'
        )
    lines.extend([
        "];",
        "",
        "pub(super) fn lookup(path: &str) -> Option<(&'static str, &'static [u8])> {",
        "    let idx = ZALO_PC_ASSETS.binary_search_by(|entry| entry.0.cmp(path)).ok()?;",
        "    let &(_, mime, data) = &ZALO_PC_ASSETS[idx];",
        "    Some((mime, data))",
        "}",
        "",
    ])
    out_rust_assets.write_text("\n".join(lines), encoding="utf-8")

    cat_counts = {c["id"]: len(c["items"]) for c in categories_out}
    print(f"png_copied={len(unique_pngs)}")
    print(f"json_copied={len(json_files)}")
    print(f"svg_copied={len(REACTION_SVGS)}")
    print(f"visible_items={len(visible_keys)} categories={cat_counts}")
    print(f"rc_entries={len(rc_out)} (source={len(emoji_rc)})")
    print(f"rust_assets={len(entries)}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
