//! Định dạng chữ cho tin nhắn Zalo: markdown nhẹ, tự nhấn mạnh số, emoji, style UTF-16 và kiểm tra ai_markup.
use std::collections::{BTreeSet, HashMap};
use serde_json::{Value, json};
use unicode_normalization::UnicodeNormalization;

pub const MAX_STYLES: usize = 200;
const HEADING_MAX: usize = 60;
const AI_FAKE_TAG_MAX_LEN: usize = 24;

pub const STYLE_SIZE: &[&str] = &["off", "small", "big", "auto"];
pub const STYLE_COLOR: &[&str] = &["off", "auto", "red", "orange", "yellow", "green"];
pub const STYLE_TOGGLE: &[&str] = &["off", "on", "auto"];
pub const STYLE_AUTO_COLOR: &[&str] = &["red", "orange", "yellow", "green"];

pub const COLORS: &[(&str, &str)] = &[
    ("red", "c_db342e"),
    ("orange", "c_f27806"),
    ("yellow", "c_f7b503"),
    ("green", "c_15a85f"),
];

pub const SIZES: &[(&str, &str)] = &[("small", "f_13"), ("big", "f_18")];

const ALIASES: &[(&str, &str)] = &[
    ("đỏ", "red"),
    ("do", "red"),
    ("cam", "orange"),
    ("vàng", "yellow"),
    ("vang", "yellow"),
    ("xanh", "green"),
    ("lam", "green"),
    ("nhỏ", "small"),
    ("nho", "small"),
    ("to", "big"),
];

const BASIC: &[&str] = &["b", "i", "u", "s"];
const LISTS: &[&str] = &["lst_1", "lst_2"];

pub const EMOJI: &[(&str, &str)] = &[
    ("ok", "✅"),
    ("xong", "✅"),
    ("check", "✅"),
    ("x", "❌"),
    ("loi", "❌"),
    ("error", "❌"),
    ("warn", "⚠️"),
    ("canhbao", "⚠️"),
    ("alert", "🚨"),
    ("khancap", "🚨"),
    ("info", "ℹ️"),
    ("thongtin", "ℹ️"),
    ("hoi", "❓"),
    ("question", "❓"),
    ("idea", "💡"),
    ("den", "💡"),
    ("fire", "🔥"),
    ("chay", "🔥"),
    ("water", "💧"),
    ("nuoc", "💧"),
    ("doam", "💧"),
    ("temp", "🌡️"),
    ("nhietdo", "🌡️"),
    ("sun", "☀️"),
    ("nang", "☀️"),
    ("rain", "🌧️"),
    ("mua", "🌧️"),
    ("moon", "🌙"),
    ("dem", "🌙"),
    ("door", "🚪"),
    ("cua", "🚪"),
    ("lock", "🔒"),
    ("khoa", "🔒"),
    ("unlock", "🔓"),
    ("mokhoa", "🔓"),
    ("bell", "🔔"),
    ("chuong", "🔔"),
    ("home", "🏠"),
    ("nha", "🏠"),
    ("car", "🚗"),
    ("xe", "🚗"),
    ("wifi", "📶"),
    ("battery", "🔋"),
    ("pin", "🔋"),
    ("power", "⚡"),
    ("dien", "⚡"),
    ("tv", "📺"),
    ("music", "🎵"),
    ("nhac", "🎵"),
    ("camera", "📷"),
    ("video", "🎥"),
    ("phone", "📞"),
    ("goi", "📞"),
    ("time", "⏰"),
    ("gio", "⏰"),
    ("calendar", "📅"),
    ("lich", "📅"),
    ("heart", "❤️"),
    ("tim", "❤️"),
    ("like", "👍"),
    ("thich", "👍"),
    ("clap", "👏"),
    ("party", "🎉"),
    ("chucmung", "🎉"),
    ("star", "⭐"),
    ("money", "💰"),
    ("tien", "💰"),
];

pub const REACTION_ICONS: &[(&str, i64, &str)] = &[
    ("haha", 0, ":>"),
    ("like", 3, "/-strong"),
    ("heart", 5, "/-heart"),
    ("wow", 32, ":o"),
    ("cry", 2, ":-(("),
    ("angry", 20, ":-h"),
    ("kiss", 8, ":-*"),
    ("tears_of_joy", 7, ":')"),
    ("shit", 66, "/-shit"),
    ("rose", 120, "/-rose"),
    ("broken_heart", 65, "/-break"),
    ("dislike", 4, "/-weak"),
    ("love", 29, ";xx"),
    ("confused", 51, ";-/"),
    ("wink", 45, ";-)"),
    ("fade", 121, "/-fade"),
    ("sun", 67, "/-li"),
    ("birthday", 126, "/-bd"),
    ("bomb", 127, "/-bome"),
    ("ok", 68, "/-ok"),
    ("peace", 69, "/-v"),
    ("thanks", 70, "/-thanks"),
    ("punch", 71, "/-punch"),
    ("share", 72, "/-share"),
    ("pray", 73, "_()_"),
    ("no", 131, "/-no"),
    ("bad", 132, "/-bad"),
    ("love_you", 133, "/-loveu"),
    ("sad", 1, "--b"),
    ("very_sad", 16, ":(("),
    ("cool", 21, "x-)"),
    ("nerd", 22, "8-)"),
    ("big_smile", 23, ";-d"),
    ("sunglasses", 26, "b-)"),
    ("neutral", 30, ":--|"),
    ("sad_face", 35, "p-("),
    ("bye", 36, ":-bye"),
    ("sleepy", 38, "|-)"),
    ("wipe", 39, ":wipe"),
    ("dig", 42, ":-dig"),
    ("anguish", 44, "&-("),
    ("handclap", 46, ":handclap"),
    ("angry_face", 47, ">-|"),
    ("f_chair", 48, ":-f"),
    ("l_chair", 49, ":-l"),
    ("r_chair", 50, ":-r"),
    ("silent", 52, ";-x"),
    ("surprise", 53, ":-o"),
    ("embarrassed", 54, ";-s"),
    ("afraid", 60, ";-a"),
    ("sad2", 61, ":-<"),
    ("big_laugh", 62, ":))"),
    ("rich", 63, "$-)"),
    ("beer", 99, "/-beer"),
];

const AUTO_EMOJI_RULES: &[(&[&str], &str)] = &[
    (
        &[
            "cảnh báo",
            "nguy hiểm",
            "khẩn cấp",
            "báo động",
            "cháy",
            "khói",
            "rò rỉ",
            "ngập",
            "xâm nhập",
        ],
        "🚨",
    ),
    (
        &[
            "lỗi",
            "thất bại",
            "không thể",
            "hỏng",
            "mất kết nối",
            "không kết nối",
        ],
        "❌",
    ),
    (
        &["chú ý", "lưu ý", "cẩn thận", "sắp hết", "pin yếu"],
        "⚠️",
    ),
    (
        &[
            "thành công",
            "hoàn tất",
            "hoàn thành",
            "đã xong",
            "xong rồi",
            "đã bật",
            "đã tắt",
            "đã mở",
            "đã đóng",
            "đã khoá",
            "đã khóa",
        ],
        "✅",
    ),
    (&["nhiệt độ"], "🌡️"),
    (&["độ ẩm"], "💧"),
    (&["đèn"], "💡"),
    (&["cửa"], "🚪"),
    (&["mưa"], "🌧️"),
    (&["nắng"], "☀️"),
];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Style {
    pub size: &'static str,
    pub color: &'static str,
    pub bold: &'static str,
    pub italic: &'static str,
    pub underline: &'static str,
    pub heading: &'static str,
    pub auto_color: &'static str,
}

