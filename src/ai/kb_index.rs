//! Chỉ mục theo chủ đề, thẻ sản phẩm và mục lục kho phục vụ truy xuất KB kích thước lớn.
use std::collections::{HashMap, HashSet};

use unicode_normalization::UnicodeNormalization;

use crate::store::fold_search_text;

use super::kb::{
    Category, DocMeta, MAX_CHUNKS_RETURNED, RetrieveContext, RetrievedChunk, STOP_WORDS,
    retrieve_from_local_chunks,
};

pub const MAX_RETRIEVAL_CONTEXT_CHARS: usize = 12_000_usize;
pub const MAX_CATALOG_CHARS: usize = 2_000_usize;
pub const MAX_CHUNKS_PER_DOC_FALLBACK: usize = 2_usize;
pub const MAX_CATALOG_SAMPLE_DOCS: usize = 8_usize;
pub const MIN_DOCS_FOR_TOPIC_INDEX: usize = 5_usize;
pub(crate) const MIN_DOCS_FOR_SUBCATALOG: usize = 6_usize;
pub(crate) const MAX_SUBCATALOG_BRANDS: usize = 10_usize;
pub(crate) const MAX_SUBCATALOG_PHRASES: usize = 16_usize;

#[derive(Debug, Clone)]
pub struct DocIndexEntry {
    pub doc_id: String,
    pub title: String,
    pub breadcrumb: String,
    pub card_text: Option<String>,
    pub price_vnd: Option<u64>,
    pub(crate) ma: Option<String>,
    pub(crate) tinh_trang: Option<String>,
    pub(crate) thuong_hieu: Option<String>,
    pub(crate) url: Option<String>,
    pub title_tokens: Vec<(String, String)>,
    pub breadcrumb_tokens: Vec<(String, String)>,
    pub body_token_set: HashSet<String>,
}

#[derive(Debug, Clone)]
pub(crate) struct ProductRecord {
    pub entry_idx: usize,
    pub id: String,
    pub ten: String,
    pub nhom: String,
    pub nhom_folded: String,
    pub ma: Option<String>,
    pub gia: Option<u64>,
    pub tinh_trang: Option<String>,
    pub thuong_hieu: Option<String>,
    pub url: Option<String>,
}

#[derive(Debug, Clone, serde::Serialize)]
pub(crate) struct SubgroupStat {
    pub ten: String,
    pub so_mau: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub gia_min: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub gia_max: Option<u64>,
}

#[derive(Debug, Clone, Default, serde::Serialize)]
pub(crate) struct GroupSubcatalog {
    pub thuong_hieu: Vec<SubgroupStat>,
    pub dac_diem: Vec<SubgroupStat>,
}

#[derive(Debug, Clone)]
pub(crate) struct SubcatalogTermStat {
    pub display: String,
    pub word_count: usize,
    pub doc_indices: Vec<usize>,
    pub gia_min: Option<u64>,
    pub gia_max: Option<u64>,
}

#[derive(Debug, Clone, Default)]
pub(crate) struct SubcatalogStats {
    pub item_count: usize,
    pub brands: HashMap<String, SubcatalogTermStat>,
    pub token_df: HashMap<String, usize>,
    pub ngrams: HashMap<String, SubcatalogTermStat>,
}

#[derive(Debug, Clone)]
pub(crate) struct PrecomputedGroupSubcatalog {
    pub entry_indices: Vec<usize>,
    pub subcatalog: GroupSubcatalog,
    pub stats: SubcatalogStats,
}

#[derive(Debug, Clone)]
pub(crate) struct ProductGroup {
    pub display_label: String,
    pub folded_key: String,
    pub count: usize,
    pub priced_count: usize,
    pub min_price: Option<u64>,
    pub max_price: Option<u64>,
    pub product_indices: Vec<usize>,
}

#[derive(Debug, Clone)]
pub struct CatalogGroup {
    pub display_label: String,
    pub count: usize,
    pub min_price: Option<u64>,
    pub max_price: Option<u64>,
    pub sample_doc_ids: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct CategoryIndex {
    pub(crate) entries: Vec<DocIndexEntry>,
    pub(crate) by_doc_id: HashMap<String, usize>,
    pub(crate) df: HashMap<String, usize>,
    pub(crate) product_doc_count: usize,
    pub(crate) groups: Vec<CatalogGroup>,
    pub(crate) catalog_text: String,
    pub(crate) products: Vec<ProductRecord>,
    pub(crate) product_groups: Vec<ProductGroup>,
    pub(crate) precomputed_subcatalogs: HashMap<String, PrecomputedGroupSubcatalog>,
}

impl CategoryIndex {
    pub fn doc_count(&self) -> usize {
        self.entries.len()
    }

    pub fn catalog_text(&self) -> &str {
        &self.catalog_text
    }

    pub(crate) fn find_precomputed_entry(
        &self,
        hint_key: Option<&str>,
        sorted_entry_indices: &[usize],
    ) -> Option<&PrecomputedGroupSubcatalog> {
        if let Some(key) = hint_key
            && let Some(pre) = self.precomputed_subcatalogs.get(key)
            && pre.entry_indices.as_slice() == sorted_entry_indices
        {
            return Some(pre);
        }
        self.precomputed_subcatalogs
            .values()
            .find(|pre| pre.entry_indices.as_slice() == sorted_entry_indices)
    }

    pub(crate) fn find_precomputed_subcatalog(
        &self,
        hint_key: Option<&str>,
        sorted_entry_indices: &[usize],
    ) -> Option<&GroupSubcatalog> {
        self.find_precomputed_entry(hint_key, sorted_entry_indices)
            .map(|pre| &pre.subcatalog)
    }

    pub(super) fn asks_for_catalog(&self, query: &str) -> bool {
        let folded = fold_search_text(query);
        let words: Vec<&str> = folded
            .split(|c: char| !c.is_alphanumeric())
            .filter(|word| !word.is_empty())
            .collect();
        let words = words.strip_prefix(&["shop"]).unwrap_or(words.as_slice());
        match words {
            ["co" | "ban", "gi"] | ["co", "loai", "nao"] | ["co" | "ban", "nhung", "loai", "nao"] => true,
            ["co" | "ban", "nhung", topic @ .., "gi" | "nao"] => {
                // Chỉ coi cụm nằm giữa là chủ đề nếu nó gọi tên một nhóm trong kho.
                // Khớp ở giữa tên riêng của một sản phẩm không đủ để thu hẹp kho.
                topic.is_empty() || !self.groups.iter().any(|group| {
                    let label = fold_search_text(&group.display_label);
                    label
                        .split(['-', '–', '/', '&'])
                        .any(|part| part.split_whitespace().eq(topic.iter().copied()))
                })
            }
            _ => false,
        }
    }
}

#[derive(Debug, Clone)]
pub struct IndexedRetrieval {
    pub chunks: Vec<RetrievedChunk>,
    pub top_score: f64,
    pub catalog: Option<String>,
    pub catalog_only: bool,
    pub summary: Option<String>,
}

fn is_stop_token(folded: &str, raw_lower: &str) -> bool {
    match folded {
        "den" => raw_lower == "đến",
        "cua" => raw_lower == "của",
        "ban" => raw_lower == "bạn",
        "co" => raw_lower == "có" || raw_lower == "co",
        "o" => raw_lower == "ở",
        "a" => raw_lower == "à" || raw_lower == "ạ",
        "u" => raw_lower == "ừ",
        other => STOP_WORDS.contains(&other),
    }
}

pub(crate) fn raw_title_tokens(text: &str) -> Vec<(String, String, bool)> {
    let mut out: Vec<(String, String, bool)> = Vec::new();
    for raw in text.split(|c: char| !c.is_alphanumeric()) {
        if raw.is_empty() {
            continue;
        }
        let raw_lower = raw.to_lowercase();
        let folded = fold_search_text(&raw_lower);
        if folded.is_empty() {
            continue;
        }
        let is_stop = is_stop_token(&folded, &raw_lower);
        out.push((folded, raw_lower, is_stop));
    }
    out
}

fn raw_slice_matches_phrase(
    raw_toks: &[(String, String, bool)],
    start: usize,
    phrase: &[(String, String)],
) -> bool {
    let Some(end) = start.checked_add(phrase.len()) else {
        return false;
    };
    if end > raw_toks.len() {
        return false;
    }
    for (i, (qf, qr)) in phrase.iter().enumerate() {
        let (tf, tr, _) = &raw_toks[start + i];
        if !(tf == qf && (tr == qr || qr == qf || tr == tf)) {
            return false;
        }
    }
    true
}

/// Kiểm tra tiêu đề sản phẩm có gọi đúng loại sản phẩm `q_phrase` ở đầu tên
/// (sau tối đa 3 tiền tố hợp lệ như thương hiệu, đoạn nhóm anh em + từ nối, hoặc danh từ quy cách).
pub(crate) fn matches_product_type_in_title(
    title: &str,
    nhom: &str,
    thuong_hieu: Option<&str>,
    q_phrase: &[(String, String)],
) -> bool {
    if q_phrase.is_empty() {
        return false;
    }
    let raw_toks = raw_title_tokens(title);
    let brand_phrase: Vec<(String, String)> = thuong_hieu
        .map(|b| {
            raw_title_tokens(b)
                .into_iter()
                .map(|(f, r, _)| (f, r))
                .collect()
        })
        .unwrap_or_default();
    let sibling_phrases: Vec<Vec<(String, String)>> = nhom
        .split(['-', '–', '/', '&'])
        .filter_map(|seg| {
            let phrase: Vec<(String, String)> = raw_title_tokens(seg)
                .into_iter()
                .map(|(f, r, _)| (f, r))
                .collect();
            if phrase.is_empty() {
                return None;
            }
            let same_as_query = phrase.len() == q_phrase.len()
                && phrase
                    .iter()
                    .zip(q_phrase.iter())
                    .all(|((pf, _), (qf, _))| pf == qf);
            if same_as_query {
                None
            } else {
                Some(phrase)
            }
        })
        .collect();

    const LEADING_TYPE_MODIFIERS: &[&str] = &[
        "bo", "mat", "hat", "cum", "combo", "set", "chiec", "cai", "hop", "day", "khung", "vien",
    ];
    const CONNECTOR_WORDS: &[&str] = &["va", "kiem", "ket", "hop"];

    let mut pos: usize = 0_usize;
    for _ in 0_usize..4_usize {
        if pos >= raw_toks.len() {
            return false;
        }
        if raw_slice_matches_phrase(&raw_toks, pos, q_phrase) {
            return true;
        }
        if !brand_phrase.is_empty() && raw_slice_matches_phrase(&raw_toks, pos, &brand_phrase) {
            pos += brand_phrase.len();
            continue;
        }
        if let Some(sib) = sibling_phrases
            .iter()
            .find(|sib| !sib.is_empty() && raw_slice_matches_phrase(&raw_toks, pos, sib))
        {
            pos += sib.len();
            while pos < raw_toks.len() && CONNECTOR_WORDS.contains(&raw_toks[pos].0.as_str()) {
                pos += 1_usize;
            }
            continue;
        }
        if LEADING_TYPE_MODIFIERS.contains(&raw_toks[pos].0.as_str()) {
            pos += 1_usize;
            continue;
        }
        return false;
    }
    false
}

/// Tách từ phục vụ chỉ mục chủ đề: giữ từ 1 ký tự (vd `"ổ cắm"` -> `"o"`, `"cam"`)
/// và phân biệt đồng âm tiếng Việt khi bỏ dấu (`đến`/`đèn`, `của`/`cửa`, `bạn`/`bán`/`bàn`).
pub fn tokenize_topic(text: &str) -> Vec<(String, String)> {
    raw_title_tokens(text)
        .into_iter()
        .filter(|(_, _, is_stop)| !*is_stop)
        .map(|(folded, raw_lower, _)| (folded, raw_lower))
        .collect()
}

/// Định dạng số tiền VND với dấu `.` ngăn cách hàng nghìn và hậu tố `₫`.
pub fn format_vnd(amount: u64) -> String {
    let s = amount.to_string();
    let bytes = s.as_bytes();
    let len = bytes.len();
    let mut out = String::with_capacity(len + len / 3_usize + 4_usize);
    for (i, &b) in bytes.iter().enumerate() {
        if i > 0_usize && (len - i) % 3_usize == 0_usize {
            out.push('.');
        }
        out.push(b as char);
    }
    out.push('₫');
    out
}

fn strip_md_links(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(open) = rest.find('[') {
        out.push_str(&rest[..open]);
        let after_open = &rest[open + 1_usize..];
        if let Some(mid) = after_open.find("](") {
            let label = &after_open[..mid];
            let after_mid = &after_open[mid + 2_usize..];
            if let Some(close) = after_mid.find(')') {
                out.push_str(label);
                rest = &after_mid[close + 1_usize..];
                continue;
            }
        }
        out.push('[');
        rest = after_open;
    }
    out.push_str(rest);
    out
}

fn parse_breadcrumb(line: &str, doc_title: &str, name: Option<&str>) -> String {
    let mut segments: Vec<String> = Vec::new();
    for part in line.split(['\u{203A}', '>']) {
        let cleaned = strip_md_links(part);
        let seg = cleaned.trim();
        if seg.is_empty() || fold_search_text(seg) == "trang chu" {
            continue;
        }
        segments.push(seg.to_owned());
    }
    if segments.len() < 2_usize {
        return String::new();
    }
    let last = &segments[segments.len() - 1_usize];
    let last_folded = fold_search_text(last);
    let title_folded = fold_search_text(doc_title.trim());
    let name_folded = name.map(fold_search_text).unwrap_or_default();
    let matches_title = (!title_folded.is_empty() && last_folded == title_folded)
        || (!name_folded.is_empty() && last_folded == name_folded);
    let chosen = if matches_title {
        &segments[segments.len() - 2_usize]
    } else {
        last
    };
    chosen.chars().take(80_usize).collect()
}

pub(crate) fn parse_price_vnd(raw: &str) -> Option<u64> {
    let folded = fold_search_text(raw);
    if folded.contains("lien he")
        || folded.contains("contact")
        || folded.contains("usd")
        || raw.contains('$')
        || folded.contains("eur")
    {
        return None;
    }
    let start = raw.find(|c: char| c.is_ascii_digit())?;
    let tail = &raw[start..];
    let end = tail
        .find(|c: char| !(c.is_ascii_digit() || c == '.' || c == ','))
        .unwrap_or(tail.len());
    let num_str = &tail[..end];
    let trimmed_decimal = match num_str.rfind(['.', ',']) {
        Some(pos)
            if num_str.len() - pos - 1_usize == 2_usize
                && num_str[pos + 1_usize..].bytes().all(|b| b.is_ascii_digit()) =>
        {
            &num_str[..pos]
        }
        _ => num_str,
    };
    let digits: String = trimmed_decimal
        .chars()
        .filter(|c| c.is_ascii_digit())
        .collect();
    let val = digits.parse::<u64>().ok()?;
    if (1_000_u64..=10_000_000_000_u64).contains(&val) {
        Some(val)
    } else {
        None
    }
}

pub(crate) fn is_in_stock(tinh_trang: &Option<String>) -> bool {
    tinh_trang
        .as_deref()
        .is_some_and(|s| fold_search_text(s).contains("con hang"))
}

fn extract_brand_from_rest(rest: &str) -> Option<String> {
    let before_dot = rest.split('·').next().unwrap_or(rest);
    let candidate = if let Some(start) = before_dot.find("**")
        && let Some(rel_end) = before_dot[start + 2_usize..].find("**")
    {
        &before_dot[start + 2_usize..start + 2_usize + rel_end]
    } else {
        before_dot
    };
    let trimmed = candidate.trim();
    if trimmed.is_empty() {
        None
    } else {
        let capped: String = trimmed.chars().take(60_usize).collect();
        let capped = capped.trim();
        if capped.is_empty() {
            None
        } else {
            Some(capped.to_owned())
        }
    }
}

fn extract_availability_after_dot(line: &str) -> Option<String> {
    for part in line.split('·').skip(1_usize) {
        let cleaned = part.replace("**", "");
        let trimmed = cleaned.trim();
        if trimmed.is_empty() {
            continue;
        }
        let folded = fold_search_text(trimmed);
        if folded.starts_with("con hang")
            || folded.starts_with("het hang")
            || folded.starts_with("tam het")
            || folded.starts_with("dat truoc")
            || folded.starts_with("sap ve")
        {
            return Some(trimmed.to_owned());
        }
    }
    None
}

pub fn parse_doc_index_entry(
    doc: &DocMeta,
    raw_text: &str,
    doc_chunks: &[String],
) -> DocIndexEntry {
    let mut name: Option<String> = None;
    let mut sku: Option<String> = None;
    let mut price_raw: Option<String> = None;
    let mut inline_price_line: Option<String> = None;
    let mut availability: Option<String> = None;
    let mut url: Option<String> = None;
    let mut breadcrumb_line: Option<String> = None;

    let mut lines = raw_text
        .lines()
        .take(40_usize)
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with("Nguồn:"))
        .peekable();
    let starts_with_heading = lines.peek().is_some_and(|line| line.starts_with("# "));
    if starts_with_heading {
        lines.next();
    }
    for trimmed in lines {
        if trimmed.starts_with("# ") {
            break;
        }
        if let Some(rest) = trimmed.strip_prefix("- Tên:") {
            let val = rest.trim();
            if !val.is_empty() && name.is_none() {
                name = Some(val.to_owned());
            }
        } else if let Some(rest) = trimmed.strip_prefix("- Mã:") {
            let val = rest.trim();
            if !val.is_empty() && sku.is_none() {
                sku = Some(val.to_owned());
            }
        } else if let Some(rest) = trimmed.strip_prefix("- Giá:") {
            let val = rest.trim();
            if !val.is_empty() && price_raw.is_none() {
                price_raw = Some(val.to_owned());
            }
        } else if let Some(rest) = trimmed.strip_prefix("- Tình trạng:") {
            let val = rest.trim();
            if !val.is_empty() && availability.is_none() {
                availability = Some(val.to_owned());
            }
        } else if let Some(rest) = trimmed.strip_prefix("- URL:") {
            let val = rest.trim();
            if !val.is_empty() && url.is_none() {
                url = Some(val.to_owned());
            }
        } else if let Some(rest) = trimmed.strip_prefix("Giá:") {
            let val = rest.trim();
            if !val.is_empty() && inline_price_line.is_none() {
                inline_price_line = Some(val.to_owned());
            }
        } else if !starts_with_heading
            && breadcrumb_line.is_none()
            && (trimmed.contains('\u{203A}') || trimmed.contains(" > "))
        {
            breadcrumb_line = Some(trimmed.to_owned());
        } else if starts_with_heading && !trimmed.starts_with("- ") {
            // Với Markdown mở đầu bằng tiêu đề, chỉ đọc khối metadata ngay sau tiêu đề.
            break;
        }
    }

