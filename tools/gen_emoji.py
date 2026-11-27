#!/usr/bin/env python3
"""Sinh static/zalo/emoji-data.js (bảng emoji cho bộ chọn dùng chung với Tele).

Nguồn: danh sách điểm mã có thuộc tính Unicode Emoji ∩ Extended_Pictographic do Node (V8) xuất ra `/tmp/emoji-cands.json`
(`node -e` đoạn đã ghi trong docs/EMOJI.md), tên tiếng Anh từ `unicodedata` (Unicode 13 — chỉ lấy emoji có tên ⇒ hiển thị được trên máy phổ biến),
từ khoá tiếng Việt viết tay cho các emoji hay dùng. Chạy lại: python3 tools/gen_emoji.py > static/zalo/emoji-data.js
"""
import json, sys, unicodedata

CANDS = json.load(open("/tmp/emoji-cands.json"))
SKIP = {0xA9, 0xAE, 0x203C, 0x2049, 0x2122, 0x2139}          # ký hiệu chữ, không phải emoji để chọn
VI = {
 "grinning face": "cười toe nhe răng", "grinning face with smiling eyes": "cười tít mắt vui", "face with tears of joy": "cười ra nước mắt haha",
 "smiling face with open mouth": "cười há miệng", "smiling face with smiling eyes": "cười dễ thương hạnh phúc", "winking face": "nháy mắt",
 "smiling face with heart-shaped eyes": "yêu mê tim mắt", "face throwing a kiss": "gửi nụ hôn", "kissing face": "hôn", "face savouring delicious food": "ngon lưỡi",
 "smiling face with sunglasses": "đeo kính ngầu", "thinking face": "suy nghĩ nghĩ ngợi", "loudly crying face": "khóc lớn hu hu", "crying face": "khóc buồn",
 "pensive face": "trầm ngâm buồn", "pouting face": "tức giận phẫn nộ", "angry face": "giận dữ", "face screaming in fear": "hét sợ hãi", "sleeping face": "ngủ",
 "face with rolling eyes": "trợn mắt chán", "face with look of triumph": "đắc ý", "zany face": "ngố điên", "partying face": "tiệc tùng ăn mừng",
 "hugging face": "ôm", "face with open mouth": "ngạc nhiên wow", "astonished face": "kinh ngạc", "relieved face": "nhẹ nhõm", "unamused face": "chán không vui",
 "thumbs up sign": "thích đồng ý like tốt", "thumbs down sign": "không thích dislike", "clapping hands sign": "vỗ tay", "person with folded hands": "cầu nguyện xin cảm ơn",
 "victory hand": "chiến thắng hòa bình", "ok hand sign": "ok được rồi", "waving hand sign": "vẫy tay chào", "flexed biceps": "cơ bắp mạnh mẽ cố lên",
 "handshake": "bắt tay", "white up pointing index": "chỉ lên", "fisted hand sign": "nắm đấm", "raised hand": "giơ tay",
 "heavy black heart": "tim yêu trái tim đỏ", "red heart": "tim yêu trái tim đỏ", "broken heart": "tan vỡ trái tim", "sparkling heart": "tim lấp lánh",
 "growing heart": "tim lớn", "blue heart": "tim xanh", "green heart": "tim xanh lá", "yellow heart": "tim vàng", "purple heart": "tim tím", "black heart": "tim đen",
 "two hearts": "hai trái tim", "revolving hearts": "tim xoay", "kiss mark": "dấu môi hôn", "fire": "lửa nóng hot", "collision symbol": "va chạm bùm",
 "pile of poo": "phân ị", "ghost": "ma", "skull": "đầu lâu", "party popper": "pháo giấy chúc mừng", "birthday cake": "bánh sinh nhật", "wrapped present": "quà tặng",
 "balloon": "bóng bay", "sparkles": "lấp lánh", "glowing star": "ngôi sao sáng", "white medium star": "ngôi sao", "sun with face": "mặt trời", "black sun with rays": "mặt trời nắng",
 "crescent moon": "trăng lưỡi liềm", "rainbow": "cầu vồng", "snowflake": "bông tuyết lạnh", "high voltage sign": "sét điện", "umbrella with rain drops": "ô mưa",
 "cherry blossom": "hoa anh đào", "rose": "hoa hồng", "tulip": "hoa tulip", "sunflower": "hoa hướng dương", "hibiscus": "hoa râm bụt", "bouquet": "bó hoa",
 "four leaf clover": "cỏ bốn lá may mắn", "palm tree": "cây cọ dừa", "christmas tree": "cây thông noel", "pine decoration": "cây tre tết", "tanabata tree": "cây ước",
 "dog face": "chó", "cat face": "mèo", "mouse face": "chuột", "cow face": "bò", "tiger face": "hổ cọp", "rabbit face": "thỏ", "pig face": "heo lợn", "monkey face": "khỉ",
 "horse face": "ngựa", "dragon face": "rồng", "snake": "rắn", "chicken": "gà", "rooster": "gà trống", "goat": "dê", "water buffalo": "trâu", "elephant": "voi", "butterfly": "bướm",
 "hamburger": "bánh hamburger", "pizza": "pizza", "french fries": "khoai tây chiên", "hot dog": "xúc xích", "spaghetti": "mì ý", "steaming bowl": "tô phở mì nóng",
 "sushi": "sushi", "cooked rice": "cơm", "bread": "bánh mì", "egg": "trứng", "cooking": "chiên trứng nấu", "ice cream": "kem", "chocolate bar": "sô cô la",
 "red apple": "táo", "banana": "chuối", "watermelon": "dưa hấu", "strawberry": "dâu tây", "pineapple": "dứa thơm", "grapes": "nho", "mango": "xoài", "peach": "đào",
 "hot beverage": "cà phê trà nóng", "beer mug": "bia", "clinking beer mugs": "cụng bia", "wine glass": "rượu vang", "cocktail glass": "cocktail", "bottle with popping cork": "sâm panh",
 "house building": "nhà", "office building": "toà nhà văn phòng", "school": "trường học", "hospital": "bệnh viện", "automobile": "ô tô xe hơi", "taxi": "taxi",
 "bus": "xe buýt", "racing motorcycle": "xe máy mô tô", "motor scooter": "xe tay ga xe máy", "motorcycle": "xe máy", "bicycle": "xe đạp", "airplane": "máy bay", "rocket": "tên lửa", "ship": "tàu thuỷ", "train": "tàu hoả", "fuel pump": "trạm xăng",
 "soccer ball": "bóng đá", "basketball and hoop": "bóng rổ", "tennis racquet and ball": "quần vợt", "trophy": "cúp chiến thắng", "video game": "chơi game",
 "musical note": "nốt nhạc", "microphone": "micro hát", "headphone": "tai nghe", "guitar": "đàn ghi ta", "clapper board": "phim quay", "artist palette": "bảng màu vẽ",
 "mobile phone": "điện thoại di động", "telephone receiver": "điện thoại ống nghe", "personal computer": "máy tính", "laptop computer": "máy tính xách tay", "camera": "máy ảnh",
 "video camera": "máy quay", "television": "tivi", "electric light bulb": "bóng đèn ý tưởng", "battery": "pin", "money bag": "túi tiền", "dollar banknote": "tiền đô",
 "credit card": "thẻ tín dụng", "gem stone": "kim cương đá quý", "key": "chìa khoá", "locked": "khoá", "bell": "chuông thông báo", "alarm clock": "đồng hồ báo thức",
 "books": "sách", "open book": "sách mở", "pencil": "bút chì", "memo": "ghi chú", "paperclip": "ghim kẹp giấy", "scissors": "kéo", "pushpin": "ghim", "round pushpin": "ghim đỏ",
 "white heavy check mark": "dấu tích đúng", "cross mark": "dấu x sai", "heavy check mark": "dấu tích", "warning sign": "cảnh báo", "no entry": "cấm", "hundred points symbol": "100 điểm tuyệt vời",
 "question mark ornament": "dấu hỏi", "heavy exclamation mark symbol": "dấu chấm than", "heavy plus sign": "dấu cộng", "heavy minus sign": "dấu trừ", "recycling symbol": "tái chế",
 "large red circle": "chấm tròn đỏ", "large blue circle": "chấm tròn xanh", "large green circle": "chấm tròn xanh lá", "large yellow circle": "chấm tròn vàng",
 "money-mouth face": "mặt tiền giàu", "nerd face": "mọt sách", "face with thermometer": "ốm sốt", "sneezing face": "hắt xì", "face with medical mask": "khẩu trang",
 "sleepy face": "buồn ngủ", "relieved face ": "nhẹ nhõm", "face with cold sweat": "toát mồ hôi lạnh", "face with stuck-out tongue": "lè lưỡi", "see-no-evil monkey": "khỉ che mắt",
}
CATS = [("recent", "Dùng gần đây", "🕘"), ("smileys", "Emoji & Con người", "😀"), ("people", "Cử chỉ & Cơ thể", "👋"), ("animals", "Động vật & Thiên nhiên", "🐶"),
        ("food", "Đồ ăn & Thức uống", "🍔"), ("activities", "Hoạt động", "⚽"), ("travel", "Du lịch & Địa điểm", "🚗"), ("objects", "Đồ vật", "💡"),
        ("symbols", "Biểu tượng", "❤️"), ("flags", "Cờ", "🏳️")]