impl Default for Style {
    fn default() -> Self {
        Self {
            size: "off",
            color: "off",
            bold: "off",
            italic: "off",
            underline: "off",
            heading: "off",
            auto_color: "red",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AiMarkupOutcome {
    pub accepted: bool,
    pub text: String,
    pub format: &'static str,
    pub style: Style,
    pub auto_emoji: bool,
}

pub fn utf16_len(s: &str) -> usize {
    s.encode_utf16().count()
}

fn lookup_pair(table: &[(&str, &'static str)], key: &str) -> Option<&'static str> {
    table.iter().find(|&&(k, _)| k == key).map(|&(_, v)| v)
}

fn alias_name(name: &str) -> &str {
    ALIASES
        .iter()
        .find(|&&(k, _)| k == name)
        .map_or(name, |&(_, v)| v)
}

fn color_code(name: &str) -> Option<&'static str> {
    lookup_pair(COLORS, name)
}

fn size_code(name: &str) -> Option<&'static str> {
    lookup_pair(SIZES, name)
}

fn is_known_tag(raw_name: &str) -> bool {
    let name = alias_name(raw_name);
    color_code(name).is_some() || size_code(name).is_some()
}

fn token_ok(tok: &str) -> bool {
    COLORS.iter().any(|&(_, c)| c == tok)
        || SIZES.iter().any(|&(_, s)| s == tok)
        || BASIC.contains(&tok)
        || LISTS.contains(&tok)
        || matches!(tok, "ind_10" | "ind_20" | "ind_30" | "ind_40")
}

fn parse_style_int(value: Option<&Value>) -> Option<i64> {
    match value? {
        Value::Number(n) => n.as_i64(),
        Value::String(s) => s.trim().parse::<i64>().ok(),
        _ => None,
    }
}

pub fn has_non_empty_styles(value: &Value) -> bool {
    match value {
        Value::Null | Value::Bool(false) => false,
        Value::Array(items) => !items.is_empty(),
        _ => true,
    }
}

pub fn validate_styles(message: &str, styles: Option<&Value>) -> Result<Vec<Value>, String> {
    let Some(value) = styles else {
        return Ok(Vec::new());
    };
    match value {
        Value::Null | Value::Bool(false) => return Ok(Vec::new()),
        Value::Array(items) if items.is_empty() => return Ok(Vec::new()),
        Value::Array(_) => {}
        _ => {
            return Err(format!(
                "styles phải là danh sách (tối đa {MAX_STYLES} mục)"
            ));
        }
    }
    let list = value.as_array().unwrap();
    if list.len() > MAX_STYLES {
        return Err(format!(
            "styles phải là danh sách (tối đa {MAX_STYLES} mục)"
        ));
    }
    let total = utf16_len(message) as i64;
    let mut out = Vec::with_capacity(list.len());
    for e in list {
        let Some(obj) = e.as_object() else {
            return Err("mỗi style cần start, len (số) và st (mã)".into());
        };
        let Some(start) = parse_style_int(obj.get("start")) else {
            return Err("mỗi style cần start, len (số) và st (mã)".into());
        };
        let Some(length) = parse_style_int(obj.get("len")) else {
            return Err("mỗi style cần start, len (số) và st (mã)".into());
        };
        let Some(st) = obj.get("st").and_then(Value::as_str) else {
            return Err("mỗi style cần start, len (số) và st (mã)".into());
        };
        let toks: Vec<&str> = st
            .split(',')
            .map(str::trim)
            .filter(|t| !t.is_empty())
            .collect();
        if toks.is_empty() || !toks.iter().all(|t| token_ok(t)) {
            return Err(format!(
                "mã style không hợp lệ: {st:?} (hợp lệ: b i u s f_13 f_18 c_db342e c_f27806 c_f7b503 c_15a85f lst_1 lst_2 ind_10..ind_40)"
            ));
        }
        if start < 0 || length <= 0 || start.checked_add(length).is_none_or(|end| end > total) {
            return Err(format!(
                "style vượt ngoài nội dung (start={start} len={length}, nội dung dài {total} đơn vị UTF-16)"
            ));
        }
        out.push(json!({"start": start, "len": length, "st": toks.join(",")}));
    }
    Ok(out)
}

pub fn text_properties(styles: &[Value]) -> String {
    json!({"styles": styles, "ver": 0}).to_string()
}

fn order_tokens(tokens: &BTreeSet<&'static str>) -> String {
    let mut items: Vec<&'static str> = tokens.iter().copied().collect();
    items.sort_by_key(|&t| {
        let rank = if t.starts_with("f_") {
            0u8
        } else if t.starts_with("c_") {
            1
        } else if BASIC.contains(&t) {
            2
        } else {
            3
        };
        (rank, t)
    });
    items.join(",")
}

fn runs(chars: &[char], marks: &[BTreeSet<&'static str>]) -> Vec<Value> {
    struct Run {
        start: usize,
        end: usize,
        mk: BTreeSet<&'static str>,
    }
    let mut out = Vec::new();
    let mut pos = 0usize;
    let mut current: Option<Run> = None;
    for (&ch, mk) in chars.iter().zip(marks.iter()) {
        let n = ch.len_utf16();
        if ch != '\n' && !mk.is_empty() {
            match current.as_mut() {
                Some(run) if run.mk == *mk && run.end == pos => {
                    run.end = pos + n;
                }
                _ => {
                    if let Some(prev) = current.take() {
                        out.push(json!({
                            "start": prev.start,
                            "len": prev.end - prev.start,
                            "st": order_tokens(&prev.mk),
                        }));
                    }
                    current = Some(Run {
                        start: pos,
                        end: pos + n,
                        mk: mk.clone(),
                    });
                }
            }
        } else if let Some(prev) = current.take() {
            out.push(json!({
                "start": prev.start,
                "len": prev.end - prev.start,
                "st": order_tokens(&prev.mk),
            }));
        }
        pos += n;
    }
    if let Some(prev) = current {
        out.push(json!({
            "start": prev.start,
            "len": prev.end - prev.start,
            "st": order_tokens(&prev.mk),
        }));
    }
    out
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum CharMask {
    Normal,
    Skip,
    Literal,
}

fn closer_ahead(chars: &[char], marker: &[char], i: usize, char_masks: &[CharMask]) -> bool {
    let start = i + marker.len();
    start < chars.len()
        && chars[start..]
            .windows(marker.len())
            .enumerate()
            .any(|(offset, w)| {
                w == marker
                    && (0..marker.len()).all(|k| {
                        char_masks
                            .get(start + offset + k)
                            .copied()
                            .unwrap_or(CharMask::Normal)
                            == CharMask::Normal
                    })
            })
}

fn parse_tag(chars: &[char], i: usize) -> Option<(bool, String, usize)> {
    if i >= chars.len() || chars[i] != '{' {
        return None;
    }
    // Mô hình hay viết thẻ có khoảng trắng («{ cam }», «{/ cam }»): bỏ dấu cách/tab ở hai đầu tên thẻ (19/12 — thẻ
    // mở có cách bị bỏ sót nên «{ cam }…{/cam}» lọt nguyên văn ra Zalo). Không nhận xuống dòng; tên vẫn không có cách giữa.
    let is_pad = |c: char| c == ' ' || c == '\t';
    let mut pos = i + 1;
    while pos < chars.len() && is_pad(chars[pos]) { pos += 1; }
    let closing = if pos < chars.len() && chars[pos] == '/' {
        pos += 1;
        true
    } else {
        false
    };
    while pos < chars.len() && is_pad(chars[pos]) { pos += 1; }
    let mut name = String::new();
    let mut count = 0usize;
    while pos < chars.len() {
        let ch = chars[pos];
        if ch == '}' {
            return Some((closing, name, pos + 1));
        }
        if is_pad(ch) && !name.is_empty() {
            let mut end = pos;
            while end < chars.len() && is_pad(chars[end]) { end += 1; }
            return (end < chars.len() && chars[end] == '}').then(|| (closing, name, end + 1));
        }
        if ch == '{' || ch.is_whitespace() || count >= 8 {
            return None;
        }
        name.push(ch);
        count += 1;
        pos += 1;
    }
    None
}

fn is_inline_escape(c: char) -> bool {
    matches!(c, '*' | '_' | '~' | '{' | '}' | '\\' | '#' | '-')
}

fn is_inline_escape_byte(b: u8) -> bool {
    matches!(b, b'*' | b'_' | b'~' | b'{' | b'}' | b'\\' | b'#' | b'-')
}

fn parse_ai_fake_tag(chars: &[char], i: usize) -> Option<usize> {
    if i >= chars.len() || chars[i] != '{' {
        return None;
    }
    let mut pos = i + 1;
    if pos < chars.len() && chars[pos] == '/' {
        pos += 1;
    }
    let mut raw = String::new();
    let mut raw_count = 0usize;
    while pos < chars.len() {
        let ch = chars[pos];
        if ch == '}' {
            if raw.is_empty() {
                return None;
            }
            let name: String = raw.nfc().collect();
            let mut count = 0usize;
            let mut has_letter = false;
            for nch in name.chars() {
                count += 1;
                if count > AI_FAKE_TAG_MAX_LEN {
                    return None;
                }
                if nch.is_alphabetic() {
                    has_letter = true;
                } else if !matches!(nch, ' ' | '_' | '-') {
                    return None;
                }
            }
            // «{ cam }» là thẻ thật có khoảng trắng (parse_tag cũng bỏ cách hai đầu) — không được coi là thẻ giả rồi xoá,
            // kẻo thẻ mở biến mất còn «{/cam}» lọt nguyên văn ra Zalo (19/12).
            if has_letter && !is_known_tag(name.trim()) {
                return Some(pos + 1);
            }
            return None;
        }
        if matches!(ch, '{' | '\n' | '\r') || raw_count >= AI_FAKE_TAG_MAX_LEN * 4 {
            return None;
        }
        raw.push(ch);
        raw_count += 1;
        pos += 1;
    }
    None
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum JsonState {
    ObjStart,
    ObjColon,
    ObjValue,
    ObjCommaOrEnd,
    ObjKey,
    ArrStart,
    ArrValue,
    ArrCommaOrEnd,
}

struct JsonFrame {
    start: usize,
    state: JsonState,
    valid_children: Vec<(usize, usize)>,
    first_str_bracket: Option<usize>,
}

fn skip_json_ws(bytes: &[u8], pos: &mut usize) {
    while *pos < bytes.len() && matches!(bytes[*pos], b' ' | b'\t' | b'\n' | b'\r') {
        *pos += 1;
    }
}

fn parse_hex4(bytes: &[u8], pos: usize) -> Option<u16> {
    let end = pos.checked_add(4)?;
    let slice = bytes.get(pos..end)?;
    let mut val = 0u16;
    for &b in slice {
        let d = match b {
            b'0'..=b'9' => b - b'0',
            b'a'..=b'f' => b - b'a' + 10,
            b'A'..=b'F' => b - b'A' + 10,
            _ => return None,
        };
        val = (val << 4) | u16::from(d);
    }
    Some(val)
}

fn scan_json_string(bytes: &[u8], start: usize) -> Result<usize, usize> {
    let n = bytes.len();
    if bytes.get(start) != Some(&b'"') {
        return Err(start.saturating_add(1).min(n));
    }
    let mut pos = start + 1;
    while pos < n {
        let b = bytes[pos];
        if b < 0x20 {
            return Err(pos);
        }
        if b == b'"' {
            return Ok(pos + 1);
        }
        if b == b'\\' {
            pos += 1;
            if pos >= n {
                return Err(n);
            }
            match bytes[pos] {
                b'"' | b'\\' | b'/' | b'b' | b'f' | b'n' | b'r' | b't' => {
                    pos += 1;
                }
                b'u' => {
                    pos += 1;
                    let Some(code) = parse_hex4(bytes, pos) else {
                        return Err(pos);
                    };
                    pos += 4;
                    if (0xDC00..=0xDFFF).contains(&code) {
                        return Err(pos);
                    }
                    if (0xD800..=0xDBFF).contains(&code) {
                        if bytes.get(pos..pos + 2) != Some(b"\\u") {
                            return Err(pos);
                        }
                        pos += 2;
                        let Some(low) = parse_hex4(bytes, pos) else {
                            return Err(pos);
                        };
                        if !(0xDC00..=0xDFFF).contains(&low) {
                            return Err(pos);
                        }
                        pos += 4;
                    }
                }
                _ => return Err(pos),
            }
            continue;
        }
        pos += 1;
    }
    Err(n)
}

fn scan_json_number(bytes: &[u8], start: usize) -> Result<usize, usize> {
    let n = bytes.len();
    let mut pos = start;
    if pos < n && bytes[pos] == b'-' {
        pos += 1;
    }
    if pos >= n {
        return Err(pos);
    }
    match bytes[pos] {
        b'0' => pos += 1,
        b'1'..=b'9' => {
            pos += 1;
            while pos < n && bytes[pos].is_ascii_digit() {
                pos += 1;
            }
        }
        _ => return Err(pos),
    }
    if pos < n && bytes[pos] == b'.' {
        pos += 1;
        if pos >= n || !bytes[pos].is_ascii_digit() {
            return Err(pos);
        }
        while pos < n && bytes[pos].is_ascii_digit() {
            pos += 1;
        }
    }
    if pos < n && matches!(bytes[pos], b'e' | b'E') {
        pos += 1;
        if pos < n && matches!(bytes[pos], b'+' | b'-') {
            pos += 1;
        }
        if pos >= n || !bytes[pos].is_ascii_digit() {
            return Err(pos);
        }
        while pos < n && bytes[pos].is_ascii_digit() {
            pos += 1;
        }
    }
    Ok(pos)
}

fn scan_json_literal(bytes: &[u8], start: usize, lit: &[u8]) -> Result<usize, usize> {
    for (k, &expected) in lit.iter().enumerate() {
        let idx = start + k;
        let Some(&actual) = bytes.get(idx) else {
            return Err(bytes.len());
        };
        if actual != expected {
            return Err(idx);
        }
    }
    Ok(start + lit.len())
}

const JSON_SCAN_FAILED: usize = usize::MAX;

fn set_json_memo(memo: &mut Vec<usize>, n: usize, idx: usize, val: usize) {
    if memo.is_empty() {
        memo.resize(n, 0);
    }
    memo[idx] = val;
}

fn find_first_container_in_slice(bytes: &[u8], start: usize, end: usize) -> Option<usize> {
    let mut k = start;
    while k < end {
        if bytes[k] == b'\\' && k + 1 < end && is_inline_escape_byte(bytes[k + 1]) {
            k += 2;
            continue;
        }
        if matches!(bytes[k], b'{' | b'[') {
            return Some(k);
        }
        k += 1;
    }
    None
}

fn record_string_bracket(frame: &mut JsonFrame, bytes: &[u8], str_start: usize, scan_end: usize) {
    if frame.first_str_bracket.is_none() {
        frame.first_str_bracket = find_first_container_in_slice(bytes, str_start + 1, scan_end);
    }
}

fn record_valid_span(
    stack: &mut [JsonFrame],
    spans: &mut Vec<(usize, usize)>,
    memo: &mut Vec<usize>,
    n: usize,
    start: usize,
    end: usize,
) {
    if let Some(parent) = stack.last_mut() {
        set_json_memo(memo, n, start, end);
        parent.valid_children.push((start, end));
    } else {
        spans.push((start, end));
    }
}

fn find_json_byte_spans(text: &str) -> Vec<(usize, usize)> {
    if !text.contains('{') && !text.contains('[') {
        return Vec::new();
    }
    let bytes = text.as_bytes();
    let n = bytes.len();
    let mut spans = Vec::new();
    let mut memo: Vec<usize> = Vec::new();
    let mut i = 0usize;
    while i < n {
        let b = bytes[i];
        if b == b'\\' && i + 1 < n && is_inline_escape_byte(bytes[i + 1]) {
            i += 2;
            continue;
        }
        if !matches!(b, b'{' | b'[') {
            i += 1;
            continue;
        }
        if let Some(&cached) = memo.get(i) {
            if cached == JSON_SCAN_FAILED {
                i += 1;
                continue;
            }
            if cached > 0 {
                spans.push((i, cached));
                i = cached;
                continue;
            }
        }
        let mut stack = vec![JsonFrame {
            start: i,
            state: if b == b'{' {
                JsonState::ObjStart
            } else {
                JsonState::ArrStart
            },
            valid_children: Vec::new(),
            first_str_bracket: None,
        }];
        let mut pos = i + 1;
        let mut failed = false;
        while let Some(state) = stack.last().map(|f| f.state) {
            match state {
                JsonState::ObjStart => {
                    skip_json_ws(bytes, &mut pos);
                    if pos >= n {
                        failed = true;
                        break;
                    }
                    if bytes[pos] == b'}' {
                        pos += 1;
                        let frame = stack.pop().unwrap();
                        record_valid_span(&mut stack, &mut spans, &mut memo, n, frame.start, pos);
                    } else {
                        stack.last_mut().unwrap().state = JsonState::ObjKey;
                    }
                }
                JsonState::ObjKey => {
                    skip_json_ws(bytes, &mut pos);
                    if pos >= n || bytes[pos] != b'"' {
                        failed = true;
                        break;
                    }
                    let str_start = pos;
                    match scan_json_string(bytes, pos) {
                        Ok(end) => {
                            record_string_bracket(stack.last_mut().unwrap(), bytes, str_start, end);
                            pos = end;
                            stack.last_mut().unwrap().state = JsonState::ObjColon;
                        }
                        Err(err_pos) => {
                            record_string_bracket(
                                stack.last_mut().unwrap(),
                                bytes,
                                str_start,
                                err_pos,
                            );
                            pos = err_pos;
                            failed = true;
                            break;
                        }
                    }
                }
                JsonState::ObjColon => {
                    skip_json_ws(bytes, &mut pos);
                    if pos >= n || bytes[pos] != b':' {
                        failed = true;
                        break;
                    }
                    pos += 1;
                    stack.last_mut().unwrap().state = JsonState::ObjValue;
                }
                JsonState::ObjValue | JsonState::ArrValue => {
                    skip_json_ws(bytes, &mut pos);
                    if pos >= n {
                        failed = true;
                        break;
                    }
                    let next_state = if state == JsonState::ObjValue {
                        JsonState::ObjCommaOrEnd
                    } else {
                        JsonState::ArrCommaOrEnd
                    };
                    match bytes[pos] {
                        b'{' | b'[' => {
                            if let Some(&cached) = memo.get(pos) {
                                if cached == JSON_SCAN_FAILED {
                                    failed = true;
                                    break;
                                }
                                if cached > 0 {
                                    record_valid_span(
                                        &mut stack,
                                        &mut spans,
                                        &mut memo,
                                        n,
                                        pos,
                                        cached,
                                    );
                                    pos = cached;
                                    stack.last_mut().unwrap().state = next_state;
                                    continue;
                                }
                            }
                            let child_state = if bytes[pos] == b'{' {
                                JsonState::ObjStart
                            } else {
                                JsonState::ArrStart
                            };
                            stack.last_mut().unwrap().state = next_state;
                            stack.push(JsonFrame {
                                start: pos,
                                state: child_state,
                                valid_children: Vec::new(),
                                first_str_bracket: None,
                            });
                            pos += 1;
                        }
                        b'"' => {
                            let str_start = pos;
                            match scan_json_string(bytes, pos) {
                                Ok(end) => {
                                    record_string_bracket(
                                        stack.last_mut().unwrap(),
                                        bytes,
                                        str_start,
                                        end,
                                    );
                                    pos = end;
                                    stack.last_mut().unwrap().state = next_state;
                                }
                                Err(err_pos) => {
                                    record_string_bracket(
                                        stack.last_mut().unwrap(),
                                        bytes,
                                        str_start,
                                        err_pos,
                                    );
                                    pos = err_pos;
                                    failed = true;
                                    break;
                                }
                            }
                        }
                        b't' => match scan_json_literal(bytes, pos, b"true") {
                            Ok(end) => {
                                pos = end;
                                stack.last_mut().unwrap().state = next_state;
                            }
                            Err(err_pos) => {
                                pos = err_pos;
                                failed = true;
                                break;
                            }
                        },
                        b'f' => match scan_json_literal(bytes, pos, b"false") {
                            Ok(end) => {
                                pos = end;
                                stack.last_mut().unwrap().state = next_state;
                            }
                            Err(err_pos) => {
                                pos = err_pos;
                                failed = true;
                                break;
                            }
                        },
                        b'n' => match scan_json_literal(bytes, pos, b"null") {
                            Ok(end) => {
                                pos = end;
                                stack.last_mut().unwrap().state = next_state;
                            }
                            Err(err_pos) => {
                                pos = err_pos;
                                failed = true;
                                break;
                            }
                        },
                        b'-' | b'0'..=b'9' => match scan_json_number(bytes, pos) {
                            Ok(end) => {
                                pos = end;
                                stack.last_mut().unwrap().state = next_state;
                            }
                            Err(err_pos) => {
                                pos = err_pos;
                                failed = true;
                                break;
                            }
                        },
                        _ => {
                            failed = true;
                            break;
                        }
                    }
                }
                JsonState::ObjCommaOrEnd => {
                    skip_json_ws(bytes, &mut pos);
                    if pos >= n {
                        failed = true;
                        break;
                    }
                    match bytes[pos] {
                        b',' => {
                            pos += 1;
                            stack.last_mut().unwrap().state = JsonState::ObjKey;
                        }
                        b'}' => {
                            pos += 1;
                            let frame = stack.pop().unwrap();
                            record_valid_span(&mut stack, &mut spans, &mut memo, n, frame.start, pos);
                        }
                        _ => {
                            failed = true;
                            break;
                        }
                    }
                }
                JsonState::ArrStart => {
                    skip_json_ws(bytes, &mut pos);
                    if pos >= n {
                        failed = true;
                        break;
                    }
                    if bytes[pos] == b']' {
                        pos += 1;
                        let frame = stack.pop().unwrap();
                        record_valid_span(&mut stack, &mut spans, &mut memo, n, frame.start, pos);
                    } else {
                        stack.last_mut().unwrap().state = JsonState::ArrValue;
                    }
                }
                JsonState::ArrCommaOrEnd => {
                    skip_json_ws(bytes, &mut pos);
                    if pos >= n {
                        failed = true;
                        break;
                    }
                    match bytes[pos] {
                        b',' => {
                            pos += 1;
                            stack.last_mut().unwrap().state = JsonState::ArrValue;
                        }
                        b']' => {
                            pos += 1;
                            let frame = stack.pop().unwrap();
                            record_valid_span(&mut stack, &mut spans, &mut memo, n, frame.start, pos);
                        }
                        _ => {
                            failed = true;
                            break;
                        }
                    }
                }
            }
        }
        if failed {
            let earliest_bracket = stack.iter().filter_map(|f| f.first_str_bracket).min();
            let limit = earliest_bracket.unwrap_or(usize::MAX);
            for frame in stack.drain(..) {
                set_json_memo(&mut memo, n, frame.start, JSON_SCAN_FAILED);
                for (cs, ce) in frame.valid_children {
                    if ce <= limit {
                        spans.push((cs, ce));
                    }
                }
            }
            i = earliest_bracket.unwrap_or_else(|| pos.max(i + 1));
        } else {
            i = pos;
        }
    }
    spans
}

pub fn strip_ai_fake_tags(text: &str) -> String {
    if !text.contains('{') {
        return text.to_owned();
    }
    let json_byte_spans = find_json_byte_spans(text);
    let src: Vec<char> = text.chars().collect();
    let char_bytes: Vec<usize> = text.char_indices().map(|(b, _)| b).collect();
    let n = src.len();
    let mut out = String::with_capacity(text.len());
    let mut i = 0usize;
    let mut span_idx = 0usize;
    while i < n {
        while span_idx < json_byte_spans.len() && json_byte_spans[span_idx].1 <= char_bytes[i] {
            span_idx += 1;
        }
        if let Some(&(start_byte, end_byte)) = json_byte_spans.get(span_idx)
            && char_bytes[i] == start_byte
        {
            out.push_str(&text[start_byte..end_byte]);
            while i < n && char_bytes[i] < end_byte {
                i += 1;
            }
            span_idx += 1;
            continue;
        }
        let c = src[i];
        if c == '\\' && i + 1 < n && is_inline_escape(src[i + 1]) {
            out.push(c);
            out.push(src[i + 1]);
            i += 2;
            continue;
        }
        if c == '{'
            && let Some(end) = parse_ai_fake_tag(&src, i)
        {
            i = end;
            continue;
        }
        out.push(c);
        i += 1;
    }
    out
}

fn scan_markup_masks(text: &str, strip_ai_fake: bool, protect_json: bool) -> Vec<CharMask> {
    if !text.contains('{') && (!protect_json || !text.contains('[')) {
        return Vec::new();
    }
    let json_byte_spans = if protect_json {
        find_json_byte_spans(text)
    } else {
        Vec::new()
    };
    if json_byte_spans.is_empty() && !text.contains('{') {
        return Vec::new();
    }
    let src: Vec<char> = text.chars().collect();
    let char_bytes: Vec<usize> = if json_byte_spans.is_empty() {
        Vec::new()
    } else {
        text.char_indices().map(|(b, _)| b).collect()
    };
    let n = src.len();
    let mut marked = vec![CharMask::Normal; n];
    let mut any_marked = false;
    let mut span_idx = 0usize;
    let mut open: HashMap<String, Vec<(usize, usize)>> = HashMap::new();
    let mut i = 0usize;
    while i < n {
        if !json_byte_spans.is_empty() {
            while span_idx < json_byte_spans.len()
                && json_byte_spans[span_idx].1 <= char_bytes[i]
            {
                span_idx += 1;
            }
            if let Some(&(start_byte, end_byte)) = json_byte_spans.get(span_idx)
                && char_bytes[i] == start_byte
            {
                let start_char = i;
                while i < n && char_bytes[i] < end_byte {
                    i += 1;
                }
                marked[start_char..i].fill(CharMask::Literal);
                any_marked = true;
                span_idx += 1;
                continue;
            }
        }
        let c = src[i];
        if c == '\\' && i + 1 < n && is_inline_escape(src[i + 1]) {
            i += 2;
            continue;
        }
        if strip_ai_fake {
            if c == '{'
                && let Some(end) = parse_ai_fake_tag(&src, i)
            {
                marked[i..end].fill(CharMask::Skip);
                any_marked = true;
                i = end;
                continue;
            }
        } else if c == '{'
            && let Some((closing, raw_name, end)) = parse_tag(&src, i)
            && !raw_name.is_empty()
        {
            if !is_known_tag(&raw_name) {
                if closing {
                    if let Some((open_start, open_end)) =
                        open.get_mut(&raw_name).and_then(Vec::pop)
                    {
                        marked[open_start..open_end].fill(CharMask::Skip);
                        marked[i..end].fill(CharMask::Skip);
                        any_marked = true;
                    }
                } else {
                    open.entry(raw_name).or_default().push((i, end));
                }
            }
            i = end;
            continue;
        }
        i += 1;
    }
    if !any_marked {
        return Vec::new();
    }
    marked
}

fn inline_line(
    line: &str,
    base: &BTreeSet<&'static str>,
    char_masks: &[CharMask],
) -> (Vec<char>, Vec<BTreeSet<&'static str>>) {
    let src: Vec<char> = line.chars().collect();
    let n = src.len();
    let mut chars = Vec::with_capacity(n);
    let mut marks = Vec::with_capacity(n);
    let mut active: BTreeSet<&'static str> = BTreeSet::new();
    let mut tags: Vec<&'static str> = Vec::new();
    let mut i = 0usize;

    let emit = |c: char,
                chars: &mut Vec<char>,
                marks: &mut Vec<BTreeSet<&'static str>>,
                active: &BTreeSet<&'static str>,
                tags: &[&'static str]| {
        let mut st = base.clone();
        for &tok in active {
            st.insert(tok);
        }
        for kind in ["c_", "f_"] {
            if let Some(&top) = tags.iter().rfind(|&&t| t.starts_with(kind)) {
                st.retain(|t| !t.starts_with(kind));
                st.insert(top);
            }
        }
        chars.push(c);
        marks.push(st);
    };

    while i < n {
        match char_masks.get(i).copied().unwrap_or(CharMask::Normal) {
            CharMask::Skip => {
                i += 1;
                continue;
            }
            CharMask::Literal => {
                emit(src[i], &mut chars, &mut marks, &active, &tags);
                i += 1;
                continue;
            }
            CharMask::Normal => {}
        }
        let c = src[i];
        if c == '\\' && i + 1 < n && is_inline_escape(src[i + 1]) {
            emit(src[i + 1], &mut chars, &mut marks, &active, &tags);
            i += 2;
            continue;
        }
        let next_normal =
            char_masks.get(i + 1).copied().unwrap_or(CharMask::Normal) == CharMask::Normal;
        if i + 1 < n && next_normal {
            let toggled = match (c, src[i + 1]) {
                ('*', '*') => Some("b"),
                ('_', '_') => Some("u"),
                ('~', '~') => Some("s"),
                _ => None,
            };
            if let Some(tok) = toggled {
                let marker = [c, c];
                if active.contains(tok) || closer_ahead(&src, &marker, i, char_masks) {
                    if !active.remove(tok) {
                        active.insert(tok);
                    }
                    i += 2;
                    continue;
                }
            }
        }
        let is_double = i + 1 < n && next_normal && src[i + 1] == c;
        if matches!(c, '*' | '_') && !is_double {
            let prev = if i > 0 { src[i - 1] } else { ' ' };
            let nxt = if i + 1 < n { src[i + 1] } else { ' ' };
            let word = c == '_';
            if active.contains("i") {
                if !prev.is_whitespace() && !(word && nxt.is_alphanumeric()) {
                    active.remove("i");
                    i += 1;
                    continue;
                }
            } else if !nxt.is_whitespace()
                && !(word && prev.is_alphanumeric())
                && closer_ahead(&src, &[c], i, char_masks)
            {
                active.insert("i");
                i += 1;
                continue;
            }
        }
        if c == '{'
            && let Some((closing, raw_name, end)) = parse_tag(&src, i)
        {
            let name = alias_name(&raw_name);
            let code = color_code(name).or_else(|| size_code(name));
            if closing
                && !tags.is_empty()
                && (name.is_empty() || code.is_some_and(|cd| tags.contains(&cd)))
            {
                if name.is_empty() {
                    tags.pop();
                } else if let Some(cd) = code
                    && let Some(pos) = tags.iter().rposition(|&t| t == cd)
                {
                    tags.remove(pos);
                }
                i = end;
                continue;
            }
            if !closing
                && let Some(cd) = code
                && src[end..].windows(2).enumerate().any(|(offset, w)| {
                    w == ['{', '/']
                        && char_masks
                            .get(end + offset)
                            .copied()
                            .unwrap_or(CharMask::Normal)
                            != CharMask::Literal
                        && char_masks
                            .get(end + offset + 1)
                            .copied()
                            .unwrap_or(CharMask::Normal)
                            != CharMask::Literal
                })
            {
                tags.push(cd);
                i = end;
                continue;
            }
        }
        emit(c, &mut chars, &mut marks, &active, &tags);
        i += 1;
    }
    (chars, marks)
}

fn match_heading_prefix(line: &str) -> Option<usize> {
    let mut idx = 0usize;
    let mut hashes = 0usize;
    for ch in line.chars() {
        if ch == '#' && hashes < 3 && idx == hashes {
            hashes += 1;
            idx += ch.len_utf8();
        } else {
            break;
        }
    }
    if hashes == 0 {
        return None;
    }
    let rest = &line[idx..];
    let mut ws = 0usize;
    for ch in rest.chars() {
        if ch.is_whitespace() {
            ws += ch.len_utf8();
        } else {
            break;
        }
    }
    (ws > 0).then_some(idx + ws)
}

fn match_bullet_prefix(line: &str) -> Option<usize> {
    let mut idx = 0usize;
    for ch in line.chars() {
        if ch.is_whitespace() {
            idx += ch.len_utf8();
        } else {
            break;
        }
    }
    let rest = &line[idx..];
    let marker = rest.chars().next()?;
    if !matches!(marker, '-' | '*' | '•') {
        return None;
    }
    idx += marker.len_utf8();
    let mut ws = 0usize;
    for ch in line[idx..].chars() {
        if ch.is_whitespace() {
            ws += ch.len_utf8();
        } else {
            break;
        }
    }
    (ws > 0).then_some(idx + ws)
}

fn match_numbered_prefix(line: &str) -> Option<usize> {
    let mut idx = 0usize;
    for ch in line.chars() {
        if ch.is_whitespace() {
            idx += ch.len_utf8();
        } else {
            break;
        }
    }
    let mut digits = 0usize;
    for ch in line[idx..].chars() {
        if ch.is_ascii_digit() {
            digits += ch.len_utf8();
        } else {
            break;
        }
    }
    if digits == 0 {
        return None;
    }
    idx += digits;
    let punct = line[idx..].chars().next()?;
    if !matches!(punct, '.' | ')') {
        return None;
    }
    idx += punct.len_utf8();
    let mut ws = 0usize;
    for ch in line[idx..].chars() {
        if ch.is_whitespace() {
            ws += ch.len_utf8();
        } else {
            break;
        }
    }
    (ws > 0).then_some(idx + ws)
}

fn line_mark_end(line: &str) -> usize {
    match_heading_prefix(line)
        .or_else(|| match_bullet_prefix(line))
        .or_else(|| match_numbered_prefix(line))
        .unwrap_or(0)
}

fn from_markdown_with_mode(
    text: &str,
    strip_ai_fake: bool,
    protect_json: bool,
) -> (String, Vec<char>, Vec<BTreeSet<&'static str>>, Vec<Value>) {
    let mut chars = Vec::new();
    let mut marks = Vec::new();
    let mut line_styles = Vec::new();
    let mut pos = 0usize;
    let char_masks = scan_markup_masks(text, strip_ai_fake, protect_json);
    let mut char_offset = 0usize;
    for (k, raw_line) in text.split('\n').enumerate() {
        let raw_line_chars = raw_line.chars().count();
        let line_masks_full = if char_masks.is_empty() {
            &[][..]
        } else {
            char_masks
                .get(char_offset..char_offset + raw_line_chars)
                .unwrap_or(&[])
        };
        let line_starts_literal = line_masks_full.first().copied() == Some(CharMask::Literal);
        let mut line = raw_line;
        let mut base = BTreeSet::new();
        let mut lst = "";
        let mut prefix_chars = 0usize;
        if !line_starts_literal {
            if let Some(end) = match_heading_prefix(line) {
                prefix_chars = line[..end].chars().count();
                line = &line[end..];
                base.insert("f_18");
                base.insert("b");
            } else if let Some(end) = match_bullet_prefix(line) {
                prefix_chars = line[..end].chars().count();
                line = &line[end..];
                lst = "lst_1";
            } else if let Some(end) = match_numbered_prefix(line) {
                prefix_chars = line[..end].chars().count();
                line = &line[end..];
                lst = "lst_2";
            }
        }
        let line_masks = line_masks_full.get(prefix_chars..).unwrap_or(&[]);
        let (c, m) = inline_line(line, &base, line_masks);
        if !char_masks.is_empty() {
            char_offset += raw_line_chars + 1;
        }
        if k > 0 {
            chars.push('\n');
            marks.push(BTreeSet::new());
            pos += 1;
        }
        let width: usize = c.iter().map(|ch| ch.len_utf16()).sum();
        if !lst.is_empty() && width > 0 {
            line_styles.push(json!({"start": pos, "len": width, "st": lst}));
        }
        pos += width;
        chars.extend(c);
        marks.extend(m);
    }
    let plain: String = chars.iter().collect();
    (plain, chars, marks, line_styles)
}

pub fn from_markdown(text: &str) -> (String, Vec<char>, Vec<BTreeSet<&'static str>>, Vec<Value>) {
    from_markdown_with_mode(text, false, false)
}

fn is_word_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

fn is_letter(c: char) -> bool {
    c.is_alphabetic()
}

fn find_numbers(chars: &[char]) -> Vec<(usize, usize)> {
    let n = chars.len();
    let mut spans = Vec::new();
    let mut i = 0usize;
    while i < n {
        let lookbehind_blocked = i > 0
            && (is_word_char(chars[i - 1])
                || matches!(chars[i - 1], '.' | ',' | ':' | '/' | '+' | '-'));
        if lookbehind_blocked {
            i += 1;
            continue;
        }
        let mut cur = i;
        if matches!(chars[cur], '+' | '-') {
            if cur + 1 >= n || !chars[cur + 1].is_ascii_digit() {
                i += 1;
                continue;
            }
            cur += 1;
        } else if !chars[cur].is_ascii_digit() {
            i += 1;
            continue;
        }
        while cur < n && chars[cur].is_ascii_digit() {
            cur += 1;
        }
        while cur + 1 < n
            && matches!(chars[cur], '.' | ',' | ':' | '/')
            && chars[cur + 1].is_ascii_digit()
        {
            cur += 1;
            while cur < n && chars[cur].is_ascii_digit() {
                cur += 1;
            }
        }
        if cur < n {
            if chars[cur] == '°' {
                cur += 1;
                if cur < n && matches!(chars[cur], 'C' | 'F' | 'c' | 'f') {
                    cur += 1;
                }
            } else if chars[cur] == '%' {
                cur += 1;
            } else if is_letter(chars[cur]) {
                let mut k = 0usize;
                while cur + k < n && is_letter(chars[cur + k]) {
                    k += 1;
                }
                if (1..=4).contains(&k) && (cur + k == n || !is_word_char(chars[cur + k])) {
                    cur += k;
                }
            }
        }
        spans.push((i, cur));
        i = cur;
    }
    spans
}

pub fn auto_emphasis(
    plain: &str,
    _chars: &[char],
    marks: &[BTreeSet<&'static str>],
    color: &str,
) -> Vec<BTreeSet<&'static str>> {
    let code = color_code(color).unwrap_or("c_db342e");
    let plain_chars: Vec<char> = plain.chars().collect();
    let mut out = marks.to_vec();
    for (start, end) in find_numbers(&plain_chars) {
        let hi = end.min(out.len());
        for mk in &mut out[start..hi] {
            if !mk.iter().any(|t| t.starts_with("c_")) {
                mk.insert("b");
                mk.insert(code);
            }
        }
    }
    for mk in &mut out {
        if mk.contains("b") && !mk.iter().any(|t| t.starts_with("c_")) {
            mk.insert(code);
        }
    }
    out
}

fn has_emoji(text: &str) -> bool {
    text.trim().chars().take(2).any(|ch| (ch as u32) >= 0x2190)
}

pub fn expand_shortcodes(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let n = chars.len();
    let mut out = String::with_capacity(text.len());
    let mut i = 0usize;
    while i < n {
        if chars[i] == ':' {
            let max_end = n.min(i + 14);
            let mut matched = None;
            for j in (i + 2)..max_end {
                if chars[j] == ':' {
                    let key_ok = chars[(i + 1)..j]
                        .iter()
                        .all(|&ch| matches!(ch, 'a'..='z' | '0'..='9' | '_'));
                    if key_ok {
                        let key: String = chars[(i + 1)..j].iter().collect();
                        matched = Some((key, j + 1));
                    }
                    break;
                }
                if !matches!(chars[j - 1], 'a'..='z' | '0'..='9' | '_') {
                    break;
                }
            }
            if let Some((key, end)) = matched {
                if let Some(emoji) = lookup_pair(EMOJI, &key) {
                    out.push_str(emoji);
                } else {
                    for &ch in &chars[i..end] {
                        out.push(ch);
                    }
                }
                i = end;
                continue;
            }
        }
        out.push(chars[i]);
        i += 1;
    }
    out
}

fn expand_shortcodes_preserving_json(text: &str) -> String {
    if !text.contains(':') {
        return text.to_owned();
    }
    let spans = find_json_byte_spans(text);
    if spans.is_empty() {
        return expand_shortcodes(text);
    }
    let mut out = String::with_capacity(text.len());
    let mut cursor = 0usize;
    for (start, end) in spans {
        if cursor < start {
            out.push_str(&expand_shortcodes(&text[cursor..start]));
        }
        out.push_str(&text[start..end]);
        cursor = end;
    }
    if cursor < text.len() {
        out.push_str(&expand_shortcodes(&text[cursor..]));
    }
    out
}

pub fn normalize_emoji(value: Option<&Value>) -> Result<Option<String>, String> {
    let Some(val) = value else {
        return Ok(None);
    };
    let s = match val {
        Value::Null | Value::Bool(false) => return Ok(None),
        Value::String(s) => s,
        _ => return Err(emoji_error()),
    };
    let v = s.trim();
    if v.is_empty() {
        return Ok(None);
    }
    let name = v.trim_matches(':').to_lowercase();
    if let Some(emoji) = lookup_pair(EMOJI, &name) {
        return Ok(Some(emoji.to_owned()));
    }
    if v.chars().any(|c| c.is_ascii_alphanumeric())
        || utf16_len(v) > 16
        || !v.chars().any(|c| (c as u32) >= 0x2190)
    {
        return Err(emoji_error());
    }
    Ok(Some(v.to_owned()))
}

fn emoji_error() -> String {
    let mut keys: Vec<&str> = EMOJI.iter().map(|&(k, _)| k).collect();
    keys.sort_unstable();
    format!(
        "emoji phải là biểu tượng hoặc một tên trong bảng: {}",
        keys.join(", ")
    )
}

pub fn zalo_emoji_code(value: Option<&Value>) -> Result<Option<&'static str>, String> {
    let Some(val) = value else {
        return Ok(None);
    };
    let v = match val {
        Value::Null | Value::Bool(false) => return Ok(None),
        Value::String(s) => s.trim().to_lowercase(),
        _ => return Err(zalo_emoji_error()),
    };
    if v.is_empty() {
        return Ok(None);
    }
    REACTION_ICONS
        .iter()
        .find(|&&(k, _, _)| k == v)
        .map(|&(_, _, code)| Some(code))
        .ok_or_else(zalo_emoji_error)
}

fn zalo_emoji_error() -> String {
    let mut keys: Vec<&str> = REACTION_ICONS.iter().map(|&(k, _, _)| k).collect();
    keys.sort_unstable();
    format!("zalo_emoji phai la mot ten trong bang: {}", keys.join(", "))
}

fn add_prefix(line: &str, emoji: &str) -> String {
    let at = line_mark_end(line);
    format!("{}{} {}", &line[..at], emoji, &line[at..])
}

fn contains_word_phrase(haystack: &[char], needle: &str) -> bool {
    let needle_chars: Vec<char> = needle.chars().collect();
    let m = needle_chars.len();
    if m == 0 || m > haystack.len() {
        return false;
    }
    for i in 0..=haystack.len() - m {
        if haystack[i..i + m] == needle_chars[..] {
            let left_ok = i == 0 || !is_word_char(haystack[i - 1]);
            let right_ok = i + m == haystack.len() || !is_word_char(haystack[i + m]);
            if left_ok && right_ok {
                return true;
            }
        }
    }
    false
}

pub fn auto_emoji_text(text: &str) -> String {
    let mut out = Vec::new();
    for line in text.split('\n') {
        let mark_end = line_mark_end(line);
        let body = &line[mark_end..];
        let mut updated = line.to_owned();
        if !body.trim().is_empty() && !has_emoji(body) {
            let lower_chars: Vec<char> = body.to_lowercase().chars().collect();
            'rules: for &(patterns, emoji) in AUTO_EMOJI_RULES {
                for &pat in patterns {
                    if contains_word_phrase(&lower_chars, pat) {
                        updated = add_prefix(line, emoji);
                        break 'rules;
                    }
                }
            }
        }
        out.push(updated);
    }
    out.join("\n")
}

pub fn normalize_emphasis(value: Option<&Value>) -> Result<Option<&'static str>, String> {
    let Some(val) = value else {
        return Ok(None);
    };
    match val {
        Value::Null | Value::Bool(false) => Ok(None),
        Value::Bool(true) => Ok(Some("red")),
        Value::Number(n) => {
            if n.as_i64() == Some(0) || n.as_f64() == Some(0.0) {
                Ok(None)
            } else if n.as_i64() == Some(1) {
                Ok(Some("red"))
            } else {
                Err("auto_emphasis phải là red/orange/yellow/green (hoặc đỏ/cam/vàng/xanh), true hoặc để trống".into())
            }
        }
        Value::String(s) => {
            let v = s.trim().to_lowercase();
            if matches!(
                v.as_str(),
                "" | "false" | "0" | "off" | "no" | "none" | "tắt" | "tat"
            ) {
                return Ok(None);
            }
            if matches!(
                v.as_str(),
                "true" | "1" | "on" | "yes" | "auto" | "bật" | "bat"
            ) {
                return Ok(Some("red"));
            }
            let canon = alias_name(&v);
            COLORS
                .iter()
                .find(|&&(k, _)| k == canon)
                .map(|&(k, _)| Some(k))
                .ok_or_else(|| {
                    "auto_emphasis phải là red/orange/yellow/green (hoặc đỏ/cam/vàng/xanh), true hoặc để trống".into()
                })
        }
        _ => Err("auto_emphasis phải là red/orange/yellow/green (hoặc đỏ/cam/vàng/xanh), true hoặc để trống".into()),
    }
}

fn parse_mode(
    key: &str,
    value: Option<&Value>,
    allowed: &[&'static str],
    extra: &[(&str, &str)],
) -> Result<&'static str, String> {
    let Some(val) = value else {
        return Ok("off");
    };
    let raw = match val {
        Value::Null | Value::Bool(false) => return Ok("off"),
        Value::Bool(true) => {
            return Ok(if allowed.contains(&"on") {
                "on"
            } else {
                "auto"
            });
        }
        Value::Number(n) => n.to_string(),
        Value::String(s) => s.clone(),
        _ => return Err(format!("{key} phải là một trong: {}", allowed.join(", "))),
    };
    let trimmed = raw.trim().to_lowercase();
    let v = extra
        .iter()
        .find(|&&(k, _)| k == trimmed.as_str())
        .map_or(trimmed.as_str(), |&(_, mapped)| mapped);
    if matches!(
        v,
        "" | "off" | "false" | "0" | "no" | "none" | "tat" | "tắt" | "khong" | "không"
    ) {
        return Ok("off");
    }
    if matches!(v, "auto" | "tu dong" | "tự động") && allowed.contains(&"auto") {
        return Ok("auto");
    }
    if matches!(v, "on" | "true" | "1" | "yes" | "bat" | "bật" | "co" | "có")
        && allowed.contains(&"on")
    {
        return Ok("on");
    }
    if let Some(&found) = allowed.iter().find(|&&a| a == v) {
        return Ok(found);
    }
    Err(format!("{key} phải là một trong: {}", allowed.join(", ")))
}

pub fn normalize_style(value: Option<&Value>) -> Result<Style, String> {
    let Some(val) = value else {
        return Ok(Style::default());
    };
    match val {
        Value::Null | Value::Bool(false) => return Ok(Style::default()),
        Value::String(s) if s.is_empty() => return Ok(Style::default()),
        Value::Object(_) => {}
        _ => {
            return Err(
                "style phải là một đối tượng {size, color, bold, italic, underline, heading, auto_color}"
                    .into(),
            );
        }
    }
    let map = val.as_object().unwrap();
    let valid_keys = [
        "size",
        "color",
        "bold",
        "italic",
        "underline",
        "heading",
        "auto_color",
    ];
    let mut unknown: Vec<&str> = map
        .keys()
        .map(String::as_str)
        .filter(|k| !valid_keys.contains(k))
        .collect();
    if !unknown.is_empty() {
        unknown.sort_unstable();
        return Err(format!("style không có khoá: {}", unknown.join(", ")));
    }
    let size_extra = [
        ("nhỏ", "small"),
        ("nho", "small"),
        ("to", "big"),
        ("lớn", "big"),
    ];
    let size = parse_mode("size", map.get("size"), STYLE_SIZE, &size_extra)?;
    let color = parse_mode("color", map.get("color"), STYLE_COLOR, ALIASES)?;
    let bold = parse_mode("bold", map.get("bold"), STYLE_TOGGLE, &[])?;
    let italic = parse_mode("italic", map.get("italic"), STYLE_TOGGLE, &[])?;
    let underline = parse_mode("underline", map.get("underline"), STYLE_TOGGLE, &[])?;
    let heading = parse_mode("heading", map.get("heading"), STYLE_TOGGLE, &[])?;
    let ac_val = map.get("auto_color");
    let ac_empty = matches!(ac_val, None | Some(Value::Null) | Some(Value::Bool(false)))
        || ac_val.and_then(Value::as_str).is_some_and(str::is_empty);
    let mut auto_color = if ac_empty {
        "red"
    } else {
        parse_mode("auto_color", ac_val, STYLE_AUTO_COLOR, ALIASES)?
    };
    if auto_color == "off" {
        auto_color = "red";
    }
    Ok(Style {
        size,
        color,
        bold,
        italic,
        underline,
        heading,
        auto_color,
    })
}

pub fn style_is_active(style: &Style) -> bool {
    style.size != "off"
        || style.color != "off"
        || style.bold != "off"
        || style.italic != "off"
        || style.underline != "off"
        || style.heading != "off"
}

fn heading_spans(plain: &str, mode: &str) -> Vec<(usize, usize, &'static str)> {
    let mut lines = Vec::new();
    let mut pos = 0usize;
    for ln in plain.split('\n') {
        let len = ln.chars().count();
        lines.push((pos, pos + len, ln));
        pos += len + 1;
    }
    let filled: Vec<(usize, usize, &str)> = lines
        .into_iter()
        .filter(|(_, _, ln)| !ln.trim().is_empty())
        .collect();
    let mut spans = Vec::new();
    if mode == "on" && !filled.is_empty() {
        spans.push((filled[0].0, filled[0].1, "big"));
    } else if mode == "auto" && filled.len() >= 2 {
        let (a, b, ln) = filled[0];
        let s = ln.trim();
        if s.chars().count() <= HEADING_MAX
            && !s.ends_with(['.', '!', '?', '…', ',', ';', ':'])
        {
            spans.push((a, b, "big"));
        }
        for &(a, b, ln) in &filled[1..] {
            let s = ln.trim();
            if s.ends_with(':') && s.chars().count() <= HEADING_MAX {
                spans.push((a, b, "sub"));
            }
        }
    }
    spans
}

fn find_quoted(chars: &[char]) -> Vec<(usize, usize)> {
    let n = chars.len();
    let mut spans = Vec::new();
    let mut i = 0usize;
    while i < n {
        let ch = chars[i];
        let close = match ch {
            '"' => Some('"'),
            '“' => Some('”'),
            '‘' => Some('’'),
            ')' => None,
            '(' => Some(')'),
            _ => None,
        };
        if let Some(close_ch) = close {
            let is_paren = ch == '(';
            let mut j = i + 1;
            let mut found = None;
            while j < n {
                let cur = chars[j];
                if cur == '\n' || (is_paren && cur == '(') {
                    break;
                }
                if cur == close_ch {
                    if j > i + 1 {
                        found = Some(j + 1);
                    }
                    break;
                }
                j += 1;
            }
            if let Some(end) = found {
                spans.push((i, end));
                i = end;
                continue;
            }
        }
        i += 1;
    }
    spans
}

fn is_email_local(c: char) -> bool {
    is_word_char(c) || matches!(c, '.' | '+' | '-')
}

fn is_domain_label(c: char) -> bool {
    is_word_char(c) || c == '-'
}

fn is_domain_rest(c: char) -> bool {
    is_word_char(c) || matches!(c, '.' | '-')
}

fn match_http_link(chars: &[char], i: usize) -> Option<usize> {
    let n = chars.len();
    let rest_len = n - i;
    let prefix_len = if rest_len >= 7 && chars[i..i + 7] == ['h', 't', 't', 'p', ':', '/', '/'] {
        7
    } else if rest_len >= 8
        && chars[i..i + 8] == ['h', 't', 't', 'p', 's', ':', '/', '/']
    {
        8
    } else {
        return None;
    };
    let mut cur = i + prefix_len;
    while cur < n && !chars[cur].is_whitespace() {
        cur += 1;
    }
    (cur > i + prefix_len).then_some(cur)
}

fn match_email_link(chars: &[char], i: usize) -> Option<usize> {
    let n = chars.len();
    let mut cur = i;
    while cur < n && is_email_local(chars[cur]) {
        cur += 1;
    }
    if cur == i || cur >= n || chars[cur] != '@' {
        return None;
    }
    cur += 1;
    let domain_start = cur;
    while cur < n && is_domain_label(chars[cur]) {
        cur += 1;
    }
    if cur == domain_start || cur >= n || chars[cur] != '.' {
        return None;
    }
    cur += 1;
    let tail_start = cur;
    while cur < n && is_domain_rest(chars[cur]) {
        cur += 1;
    }
    (cur > tail_start).then_some(cur)
}

fn find_links(chars: &[char]) -> Vec<(usize, usize)> {
    let n = chars.len();
    let mut spans = Vec::new();
    let mut i = 0usize;
    while i < n {
        if let Some(end) = match_http_link(chars, i).or_else(|| match_email_link(chars, i)) {
            spans.push((i, end));
            i = end;
            continue;
        }
        i += 1;
    }
    spans
}

pub fn apply_style(
    plain: &str,
    marks: &[BTreeSet<&'static str>],
    style: &Style,
) -> Vec<BTreeSet<&'static str>> {
    let plain_chars: Vec<char> = plain.chars().collect();
    let n = plain_chars.len();
    let mut out = marks.to_vec();

    let add = |a: usize,
               b: usize,
               tokens: &[&'static str],
               skip_prefix: &str,
               out: &mut [BTreeSet<&'static str>]| {
        let limit = b.min(n).min(out.len());
        for k in a..limit {
            if plain_chars[k] == '\n' {
                continue;
            }
            if !skip_prefix.is_empty() && out[k].iter().any(|t| t.starts_with(skip_prefix)) {
                continue;
            }
            for &tok in tokens {
                out[k].insert(tok);
            }
        }
    };

    for (a, b, kind) in heading_spans(plain, style.heading) {
        if kind == "big" {
            add(a, b, &["b", "f_18"], "f_", &mut out);
        } else {
            add(a, b, &["b"], "", &mut out);
        }
    }
    if matches!(style.size, "small" | "big") {
        if let Some(sz) = size_code(style.size) {
            add(0, n, &[sz], "f_", &mut out);
        }
    } else if style.size == "auto" {
        let mut pos = 0usize;
        for ln in plain.split('\n') {
            let len = ln.chars().count();
            let s = ln.trim();
            if s.chars().count() > 2 && s.starts_with('(') && s.ends_with(')') {
                add(pos, pos + len, &["f_13"], "f_", &mut out);
            }
            pos += len + 1;
        }
    }
    if let Some(col) = color_code(style.color) {
        add(0, n, &[col], "c_", &mut out);
    } else if style.color == "auto" {
        let col = color_code(style.auto_color).unwrap_or("c_db342e");
        for (a, b) in find_numbers(&plain_chars) {
            add(a, b, &[col], "c_", &mut out);
        }
    }
    for (mode, tok, spans_fn) in [
        (
            style.bold,
            "b",
            find_numbers as fn(&[char]) -> Vec<(usize, usize)>,
        ),
        (style.italic, "i", find_quoted),
        (style.underline, "u", find_links),
    ] {
        if mode == "on" {
            add(0, n, &[tok], "", &mut out);
        } else if mode == "auto" {
            for (a, b) in spans_fn(&plain_chars) {
                add(a, b, &[tok], "", &mut out);
            }
        }
    }
    out
}

fn skeleton(text: &str) -> String {
    text.chars()
        .filter(|&ch| !ch.is_whitespace() && (ch as u32) < 0x2190)
        .collect()
}

pub fn ai_markup_accepted(original: &str, ai_markup: &Value, original_markdown: bool) -> bool {
    let Some(mk) = ai_markup.as_str() else {
        return false;
    };
    if mk.trim().is_empty() || mk.chars().count() > 4 * original.chars().count() + 400 {
        return false;
    }
    let rendered = from_markdown_with_mode(mk, true, true).0;
    if rendered.trim().is_empty() {
        return false;
    }
    let base = if original_markdown {
        from_markdown_with_mode(original, false, true).0
    } else {
        original.to_owned()
    };
    skeleton(&rendered) == skeleton(&base)
}

pub fn use_ai_markup(
    original: &str,
    ai_markup: &Value,
    style: Option<&Value>,
    auto_emoji: bool,
    original_markdown: bool,
) -> Result<AiMarkupOutcome, String> {
    let mut st = normalize_style(style)?;
    if !ai_markup_accepted(original, ai_markup, original_markdown) {
        return Ok(AiMarkupOutcome {
            accepted: false,
            text: original.to_owned(),
            format: if original_markdown { "markdown" } else { "plain" },
            style: st,
            auto_emoji,
        });
    }
    let clear_auto = |v: &'static str| if v == "auto" { "off" } else { v };
    st.size = clear_auto(st.size);
    st.color = clear_auto(st.color);
    st.bold = clear_auto(st.bold);
    st.italic = clear_auto(st.italic);
    st.underline = clear_auto(st.underline);
    st.heading = clear_auto(st.heading);
    Ok(AiMarkupOutcome {
        accepted: true,
        text: ai_markup.as_str().unwrap().to_owned(),
        format: "markdown",
        style: st,
        auto_emoji: false,
    })
}

pub fn parse_auto_emoji_flag(value: Option<&Value>) -> bool {
    let Some(val) = value else {
        return false;
    };
    match val {
        Value::Null | Value::Bool(false) => false,
        Value::Bool(true) => true,
        Value::Number(n) => n.as_i64() != Some(0) && n.as_f64() != Some(0.0),
        Value::String(s) => !matches!(
            s.trim().to_lowercase().as_str(),
            "" | "0" | "false" | "off" | "no" | "none"
        ),
        _ => true,
    }
}

#[allow(clippy::too_many_arguments)]
pub fn render_with_mode(
    text: &str,
    fmt: &str,
    emphasis: Option<&str>,
    styles: Option<&Value>,
    emoji: Option<&Value>,
    auto_emoji: bool,
    zalo_emoji: Option<&Value>,
    style: &Style,
    strip_ai_fake: bool,
) -> Result<(String, Vec<Value>), String> {
    let mut work = text.to_owned();
    let mut prefix = normalize_emoji(emoji)?;
    let zcode = zalo_emoji_code(zalo_emoji)?;
    if styles.is_some_and(has_non_empty_styles) {
        if fmt == "markdown"
            || emphasis.is_some()
            || prefix.is_some()
            || zcode.is_some()
            || auto_emoji
            || style_is_active(style)
        {
            return Err(
                "styles tự tính không dùng chung với format=markdown, style, auto_emphasis, emoji hay auto_emoji (chữ bị đổi thì khoảng tự tính không còn khớp)"
                    .into(),
            );
        }
        let validated = validate_styles(&work, styles)?;
        return Ok((work, validated));
    }
    if !matches!(fmt, "plain" | "markdown" | "") {
        return Err("format phải là plain hoặc markdown".into());
    }
    if fmt == "markdown" || prefix.is_some() || auto_emoji {
        work = if strip_ai_fake {
            expand_shortcodes_preserving_json(&work)
        } else {
            expand_shortcodes(&work)
        };
    }
    if auto_emoji {
        work = auto_emoji_text(&work);
    }
    if let Some(zc) = zcode {
        prefix = Some(match prefix {
            Some(p) => format!("{zc} {p}"),
            None => zc.to_owned(),
        });
    }
    if let Some(p) = prefix {
        if let Some((first, rest)) = work.split_once('\n') {
            work = format!("{}\n{rest}", add_prefix(first, &p));
        } else {
            work = add_prefix(&work, &p);
        }
    }
    let (plain, chars, mut marks, mut line_styles) = if fmt == "markdown" {
        from_markdown_with_mode(&work, strip_ai_fake, strip_ai_fake)
    } else {
        let c: Vec<char> = work.chars().collect();
        let m = vec![BTreeSet::new(); c.len()];
        (work, c, m, Vec::new())
    };
    if let Some(emp_color) = emphasis {
        marks = auto_emphasis(&plain, &chars, &marks, emp_color);
    }
    if style_is_active(style) {
        marks = apply_style(&plain, &marks, style);
    }
    let mut combined = runs(&chars, &marks);
    combined.append(&mut line_styles);
    let validated = validate_styles(&plain, Some(&Value::Array(combined)))?;
    Ok((plain, validated))
}

#[allow(clippy::too_many_arguments)]
pub fn render(
    text: &str,
    fmt: &str,
    emphasis: Option<&str>,
    styles: Option<&Value>,
    emoji: Option<&Value>,
    auto_emoji: bool,
    zalo_emoji: Option<&Value>,
    style: &Style,
) -> Result<(String, Vec<Value>), String> {
    render_with_mode(
        text,
        fmt,
        emphasis,
        styles,
        emoji,
        auto_emoji,
        zalo_emoji,
        style,
        false,
    )
}

pub fn render_ai_markdown(text: &str) -> Result<(String, Vec<Value>), String> {
    render_with_mode(
        text,
        "markdown",
        None,
        None,
        None,
        false,
        None,
        &Style::default(),
        true,
    )
}

pub fn ui_catalog() -> Value {
    let mut emoji = serde_json::Map::new();
    for &(k, v) in EMOJI {
        emoji.insert(k.to_owned(), json!(v));
    }
    let mut reactions: Vec<&str> = REACTION_ICONS.iter().map(|&(k, _, _)| k).collect();
    reactions.sort_unstable();
    json!({
        "emoji": emoji,
        "reactions": reactions,
        "style": {
            "size": STYLE_SIZE,
            "color": STYLE_COLOR,
            "toggle": STYLE_TOGGLE,
            "auto_color": STYLE_AUTO_COLOR,
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn python_rich_text_vectors_match_byte_for_byte() {
        let vectors: Value =
            serde_json::from_str(include_str!("../../tests/contract/b45-rich-text-vectors.json"))
                .unwrap();
        assert_eq!(EMOJI.len(), vectors["emoji_count"].as_u64().unwrap() as usize);
        assert_eq!(
            REACTION_ICONS.len(),
            vectors["reaction_count"].as_u64().unwrap() as usize
        );

        for case in vectors["render_cases"].as_array().unwrap() {
            let name = case["name"].as_str().unwrap();
            let input = &case["input"];
            let text = input["text"].as_str().unwrap();
            let fmt = input.get("fmt").and_then(Value::as_str).unwrap_or("plain");
            let emphasis = normalize_emphasis(input.get("emphasis")).unwrap();
            let style = normalize_style(input.get("style")).unwrap();
            let auto_emoji = parse_auto_emoji_flag(input.get("auto_emoji"));
            let (plain, styles) = render(
                text,
                fmt,
                emphasis,
                input.get("styles"),
                input.get("emoji"),
                auto_emoji,
                input.get("zalo_emoji"),
                &style,
            )
            .unwrap_or_else(|e| panic!("{name}: unexpected error: {e}"));
            assert_eq!(plain, case["plain"].as_str().unwrap(), "{name}");
            assert_eq!(Value::Array(styles), case["styles"], "{name}");
        }

        for case in vectors["error_cases"].as_array().unwrap() {
            let name = case["name"].as_str().unwrap();
            let input = &case["input"];
            let text = input["text"].as_str().unwrap();
            let fmt = input.get("fmt").and_then(Value::as_str).unwrap_or("plain");
            let auto_emoji = parse_auto_emoji_flag(input.get("auto_emoji"));
            let res = (|| -> Result<(), String> {
                let emphasis = normalize_emphasis(input.get("emphasis"))?;
                let style = normalize_style(input.get("style"))?;
                render(
                    text,
                    fmt,
                    emphasis,
                    input.get("styles"),
                    input.get("emoji"),
                    auto_emoji,
                    input.get("zalo_emoji"),
                    &style,
                )?;
                Ok(())
            })();
            assert!(res.is_err(), "{name}: expected error");
        }

        for case in vectors["ai_markup_cases"].as_array().unwrap() {
            let name = case["name"].as_str().unwrap();
            let outcome = use_ai_markup(
                case["original"].as_str().unwrap(),
                &case["ai_markup"],
                case.get("style"),
                case["auto_emoji"].as_bool().unwrap(),
                case["original_markdown"].as_bool().unwrap(),
            )
            .unwrap();
            assert_eq!(outcome.accepted, case["accepted"].as_bool().unwrap(), "{name}");
            assert_eq!(outcome.text, case["out_text"].as_str().unwrap(), "{name}");
            assert_eq!(
                outcome.format,
                case["out_format"].as_str().unwrap(),
                "{name}"
            );
            assert_eq!(
                outcome.auto_emoji,
                case["out_auto_emoji"].as_bool().unwrap(),
                "{name}"
            );
            if outcome.accepted {
                let expected = normalize_style(case.get("out_style")).unwrap();
                assert_eq!(outcome.style, expected, "{name}");
            }
        }

        let catalog = ui_catalog();
        assert_eq!(catalog["emoji"].as_object().unwrap().len(), 67);
        assert_eq!(catalog["reactions"].as_array().unwrap().len(), 54);
        assert_eq!(catalog["style"]["color"].as_array().unwrap().len(), 6);
    }

    #[test]
    fn inline_size_tag_overrides_heading_base_size_token() {
        let (plain, styles) = render(
            "# Tiêu đề {small}(phụ){/}",
            "markdown",
            None,
            None,
            None,
            false,
            None,
            &Style::default(),
        )
        .unwrap();
        assert_eq!(plain, "Tiêu đề (phụ)");
        assert_eq!(
            styles,
            vec![
                json!({"start": 0, "len": 8, "st": "f_18,b"}),
                json!({"start": 8, "len": 5, "st": "f_13,b"}),
            ]
        );
    }

    fn render_md(text: &str) -> (String, Vec<Value>) {
        render(
            text,
            "markdown",
            None,
            None,
            None,
            false,
            None,
            &Style::default(),
        )
        .unwrap()
    }

    #[test]
    fn lam_alias_maps_to_green_without_leaking_tag() {
        let (plain, styles) = render_md("{lam}x{/lam}");
        assert_eq!(plain, "x");
        assert_eq!(styles, vec![json!({"start": 0, "len": 1, "st": "c_15a85f"})]);

        let sample = "Giá công tắc tham khảo tại Kinh Bắc Smarthome";
        let (plain_real, styles_real) = render_md(&format!("{{lam}}{sample}{{/lam}}"));
        assert_eq!(plain_real, sample);
        assert_eq!(
            styles_real,
            vec![json!({"start": 0, "len": utf16_len(sample), "st": "c_15a85f"})]
        );
    }

    #[test]
    fn balanced_unknown_tags_stripped_preserving_content_and_styles() {
        let (plain, styles) = render_md("{tim}x{/tim}");
        assert_eq!(plain, "x");
        assert!(styles.is_empty());

        let (plain_bold, styles_bold) = render_md("**{tim}nổi bật{/tim}**");
        assert_eq!(plain_bold, "nổi bật");
        assert_eq!(
            styles_bold,
            vec![json!({"start": 0, "len": utf16_len("nổi bật"), "st": "b"})]
        );

        let (plain_multi, styles_multi) =
            render_md("A {tim}một{/tim} và {xanhlam}hai{/xanhlam} {vang2}ba{/vang2}");
        assert_eq!(plain_multi, "A một và hai ba");
        assert!(styles_multi.is_empty());

        let (plain_in_cam, styles_in_cam) = render_md("{cam}{tim}ok{/tim}{/cam}");
        assert_eq!(plain_in_cam, "ok");
        assert_eq!(
            styles_in_cam,
            vec![json!({"start": 0, "len": 2, "st": "c_f27806"})]
        );

        let (plain_wrap_cam, styles_wrap_cam) = render_md("{tim}{cam}ok{/}{/tim}");
        assert_eq!(plain_wrap_cam, "ok");
        assert_eq!(
            styles_wrap_cam,
            vec![json!({"start": 0, "len": 2, "st": "c_f27806"})]
        );

        let (plain_nested, styles_nested) = render_md("{tim}a {tim}b{/tim} c{/tim}");
        assert_eq!(plain_nested, "a b c");
        assert!(styles_nested.is_empty());
    }

    #[test]
    fn unmatched_or_non_tag_braces_are_preserved() {
        let (p1, s1) = render_md("{x}");
        assert_eq!(p1, "{x}");
        assert!(s1.is_empty());

        let (p2, s2) = render_md("Công thức {x} + {y} và {tim}chưa đóng");
        assert_eq!(p2, "Công thức {x} + {y} và {tim}chưa đóng");
        assert!(s2.is_empty());

        let (p3, s3) = render_md("{tim}a{/}");
        assert_eq!(p3, "{tim}a{/}");
        assert!(s3.is_empty());

        let (p4, s4) = render_md(r##"{/tim} và {tim}a\{/tim}"##);
        assert_eq!(p4, "{/tim} và {tim}a{/tim}");
        assert!(s4.is_empty());

        let (p5, s5) = render_md("{tim}a {tim}b{/tim}");
        assert_eq!(p5, "{tim}a b");
        assert!(s5.is_empty());

        let (p5_ml, s5_ml) = render_md("{tim}a\n{tim}b{/tim}");
        assert_eq!(p5_ml, "{tim}a\nb");
        assert!(s5_ml.is_empty());

        let (p6, s6) = render_md("{} {/} {qua_dai_9}a{/qua_dai_9}");
        assert_eq!(p6, "{} {/} {qua_dai_9}a{/qua_dai_9}");
        assert!(s6.is_empty());

        let (p_plain, s_plain) = render(
            "{tim}x{/tim}",
            "plain",
            None,
            None,
            None,
            false,
            None,
            &Style::default(),
        )
        .unwrap();
        assert_eq!(p_plain, "{tim}x{/tim}");
        assert!(s_plain.is_empty());
    }

    #[test]
    fn known_cam_tag_regression_and_ai_markup_path() {
        let (plain, styles) = render_md("{cam}20°C{/cam}");
        assert_eq!(plain, "20°C");
        assert_eq!(styles, vec![json!({"start": 0, "len": 4, "st": "c_f27806"})]);

        let outcome = use_ai_markup("chào bạn", &json!("{tim}chào{/tim} bạn"), None, false, false)
            .unwrap();
        assert!(outcome.accepted);
        let (rendered, r_styles) = render(
            &outcome.text,
            outcome.format,
            None,
            None,
            None,
            outcome.auto_emoji,
            None,
            &outcome.style,
        )
        .unwrap();
        assert_eq!(rendered, "chào bạn");
        assert!(r_styles.is_empty());
    }

    #[test]
    fn multiline_and_empty_unknown_tags_stripped_preserving_newlines() {
        let (p1, s1) = render_md("{tim}Giá\ntham khảo{/tim}");
        assert_eq!(p1, "Giá\ntham khảo");
        assert!(s1.is_empty());

        let (p2, s2) = render_md("Đầu\n{tim}Giá\n**tham khảo**{/tim}\nCuối");
        assert_eq!(p2, "Đầu\nGiá\ntham khảo\nCuối");
        assert_eq!(
            s2,
            vec![json!({"start": utf16_len("Đầu\nGiá\n"), "len": utf16_len("tham khảo"), "st": "b"})]
        );

        let (p3, s3) = render_md("{tim}{/tim}");
        assert_eq!(p3, "");
        assert!(s3.is_empty());
    }

    #[test]
    fn balanced_unknown_tag_names_are_not_markdown_closers() {
        for (input, expected) in [
            ("_Giá {xanh_la}A{/xanh_la}", "_Giá A"),
            ("**Giá {xanh**la}A{/xanh**la}", "**Giá A"),
            ("__Giá {xanh__la}A{/xanh__la}", "__Giá A"),
            ("~~Giá {xanh~~la}A{/xanh~~la}", "~~Giá A"),
        ] {
            let (plain, styles) = render_md(input);
            assert_eq!(plain, expected, "{input}");
            assert!(styles.is_empty(), "{input}: {styles:?}");
        }

        let (plain, styles) = render_md("_Giá {xanh_la}A{/xanh_la}_");
        assert_eq!(plain, "Giá A");
        assert_eq!(
            styles,
            vec![json!({"start": 0, "len": utf16_len("Giá A"), "st": "i"})]
        );
    }

    #[test]
    fn unknown_tags_do_not_alter_surrounding_markdown_or_known_tags() {
        // Không ghép `#{tim}{/tim} Giá` thành tiêu đề `# Giá`
        let (p_hash, s_hash) = render_md("#{tim}{/tim} Giá");
        assert_eq!(p_hash, "# Giá");
        assert!(s_hash.is_empty());

        // Không ghép `-{tim}{/tim} mục` thành danh sách `- mục`
        let (p_bullet, s_bullet) = render_md("-{tim}{/tim} mục");
        assert_eq!(p_bullet, "- mục");
        assert!(s_bullet.is_empty());

        // `{cam}` vẫn nhận thẻ đóng `{/` từ `{/tim}` trên văn bản gốc giống hành vi cũ
        let (p_cam, s_cam) = render_md("{cam}A {tim}B{/tim}");
        assert_eq!(p_cam, "A B");
        assert_eq!(
            s_cam,
            vec![json!({"start": 0, "len": 3, "st": "c_f27806"})]
        );

        // Tiền tố đầu dòng nhiều byte (`• `) và nhiều dòng vẫn căn đúng vị trí thẻ lạ
        // Lưu ý thứ tự styles trong `render`: `runs` (f_18,b) trước `line_styles` (lst_1).
        let (p_utf8_prefix, s_utf8_prefix) =
            render_md("• {tim}mục{/tim}\n# {tim}Tiêu đề{/tim}");
        assert_eq!(p_utf8_prefix, "mục\nTiêu đề");
        assert_eq!(
            s_utf8_prefix,
            vec![
                json!({"start": utf16_len("mục\n"), "len": utf16_len("Tiêu đề"), "st": "f_18,b"}),
                json!({"start": 0, "len": utf16_len("mục"), "st": "lst_1"}),
            ]
        );
    }

    #[test]
    fn ai_fake_tags_stripped_only_on_ai_paths() {
        let (p1, s1) = render_ai_markdown("{canh bao}Dạ…").unwrap();
        assert_eq!(p1, "Dạ…");
        assert!(s1.is_empty());

        let (p2, s2) = render_ai_markdown("{ghi chu}x{/ghi chu}").unwrap();
        assert_eq!(p2, "x");
        assert!(s2.is_empty());

        let (p3, s3) = render_ai_markdown("{Lưu ý}A {canh_bao}B {ghi-chu}C").unwrap();
        assert_eq!(p3, "A B C");
        assert!(s3.is_empty());

        let tag_24 = "a".repeat(24);
        let (p_24, s_24) = render_ai_markdown(&format!("{{{tag_24}}}X")).unwrap();
        assert_eq!(p_24, "X");
        assert!(s_24.is_empty());

        let tag_25 = "a".repeat(25);
        let input_25 = format!("{{{tag_25}}}X");
        let (p_25, s_25) = render_ai_markdown(&input_25).unwrap();
        assert_eq!(p_25, input_25);
        assert!(s_25.is_empty());

        let (p_valid, s_valid) =
            render_ai_markdown("{canh bao}{cam}cảnh báo{/cam} **đậm**").unwrap();
        assert_eq!(p_valid, "cảnh báo đậm");
        assert_eq!(
            s_valid,
            vec![
                json!({"start": 0, "len": utf16_len("cảnh báo"), "st": "c_f27806"}),
                json!({"start": utf16_len("cảnh báo "), "len": utf16_len("đậm"), "st": "b"}),
            ]
        );

        let kept = r##"{1,2} {x+1} {"a":1} {} {/} {   } {---} {___}"##;
        let (p_kept, s_kept) = render_ai_markdown(kept).unwrap();
        assert_eq!(p_kept, kept);
        assert!(s_kept.is_empty());

        let (p_esc, s_esc) = render_ai_markdown(r##"\{canh bao\}"##).unwrap();
        assert_eq!(p_esc, "{canh bao}");
        assert!(s_esc.is_empty());

        for sample in ["{canh bao}Dạ…", "{Lưu ý}", "{ghi chu}x{/ghi chu}"] {
            let (p_md, s_md) = render_md(sample);
            assert_eq!(p_md, sample, "render_md: {sample}");
            assert!(s_md.is_empty(), "render_md: {sample}");

            let (p_plain, s_plain) = render(
                sample,
                "plain",
                None,
                None,
                None,
                false,
                None,
                &Style::default(),
            )
            .unwrap();
            assert_eq!(p_plain, sample, "plain: {sample}");
            assert!(s_plain.is_empty(), "plain: {sample}");
        }

        // Lỗi 1: cặp có ký hiệu `{x+1}...{/x+1}` chỉ xóa trên đường tin thường, đường AI giữ nguyên
        let expr_pair = "Mở {x+1}, đóng {/x+1}";
        let (p_ai_expr, s_ai_expr) = render_ai_markdown(expr_pair).unwrap();
        assert_eq!(p_ai_expr, expr_pair);
        assert!(s_ai_expr.is_empty());
        let (p_user_expr, s_user_expr) = render_md(expr_pair);
        assert_eq!(p_user_expr, "Mở , đóng ");
        assert!(s_user_expr.is_empty());

        // Lỗi 2: JSON chứa cụm thẻ giả bên trong chuỗi được giữ nguyên
        let json_only = r##"{"mau":"{canh bao}"}"##;
        let (p_json, s_json) = render_ai_markdown(json_only).unwrap();
        assert_eq!(p_json, json_only);
        assert!(s_json.is_empty());
        let json_mixed = r##"{canh bao}JSON {"mau":"{canh bao}","nested":{"k":"{Lưu ý}"}} và ["{ghi chu}"]"##;
        let (p_json_mixed, s_json_mixed) = render_ai_markdown(json_mixed).unwrap();
        assert_eq!(
            p_json_mixed,
            r##"JSON {"mau":"{canh bao}","nested":{"k":"{Lưu ý}"}} và ["{ghi chu}"]"##
        );
        assert!(s_json_mixed.is_empty());
        assert_eq!(
            strip_ai_fake_tags(r##"{canh bao}{"mau":"{canh bao}"}"##),
            json_only
        );

        // Lỗi 3: Unicode tổ hợp NFD được chuẩn hóa NFC trước khi nhận diện và đếm độ dài
        let nfd_luu_y = "{Lu\u{031B}u y\u{0301}}";
        let (p_nfd_single, s_nfd_single) = render_ai_markdown(&format!("{nfd_luu_y}A")).unwrap();
        assert_eq!(p_nfd_single, "A");
        assert!(s_nfd_single.is_empty());
        let (p_nfd_pair, s_nfd_pair) =
            render_ai_markdown(&format!("{nfd_luu_y}A{{/Lu\u{031B}u y\u{0301}}}")).unwrap();
        assert_eq!(p_nfd_pair, "A");
        assert!(s_nfd_pair.is_empty());
        assert_eq!(strip_ai_fake_tags(&format!("{nfd_luu_y}A")), "A");

        let nfd_24 = "e\u{0302}\u{0323}".repeat(24);
        let (p_nfd_24, s_nfd_24) = render_ai_markdown(&format!("{{{nfd_24}}}X")).unwrap();
        assert_eq!(p_nfd_24, "X");
        assert!(s_nfd_24.is_empty());
        let nfd_25 = "e\u{0302}\u{0323}".repeat(25);
        let input_nfd_25 = format!("{{{nfd_25}}}X");
        let (p_nfd_25, s_nfd_25) = render_ai_markdown(&input_nfd_25).unwrap();
        assert_eq!(p_nfd_25, input_nfd_25);
        assert!(s_nfd_25.is_empty());

        let (p_user_nfd_md, _) = render_md(nfd_luu_y);
        assert_eq!(p_user_nfd_md, nfd_luu_y);
        let (p_user_nfd_plain, _) = render(
            nfd_luu_y,
            "plain",
            None,
            None,
            None,
            false,
            None,
            &Style::default(),
        )
        .unwrap();
        assert_eq!(p_user_nfd_plain, nfd_luu_y);

        let json_bold = r##"{"mau":"**{canh bao}**"}"##;
        let (p_json_bold, s_json_bold) = render_ai_markdown(json_bold).unwrap();
        assert_eq!(p_json_bold, json_bold);
        assert!(s_json_bold.is_empty());

        let json_complex = r##"{canh bao}**Cấu hình** {"mau":"**{canh bao}**","tag":"{cam}x{/cam}","esc":"a\\*b","icon":":ok:"}"##;
        let (p_json_complex, s_json_complex) = render_ai_markdown(json_complex).unwrap();
        assert_eq!(
            p_json_complex,
            r##"Cấu hình {"mau":"**{canh bao}**","tag":"{cam}x{/cam}","esc":"a\\*b","icon":":ok:"}"##
        );
        assert_eq!(
            s_json_complex,
            vec![json!({"start": 0, "len": utf16_len("Cấu hình"), "st": "b"})]
        );

        let json_arr = r##"["**{canh bao}**"]"##;
        let (p_json_arr, s_json_arr) = render_ai_markdown(json_arr).unwrap();
        assert_eq!(p_json_arr, json_arr);
        assert!(s_json_arr.is_empty());

        let json_multiline = "{\n  \"- item\": \"**{canh bao}**\",\n  \"# title\": 1\n}";
        let (p_json_ml, s_json_ml) = render_ai_markdown(json_multiline).unwrap();
        assert_eq!(p_json_ml, json_multiline);
        assert!(s_json_ml.is_empty());

        let json_unclosed_bold = r##"a **b {"k":"**"}"##;
        let (p_ub, s_ub) = render_ai_markdown(json_unclosed_bold).unwrap();
        assert_eq!(p_ub, json_unclosed_bold);
        assert!(s_ub.is_empty());

        let json_unclosed_tag = r##"{cam}a {"k":"{/cam}"}"##;
        let (p_ut, s_ut) = render_ai_markdown(json_unclosed_tag).unwrap();
        assert_eq!(p_ut, json_unclosed_tag);
        assert!(s_ut.is_empty());
    }

    #[test]
    fn use_ai_markup_strips_fake_tags_and_keeps_valid_markup() {
        let original = r##"20°C danh sách {1,2} {"a":1}"##;
        let ai_markup = json!(
            r##"{canh bao}{cam}20°C{/cam} {ghi chu}**danh sách**{/ghi chu} {Lưu ý}{1,2} {"a":1}"##
        );
        let outcome = use_ai_markup(original, &ai_markup, None, false, false).unwrap();
        assert!(outcome.accepted);
        assert_eq!(outcome.text, ai_markup.as_str().unwrap());
        assert_eq!(outcome.format, "markdown");
        let (plain, styles) = render_with_mode(
            &outcome.text,
            outcome.format,
            None,
            None,
            None,
            outcome.auto_emoji,
            None,
            &outcome.style,
            outcome.accepted,
        )
        .unwrap();
        assert_eq!(plain, original);
        assert_eq!(
            styles,
            vec![
                json!({"start": 0, "len": utf16_len("20°C"), "st": "c_f27806"}),
                json!({"start": utf16_len("20°C "), "len": utf16_len("danh sách"), "st": "b"}),
            ]
        );

        // Lỗi 4: `# Giá` + `#{tim}{/tim} **Giá**` hoặc `#{canh bao} **Giá**` giữ nguyên `# ` thường, không biến thành tiêu đề
        for heading_mk in ["#{tim}{/tim} **Giá**", "#{canh bao} **Giá**"] {
            let h_out = use_ai_markup("# Giá", &json!(heading_mk), None, false, false).unwrap();
            assert!(h_out.accepted, "{heading_mk}");
            assert_eq!(h_out.format, "markdown");
            let (h_plain, h_styles) = render_with_mode(
                &h_out.text,
                h_out.format,
                None,
                None,
                None,
                h_out.auto_emoji,
                None,
                &h_out.style,
                h_out.accepted,
            )
            .unwrap();
            assert_eq!(h_plain, "# Giá", "{heading_mk}");
            assert_eq!(
                h_styles,
                vec![json!({"start": utf16_len("# "), "len": utf16_len("Giá"), "st": "b"})],
                "{heading_mk}"
            );
        }

        // Lỗi 1 trên use_ai_markup: `{x+1}...{/x+1}` được giữ nguyên
        let expr_orig = "Mở {x+1}, đóng {/x+1}";
        let expr_out = use_ai_markup(
            expr_orig,
            &json!("{canh bao}**Mở** {x+1}, đóng {/x+1}"),
            None,
            false,
            false,
        )
        .unwrap();
        assert!(expr_out.accepted);
        let (expr_plain, expr_styles) = render_with_mode(
            &expr_out.text,
            expr_out.format,
            None,
            None,
            None,
            expr_out.auto_emoji,
            None,
            &expr_out.style,
            expr_out.accepted,
        )
        .unwrap();
        assert_eq!(expr_plain, expr_orig);
        assert_eq!(
            expr_styles,
            vec![json!({"start": 0, "len": utf16_len("Mở"), "st": "b"})]
        );

        // Lỗi 2 trên use_ai_markup: JSON chứa thẻ giả trong chuỗi được giữ nguyên
        let json_orig = r##"Cấu hình {"mau":"{canh bao}"}"##;
        let json_out = use_ai_markup(
            json_orig,
            &json!(r##"{canh bao}**Cấu hình** {"mau":"{canh bao}"}"##),
            None,
            false,
            false,
        )
        .unwrap();
        assert!(json_out.accepted);
        let (json_plain, json_styles) = render_with_mode(
            &json_out.text,
            json_out.format,
            None,
            None,
            None,
            json_out.auto_emoji,
            None,
            &json_out.style,
            json_out.accepted,
        )
        .unwrap();
        assert_eq!(json_plain, json_orig);
        assert_eq!(
            json_styles,
            vec![json!({"start": 0, "len": utf16_len("Cấu hình"), "st": "b"})]
        );

        // Lỗi 3 trên use_ai_markup: thẻ NFD được bỏ sạch
        let nfd_orig = "Lưu ý: nóng";
        let nfd_out = use_ai_markup(
            nfd_orig,
            &json!("{Lu\u{031B}u y\u{0301}}**Lưu ý:** nóng"),
            None,
            false,
            false,
        )
        .unwrap();
        assert!(nfd_out.accepted);
        let (nfd_plain, nfd_styles) = render_with_mode(
            &nfd_out.text,
            nfd_out.format,
            None,
            None,
            None,
            nfd_out.auto_emoji,
            None,
            &nfd_out.style,
            nfd_out.accepted,
        )
        .unwrap();
        assert_eq!(nfd_plain, nfd_orig);
        assert_eq!(
            nfd_styles,
            vec![json!({"start": 0, "len": utf16_len("Lưu ý:"), "st": "b"})]
        );

        let empty_after_strip = use_ai_markup("chào", &json!("{Lưu ý}"), None, false, false).unwrap();
        assert!(!empty_after_strip.accepted);
        assert_eq!(empty_after_strip.text, "chào");

        let user_orig = "{canh bao} Nội dung";
        let rejected = use_ai_markup(
            user_orig,
            &json!("{canh bao} **Nội dung**"),
            None,
            false,
            false,
        )
        .unwrap();
        assert!(!rejected.accepted);
        assert_eq!(rejected.text, user_orig);
        assert_eq!(rejected.format, "plain");

        let json_bold_orig = r##"Cấu hình {"mau":"**{canh bao}**"}"##;
        let json_bold_out = use_ai_markup(
            json_bold_orig,
            &json!(r##"{canh bao}**Cấu hình** {"mau":"**{canh bao}**"}"##),
            None,
            false,
            false,
        )
        .unwrap();
        assert!(json_bold_out.accepted);
        let (jb_plain, jb_styles) = render_with_mode(
            &json_bold_out.text,
            json_bold_out.format,
            None,
            None,
            None,
            json_bold_out.auto_emoji,
            None,
            &json_bold_out.style,
            json_bold_out.accepted,
        )
        .unwrap();
        assert_eq!(jb_plain, json_bold_orig);
        assert_eq!(
            jb_styles,
            vec![json!({"start": 0, "len": utf16_len("Cấu hình"), "st": "b"})]
        );

        let json_only_orig = r##"{"mau":"**{canh bao}**"}"##;
        let json_only_out = use_ai_markup(
            json_only_orig,
            &json!(r##"{canh bao}{"mau":"**{canh bao}**"}"##),
            None,
            false,
            false,
        )
        .unwrap();
        assert!(json_only_out.accepted);
        let (jo_plain, jo_styles) = render_with_mode(
            &json_only_out.text,
            json_only_out.format,
            None,
            None,
            None,
            json_only_out.auto_emoji,
            None,
            &json_only_out.style,
            json_only_out.accepted,
        )
        .unwrap();
        assert_eq!(jo_plain, json_only_orig);
        assert!(jo_styles.is_empty());
    }

    #[test]
    fn json_span_single_pass_handles_many_unclosed_brackets() {
        let prefix = "[".repeat(20_000);
        let payload = r##"{"mau":"**{canh bao}**"}"##;

        let case1 = format!("{{{}{}", prefix, r##"{canh bao}{"mau":"**{canh bao}**"}"##);
        let spans1 = find_json_byte_spans(&case1);
        assert_eq!(spans1.len(), 1);
        assert_eq!(&case1[spans1[0].0..spans1[0].1], payload);
        let (p1, s1) = render_ai_markdown(&case1).unwrap();
        assert_eq!(p1, format!("{{{prefix}{payload}"));
        assert!(s1.is_empty());

        let case2 = format!("{prefix}{payload}");
        let (p2, s2) = render_ai_markdown(&case2).unwrap();
        assert_eq!(p2, case2);
        assert!(s2.is_empty());

        let case3 = format!("{{{prefix}{{canh bao}}ok");
        let (p3, s3) = render_ai_markdown(&case3).unwrap();
        assert_eq!(p3, format!("{{{prefix}ok"));
        assert!(s3.is_empty());
    }

    #[test]
    fn use_ai_markup_preserves_json_when_original_markdown() {
        let json_only = r##"{"mau":"**{canh bao}**"}"##;
        let out = use_ai_markup(json_only, &json!(json_only), None, false, true).unwrap();
        assert!(out.accepted);
        assert_eq!(out.format, "markdown");
        let (plain, styles) = render_with_mode(
            &out.text,
            out.format,
            None,
            None,
            None,
            out.auto_emoji,
            None,
            &out.style,
            out.accepted,
        )
        .unwrap();
        assert_eq!(plain, json_only);
        assert!(styles.is_empty());

        let md_orig = r##"**Cấu hình** {"mau":"**{canh bao}**"}"##;
        let md_ai = json!(r##"{canh bao}**Cấu hình** {"mau":"**{canh bao}**"}"##);
        let md_out = use_ai_markup(md_orig, &md_ai, None, false, true).unwrap();
        assert!(md_out.accepted);
        let (md_plain, md_styles) = render_with_mode(
            &md_out.text,
            md_out.format,
            None,
            None,
            None,
            md_out.auto_emoji,
            None,
            &md_out.style,
            md_out.accepted,
        )
        .unwrap();
        assert_eq!(md_plain, r##"Cấu hình {"mau":"**{canh bao}**"}"##);
        assert_eq!(
            md_styles,
            vec![json!({"start": 0, "len": utf16_len("Cấu hình"), "st": "b"})]
        );

        let user_orig = "{canh bao} Nội dung";
        let rejected = use_ai_markup(
            user_orig,
            &json!("{canh bao} **Nội dung**"),
            None,
            false,
            true,
        )
        .unwrap();
        assert!(!rejected.accepted);
        assert_eq!(rejected.text, user_orig);
        assert_eq!(rejected.format, "markdown");
    }

    #[test]
    fn json_span_recovers_json_after_unclosed_quote_in_bracket() {
        let payload = r##"{"mau":"**{canh bao}**"}"##;
        let input = format!(r##"Ký tự ["] và mẫu {payload}"##);
        let spans = find_json_byte_spans(&input);
        assert_eq!(spans.len(), 1);
        assert_eq!(&input[spans[0].0..spans[0].1], payload);
        let (plain, styles) = render_ai_markdown(&input).unwrap();
        assert_eq!(plain, input);
        assert!(styles.is_empty());
        assert_eq!(strip_ai_fake_tags(&input), input);

        let unterm = r##"Ký tự ["] [1,2]"##;
        let spans_unterm = find_json_byte_spans(unterm);
        assert_eq!(spans_unterm.len(), 1);
        assert_eq!(&unterm[spans_unterm[0].0..spans_unterm[0].1], "[1,2]");

        let deferred = r##"{"a":"[1,2]","b":[3,4],bad"##;
        let spans_def = find_json_byte_spans(deferred);
        let got_def: Vec<&str> = spans_def.iter().map(|&(s, e)| &deferred[s..e]).collect();
        assert_eq!(got_def, vec!["[1,2]", "[3,4]"]);

        let repeated = format!("{}{payload}", r##"["[","##.repeat(5_000));
        let spans_rep = find_json_byte_spans(&repeated);
        assert_eq!(spans_rep.len(), 1);
        assert_eq!(&repeated[spans_rep[0].0..spans_rep[0].1], payload);
    }
}