    let mut thuong_hieu: Option<String> = None;
    let mut post_inline_price: Option<String> = None;

    for line in raw_text.lines().take(120_usize) {
        let trimmed_start = line.trim_start();
        let trimmed = trimmed_start.trim_end();
        if trimmed.is_empty() {
            continue;
        }
        if thuong_hieu.is_none() {
            if let Some(rest) = trimmed.strip_prefix("Thương hiệu:") {
                thuong_hieu = extract_brand_from_rest(rest);
            } else if let Some(colon) = trimmed.find(':')
                && fold_search_text(trimmed[..colon].trim_start_matches('-').trim())
                    == "thuong hieu"
            {
                thuong_hieu = extract_brand_from_rest(&trimmed[colon + 1_usize..]);
            } else if trimmed.starts_with('|') {
                let mut cells = trimmed.trim_matches('|').split('|');
                let c1 = cells.next().unwrap_or("").replace("**", "");
                let c2 = cells.next().unwrap_or("").replace("**", "");
                if fold_search_text(c1.trim()) == "thuong hieu" {
                    let val = c2.trim();
                    if !val.is_empty() {
                        let capped: String = val.chars().take(60_usize).collect();
                        let capped = capped.trim();
                        if !capped.is_empty() {
                            thuong_hieu = Some(capped.to_owned());
                        }
                    }
                }
            }
        }

        if let Some(rest) = trimmed.strip_prefix("Giá:") {
            let val = rest.trim();
            if price_raw.is_none()
                && inline_price_line.is_none()
                && post_inline_price.is_none()
                && !val.is_empty()
            {
                post_inline_price = Some(val.to_owned());
            }
            if availability.is_none() && val.contains('·') {
                availability = extract_availability_after_dot(val);
            }
        }
    }

    if availability.is_none()
        && let Some(ref inline_val) = inline_price_line
        && inline_val.contains('·')
    {
        availability = extract_availability_after_dot(inline_val);
    }

    if price_raw.is_none()
        && let Some(ref inline_val) = inline_price_line
        && fold_search_text(inline_val).contains("lien he")
    {
        price_raw = Some("liên hệ".to_owned());
    }

    let price_vnd = price_raw
        .as_deref()
        .or(inline_price_line.as_deref())
        .or(post_inline_price.as_deref())
        .and_then(parse_price_vnd);

    let breadcrumb = breadcrumb_line
        .as_deref()
        .map(|line| parse_breadcrumb(line, &doc.title, name.as_deref()))
        .unwrap_or_default();

    let resolved_url = if !doc.source_url.trim().is_empty() {
        Some(doc.source_url.trim().to_owned())
    } else {
        url.as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
    };

    let card_text = if let Some(ref name_val) = name
        && (price_raw.is_some() || sku.is_some())
    {
        let mut lines: Vec<String> = Vec::with_capacity(5_usize);
        lines.push(format!("- Tên: {name_val}"));
        if let Some(ref sku_val) = sku {
            lines.push(format!("- Mã: {sku_val}"));
        }
        if let Some(p) = price_vnd {
            lines.push(format!("- Giá: {}", format_vnd(p)));
        } else if let Some(ref p_raw) = price_raw {
            lines.push(format!("- Giá: {p_raw}"));
        }
        if let Some(ref avail) = availability {
            lines.push(format!("- Tình trạng: {avail}"));
        }
        if let Some(ref src_val) = resolved_url {
            lines.push(format!("- Nguồn: {src_val}"));
        }
        Some(lines.join("\n"))
    } else {
        None
    };

    let title = if !doc.title.trim().is_empty() {
        doc.title.trim().to_owned()
    } else if let Some(ref name_val) = name {
        name_val.clone()
    } else {
        doc.filename.trim().to_owned()
    };

    let title_tokens = tokenize_topic(&title);
    let breadcrumb_tokens = tokenize_topic(&breadcrumb);
    let mut body_token_set: HashSet<String> = HashSet::new();
    for (f, _) in &title_tokens {
        body_token_set.insert(f.clone());
    }
    for (f, _) in &breadcrumb_tokens {
        body_token_set.insert(f.clone());
    }
    for ch in doc_chunks {
        for (f, _) in tokenize_topic(ch) {
            body_token_set.insert(f);
        }
    }

    DocIndexEntry {
        doc_id: doc.id.clone(),
        title,
        breadcrumb,
        card_text,
        price_vnd,
        ma: sku,
        tinh_trang: availability,
        thuong_hieu,
        url: resolved_url,
        title_tokens,
        breadcrumb_tokens,
        body_token_set,
    }
}

pub(crate) fn derive_group_label(entry: &DocIndexEntry) -> String {
    if !entry.breadcrumb.is_empty() {
        return entry.breadcrumb.clone();
    }
    let first_two: String = entry
        .title
        .split_whitespace()
        .take(2_usize)
        .collect::<Vec<_>>()
        .join(" ");
    let trimmed = first_two.trim_matches(['-', ':', ',', '.']).trim();
    if trimmed.is_empty() || fold_search_text(trimmed).is_empty() {
        "Khác".to_owned()
    } else {
        trimmed.to_owned()
    }
}

fn format_group_line(g: &CatalogGroup) -> String {
    match (g.min_price, g.max_price) {
        (Some(lo), Some(hi)) if lo < hi => format!(
            "- {}: {} mẫu (giá từ {} đến {})",
            g.display_label,
            g.count,
            format_vnd(lo),
            format_vnd(hi)
        ),
        (Some(lo), Some(_)) => {
            format!("- {}: {} mẫu (giá {})", g.display_label, g.count, format_vnd(lo))
        }
        _ => format!("- {}: {} mẫu", g.display_label, g.count),
    }
}