def cat(cp):
    r = lambda a, b: a <= cp <= b
    if r(0x1F600, 0x1F637) or r(0x1F641, 0x1F644) or r(0x1F910, 0x1F915) or cp == 0x1F917 or r(0x1F920, 0x1F925) or r(0x1F927, 0x1F92F) or r(0x1F970, 0x1F976) or cp in (0x1F97A, 0x1F9D0, 0x2639, 0x263A, 0x1F608, 0x1F609, 0x1F4A9, 0x1F480, 0x1F47B, 0x1F47D, 0x1F47E, 0x1F47F, 0x1F916) or r(0x1F63A, 0x1F640) or r(0x1F648, 0x1F64A): return "smileys"
    if r(0x1F446, 0x1F450) or r(0x1F91A, 0x1F91F) or r(0x1F930, 0x1F93A) or cp in (0x261D, 0x270A, 0x270B, 0x270C, 0x270D, 0x1F4AA, 0x1F440, 0x1F441, 0x1F442, 0x1F443, 0x1F444, 0x1F445, 0x1F64B, 0x1F64C, 0x1F64D, 0x1F64E, 0x1F64F, 0x1F91D) or r(0x1F466, 0x1F478) or r(0x1F481, 0x1F487) or r(0x1F9B0, 0x1F9B7) or r(0x1F9D1, 0x1F9DF) or r(0x1F574, 0x1F575) or r(0x1F645, 0x1F647) or r(0x1F574, 0x1F57A): return "people"
    if r(0x1F400, 0x1F43F) or r(0x1F980, 0x1F9AE) or r(0x1F330, 0x1F344) or r(0x1F490, 0x1F490) or r(0x1F338, 0x1F33F) or cp in (0x1F331, 0x1F332, 0x1F333, 0x1F334, 0x1F335, 0x1F337, 0x2618, 0x1F3F5, 0x1F43E): return "animals"
    if r(0x1F345, 0x1F37F) or r(0x1F950, 0x1F96B) or r(0x1F9C0, 0x1F9CB) or cp in (0x1F96C, 0x1F96D, 0x1F96E, 0x1F96F, 0x2615, 0x1F9C2): return "food"
    if r(0x1F380, 0x1F3CF) or r(0x1F3D0, 0x1F3D3) or r(0x1F94A, 0x1F94F) or r(0x1F93B, 0x1F93F) or cp in (0x26BD, 0x26BE, 0x26F3, 0x26F8, 0x1F3AE, 0x1F3B0, 0x1F9E9, 0x1FA80, 0x1FA81, 0x265F, 0x1F9FF, 0x1F3A8, 0x1F3AD, 0x1F3A4, 0x1F3A7, 0x1F3B5, 0x1F3B6, 0x1F3B8): return "activities"
    if r(0x1F680, 0x1F6FF) or r(0x1F3D4, 0x1F3DF) or r(0x1F3E0, 0x1F3F0) or r(0x1F30D, 0x1F32C) or r(0x1F5FA, 0x1F5FF) or r(0x26F0, 0x26FA) or cp in (0x2708, 0x1F301, 0x1F302, 0x1F303, 0x1F304, 0x1F305, 0x1F306, 0x1F307, 0x1F308, 0x1F309, 0x1F30A, 0x1F30B, 0x1F30C, 0x26F4, 0x26F5, 0x2693, 0x231B, 0x231A, 0x23F0, 0x23F3, 0x2600, 0x2601, 0x2602, 0x2614, 0x26C4, 0x26C5, 0x2744, 0x26A1, 0x1F525): return "travel"
    if r(0x1F4A1, 0x1F4FF) or r(0x1F50B, 0x1F52E) or r(0x1F9E0, 0x1F9FE) or r(0x1F5A5, 0x1F5FF) or r(0x1F570, 0x1F579) or cp in (0x260E, 0x2328, 0x2709, 0x270F, 0x2712, 0x2702, 0x2692, 0x2694, 0x2699, 0x26CF, 0x26D3, 0x1F4DE, 0x1F4F1, 0x1F4BB): return "objects"
    return "symbols"

