//! Định dạng chữ cho tin nhắn Zalo: markdown nhẹ, tự nhấn mạnh số, emoji, style UTF-16 và kiểm tra ai_markup.
use std::collections::BTreeSet;
use serde_json::{Value, json};

pub const MAX_STYLES: usize = 200;
const HEADING_MAX: usize = 60;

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

fn closer_ahead(chars: &[char], marker: &[char], i: usize) -> bool {
    let start = i + marker.len();
    start < chars.len() && chars[start..].windows(marker.len()).any(|w| w == marker)
}

fn parse_tag(chars: &[char], i: usize) -> Option<(bool, String, usize)> {
    if i >= chars.len() || chars[i] != '{' {
        return None;
    }
    let mut pos = i + 1;
    let closing = if pos < chars.len() && chars[pos] == '/' {
        pos += 1;
        true
    } else {
        false
    };
    let mut name = String::new();
    let mut count = 0usize;
    while pos < chars.len() {
        let ch = chars[pos];
        if ch == '}' {
            return Some((closing, name, pos + 1));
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

fn inline_line(line: &str, base: &BTreeSet<&'static str>) -> (Vec<char>, Vec<BTreeSet<&'static str>>) {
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
        let c = src[i];
        if c == '\\'
            && i + 1 < n
            && matches!(src[i + 1], '*' | '_' | '~' | '{' | '}' | '\\' | '#' | '-')
        {
            emit(src[i + 1], &mut chars, &mut marks, &active, &tags);
            i += 2;
            continue;
        }
        if i + 1 < n {
            let toggled = match (c, src[i + 1]) {
                ('*', '*') => Some("b"),
                ('_', '_') => Some("u"),
                ('~', '~') => Some("s"),
                _ => None,
            };
            if let Some(tok) = toggled {
                let marker = [c, c];
                if active.contains(tok) || closer_ahead(&src, &marker, i) {
                    if !active.remove(tok) {
                        active.insert(tok);
                    }
                    i += 2;
                    continue;
                }
            }
        }
        let is_double = i + 1 < n && src[i + 1] == c;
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
                && closer_ahead(&src, &[c], i)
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
                && src[end..].windows(2).any(|w| w == ['{', '/'])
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

pub fn from_markdown(text: &str) -> (String, Vec<char>, Vec<BTreeSet<&'static str>>, Vec<Value>) {
    let mut chars = Vec::new();
    let mut marks = Vec::new();
    let mut line_styles = Vec::new();
    let mut pos = 0usize;
    for (k, raw_line) in text.split('\n').enumerate() {
        let mut line = raw_line;
        let mut base = BTreeSet::new();
        let mut lst = "";
        if let Some(end) = match_heading_prefix(line) {
            line = &line[end..];
            base.insert("f_18");
            base.insert("b");
        } else if let Some(end) = match_bullet_prefix(line) {
            line = &line[end..];
            lst = "lst_1";
        } else if let Some(end) = match_numbered_prefix(line) {
            line = &line[end..];
            lst = "lst_2";
        }
        let (c, m) = inline_line(line, &base);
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
    let base = if original_markdown {
        from_markdown(original).0
    } else {
        original.to_owned()
    };
    skeleton(&from_markdown(mk).0) == skeleton(&base)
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
        work = expand_shortcodes(&work);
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
        from_markdown(&work)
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
}