pub fn build_category_index(category_label: &str, entries: &[&DocIndexEntry]) -> CategoryIndex {
    let mut owned_entries: Vec<DocIndexEntry> = Vec::with_capacity(entries.len());
    let mut by_doc_id: HashMap<String, usize> = HashMap::with_capacity(entries.len());
    let mut df: HashMap<String, usize> = HashMap::new();
    let mut product_doc_count: usize = 0_usize;
    let mut products: Vec<ProductRecord> = Vec::new();

    struct GroupAcc<'a> {
        display_label: String,
        docs: Vec<&'a DocIndexEntry>,
        min_price: Option<u64>,
        max_price: Option<u64>,
    }

    struct ProductGroupAcc {
        display_label: String,
        folded_key: String,
        priced_count: usize,
        min_price: Option<u64>,
        max_price: Option<u64>,
        product_indices: Vec<usize>,
    }

    let mut group_map: HashMap<String, usize> = HashMap::new();
    let mut group_accs: Vec<GroupAcc<'_>> = Vec::new();
    let mut product_group_map: HashMap<String, usize> = HashMap::new();
    let mut product_group_accs: Vec<ProductGroupAcc> = Vec::new();

    for (idx, &entry) in entries.iter().enumerate() {
        owned_entries.push(entry.clone());
        by_doc_id.insert(entry.doc_id.clone(), idx);
        for tok in &entry.body_token_set {
            *df.entry(tok.clone()).or_insert(0_usize) += 1_usize;
        }
        let label = derive_group_label(entry);
        let key = fold_search_text(&label);

        if entry.card_text.is_some() {
            product_doc_count += 1_usize;
            let prod_idx = products.len();
            products.push(ProductRecord {
                entry_idx: idx,
                id: entry.doc_id.clone(),
                ten: entry.title.clone(),
                nhom: label.clone(),
                nhom_folded: key.clone(),
                ma: entry.ma.clone(),
                gia: entry.price_vnd,
                tinh_trang: entry.tinh_trang.clone(),
                thuong_hieu: entry.thuong_hieu.clone(),
                url: entry.url.clone(),
            });
            if let Some(&pg_idx) = product_group_map.get(&key) {
                let pg = &mut product_group_accs[pg_idx];
                pg.product_indices.push(prod_idx);
                if let Some(p) = entry.price_vnd {
                    pg.priced_count += 1_usize;
                    pg.min_price = Some(pg.min_price.map_or(p, |m| m.min(p)));
                    pg.max_price = Some(pg.max_price.map_or(p, |m| m.max(p)));
                }
            } else {
                let pg_idx = product_group_accs.len();
                product_group_map.insert(key.clone(), pg_idx);
                product_group_accs.push(ProductGroupAcc {
                    display_label: label.clone(),
                    folded_key: key.clone(),
                    priced_count: if entry.price_vnd.is_some() { 1_usize } else { 0_usize },
                    min_price: entry.price_vnd,
                    max_price: entry.price_vnd,
                    product_indices: vec![prod_idx],
                });
            }
        }

        if let Some(&g_idx) = group_map.get(&key) {
            let acc = &mut group_accs[g_idx];
            acc.docs.push(entry);
            if let Some(p) = entry.price_vnd {
                acc.min_price = Some(acc.min_price.map_or(p, |m| m.min(p)));
                acc.max_price = Some(acc.max_price.map_or(p, |m| m.max(p)));
            }
        } else {
            let g_idx = group_accs.len();
            group_map.insert(key, g_idx);
            group_accs.push(GroupAcc {
                display_label: label,
                docs: vec![entry],
                min_price: entry.price_vnd,
                max_price: entry.price_vnd,
            });
        }
    }

    let mut groups: Vec<CatalogGroup> = Vec::with_capacity(group_accs.len());
    for acc in group_accs {
        let mut sample_doc_ids: Vec<String> = Vec::with_capacity(2_usize);
        if let Some(first) = acc
            .docs
            .iter()
            .copied()
            .find(|e| e.card_text.is_some())
            .or_else(|| acc.docs.first().copied())
        {
            sample_doc_ids.push(first.doc_id.clone());
            let second = acc
                .docs
                .iter()
                .copied()
                .filter(|e| e.doc_id != first.doc_id)
                .min_by_key(|e| {
                    let has_card = if e.card_text.is_some() { 2_u8 } else { 0_u8 };
                    let diff_price = match (first.price_vnd, e.price_vnd) {
                        (Some(p1), Some(p2)) if p1 != p2 => 1_u8,
                        _ => 0_u8,
                    };
                    3_u8 - (has_card + diff_price)
                });
            if let Some(sec) = second {
                sample_doc_ids.push(sec.doc_id.clone());
            }
        }
        groups.push(CatalogGroup {
            display_label: acc.display_label,
            count: acc.docs.len(),
            min_price: acc.min_price,
            max_price: acc.max_price,
            sample_doc_ids,
        });
    }

    groups.sort_by(|a, b| {
        b.count
            .cmp(&a.count)
            .then_with(|| a.display_label.cmp(&b.display_label))
    });

    let mut precomputed_subcatalogs: HashMap<String, PrecomputedGroupSubcatalog> = HashMap::new();
    let mut product_groups: Vec<ProductGroup> = product_group_accs
        .into_iter()
        .map(|pg| {
            let items: Vec<(&str, Option<&str>, Option<u64>)> = pg
                .product_indices
                .iter()
                .map(|&p_idx| {
                    let p = &products[p_idx];
                    (p.ten.as_str(), p.thuong_hieu.as_deref(), p.gia)
                })
                .collect();
            let stats = build_subcatalog_stats(&pg.display_label, &items);
            let subcatalog = finalize_subcatalog(&stats);
            let mut entry_indices: Vec<usize> = pg
                .product_indices
                .iter()
                .map(|&p_idx| products[p_idx].entry_idx)
                .collect();
            entry_indices.sort_unstable();
            precomputed_subcatalogs
                .entry(pg.folded_key.clone())
                .or_insert_with(|| PrecomputedGroupSubcatalog {
                    entry_indices,
                    subcatalog,
                    stats,
                });
            ProductGroup {
                display_label: pg.display_label,
                folded_key: pg.folded_key,
                count: pg.product_indices.len(),
                priced_count: pg.priced_count,
                min_price: pg.min_price,
                max_price: pg.max_price,
                product_indices: pg.product_indices,
            }
        })
        .collect();
    product_groups.sort_by(|a, b| {
        b.count
            .cmp(&a.count)
            .then_with(|| a.display_label.cmp(&b.display_label))
    });

    let mut segment_product_indices: HashMap<String, (String, Vec<usize>)> = HashMap::new();
    for pg in &product_groups {
        if !pg.display_label.contains(['-', '–', '/', '&']) {
            continue;
        }
        let mut seen_segs_in_pg: HashSet<String> = HashSet::new();
        for seg in pg.display_label.split(['-', '–', '/', '&']) {
            let seg_trimmed = seg.trim();
            let seg_folded = fold_search_text(seg_trimmed);
            if seg_folded.is_empty()
                || precomputed_subcatalogs.contains_key(&seg_folded)
                || !seen_segs_in_pg.insert(seg_folded.clone())
            {
                continue;
            }
            let seg_phrase: Vec<(String, String)> = raw_title_tokens(seg_trimmed)
                .into_iter()
                .map(|(f, r, _)| (f, r))
                .collect();
            if seg_phrase.is_empty() {
                continue;
            }
            let seg_p_indices: Vec<usize> = pg
                .product_indices
                .iter()
                .copied()
                .filter(|&p_idx| {
                    let p = &products[p_idx];
                    matches_product_type_in_title(
                        &p.ten,
                        &p.nhom,
                        p.thuong_hieu.as_deref(),
                        &seg_phrase,
                    )
                })
                .collect();
            if !seg_p_indices.is_empty() {
                segment_product_indices
                    .entry(seg_folded)
                    .or_insert_with(|| (seg_trimmed.to_owned(), Vec::new()))
                    .1
                    .extend(seg_p_indices);
            }
        }
    }

    for (seg_folded, (seg_label, mut seg_p_indices)) in segment_product_indices {
        if seg_p_indices.is_empty() {
            continue;
        }
        seg_p_indices.sort_unstable();
        seg_p_indices.dedup();
        let seg_items: Vec<(&str, Option<&str>, Option<u64>)> = seg_p_indices
            .iter()
            .map(|&p_idx| {
                let p = &products[p_idx];
                (p.ten.as_str(), p.thuong_hieu.as_deref(), p.gia)
            })
            .collect();
        let mut seg_entry_indices: Vec<usize> = seg_p_indices
            .iter()
            .map(|&p_idx| products[p_idx].entry_idx)
            .collect();
        seg_entry_indices.sort_unstable();
        let seg_stats = build_subcatalog_stats(&seg_label, &seg_items);
        let seg_sub = finalize_subcatalog(&seg_stats);
        precomputed_subcatalogs.insert(
            seg_folded,
            PrecomputedGroupSubcatalog {
                entry_indices: seg_entry_indices,
                subcatalog: seg_sub,
                stats: seg_stats,
            },
        );
    }

    let catalog_text = if owned_entries.is_empty() {
        String::new()
    } else {
        let n = owned_entries.len();
        let ng = groups.len();
        let mut out = format!("MỤC LỤC KHO ({category_label} — {n} tài liệu, {ng} nhóm):");
        if out.chars().count() > MAX_CATALOG_CHARS {
            out = out.chars().take(MAX_CATALOG_CHARS).collect();
        } else {
            let mut cur_chars = out.chars().count();
            for (i, g) in groups.iter().enumerate() {
                let line = format_group_line(g);
                let line_chars = 1_usize + line.chars().count();
                let footer_reserve = if i + 1_usize < ng {
                    format!("\n... (và {} nhóm khác)", ng - (i + 1_usize))
                        .chars()
                        .count()
                } else {
                    0_usize
                };
                if cur_chars + line_chars + footer_reserve > MAX_CATALOG_CHARS {
                    let footer = format!("\n... (và {} nhóm khác)", ng - i);
                    if cur_chars + footer.chars().count() <= MAX_CATALOG_CHARS {
                        out.push_str(&footer);
                    }
                    break;
                }
                out.push('\n');
                out.push_str(&line);
                cur_chars += line_chars;
            }
        }
        out
    };

    CategoryIndex {
        entries: owned_entries,
        by_doc_id,
        df,
        product_doc_count,
        groups,
        catalog_text,
        products,
        product_groups,
        precomputed_subcatalogs,
    }
}

pub(crate) fn score_field(
    field_tokens: &[(String, String)],
    q_unique: &[(String, String)],
    q_bigrams: &[(&str, &str)],
    idf: &impl Fn(&str) -> f64,
) -> (f64, bool) {
    if field_tokens.is_empty() {
        return (0.0_f64, false);
    }
    let mut score = 0.0_f64;
    let mut has_strong = false;
    for (qf, qr) in q_unique {
        if field_tokens.iter().any(|(tf, _)| tf == qf) {
            let has_exact_raw = field_tokens.iter().any(|(tf, tr)| tf == qf && tr == qr);
            let has_unaccented_field = field_tokens.iter().any(|(tf, tr)| tf == qf && tr == tf);
            let mult = if qr != qf && has_exact_raw {
                has_strong = true;
                1.5_f64
            } else if qr != qf && !has_unaccented_field {
                // Truy vấn có dấu nhưng mọi từ khớp trong tài liệu đều mang dấu khác (vd "bán" vs "bàn").
                0.20_f64
            } else {
                has_strong = true;
                1.0_f64
            };
            score += idf(qf) * mult;
        }
    }
    for &(b0, b1) in q_bigrams {
        if field_tokens
            .windows(2_usize)
            .any(|w| w[0_usize].0 == b0 && w[1_usize].0 == b1)
        {
            score += 0.45_f64 * (idf(b0) + idf(b1)) * 0.5_f64;
        }
    }
    (score, has_strong)
}

fn with_source_header(doc_meta: Option<&DocMeta>, raw_text: &str, ensure_source_header: bool) -> String {
    if let Some(doc) = doc_meta
        && ensure_source_header
        && !doc.source_url.is_empty()
        && !raw_text.contains("Nguồn: ")
    {
        format!("Nguồn: {}\n{}", doc.source_url, raw_text)
    } else {
        raw_text.to_owned()
    }
}