def need_vs16(cp, presentation): return not presentation
def main():
    items = {c[0]: [] for c in CATS}
    for cp, pres in CANDS:
        if cp in SKIP or 0x1F3FB <= cp <= 0x1F3FF: continue
        ch = chr(cp)
        try: name = unicodedata.name(ch).lower()
        except ValueError: continue                         # Unicode > 13: không có tên ⇒ bỏ (máy cũ chưa hiển thị được)
        if name.startswith(("regional indicator", "variation selector", "zero width")): continue
        items[cat(cp)].append([ch + ("️" if not pres else ""), name, VI.get(name, "")])
    flags = [("VN", "vietnam", "việt nam"), ("US", "united states", "mỹ hoa kỳ"), ("JP", "japan", "nhật bản"), ("KR", "south korea", "hàn quốc"), ("CN", "china", "trung quốc"),
             ("TH", "thailand", "thái lan"), ("SG", "singapore", "singapore"), ("MY", "malaysia", "malaysia"), ("ID", "indonesia", "indonesia"), ("PH", "philippines", "philippines"),
             ("LA", "laos", "lào"), ("KH", "cambodia", "campuchia"), ("IN", "india", "ấn độ"), ("GB", "united kingdom", "anh"), ("FR", "france", "pháp"), ("DE", "germany", "đức"),
             ("IT", "italy", "ý"), ("ES", "spain", "tây ban nha"), ("RU", "russia", "nga"), ("AU", "australia", "úc"), ("CA", "canada", "canada"), ("BR", "brazil", "brazil"),
             ("TW", "taiwan", "đài loan"), ("HK", "hong kong", "hồng kông"), ("NL", "netherlands", "hà lan"), ("CH", "switzerland", "thuỵ sĩ"), ("SE", "sweden", "thuỵ điển"),
             ("TR", "turkey", "thổ nhĩ kỳ"), ("SA", "saudi arabia", "ả rập xê út"), ("AE", "united arab emirates", "các tiểu vương quốc ả rập"), ("EG", "egypt", "ai cập"), ("MX", "mexico", "mexico"),
             ("AR", "argentina", "argentina"), ("NZ", "new zealand", "new zealand"), ("PL", "poland", "ba lan"), ("UA", "ukraine", "ukraine"), ("PT", "portugal", "bồ đào nha")]
    for code, en, vi in flags:
        items["flags"].append(["".join(chr(0x1F1E6 + ord(c) - 65) for c in code), "flag " + en, "cờ " + vi])
    cats = [{"id": i, "label": l, "icon": ic, "items": items.get(i, [])} for i, l, ic in CATS if i != "recent"]
    total = sum(len(c["items"]) for c in cats)
    sys.stdout.write("/* SINH TỰ ĐỘNG bởi tools/gen_emoji.py — đừng sửa tay. %d emoji. */\nwindow.EmojiData = %s;\n" % (total, json.dumps({"categories": cats}, ensure_ascii=False, separators=(",", ":"))))
    sys.stderr.write("tổng %d emoji; theo nhóm: %s\n" % (total, {c["id"]: len(c["items"]) for c in cats}))
main()