fn doc_chunk_zero(
    category: &Category,
    doc_id: &str,
    doc_meta: Option<&DocMeta>,
    chunks_by_doc: &HashMap<(String, String), Vec<String>>,
    ensure_source_header: bool,
    score: f64,
) -> Option<RetrievedChunk> {
    let text = match chunks_by_doc
        .get(&(category.id.clone(), doc_id.to_owned()))
        .and_then(|v| v.first())
    {
        Some(chunk0) => with_source_header(doc_meta, chunk0, ensure_source_header),
        None => {
            let doc = doc_meta.filter(|doc| !doc.title.trim().is_empty())?;
            let title_only = format!("- Tên: {}", doc.title.trim());
            with_source_header(Some(doc), &title_only, ensure_source_header)
        }
    };
    Some(RetrievedChunk {
        category_id: category.id.clone(),
        category_label: category.label.clone(),
        doc_id: doc_id.to_owned(),
        filename: doc_meta.map(|d| d.filename.clone()).unwrap_or_default(),
        chunk_index: 0_usize,
        text,
        score,
        matched_keywords: Vec::new(),
    })
}

fn build_catalog_only(
    index: &CategoryIndex,
    category: &Category,
    doc_by_id: &HashMap<&str, &DocMeta>,
    chunks_by_doc: &HashMap<(String, String), Vec<String>>,
    ensure_source_header: bool,
) -> IndexedRetrieval {
    let max_samples = index
        .groups
        .iter()
        .map(|g| g.sample_doc_ids.len())
        .max()
        .unwrap_or(0_usize);
    let catalog_chars = index.catalog_text.chars().count();
    let mut used_chunk_chars: usize = 0_usize;
    let mut seen_docs: HashSet<String> = HashSet::new();
    let mut chunks: Vec<RetrievedChunk> = Vec::with_capacity(MAX_CATALOG_SAMPLE_DOCS);

    for round in 0_usize..max_samples {
        if chunks.len() >= MAX_CATALOG_SAMPLE_DOCS {
            break;
        }
        for g in &index.groups {
            if chunks.len() >= MAX_CATALOG_SAMPLE_DOCS {
                break;
            }
            let Some(doc_id) = g.sample_doc_ids.get(round) else {
                continue;
            };
            if !seen_docs.insert(doc_id.clone()) {
                continue;
            }
            let doc_meta = doc_by_id.get(doc_id.as_str()).copied();
            let entry = index
                .by_doc_id
                .get(doc_id)
                .map(|&idx| &index.entries[idx]);
            let chunk = if let Some(card) = entry.and_then(|e| e.card_text.as_deref()) {
                Some(RetrievedChunk {
                    category_id: category.id.clone(),
                    category_label: category.label.clone(),
                    doc_id: doc_id.clone(),
                    filename: doc_meta.map(|d| d.filename.clone()).unwrap_or_default(),
                    chunk_index: 0_usize,
                    text: with_source_header(doc_meta, card, ensure_source_header),
                    score: 0.85_f64,
                    matched_keywords: Vec::new(),
                })
            } else {
                doc_chunk_zero(
                    category,
                    doc_id,
                    doc_meta,
                    chunks_by_doc,
                    ensure_source_header,
                    0.85_f64,
                )
            };
            let Some(ch) = chunk else {
                continue;
            };
            let ch_len = ch.text.chars().count();
            if catalog_chars + used_chunk_chars + ch_len > MAX_RETRIEVAL_CONTEXT_CHARS {
                continue;
            }
            used_chunk_chars += ch_len;
            chunks.push(ch);
        }
    }

    IndexedRetrieval {
        chunks,
        top_score: 0.85_f64,
        catalog: Some(index.catalog_text.clone()),
        catalog_only: true,
        summary: None,
    }
}

fn sort_local_chunks(chunks: &mut [RetrievedChunk]) {
    chunks.sort_by(|a, b| {
        b.score
            .total_cmp(&a.score)
            .then_with(|| b.matched_keywords.len().cmp(&a.matched_keywords.len()))
            .then_with(|| a.doc_id.cmp(&b.doc_id))
            .then_with(|| a.chunk_index.cmp(&b.chunk_index))
    });
}

pub(crate) fn format_price_range(min_p: Option<u64>, max_p: Option<u64>) -> String {
    match (min_p, max_p) {
        (Some(lo), Some(hi)) if lo < hi => {
            format!(" (giá từ {} đến {})", format_vnd(lo), format_vnd(hi))
        }
        (Some(lo), Some(_)) => format!(" (giá {})", format_vnd(lo)),
        _ => String::new(),
    }
}

fn opt_min(a: Option<u64>, b: Option<u64>) -> Option<u64> {
    match (a, b) {
        (Some(x), Some(y)) => Some(x.min(y)),
        (Some(x), None) | (None, Some(x)) => Some(x),
        (None, None) => None,
    }
}

fn opt_max(a: Option<u64>, b: Option<u64>) -> Option<u64> {
    match (a, b) {
        (Some(x), Some(y)) => Some(x.max(y)),
        (Some(x), None) | (None, Some(x)) => Some(x),
        (None, None) => None,
    }
}

fn merge_term_stat_map(
    dst: &mut HashMap<String, SubcatalogTermStat>,
    src: &HashMap<String, SubcatalogTermStat>,
    offset: usize,
) {
    for (key, stat) in src {
        let entry = dst.entry(key.clone()).or_insert_with(|| SubcatalogTermStat {
            display: stat.display.clone(),
            word_count: stat.word_count,
            doc_indices: Vec::with_capacity(stat.doc_indices.len()),
            gia_min: None,
            gia_max: None,
        });
        entry
            .doc_indices
            .extend(stat.doc_indices.iter().map(|&d| d + offset));
        entry.gia_min = opt_min(entry.gia_min, stat.gia_min);
        entry.gia_max = opt_max(entry.gia_max, stat.gia_max);
    }
}

fn build_subcatalog_stats(
    group_label: &str,
    items: &[(&str, Option<&str>, Option<u64>)],
) -> SubcatalogStats {
    let mut brands: HashMap<String, SubcatalogTermStat> = HashMap::new();
    for (idx, &(_, thuong_hieu, price_vnd)) in items.iter().enumerate() {
        let Some(raw_brand) = thuong_hieu else {
            continue;
        };
        let trimmed = raw_brand.trim();
        let folded = fold_search_text(trimmed);
        if trimmed.is_empty() || folded.is_empty() {
            continue;
        }
        let stat = brands.entry(folded).or_insert_with(|| SubcatalogTermStat {
            display: trimmed.to_owned(),
            word_count: 1_usize,
            doc_indices: Vec::new(),
            gia_min: None,
            gia_max: None,
        });
        if stat.doc_indices.last().copied() != Some(idx) {
            stat.doc_indices.push(idx);
            stat.gia_min = opt_min(stat.gia_min, price_vnd);
            stat.gia_max = opt_max(stat.gia_max, price_vnd);
        }
    }

    let n = items.len();
    let mut all_tokens: Vec<Vec<(String, String, bool)>> = Vec::with_capacity(n);
    let mut token_df: HashMap<String, usize> = HashMap::new();
    for &(title, _, _) in items {
        let toks = raw_title_tokens(title);
        let mut seen: HashSet<String> = HashSet::new();
        for (folded, _, _) in &toks {
            if seen.insert(folded.clone()) {
                *token_df.entry(folded.clone()).or_insert(0_usize) += 1_usize;
            }
        }
        all_tokens.push(toks);
    }

    let group_label_tokens: HashSet<String> = raw_title_tokens(group_label)
        .into_iter()
        .filter(|(_, _, is_stop)| !*is_stop)
        .map(|(folded, _, _)| folded)
        .collect();
    let group_segments: HashSet<String> = fold_search_text(group_label)
        .split(['-', '–', '/', '&'])
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .collect();

    let mut ngrams: HashMap<String, SubcatalogTermStat> = HashMap::new();
    for (idx, toks) in all_tokens.iter().enumerate() {
        let price_vnd = items[idx].2;
        for k in 1_usize..=3_usize {
            if toks.len() < k {
                continue;
            }
            for win in toks.windows(k) {
                if k == 1_usize {
                    let (folded, _, is_stop) = &win[0_usize];
                    if *is_stop
                        || folded.chars().count() <= 1_usize
                        || folded.bytes().all(|b| b.is_ascii_digit())
                    {
                        continue;
                    }
                } else if win[0_usize].2 || win[k - 1_usize].2 {
                    continue;
                }
                let key = win
                    .iter()
                    .map(|(f, _, _)| f.as_str())
                    .collect::<Vec<_>>()
                    .join(" ");
                if k >= 2_usize
                    && win.iter().any(|(f, _, _)| group_label_tokens.contains(f))
                    && !group_segments.contains(&key)
                {
                    continue;
                }
                let stat = ngrams.entry(key).or_insert_with(|| {
                    let display = win
                        .iter()
                        .map(|(_, r, _)| r.as_str())
                        .collect::<Vec<_>>()
                        .join(" ");
                    SubcatalogTermStat {
                        display,
                        word_count: k,
                        doc_indices: Vec::new(),
                        gia_min: None,
                        gia_max: None,
                    }
                });
                if stat.doc_indices.last().copied() != Some(idx) {
                    stat.doc_indices.push(idx);
                    stat.gia_min = opt_min(stat.gia_min, price_vnd);
                    stat.gia_max = opt_max(stat.gia_max, price_vnd);
                }
            }
        }
    }

    SubcatalogStats {
        item_count: n,
        brands,
        token_df,
        ngrams,
    }
}

fn finalize_subcatalog(stats: &SubcatalogStats) -> GroupSubcatalog {
    let mut thuong_hieu: Vec<SubgroupStat> = stats
        .brands
        .values()
        .map(|stat| SubgroupStat {
            ten: stat.display.clone(),
            so_mau: stat.doc_indices.len(),
            gia_min: stat.gia_min,
            gia_max: stat.gia_max,
        })
        .collect();
    thuong_hieu.sort_by(|a, b| b.so_mau.cmp(&a.so_mau).then_with(|| a.ten.cmp(&b.ten)));
    thuong_hieu.truncate(MAX_SUBCATALOG_BRANDS);

    let n = stats.item_count;
    if n < 4_usize {
        return GroupSubcatalog {
            thuong_hieu,
            dac_diem: Vec::new(),
        };
    }
    let min_df = 2_usize.max((n * 5_usize) / 100_usize);
    let max_df = (n * 80_usize) / 100_usize;
    if max_df < min_df {
        return GroupSubcatalog {
            thuong_hieu,
            dac_diem: Vec::new(),
        };
    }

    struct Candidate<'a> {
        key: &'a str,
        stat: &'a SubcatalogTermStat,
        words: Vec<&'a str>,
        doc_set: HashSet<usize>,
    }

    let mut candidates: Vec<Candidate<'_>> = Vec::new();
    for (key, stat) in &stats.ngrams {
        let df = stat.doc_indices.len();
        if df < min_df || df > max_df || stats.brands.contains_key(key) {
            continue;
        }
        if stat.word_count == 1_usize
            && stats.token_df.get(key).copied().unwrap_or(0_usize) > max_df
        {
            continue;
        }
        let words: Vec<&str> = key.split(' ').collect();
        let doc_set: HashSet<usize> = stat.doc_indices.iter().copied().collect();
        candidates.push(Candidate {
            key: key.as_str(),
            stat,
            words,
            doc_set,
        });
    }

    candidates.sort_by(|a, b| {
        b.stat
            .word_count
            .cmp(&a.stat.word_count)
            .then_with(|| b.stat.doc_indices.len().cmp(&a.stat.doc_indices.len()))
            .then_with(|| a.key.cmp(b.key))
    });

    let brand_doc_sets: Vec<HashSet<usize>> = stats
        .brands
        .values()
        .filter(|b| b.doc_indices.len() >= min_df)
        .map(|b| b.doc_indices.iter().copied().collect())
        .collect();

    let mut kept: Vec<Candidate<'_>> = Vec::new();
    for cand in candidates {
        let df = cand.stat.doc_indices.len();
        let threshold = (df * 85_usize).div_ceil(100_usize);
        let overlaps_brand = brand_doc_sets.iter().any(|b_set| {
            cand.stat
                .doc_indices
                .iter()
                .filter(|d| b_set.contains(d))
                .count()
                >= threshold
        });
        if overlaps_brand {
            continue;
        }
        let subsumed_by_longer = kept.iter().any(|k2| {
            if k2.stat.word_count <= cand.stat.word_count || cand.words.is_empty() {
                return false;
            }
            let is_sub = k2
                .words
                .windows(cand.words.len())
                .any(|w| w == cand.words.as_slice());
            if !is_sub {
                return false;
            }
            let overlap = cand
                .stat
                .doc_indices
                .iter()
                .filter(|d| k2.doc_set.contains(d))
                .count();
            overlap >= threshold
        });
        if subsumed_by_longer {
            continue;
        }
        kept.push(cand);
    }

    kept.sort_by(|a, b| {
        b.stat
            .doc_indices
            .len()
            .cmp(&a.stat.doc_indices.len())
            .then_with(|| b.stat.word_count.cmp(&a.stat.word_count))
            .then_with(|| a.key.cmp(b.key))
    });
    kept.truncate(MAX_SUBCATALOG_PHRASES);

    let dac_diem: Vec<SubgroupStat> = kept
        .into_iter()
        .map(|cand| SubgroupStat {
            ten: cand.stat.display.clone(),
            so_mau: cand.stat.doc_indices.len(),
            gia_min: cand.stat.gia_min,
            gia_max: cand.stat.gia_max,
        })
        .collect();

    GroupSubcatalog {
        thuong_hieu,
        dac_diem,
    }
}

pub(crate) fn merge_precomputed_subcatalogs(parts: &[&SubcatalogStats]) -> GroupSubcatalog {
    let mut merged = SubcatalogStats::default();
    let mut offset: usize = 0_usize;

    for &part in parts {
        merge_term_stat_map(&mut merged.brands, &part.brands, offset);
        for (tok, &df) in &part.token_df {
            *merged.token_df.entry(tok.clone()).or_insert(0_usize) += df;
        }
        merge_term_stat_map(&mut merged.ngrams, &part.ngrams, offset);
        offset += part.item_count;
    }
    merged.item_count = offset;

    finalize_subcatalog(&merged)
}

pub(crate) fn compute_subcatalog(
    group_label: &str,
    items: &[(&str, Option<&str>, Option<u64>)],
) -> GroupSubcatalog {
    finalize_subcatalog(&build_subcatalog_stats(group_label, items))
}

fn format_subgroup_stat(s: &SubgroupStat) -> String {
    match (s.gia_min, s.gia_max) {
        (Some(lo), Some(hi)) if lo < hi => format!(
            "{} ({} mẫu, giá từ {} đến {})",
            s.ten,
            s.so_mau,
            format_vnd(lo),
            format_vnd(hi)
        ),
        (Some(lo), Some(_)) => format!("{} ({} mẫu, giá {})", s.ten, s.so_mau, format_vnd(lo)),
        _ => format!("{} ({} mẫu)", s.ten, s.so_mau),
    }
}

pub(crate) fn format_subcatalog_text(
    label: &str,
    total: usize,
    sub: &GroupSubcatalog,
    max_chars: usize,
) -> String {
    if max_chars == 0_usize {
        return String::new();
    }
    let mut lines: Vec<String> = Vec::with_capacity(3_usize);
    lines.push(format!("MỤC LỤC TẦNG CON ({label} — {total} mẫu):"));
    if !sub.thuong_hieu.is_empty() {
        let joined = sub
            .thuong_hieu
            .iter()
            .map(format_subgroup_stat)
            .collect::<Vec<_>>()
            .join("; ");
        lines.push(format!("- Thương hiệu: {joined}"));
    }
    if !sub.dac_diem.is_empty() {
        let joined = sub
            .dac_diem
            .iter()
            .map(format_subgroup_stat)
            .collect::<Vec<_>>()
            .join("; ");
        lines.push(format!("- Đặc điểm: {joined}"));
    }
    let out = lines.join("\n");
    if out.chars().count() > max_chars {
        out.chars().take(max_chars).collect()
    } else {
        out
    }
}

pub fn diversify_and_cap_chunks(
    sorted_chunks: Vec<RetrievedChunk>,
    max_chunks: usize,
    max_per_doc: usize,
    max_chars: usize,
) -> Vec<RetrievedChunk> {
    if max_chunks == 0_usize || max_per_doc == 0_usize {
        return Vec::new();
    }
    let mut out: Vec<RetrievedChunk> = Vec::with_capacity(max_chunks.min(sorted_chunks.len()));
    let mut per_doc: HashMap<String, usize> = HashMap::new();
    let mut total_chars: usize = 0_usize;
    for chunk in sorted_chunks {
        if out.len() >= max_chunks {
            break;
        }
        let doc_count = per_doc.get(&chunk.doc_id).copied().unwrap_or(0_usize);
        if doc_count >= max_per_doc {
            continue;
        }
        let chunk_chars = chunk.text.chars().count();
        if total_chars + chunk_chars > max_chars {
            continue;
        }
        total_chars += chunk_chars;
        per_doc.insert(chunk.doc_id.clone(), doc_count + 1_usize);
        out.push(chunk);
    }
    out
}

pub fn retrieve_indexed(
    index: &CategoryIndex,
    category: &Category,
    query: &str,
    docs: &[DocMeta],
    chunks_by_doc: &HashMap<(String, String), Vec<String>>,
    ensure_source_header: bool,
) -> Option<IndexedRetrieval> {
    let doc_by_id: HashMap<&str, &DocMeta> =
        docs.iter().map(|d| (d.id.as_str(), d)).collect();
    if !index.catalog_text.is_empty() && index.asks_for_catalog(query) {
        return Some(build_catalog_only(
            index,
            category,
            &doc_by_id,
            chunks_by_doc,
            ensure_source_header,
        ));
    }
    let normalized_query: String = query.nfc().collect();
    let q_tokens = tokenize_topic(&normalized_query);
    if q_tokens.is_empty() {
        return None;
    }

    let mut seen_qf: HashSet<String> = HashSet::new();
    let mut q_unique: Vec<(String, String)> = Vec::with_capacity(q_tokens.len());
    for (f, r) in &q_tokens {
        if seen_qf.insert(f.clone()) {
            q_unique.push((f.clone(), r.clone()));
        }
    }
    let q_bigrams: Vec<(&str, &str)> = q_tokens
        .windows(2_usize)
        .map(|w| (w[0_usize].0.as_str(), w[1_usize].0.as_str()))
        .collect();

    let n = index.entries.len() as f64;
    let idf = |tok: &str| -> f64 {
        let df = index.df.get(tok).copied().unwrap_or(0_usize) as f64;
        ((n + 1.0_f64) / (df + 1.0_f64)).ln()
    };

    #[derive(Clone, Copy)]
    struct ScoredEntry {
        idx: usize,
        total_score: f64,
    }

    let mut scored: Vec<ScoredEntry> = Vec::new();
    let mut max_score = 0.0_f64;
    let mut max_title_score = 0.0_f64;
    let mut any_strong_field = false;

    for (idx, entry) in index.entries.iter().enumerate() {
        let matched_terms = q_unique
            .iter()
            .filter(|(qf, qr)| {
                entry
                    .title_tokens
                    .iter()
                    .chain(&entry.breadcrumb_tokens)
                    .any(|(tf, tr)| tf == qf && (tr == qr || qr == qf || tr == tf))
            })
            .count();
        // Một từ trùng lẻ không đủ cho câu dài; vẫn chấp nhận chủ đề trong câu
        // có thêm phần hỏi, ví dụ hai từ chủ đề trong truy vấn năm từ.
        if matched_terms * 5 < q_unique.len() * 2 {
            continue;
        }
        let (title_score, title_strong) =
            score_field(&entry.title_tokens, &q_unique, &q_bigrams, &idf);
        let (breadcrumb_score, bc_strong) =
            score_field(&entry.breadcrumb_tokens, &q_unique, &q_bigrams, &idf);
        let total_score = title_score + 0.35_f64 * breadcrumb_score;
        if total_score > 0.0_f64 {
            if total_score > max_score {
                max_score = total_score;
            }
            max_title_score = max_title_score.max(title_score);
            any_strong_field |= title_strong || bc_strong;
            scored.push(ScoredEntry { idx, total_score });
        }
    }

    let mut filtered: Vec<ScoredEntry> = if !any_strong_field && max_score < 0.5_f64 {
        Vec::new()
    } else {
        scored
            .into_iter()
            .filter(|s| s.total_score >= max_score * 0.55_f64)
            .collect()
    };
    filtered.sort_by(|a, b| {
        b.total_score
            .total_cmp(&a.total_score)
            .then_with(|| index.entries[a.idx].doc_id.cmp(&index.entries[b.idx].doc_id))
    });

    let ctx = RetrieveContext {
        docs,
        chunks_by_doc,
        has_secret: false,
    };
    let mut opt_catalog = if index.catalog_text.is_empty() {
        None
    } else {
        Some(index.catalog_text.clone())
    };
    let mut budget = MAX_RETRIEVAL_CONTEXT_CHARS
        .saturating_sub(opt_catalog.as_ref().map_or(0_usize, |s| s.chars().count()))
        .saturating_sub(200_usize)
        .max(2_000_usize);

    let is_short_vague_query = !index.catalog_text.is_empty()
        && index.product_doc_count >= 2_usize
        && q_unique.len() <= 3_usize
        && q_unique
            .iter()
            .all(|(f, _)| f.chars().count() <= 5_usize && !f.chars().any(|c| c.is_ascii_digit()));

    if filtered.is_empty() {
        let mut local = retrieve_from_local_chunks(category, query, &ctx, ensure_source_header);
        if is_short_vague_query && q_tokens.iter().any(|(folded, raw)| folded != raw) {
            // Điểm dò đoạn văn bỏ dấu. Cần ít nhất một từ thực sự khớp để bỏ qua mục lục.
            local.retain(|chunk| {
                let Some(text) = chunks_by_doc
                    .get(&(category.id.clone(), chunk.doc_id.clone()))
                    .and_then(|chunks| chunks.get(chunk.chunk_index))
                else {
                    return false;
                };
                let text: String = text.nfc().collect();
                tokenize_topic(&text).iter().any(|(folded, raw)| {
                    chunk.matched_keywords.contains(folded)
                        && q_tokens.iter().any(|(qf, qr)| {
                            folded == qf && (raw == qr || qr == qf || raw == folded)
                        })
                })
            });
        }
        if !local.is_empty() {
            sort_local_chunks(&mut local);
            let top_local = local[0_usize].score;
            if is_short_vague_query && top_local < 0.65_f64 {
                return Some(build_catalog_only(
                    index,
                    category,
                    &doc_by_id,
                    chunks_by_doc,
                    ensure_source_header,
                ));
            }
            let chunks = diversify_and_cap_chunks(
                local,
                MAX_CHUNKS_RETURNED,
                MAX_CHUNKS_PER_DOC_FALLBACK,
                budget,
            );
            let top_score = chunks.first().map_or(0.0_f64, |c| c.score);
            return Some(IndexedRetrieval {
                chunks,
                top_score,
                catalog: opt_catalog,
                catalog_only: false,
                summary: None,
            });
        }
        if is_short_vague_query
            || (!index.catalog_text.is_empty()
                && index.product_doc_count >= 2_usize
                && q_unique.len() <= 4_usize
                && q_unique
                    .iter()
                    .all(|(f, _)| f.chars().count() <= 5_usize && !f.chars().any(|c| c.is_ascii_digit())))
        {
            return Some(build_catalog_only(
                index,
                category,
                &doc_by_id,
                chunks_by_doc,
                ensure_source_header,
            ));
        }
        return None;
    }

    if !index.catalog_text.is_empty() && index.product_doc_count >= 2_usize {
        let ratio = (filtered.len() as f64) / (index.entries.len() as f64);
        let distinct_groups = filtered
            .iter()
            .map(|s| fold_search_text(&derive_group_label(&index.entries[s.idx])))
            .collect::<HashSet<String>>()
            .len();
        let has_any_product_card = filtered
            .iter()
            .any(|s| index.entries[s.idx].card_text.is_some());
        let is_too_broad = (ratio > 0.55_f64 && distinct_groups >= 3_usize)
            || (max_title_score <= 0.0_f64 && ratio > 0.25_f64)
            || (!has_any_product_card
                && max_title_score <= 0.0_f64
                && q_unique.len() <= 4_usize)
            || (!any_strong_field && q_unique.len() <= 4_usize);
        if is_too_broad {
            return Some(build_catalog_only(
                index,
                category,
                &doc_by_id,
                chunks_by_doc,
                ensure_source_header,
            ));
        }
    }

    let max_possible_idf = q_unique
        .iter()
        .filter(|(f, _)| index.df.get(f).copied().unwrap_or(0_usize) > 0_usize)
        .map(|(f, _)| idf(f))
        .sum::<f64>();
    let base = if max_possible_idf > 0.0_f64 {
        (max_score / max_possible_idf).clamp(0.0_f64, 1.0_f64)
    } else {
        0.5_f64
    };
    let top_score = if max_title_score > 0.0_f64 {
        (0.55_f64 + 0.45_f64 * base).min(1.0_f64)
    } else {
        (0.45_f64 + 0.40_f64 * base).min(0.90_f64)
    };

    if filtered.len() <= 2_usize {
        let mut local = retrieve_from_local_chunks(category, query, &ctx, ensure_source_header);
        sort_local_chunks(&mut local);

        let mut candidates: Vec<RetrievedChunk> = Vec::new();
        for item in &filtered {
            let entry = &index.entries[item.idx];
            let mut per_doc_taken: usize = 0_usize;
            for ch in &local {
                if ch.doc_id == entry.doc_id {
                    candidates.push(ch.clone());
                    per_doc_taken += 1_usize;
                    if per_doc_taken >= MAX_CHUNKS_PER_DOC_FALLBACK {
                        break;
                    }
                }
            }
            if per_doc_taken == 0_usize
                && let Some(ch0) = doc_chunk_zero(
                    category,
                    &entry.doc_id,
                    doc_by_id.get(entry.doc_id.as_str()).copied(),
                    chunks_by_doc,
                    ensure_source_header,
                    top_score,
                )
            {
                candidates.push(ch0);
            }
        }
        let max_chunks = filtered.len() * MAX_CHUNKS_PER_DOC_FALLBACK;
        let chunks = diversify_and_cap_chunks(
            candidates,
            max_chunks,
            MAX_CHUNKS_PER_DOC_FALLBACK,
            budget,
        );
        return Some(IndexedRetrieval {
            chunks,
            top_score,
            catalog: opt_catalog,
            catalog_only: false,
            summary: None,
        });
    }

    if filtered.len() >= MIN_DOCS_FOR_SUBCATALOG {
        let mut first_label: Option<String> = None;
        let mut first_folded: Option<String> = None;
        let mut same_group = true;
        let mut filtered_entry_indices: Vec<usize> = Vec::with_capacity(filtered.len());
        for item in &filtered {
            filtered_entry_indices.push(item.idx);
            let entry = &index.entries[item.idx];
            let g_label = derive_group_label(entry);
            let g_folded = fold_search_text(&g_label);
            match (&first_folded, &first_label) {
                (None, None) => {
                    first_folded = Some(g_folded);
                    first_label = Some(g_label);
                }
                (Some(ff), _) if ff != &g_folded => {
                    same_group = false;
                }
                _ => {}
            }
        }
        filtered_entry_indices.sort_unstable();
        let sub_label = if same_group {
            first_label.as_deref().unwrap_or(&category.label)
        } else {
            category.label.as_str()
        };
        let precomputed =
            index.find_precomputed_subcatalog(first_folded.as_deref(), &filtered_entry_indices);
        let mut owned_sub: Option<GroupSubcatalog> = None;
        let sub: &GroupSubcatalog = if let Some(pre) = precomputed {
            pre
        } else {
            let sub_items: Vec<(&str, Option<&str>, Option<u64>)> = filtered
                .iter()
                .map(|item| {
                    let entry = &index.entries[item.idx];
                    (
                        entry.title.as_str(),
                        entry.thuong_hieu.as_deref(),
                        entry.price_vnd,
                    )
                })
                .collect();
            owned_sub.insert(compute_subcatalog(sub_label, &sub_items))
        };
        if !sub.thuong_hieu.is_empty() || !sub.dac_diem.is_empty() {
            let sub_text = format_subcatalog_text(sub_label, filtered.len(), sub, 1_200_usize);
            let cost = sub_text.chars().count() + 2_usize;
            if !sub_text.is_empty() && budget.saturating_sub(cost) >= 2_000_usize {
                match opt_catalog {
                    Some(ref mut cat) => {
                        cat.push_str("\n\n");
                        cat.push_str(&sub_text);
                    }
                    None => {
                        opt_catalog = Some(sub_text);
                    }
                }
                budget -= cost;
            }
        }
    }

    let need_local = filtered
        .iter()
        .any(|item| index.entries[item.idx].card_text.is_none());
    let mut local_by_doc: HashMap<String, RetrievedChunk> = HashMap::new();
    if need_local {
        let mut local = retrieve_from_local_chunks(category, query, &ctx, ensure_source_header);
        sort_local_chunks(&mut local);
        for ch in local {
            local_by_doc.entry(ch.doc_id.clone()).or_insert(ch);
        }
    }

    struct RepDoc {
        doc_id: String,
        price_vnd: Option<u64>,
        score: f64,
        chunk: RetrievedChunk,
    }

    let mut reps: Vec<RepDoc> = Vec::with_capacity(filtered.len());
    for item in &filtered {
        let entry = &index.entries[item.idx];
        let doc_meta = doc_by_id.get(entry.doc_id.as_str()).copied();
        let chunk = if let Some(ref card) = entry.card_text {
            Some(RetrievedChunk {
                category_id: category.id.clone(),
                category_label: category.label.clone(),
                doc_id: entry.doc_id.clone(),
                filename: doc_meta.map(|d| d.filename.clone()).unwrap_or_default(),
                chunk_index: 0_usize,
                text: with_source_header(doc_meta, card, ensure_source_header),
                score: item.total_score,
                matched_keywords: Vec::new(),
            })
        } else if let Some(best_local) = local_by_doc.remove(&entry.doc_id) {
            Some(best_local)
        } else {
            doc_chunk_zero(
                category,
                &entry.doc_id,
                doc_meta,
                chunks_by_doc,
                ensure_source_header,
                item.total_score,
            )
        };
        if let Some(ch) = chunk {
            reps.push(RepDoc {
                doc_id: entry.doc_id.clone(),
                price_vnd: entry.price_vnd,
                score: item.total_score,
                chunk: ch,
            });
        }
    }

    let n_match = filtered.len();
    let mut overall_min: Option<u64> = None;
    let mut overall_max: Option<u64> = None;
    for r in &reps {
        if let Some(p) = r.price_vnd {
            overall_min = Some(overall_min.map_or(p, |m| m.min(p)));
            overall_max = Some(overall_max.map_or(p, |m| m.max(p)));
        }
    }
    let price_part = format_price_range(overall_min, overall_max);

    reps.retain(|r| r.chunk.text.chars().count() <= budget);
    let total_chars: usize = reps.iter().map(|r| r.chunk.text.chars().count()).sum();
    if total_chars <= budget {
        let m_shown = reps.len();
        let chunks: Vec<RetrievedChunk> = reps.into_iter().map(|r| r.chunk).collect();
        let summary = Some(if m_shown < n_match {
            format!("Có {n_match} mẫu khớp, dưới đây {m_shown} mẫu tiêu biểu{price_part}.")
        } else {
            format!("Có {n_match} mẫu khớp{price_part}.")
        });
        return Some(IndexedRetrieval {
            chunks,
            top_score,
            catalog: opt_catalog,
            catalog_only: false,
            summary,
        });
    }

    let reps_len = reps.len().max(1_usize);
    let avg_len = (total_chars / reps_len).max(1_usize);
    let k = (budget / avg_len).max(3_usize).min(reps_len);

    let mut priced: Vec<RepDoc> = Vec::new();
    let mut unpriced: Vec<RepDoc> = Vec::new();
    for r in reps {
        if r.price_vnd.is_some() {
            priced.push(r);
        } else {
            unpriced.push(r);
        }
    }
    priced.sort_by(|a, b| {
        a.price_vnd
            .cmp(&b.price_vnd)
            .then_with(|| b.score.total_cmp(&a.score))
            .then_with(|| a.doc_id.cmp(&b.doc_id))
    });
    unpriced.sort_by(|a, b| {
        b.score
            .total_cmp(&a.score)
            .then_with(|| a.doc_id.cmp(&b.doc_id))
    });

    let p_len = priced.len();
    let p_target = k.min(p_len);
    let mut selected_flags = vec![false; p_len];
    let mut pick_order: Vec<usize> = Vec::with_capacity(p_target);
    if p_len >= 1_usize && p_target >= 1_usize {
        pick_order.push(0_usize);
    }
    if p_len >= 2_usize && p_target >= 2_usize {
        pick_order.push(p_len - 1_usize);
    }
    if p_target >= 3_usize && p_len >= 3_usize {
        for j in 1_usize..(p_target - 1_usize) {
            let idx = (j * (p_len - 1_usize)) / (p_target - 1_usize);
            if idx != 0_usize && idx != p_len - 1_usize && !pick_order.contains(&idx) {
                pick_order.push(idx);
            }
        }
    }

    let mut selected_count: usize = 0_usize;
    let mut used_chars: usize = 0_usize;
    for idx in pick_order {
        let c_len = priced[idx].chunk.text.chars().count();
        if used_chars + c_len <= budget {
            selected_flags[idx] = true;
            used_chars += c_len;
            selected_count += 1_usize;
        }
    }

    let mut selected_chunks: Vec<RetrievedChunk> = priced
        .into_iter()
        .enumerate()
        .filter(|(i, _)| selected_flags[*i])
        .map(|(_, r)| r.chunk)
        .collect();

    for r in unpriced {
        if selected_count >= k {
            break;
        }
        let c_len = r.chunk.text.chars().count();
        if used_chars + c_len <= budget {
            used_chars += c_len;
            selected_count += 1_usize;
            selected_chunks.push(r.chunk);
        }
    }

    let m_shown = selected_chunks.len();
    let summary = Some(format!(
        "Có {n_match} mẫu khớp, dưới đây {m_shown} mẫu tiêu biểu{price_part}."
    ));
    Some(IndexedRetrieval {
        chunks: selected_chunks,
        top_score,
        catalog: opt_catalog,
        catalog_only: false,
        summary,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ai::kb::{KbSourceConfig, KbSourceKind};

    fn make_category(id: &str, label: &str) -> Category {
        Category {
            id: id.to_owned(),
            label: label.to_owned(),
            cong_khai: true,
            description: String::new(),
            source_type: KbSourceKind::Online,
            source_config: KbSourceConfig::default(),
            created_at: 0_u64,
            updated_at: 0_u64,
        }
    }

    fn make_doc(id: &str, cat_id: &str, title: &str, url: &str) -> DocMeta {
        DocMeta {
            id: id.to_owned(),
            category_id: cat_id.to_owned(),
            filename: format!("{id}.md"),
            size_bytes: 512_usize,
            chunk_count: 1_usize,
            uploaded_at: 0_u64,
            source_url: url.to_owned(),
            title: title.to_owned(),
        }
    }

    fn make_chunk(doc_id: &str, idx: usize, text: &str, score: f64) -> RetrievedChunk {
        RetrievedChunk {
            category_id: "cat".to_owned(),
            category_label: "Cat".to_owned(),
            doc_id: doc_id.to_owned(),
            filename: format!("{doc_id}.md"),
            chunk_index: idx,
            text: text.to_owned(),
            score,
            matched_keywords: Vec::new(),
        }
    }

    #[test]
    fn test_format_vnd() {
        assert_eq!(format_vnd(0_u64), "0₫");
        assert_eq!(format_vnd(999_u64), "999₫");
        assert_eq!(format_vnd(1_000_u64), "1.000₫");
        assert_eq!(format_vnd(709_000_u64), "709.000₫");
        assert_eq!(format_vnd(1_234_567_u64), "1.234.567₫");
        assert_eq!(format_vnd(10_000_000_000_u64), "10.000.000.000₫");
    }

    #[test]
    fn test_tokenize_topic_preserves_one_char_and_homographs() {
        let ổ_cắm = tokenize_topic("Ổ cắm Wi-Fi");
        assert_eq!(
            ổ_cắm,
            vec![
                ("o".to_owned(), "ổ".to_owned()),
                ("cam".to_owned(), "cắm".to_owned()),
                ("wi".to_owned(), "wi".to_owned()),
                ("fi".to_owned(), "fi".to_owned()),
            ]
        );

        let đèn_và_đến = tokenize_topic("Đèn và đến từ den");
        assert_eq!(
            đèn_và_đến,
            vec![
                ("den".to_owned(), "đèn".to_owned()),
                ("den".to_owned(), "den".to_owned()),
            ]
        );

        let cửa_của = tokenize_topic("Khóa cửa của bạn bán bàn ban");
        assert_eq!(
            cửa_của,
            vec![
                ("khoa".to_owned(), "khóa".to_owned()),
                ("cua".to_owned(), "cửa".to_owned()),
                ("ban".to_owned(), "bán".to_owned()),
                ("ban".to_owned(), "bàn".to_owned()),
                ("ban".to_owned(), "ban".to_owned()),
            ]
        );
    }

    #[test]
    fn test_parse_doc_index_entry_variants() {
        let doc1 = make_doc(
            "d1",
            "cat1",
            "Công tắc thông minh S1",
            "https://shop.example/s1",
        );
        let raw1 = "\
Nguồn: https://shop.example/s1

- Tên: Công tắc thông minh S1
- Mã: CT-S1
- Giá: 709.000₫
- Tình trạng: Còn hàng
- URL: https://shop.example/s1

[Trang chủ](https://shop.example) › [Kinh Bắc Smarthome](https://shop.example/kb) › [Công tắc - Ổ cắm](https://shop.example/ct) › Công tắc thông minh S1

# Công tắc thông minh S1
Mô tả dài về sản phẩm.";
        let e1 = parse_doc_index_entry(&doc1, raw1, &[raw1.to_owned()]);
        assert_eq!(e1.breadcrumb, "Công tắc - Ổ cắm");
        assert_eq!(e1.price_vnd, Some(709_000_u64));
        let card1 = e1.card_text.as_deref().unwrap();
        assert!(card1.contains("- Tên: Công tắc thông minh S1"));
        assert!(card1.contains("- Mã: CT-S1"));
        assert!(card1.contains("- Giá: 709.000₫"));
        assert!(card1.contains("- Tình trạng: Còn hàng"));
        assert!(card1.contains("- Nguồn: https://shop.example/s1"));
        assert!(e1.body_token_set.contains("s1"));

        let doc2 = make_doc("d2", "cat1", "Cảm biến khói", "");
        let raw2 = "\
- Tên: Cảm biến khói
- URL: https://shop.example/khoi
Giá: liên hệ · Còn hàng
Kinh Bắc Smarthome › Cảm biến an ninh
# Cảm biến khói";
        let e2 = parse_doc_index_entry(&doc2, raw2, &[raw2.to_owned()]);
        assert_eq!(e2.breadcrumb, "Cảm biến an ninh");
        assert_eq!(e2.price_vnd, None);
        let card2 = e2.card_text.as_deref().unwrap();
        assert!(card2.contains("- Giá: liên hệ"));
        assert!(card2.contains("- Nguồn: https://shop.example/khoi"));

        let doc3 = make_doc("d3", "cat1", "Hướng dẫn lắp đặt", "");
        let raw3 = "Trang chủ › Hướng dẫn lắp đặt\n# Hướng dẫn lắp đặt\nNội dung chi tiết.";
        let e3 = parse_doc_index_entry(&doc3, raw3, &[raw3.to_owned()]);
        assert_eq!(e3.breadcrumb, "");
        assert!(e3.card_text.is_none());
        assert_eq!(e3.price_vnd, None);

        let guide = "# Hướng dẫn lắp đặt\nBước 1 > Bước 2\n\n- Tên: Ví dụ\n- Mã: VD-1";
        let guide_entry = parse_doc_index_entry(&doc3, guide, &[]);
        assert!(guide_entry.breadcrumb.is_empty());
        assert!(guide_entry.card_text.is_none());

        assert_eq!(parse_price_vnd("150,000 - 350,000 VND"), Some(150_000_u64));
        assert_eq!(parse_price_vnd("709000.00"), Some(709_000_u64));
        assert_eq!(parse_price_vnd("199.00 USD"), None);
        assert_eq!(parse_price_vnd("500"), None);
        assert_eq!(parse_price_vnd("12.000.000.000"), None);
    }

    #[test]
    fn test_build_category_index_groups_and_catalog_cap() {
        let mut entries: Vec<DocIndexEntry> = Vec::new();
        for i in 0_usize..60_usize {
            let group_name = format!("Nhóm thiết bị thông minh loại đặc biệt số {i:02} dành cho nhà phố");
            let title = format!("Sản phẩm mẫu {i:02}");
            let doc = make_doc(&format!("d{i:02}"), "cat1", &title, "https://shop.example/p");
            let price = 100_000_u64 + (i as u64) * 10_000_u64;
            let raw = format!(
                "- Tên: {title}\n- Giá: {price}\nKinh Bắc › {group_name} › {title}\n# {title}"
            );
            entries.push(parse_doc_index_entry(&doc, &raw, &[raw.clone()]));
        }
        let refs: Vec<&DocIndexEntry> = entries.iter().collect();
        let idx = build_category_index("Nhà thông minh", &refs);
        assert_eq!(idx.doc_count(), 60_usize);
        assert_eq!(idx.product_doc_count, 60_usize);
        assert!(idx.catalog_text().chars().count() <= MAX_CATALOG_CHARS);
        assert!(idx.catalog_text().contains("MỤC LỤC KHO (Nhà thông minh — 60 tài liệu, 60 nhóm):"));
        assert!(idx.catalog_text().contains("nhóm khác)"));
    }

    #[test]
    fn test_diversify_and_cap_chunks() {
        let input = vec![
            make_chunk("d1", 0_usize, &"a".repeat(500_usize), 0.9_f64),
            make_chunk("d1", 1_usize, &"b".repeat(500_usize), 0.85_f64),
            make_chunk("d1", 2_usize, &"c".repeat(500_usize), 0.80_f64),
            make_chunk("d2", 0_usize, &"d".repeat(500_usize), 0.75_f64),
            make_chunk("d3", 0_usize, &"e".repeat(500_usize), 0.70_f64),
        ];
        let out = diversify_and_cap_chunks(input, 4_usize, 2_usize, 1_500_usize);
        assert_eq!(out.len(), 3_usize);
        assert_eq!(out[0_usize].doc_id, "d1");
        assert_eq!(out[1_usize].doc_id, "d1");
        assert_eq!(out[2_usize].doc_id, "d2");

        let huge_first = vec![make_chunk("d1", 0_usize, &"x".repeat(3_000_usize), 0.9_f64)];
        let out_first = diversify_and_cap_chunks(huge_first, 2_usize, 1_usize, 100_usize);
        assert!(out_first.is_empty());
    }

    #[test]
    fn oversized_first_product_card_cannot_exceed_budget() {
        let cat = make_category("kho", "Nhà thông minh");
        let docs: Vec<_> = ["Đèn LED 0", "Đèn LED 1", "Đèn LED 2", "Đèn LED 3", "Ổ cắm"]
            .iter()
            .enumerate()
            .map(|(i, title)| make_doc(&format!("p{i}"), &cat.id, title, ""))
            .collect();
        let entries: Vec<_> = docs
            .iter()
            .enumerate()
            .map(|(i, doc)| {
                let detail = if i == 0 {
                    "đ".repeat(MAX_RETRIEVAL_CONTEXT_CHARS)
                } else {
                    String::new()
                };
                let raw = format!("- Tên: {}{detail}\n- Giá: {}", doc.title, 100_000 + i);
                parse_doc_index_entry(doc, &raw, &[])
            })
            .collect();
        let refs: Vec<_> = entries.iter().collect();
        let index = build_category_index(&cat.label, &refs);
        let result = retrieve_indexed(&index, &cat, "Giá đèn", &docs, &HashMap::new(), true)
            .expect("nhóm đèn có sản phẩm khớp");
        let total_chars = result.chunks.iter().map(|chunk| chunk.text.chars().count()).sum::<usize>()
            + result.catalog.as_deref().unwrap().chars().count()
            + result.summary.as_deref().unwrap().chars().count();
        assert!(!result.catalog_only);
        assert_eq!(result.chunks.len(), 3);
        assert!(total_chars <= MAX_RETRIEVAL_CONTEXT_CHARS);
    }

    #[test]
    fn test_retrieve_indexed_simulated_catalog_65_products() {
        let cat = make_category("smarthome", "Nhà thông minh");
        let mut docs: Vec<DocMeta> = Vec::new();
        let mut chunks_by_doc: HashMap<(String, String), Vec<String>> = HashMap::new();
        let mut entries: Vec<DocIndexEntry> = Vec::new();

        let specs: [(&str, &str, usize, u64, u64); 5] = [
            (
                "Công tắc thông minh điều khiển từ xa WiFi Zigbee âm tường mặt kính cường lực sang trọng chống nước chuẩn IP65 bảo hành chính hãng 24 tháng dùng cho nhà phố biệt thự căn hộ chung cư hiện đại tiết kiệm điện năng an toàn tuyệt đối dễ lắp đặt thay thế công tắc cơ truyền thống tương thích Google Home Apple HomeKit Alexa tích hợp nút chạm siêu nhạy mặt kính chống xước chịu lực cao cấp màu trắng đen phù hợp mọi không gian nội thất bảo vệ quá tải tự ngắt khi quá nhiệt an toàn cho trẻ nhỏ và người cao tuổi lắp đặt nhanh chóng chuẩn đế âm Việt Nam phiên bản cao cấp",
                "Công tắc",
                25_usize,
                350_000_u64,
                50_000_u64,
            ),
            ("Ổ cắm thông minh WiFi", "Ổ cắm", 12_usize, 180_000_u64, 30_000_u64),
            ("Cảm biến chuyển động", "Cảm biến", 10_usize, 220_000_u64, 40_000_u64),
            ("Đèn LED thông minh âm trần", "Đèn chiếu sáng", 10_usize, 150_000_u64, 25_000_u64),
            ("Khóa cửa vân tay", "Khóa cửa", 8_usize, 3_500_000_u64, 500_000_u64),
        ];

        let mut counter: usize = 0_usize;
        for (prefix, group, count, base_price, step) in specs {
            for j in 0_usize..count {
                counter += 1_usize;
                let doc_id = format!("p{counter:03}");
                let sku = format!("SKU-{counter:03}");
                let title = if j == 0 && prefix.starts_with("Ổ cắm") {
                    format!("{prefix} — điều khiển RF 9 thiết bị Zemismart mẫu {sku}")
                } else {
                    format!("{prefix} mẫu {sku}")
                };
                let url = format!("https://shop.example/{doc_id}");
                let price = base_price + (j as u64) * step;
                let raw = format!(
                    "Nguồn: {url}\n\n- Tên: {title}\n- Mã: {sku}\n- Giá: {price}\n- Tình trạng: Còn hàng\n\nKinh Bắc › {group} › {title}\n\n# {title}\nChi tiết sản phẩm {title}."
                );
                let doc = make_doc(&doc_id, &cat.id, &title, &url);
                let doc_chunks = if j == 0_usize && prefix.starts_with("Khóa cửa") {
                    vec![
                        raw.clone(),
                        "Hỗ trợ mở khóa khẩn cấp bằng chìa cơ và cổng sạc dự phòng USB-C.".to_owned(),
                    ]
                } else {
                    vec![raw.clone()]
                };
                let entry = parse_doc_index_entry(&doc, &raw, &doc_chunks);
                docs.push(doc);
                chunks_by_doc.insert((cat.id.clone(), doc_id), doc_chunks);
                entries.push(entry);
            }
        }
        assert_eq!(entries.len(), 65_usize);

        let refs: Vec<&DocIndexEntry> = entries.iter().collect();
        let index = build_category_index(&cat.label, &refs);

        let r_sku = retrieve_indexed(&index, &cat, "SKU-045", &docs, &chunks_by_doc, true)
            .expect("exact SKU should retrieve");
        assert!(!r_sku.catalog_only);
        assert!(r_sku.summary.is_none());
        assert!(r_sku.chunks.iter().any(|c| c.doc_id == "p045"));

        let r_group = retrieve_indexed(&index, &cat, "khóa cửa", &docs, &chunks_by_doc, true)
            .expect("group query should retrieve");
        assert!(!r_group.catalog_only);
        let summary_group = r_group.summary.as_deref().unwrap();
        assert!(summary_group.contains("8 mẫu khớp"));
        assert!(summary_group.contains("3.500.000₫"));

        let r_sampled = retrieve_indexed(&index, &cat, "công tắc", &docs, &chunks_by_doc, true)
            .expect("medium-large group exceeding budget should sample across price range");
        assert!(!r_sampled.catalog_only);
        let summary_sampled = r_sampled.summary.as_deref().unwrap();
        assert!(summary_sampled.contains("25 mẫu khớp, dưới đây"));
        assert!(summary_sampled.contains("mẫu tiêu biểu"));
        assert!(r_sampled.chunks.len() < 25_usize);
        assert!(r_sampled.chunks.iter().any(|c| c.text.contains("350.000₫")));
        assert!(r_sampled.chunks.iter().any(|c| c.text.contains("1.550.000₫")));

        let r_socket = retrieve_indexed(&index, &cat, "ổ cắm", &docs, &chunks_by_doc, true)
            .expect("1-char + folded token should match ổ cắm");
        assert!(!r_socket.catalog_only);
        assert!(r_socket.chunks.iter().all(|c| c.text.contains("Ổ cắm")));

        let r_light = retrieve_indexed(&index, &cat, "đèn led", &docs, &chunks_by_doc, true)
            .expect("đèn should not be treated as stop-word đến");
        assert!(!r_light.catalog_only);
        assert!(r_light.chunks.iter().any(|c| c.text.contains("Đèn LED")));

        let r_broad = retrieve_indexed(&index, &cat, "thông minh", &docs, &chunks_by_doc, true)
            .expect("very broad query should return catalog only");
        assert!(r_broad.catalog_only);
        assert!(r_broad.catalog.is_some());
        assert!(r_broad.chunks.len() <= MAX_CATALOG_SAMPLE_DOCS);

        let r_body = retrieve_indexed(
            &index,
            &cat,
            "chìa cơ dự phòng",
            &docs,
            &chunks_by_doc,
            true,
        )
        .expect("body-only match should fallback to local chunks");
        assert!(!r_body.catalog_only);
        assert!(r_body.chunks.iter().any(|c| c.text.contains("USB-C")));

        let r_short_miss = retrieve_indexed(&index, &cat, "tư vấn", &docs, &chunks_by_doc, true)
            .expect("short non-numeric unmatched query should return catalog");
        assert!(r_short_miss.catalog_only);
        let r_decomposed_miss =
            retrieve_indexed(&index, &cat, "tư va\u{0302}\u{0301}n", &docs, &chunks_by_doc, true)
                .expect("the same query in decomposed Unicode should return catalog");
        assert!(r_decomposed_miss.catalog_only);

        let r_cat_q1 =
            retrieve_indexed(&index, &cat, "có những thiết bị gì", &docs, &chunks_by_doc, true)
                .expect("catalog question 'có những thiết bị gì' should return catalog");
        assert!(r_cat_q1.catalog_only);
        assert!(r_cat_q1.catalog.is_some());
        let r_named_group =
            retrieve_indexed(&index, &cat, "có những công tắc gì", &docs, &chunks_by_doc, true)
                .expect("câu liệt kê có tên nhóm phải giữ chế độ sản phẩm");
        assert!(!r_named_group.catalog_only);

        let r_cat_q2 = retrieve_indexed(&index, &cat, "bán gì", &docs, &chunks_by_doc, true)
            .expect("catalog question 'bán gì' should return catalog");
        assert!(r_cat_q2.catalog_only);

        let r_cat_q3 = retrieve_indexed(&index, &cat, "có loại nào", &docs, &chunks_by_doc, true)
            .expect("catalog question 'có loại nào' should return catalog");
        assert!(r_cat_q3.catalog_only);

        let r_none = retrieve_indexed(&index, &cat, "XYZ99999", &docs, &chunks_by_doc, true);
        assert!(r_none.is_none());

        let r_unrelated = retrieve_indexed(
            &index,
            &cat,
            "thời tiết hôm nay ở Paris thế nào",
            &docs,
            &chunks_by_doc,
            true,
        );
        assert!(r_unrelated.is_none());

        let body_match = "Tư va\u{0302}\u{0301}n miễn phí.";
        chunks_by_doc
            .get_mut(&(cat.id.clone(), docs[0].id.clone()))
            .unwrap()
            .push(body_match.to_owned());
        let r_short_match = retrieve_indexed(&index, &cat, "tư vấn", &docs, &chunks_by_doc, true)
            .expect("short query with a matching body chunk should return that chunk");
        assert!(!r_short_match.catalog_only);
        assert_eq!(r_short_match.chunks.len(), 1);
        assert!(r_short_match.chunks[0].text.contains(body_match));
    }

    #[test]
    fn test_compute_subcatalog_preserves_button_and_switch_type_and_ceil_threshold() {
        let toks = tokenize_topic("Công tắc nút cơ có dây");
        assert!(toks.contains(&("co".to_owned(), "cơ".to_owned())));
        assert!(!toks.iter().any(|(_, raw)| raw == "có"));

        let items: Vec<(&str, Option<&str>, Option<u64>)> = vec![
            ("Công tắc 1 nút cơ Zigbee", Some("Moes"), Some(250_000_u64)),
            ("Công tắc cảm ứng 1 nút WiFi", Some("Moes"), Some(300_000_u64)),
            ("Công tắc 2 nút cơ WiFi", Some("Moes"), Some(350_000_u64)),
            ("Công tắc cảm ứng 2 nút Zigbee", Some("Moes"), Some(400_000_u64)),
            ("Công tắc 1 nút cơ WiFi", Some("Zemismart"), Some(280_000_u64)),
            ("Công tắc cảm ứng 1 nút Zigbee", Some("Zemismart"), Some(320_000_u64)),
            ("Công tắc 2 nút cơ Zigbee", Some("Zemismart"), Some(380_000_u64)),
            ("Công tắc cảm ứng 2 nút WiFi", Some("Zemismart"), Some(450_000_u64)),
        ];

        let sub = compute_subcatalog("Công tắc", &items);

        assert_eq!(sub.thuong_hieu.len(), 2_usize);
        assert_eq!(sub.thuong_hieu[0_usize].ten, "Moes");
        assert_eq!(sub.thuong_hieu[0_usize].so_mau, 4_usize);
        assert_eq!(sub.thuong_hieu[0_usize].gia_min, Some(250_000_u64));
        assert_eq!(sub.thuong_hieu[0_usize].gia_max, Some(400_000_u64));
        assert_eq!(sub.thuong_hieu[1_usize].ten, "Zemismart");
        assert_eq!(sub.thuong_hieu[1_usize].so_mau, 4_usize);
        assert_eq!(sub.thuong_hieu[1_usize].gia_min, Some(280_000_u64));
        assert_eq!(sub.thuong_hieu[1_usize].gia_max, Some(450_000_u64));

        assert!(
            sub.dac_diem
                .iter()
                .any(|s| s.ten == "1 nút" && s.so_mau == 4_usize)
        );
        assert!(
            sub.dac_diem
                .iter()
                .any(|s| s.ten == "2 nút" && s.so_mau == 4_usize)
        );
        assert!(
            sub.dac_diem
                .iter()
                .any(|s| s.ten == "nút cơ" && s.so_mau == 4_usize)
        );
        assert!(
            sub.dac_diem
                .iter()
                .any(|s| s.ten == "cảm ứng" && s.so_mau == 4_usize)
        );
        assert!(
            sub.dac_diem
                .iter()
                .any(|s| s.ten == "zigbee" && s.so_mau == 4_usize)
        );
        assert!(
            sub.dac_diem
                .iter()
                .any(|s| s.ten == "wifi" && s.so_mau == 4_usize)
        );
        assert!(!sub.dac_diem.iter().any(|s| s.ten == "nút"));
        assert!(
            sub.dac_diem.iter().any(|s| s.so_mau == 2_usize),
            "div_ceil(100) threshold must avoid dropping df=2 phrases on 50% brand overlap"
        );
        assert_eq!(sub.dac_diem.len(), MAX_SUBCATALOG_PHRASES);

        let full_text = format_subcatalog_text("Công tắc", items.len(), &sub, 2_000_usize);
        assert!(full_text.contains("MỤC LỤC TẦNG CON"));
        assert!(full_text.chars().count() <= 2_000_usize);

        let capped_text = format_subcatalog_text("Công tắc", items.len(), &sub, 60_usize);
        assert!(capped_text.contains("MỤC LỤC TẦNG CON"));
        assert!(capped_text.chars().count() <= 60_usize);
    }

    #[test]
    fn test_build_category_index_precomputes_and_retrieve_reuses_subcatalogs() {
        let cat = make_category("smarthome", "Nhà thông minh");
        let mut docs: Vec<DocMeta> = Vec::new();
        let mut chunks_by_doc: HashMap<(String, String), Vec<String>> = HashMap::new();
        let mut entries: Vec<DocIndexEntry> = Vec::new();

        let mut push_prod = |id: &str, title: &str, group: &str, brand: &str, price: u64| {
            let url = format!("https://shop.example/{id}");
            let raw = format!(
                "Nguồn: {url}\n\n- Tên: {title}\n- Mã: {id}\n- Giá: {price}\n- Tình trạng: Còn hàng\nThương hiệu: {brand}\n\nKinh Bắc › {group} › {title}\n\n# {title}"
            );
            let doc = make_doc(id, &cat.id, title, &url);
            let entry = parse_doc_index_entry(&doc, &raw, std::slice::from_ref(&raw));
            docs.push(doc);
            chunks_by_doc.insert((cat.id.clone(), id.to_owned()), vec![raw]);
            entries.push(entry);
        };

        for i in 1_usize..=6_usize {
            let brand = if i <= 3_usize { "Moes" } else { "Tuya" };
            push_prod(
                &format!("ct{i}"),
                &format!("Công tắc thông minh nút cơ mẫu {i}"),
                "Công tắc - Ổ cắm",
                brand,
                200_000_u64 + (i as u64) * 20_000_u64,
            );
        }
        for i in 1_usize..=6_usize {
            let brand = if i <= 3_usize { "Moes" } else { "Tuya" };
            push_prod(
                &format!("oc{i}"),
                &format!("Ổ cắm thông minh WiFi mẫu {i}"),
                "Công tắc - Ổ cắm",
                brand,
                150_000_u64 + (i as u64) * 20_000_u64,
            );
        }
        for i in 1_usize..=6_usize {
            let brand = if i <= 3_usize { "Aqara" } else { "Tuya" };
            push_prod(
                &format!("cb{i}"),
                &format!("Cảm biến chuyển động Zigbee mẫu {i}"),
                "Cảm biến",
                brand,
                300_000_u64 + (i as u64) * 20_000_u64,
            );
        }

        let refs: Vec<&DocIndexEntry> = entries.iter().collect();
        let mut idx = build_category_index(&cat.label, &refs);

        assert!(idx.precomputed_subcatalogs.contains_key("cong tac - o cam"));
        assert!(idx.precomputed_subcatalogs.contains_key("cong tac"));
        assert!(idx.precomputed_subcatalogs.contains_key("o cam"));
        assert!(idx.precomputed_subcatalogs.contains_key("cam bien"));

        let oc_pre = idx.precomputed_subcatalogs.get("o cam").unwrap();
        assert_eq!(oc_pre.entry_indices.len(), 6_usize);
        assert_eq!(oc_pre.subcatalog.thuong_hieu.len(), 2_usize);

        idx.precomputed_subcatalogs
            .get_mut("o cam")
            .unwrap()
            .subcatalog
            .thuong_hieu
            .push(SubgroupStat {
                ten: "__SENTINEL_OC_PRECOMPUTED__".to_owned(),
                so_mau: 88_usize,
                gia_min: None,
                gia_max: None,
            });
        idx.precomputed_subcatalogs
            .get_mut("cam bien")
            .unwrap()
            .subcatalog
            .thuong_hieu
            .push(SubgroupStat {
                ten: "__SENTINEL_CB_PRECOMPUTED__".to_owned(),
                so_mau: 99_usize,
                gia_min: None,
                gia_max: None,
            });

        let r_oc = retrieve_indexed(&idx, &cat, "ổ cắm", &docs, &chunks_by_doc, true)
            .expect("truy vấn ổ cắm phải trả về kết quả");
        let cat_oc = r_oc.catalog.as_deref().unwrap();
        assert!(cat_oc.contains("__SENTINEL_OC_PRECOMPUTED__ (88 mẫu)"));

        let r_cb = retrieve_indexed(&idx, &cat, "cảm biến", &docs, &chunks_by_doc, true)
            .expect("truy vấn cảm biến phải trả về kết quả");
        let cat_cb = r_cb.catalog.as_deref().unwrap();
        assert!(cat_cb.contains("__SENTINEL_CB_PRECOMPUTED__ (99 mẫu)"));
    }
}
