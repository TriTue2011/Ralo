//! Bộ công cụ tra cứu kho sản phẩm (mục lục, tìm kiếm/lọc, xem chi tiết) trên `CategoryIndex`.
use std::collections::{HashMap, HashSet};

use serde_json::{Map, Value, json};

use crate::store::fold_search_text;

use super::kb_index::{
    CategoryIndex, GroupSubcatalog, PrecomputedGroupSubcatalog, ProductRecord, SubcatalogStats,
    compute_subcatalog, format_vnd, is_in_stock, matches_product_type_in_title,
    merge_precomputed_subcatalogs, parse_price_vnd, raw_title_tokens, score_field, tokenize_topic,
};
use super::mcp::ToolDef;
use super::sanitize_untrusted_text;

pub(crate) const MAX_KB_TOOL_RESULT_CHARS: usize = 6_000_usize;
pub(crate) const MAX_KB_DETAIL_CHARS: usize = 3_000_usize;
pub(crate) const DEFAULT_KB_SEARCH_LIMIT: usize = 10_usize;
pub(crate) const MAX_KB_SEARCH_LIMIT: usize = 20_usize;
pub(crate) const MAX_GROUP_SAMPLE_ITEMS: usize = 6_usize;
pub(crate) const TOOL_MUC_LUC: &str = "kho_muc_luc";
pub(crate) const TOOL_TIM: &str = "kho_tim";
pub(crate) const TOOL_CHI_TIET: &str = "kho_chi_tiet";

type ProductRef<'a> = (&'a CategoryIndex, &'a ProductRecord);

#[derive(Debug, Clone)]
pub(crate) struct DetailPayload {
    pub id: String,
    pub ten: String,
    pub nhom: String,
    pub ma: Option<String>,
    pub gia: Option<u64>,
    pub tinh_trang: Option<String>,
    pub thuong_hieu: Option<String>,
    pub url: Option<String>,
    pub noi_dung: Option<String>,
}

#[derive(Debug, Clone)]
struct MergedGroup {
    ten: String,
    so_mau: usize,
    co_gia: usize,
    gia_min: Option<u64>,
    gia_max: Option<u64>,
}

#[derive(Debug, Clone, Copy)]
struct ScoredProduct<'a> {
    prod: &'a ProductRecord,
    score: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SortMode {
    LienQuan,
    GiaTang,
    GiaGiam,
}

impl SortMode {
    fn parse(raw: Option<&str>) -> Self {
        match raw.map(str::trim) {
            Some("gia_tang") => Self::GiaTang,
            Some("gia_giam") => Self::GiaGiam,
            _ => Self::LienQuan,
        }
    }
}

/// Khai báo danh sách 3 công cụ tra cứu kho cho OpenAI/MCP tool calling.
pub(crate) fn kb_tool_defs() -> Vec<ToolDef> {
    vec![
        ToolDef {
            name: TOOL_MUC_LUC.to_owned(),
            description: "Xem mục lục kho sản phẩm. Bỏ trống 'nhom' để lấy danh sách các nhóm sản phẩm (tên nhóm, số mẫu, giá thấp nhất/cao nhất). Truyền 'nhom' để lấy mục lục tầng con của nhóm đó (thương hiệu, đặc điểm phân biệt kèm số mẫu và khoảng giá) và các mẫu tiêu biểu trải đều giá.".to_owned(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "nhom": {
                        "type": "string",
                        "description": "Tên nhóm sản phẩm cần xem mục lục tầng con; bỏ trống để xem danh sách tất cả các nhóm."
                    }
                }
            }),
        },
        ToolDef {
            name: TOOL_TIM.to_owned(),
            description: "Tìm kiếm và lọc sản phẩm trong kho theo nhóm, từ khóa, khoảng giá (VND), tình trạng còn hàng, sắp xếp và phân trang. Công cụ trả về tổng số mẫu khớp cùng gia_min, gia_max, gia_trung_vi tính trên toàn tập đã lọc.".to_owned(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "nhom": {
                        "type": "string",
                        "description": "Tên nhóm sản phẩm cần lọc (tùy chọn)."
                    },
                    "tu_khoa": {
                        "type": "string",
                        "description": "Từ khóa tìm kiếm theo tên, mã, thương hiệu hoặc mô tả sản phẩm."
                    },
                    "gia_tu": {
                        "type": "integer",
                        "description": "Giá tối thiểu tính theo VND."
                    },
                    "gia_den": {
                        "type": "integer",
                        "description": "Giá tối đa tính theo VND."
                    },
                    "con_hang": {
                        "type": "boolean",
                        "description": "true để lọc mẫu còn hàng, false để lọc mẫu hết hàng/chưa rõ."
                    },
                    "sap_xep": {
                        "type": "string",
                        "enum": ["lien_quan", "gia_tang", "gia_giam"],
                        "description": "Thứ tự sắp xếp kết quả: lien_quan (mặc định), gia_tang, gia_giam."
                    },
                    "gioi_han": {
                        "type": "integer",
                        "description": "Số mẫu tối đa mỗi trang (mặc định 10, tối đa 20)."
                    },
                    "trang": {
                        "type": "integer",
                        "description": "Số thứ tự trang cần xem (bắt đầu từ 1)."
                    },
                    "bat_dau": {
                        "type": "integer",
                        "description": "Vị trí bắt đầu (0-based) để lấy trang tiếp theo theo vi_tri_tiep_theo từ kết quả trước."
                    }
                }
            }),
        },
        ToolDef {
            name: TOOL_CHI_TIET.to_owned(),
            description: "Lấy thông tin chi tiết của một sản phẩm theo id, bao gồm giá, tình trạng, thương hiệu, đường dẫn và nội dung mô tả/thông số kỹ thuật.".to_owned(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "id": {
                        "type": "string",
                        "description": "Mã id của tài liệu sản phẩm cần xem chi tiết."
                    }
                },
                "required": ["id"]
            }),
        },
    ]
}

/// Kiểm tra tên công cụ có thuộc nhóm công cụ tra cứu kho hay không.
pub(crate) fn is_kb_tool_name(name: &str) -> bool {
    matches!(name.trim(), TOOL_MUC_LUC | TOOL_TIM | TOOL_CHI_TIET)
}

fn truncate_chars(s: &str, max_chars: usize) -> String {
    match s.char_indices().nth(max_chars) {
        Some((byte_idx, _)) => s[..byte_idx].to_owned(),
        None => s.to_owned(),
    }
}

fn opt_trimmed_str<'a>(args: &'a Value, key: &str) -> Option<&'a str> {
    args.get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

fn parse_optional_u64(val: Option<&Value>) -> Option<u64> {
    let v = val?;
    match v {
        Value::Number(num) => {
            if let Some(u) = num.as_u64() {
                return Some(u);
            }
            if let Some(f) = num.as_f64()
                && f.is_finite()
                && f >= 0.0_f64
                && f <= (u64::MAX as f64)
            {
                return Some(f.round() as u64);
            }
            None
        }
        Value::String(s) => {
            let trimmed = s.trim();
            if trimmed.is_empty() {
                return None;
            }
            trimmed
                .parse::<u64>()
                .ok()
                .or_else(|| parse_price_vnd(trimmed))
        }
        _ => None,
    }
}

fn tokens_match((tf, tr): &(String, String), (qf, qr): &(String, String)) -> bool {
    tf == qf && (tr == qr || qr == qf || tr == tf)
}

fn collect_all_products<'a>(indexes: &[(&str, &'a CategoryIndex)]) -> Vec<ProductRef<'a>> {
    let total: usize = indexes.iter().map(|(_, idx)| idx.products.len()).sum();
    let mut out: Vec<ProductRef<'a>> = Vec::with_capacity(total);
    for (_, idx) in indexes {
        for prod in &idx.products {
            out.push((*idx, prod));
        }
    }
    out
}

/// Lọc sản phẩm theo tên nhóm qua 3 tầng: khớp chính xác, khớp đoạn nhãn ghép, và khớp ngữ nghĩa nhóm + loại sản phẩm ở đầu tiêu đề.
fn filter_by_group<'a>(all: &[ProductRef<'a>], nhom: &str) -> Vec<ProductRef<'a>> {
    if nhom.trim().is_empty() {
        return all.to_vec();
    }
    let nf = fold_search_text(nhom);
    if nf.is_empty() {
        return Vec::new();
    }

    // Tầng 1: khớp chính xác tên nhóm đã bỏ dấu.
    let tier1: Vec<ProductRef<'a>> = all
        .iter()
        .copied()
        .filter(|(_, p)| p.nhom_folded == nf)
        .collect();
    if !tier1.is_empty() {
        return tier1;
    }

    let q_tokens = tokenize_topic(nhom);
    let q_phrase: Vec<(String, String)> = raw_title_tokens(nhom)
        .into_iter()
        .map(|(f, r, _)| (f, r))
        .collect();

    // Tầng 2: khớp một đoạn trong nhãn ghép (ví dụ "Công tắc - Ổ cắm") và tiêu đề gọi đúng loại sản phẩm.
    if !q_phrase.is_empty() {
        let sub: Vec<ProductRef<'a>> = all
            .iter()
            .copied()
            .filter(|(_, p)| {
                p.nhom_folded
                    .split(['-', '–', '/', '&'])
                    .any(|seg| seg.trim() == nf)
                    && matches_product_type_in_title(
                        &p.ten,
                        &p.nhom,
                        p.thuong_hieu.as_deref(),
                        &q_phrase,
                    )
            })
            .collect();
        if !sub.is_empty() {
            return sub;
        }
    }

    // Tầng 3: giao tối thiểu 1 token với tên nhóm VÀ tiêu đề gọi đúng loại sản phẩm đó.
    if !q_tokens.is_empty() && !q_phrase.is_empty() {
        let tier3: Vec<ProductRef<'a>> = all
            .iter()
            .copied()
            .filter(|(_, p)| {
                let nhom_tokens = tokenize_topic(&p.nhom);
                let has_group_overlap = nhom_tokens
                    .iter()
                    .any(|nt| q_tokens.iter().any(|qt| tokens_match(nt, qt)));
                if !has_group_overlap {
                    return false;
                }
                matches_product_type_in_title(
                    &p.ten,
                    &p.nhom,
                    p.thuong_hieu.as_deref(),
                    &q_phrase,
                )
            })
            .collect();
        if !tier3.is_empty() {
            return tier3;
        }
    }

    Vec::new()
}

fn product_card_json(prod: &ProductRecord) -> Value {
    let mut obj = Map::new();
    obj.insert("id".to_owned(), Value::String(sanitize_untrusted_text(&prod.id)));
    obj.insert(
        "ten".to_owned(),
        Value::String(truncate_chars(&sanitize_untrusted_text(&prod.ten), 300_usize)),
    );
    obj.insert(
        "nhom".to_owned(),
        Value::String(truncate_chars(&sanitize_untrusted_text(&prod.nhom), 160_usize)),
    );
    if let Some(ref ma) = prod.ma {
        obj.insert(
            "ma".to_owned(),
            Value::String(truncate_chars(&sanitize_untrusted_text(ma), 120_usize)),
        );
    }
    obj.insert("gia".to_owned(), prod.gia.map_or(Value::Null, |g| json!(g)));
    if let Some(ref tinh_trang) = prod.tinh_trang {
        obj.insert(
            "tinh_trang".to_owned(),
            Value::String(truncate_chars(
                &sanitize_untrusted_text(tinh_trang),
                120_usize,
            )),
        );
    }
    if let Some(ref thuong_hieu) = prod.thuong_hieu {
        obj.insert(
            "thuong_hieu".to_owned(),
            Value::String(truncate_chars(
                &sanitize_untrusted_text(thuong_hieu),
                120_usize,
            )),
        );
    }
    if let Some(ref url) = prod.url {
        obj.insert(
            "url".to_owned(),
            Value::String(truncate_chars(&sanitize_untrusted_text(url), 500_usize)),
        );
    }
    Value::Object(obj)
}

fn merge_min(cur: Option<u64>, next: Option<u64>) -> Option<u64> {
    match (cur, next) {
        (Some(a), Some(b)) => Some(a.min(b)),
        (Some(a), None) => Some(a),
        (None, Some(b)) => Some(b),
        (None, None) => None,
    }
}

fn merge_max(cur: Option<u64>, next: Option<u64>) -> Option<u64> {
    match (cur, next) {
        (Some(a), Some(b)) => Some(a.max(b)),
        (Some(a), None) => Some(a),
        (None, Some(b)) => Some(b),
        (None, None) => None,
    }
}

fn merge_product_groups(indexes: &[(&str, &CategoryIndex)]) -> (usize, Vec<MergedGroup>) {
    let mut total_products: usize = 0_usize;
    let mut map_idx: HashMap<String, usize> = HashMap::new();
    let mut groups: Vec<MergedGroup> = Vec::new();

    for (_, idx) in indexes {
        total_products += idx.products.len();
        for g in &idx.product_groups {
            if let Some(&pos) = map_idx.get(&g.folded_key) {
                let acc = &mut groups[pos];
                acc.so_mau += g.count;
                acc.co_gia += g.priced_count;
                acc.gia_min = merge_min(acc.gia_min, g.min_price);
                acc.gia_max = merge_max(acc.gia_max, g.max_price);
            } else {
                let pos = groups.len();
                map_idx.insert(g.folded_key.clone(), pos);
                groups.push(MergedGroup {
                    ten: sanitize_untrusted_text(&g.display_label),
                    so_mau: g.count,
                    co_gia: g.priced_count,
                    gia_min: g.min_price,
                    gia_max: g.max_price,
                });
            }
        }
    }

    groups.sort_by(|a, b| b.so_mau.cmp(&a.so_mau).then_with(|| a.ten.cmp(&b.ten)));
    (total_products, groups)
}

fn merged_group_json(g: &MergedGroup) -> Value {
    let mut obj = Map::new();
    obj.insert("ten".to_owned(), Value::String(g.ten.clone()));
    obj.insert("so_mau".to_owned(), json!(g.so_mau));
    obj.insert("co_gia".to_owned(), json!(g.co_gia));
    if let Some(lo) = g.gia_min {
        obj.insert("gia_min".to_owned(), json!(lo));
    }
    if let Some(hi) = g.gia_max {
        obj.insert("gia_max".to_owned(), json!(hi));
    }
    Value::Object(obj)
}

fn serialize_capped_value(val: &Value) -> String {
    let raw = serde_json::to_string(val).unwrap_or_else(|_| "{}".to_owned());
    if raw.chars().count() <= MAX_KB_TOOL_RESULT_CHARS {
        raw
    } else {
        truncate_chars(&raw, MAX_KB_TOOL_RESULT_CHARS)
    }
}

fn sanitize_subcatalog(sub: &mut GroupSubcatalog) {
    for item in &mut sub.thuong_hieu {
        item.ten = sanitize_untrusted_text(&item.ten);
    }
    for item in &mut sub.dac_diem {
        item.ten = sanitize_untrusted_text(&item.ten);
    }
}

fn pick_group_samples(matched: &[ProductRef<'_>]) -> Vec<Value> {
    let mut priced: Vec<&ProductRecord> = Vec::new();
    let mut unpriced: Vec<&ProductRecord> = Vec::new();
    for &(_, p) in matched {
        if p.gia.is_some() {
            priced.push(p);
        } else {
            unpriced.push(p);
        }
    }

    priced.sort_by(|a, b| a.gia.cmp(&b.gia).then_with(|| a.id.cmp(&b.id)));
    unpriced.sort_by(|a, b| a.id.cmp(&b.id));

    let p_len = priced.len();
    let p_target = MAX_GROUP_SAMPLE_ITEMS.min(p_len);
    let mut pick_indices: Vec<usize> = Vec::with_capacity(p_target);
    if p_len >= 1_usize && p_target >= 1_usize {
        pick_indices.push(0_usize);
    }
    if p_len >= 2_usize && p_target >= 2_usize {
        pick_indices.push(p_len - 1_usize);
    }
    if p_target >= 3_usize && p_len >= 3_usize {
        for j in 1_usize..(p_target - 1_usize) {
            let idx = (j * (p_len - 1_usize)) / (p_target - 1_usize);
            if idx != 0_usize && idx != p_len - 1_usize && !pick_indices.contains(&idx) {
                pick_indices.push(idx);
            }
        }
    }
    pick_indices.sort_unstable();

    let mut samples: Vec<Value> = pick_indices
        .into_iter()
        .map(|idx| product_card_json(priced[idx]))
        .collect();

    let remaining_slots = MAX_GROUP_SAMPLE_ITEMS.saturating_sub(samples.len());
    if remaining_slots > 0_usize {
        let extra_cap = if p_len > 0_usize {
            remaining_slots.min(2_usize)
        } else {
            remaining_slots
        };
        for p in unpriced.into_iter().take(extra_cap) {
            samples.push(product_card_json(p));
        }
    }

    samples
}

fn execute_muc_luc(args: &Value, indexes: &[(&str, &CategoryIndex)]) -> String {
    let Some(nhom_raw) = opt_trimmed_str(args, "nhom") else {
        let (total_products, merged_groups) = merge_product_groups(indexes);
        let total_groups = merged_groups.len();
        let mut group_values: Vec<Value> = merged_groups.iter().map(merged_group_json).collect();
        let mut removed: usize = 0_usize;

        loop {
            let mut root = Map::new();
            root.insert("tong_san_pham".to_owned(), json!(total_products));
            root.insert("so_nhom".to_owned(), json!(total_groups));
            root.insert("nhom".to_owned(), Value::Array(group_values.clone()));
            if removed > 0_usize {
                root.insert("con_lai".to_owned(), json!(removed));
            }
            let encoded = serde_json::to_string(&Value::Object(root)).unwrap_or_default();
            if encoded.chars().count() <= MAX_KB_TOOL_RESULT_CHARS || group_values.is_empty() {
                return if encoded.chars().count() <= MAX_KB_TOOL_RESULT_CHARS {
                    encoded
                } else {
                    truncate_chars(&encoded, MAX_KB_TOOL_RESULT_CHARS)
                };
            }
            group_values.pop();
            removed += 1_usize;
        }
    };

    let all = collect_all_products(indexes);
    let matched = filter_by_group(&all, nhom_raw);
    if matched.is_empty() {
        let (_, merged_groups) = merge_product_groups(indexes);
        let mut available: Vec<String> = merged_groups
            .into_iter()
            .take(20_usize)
            .map(|g| g.ten)
            .collect();
        let nhom_clean = truncate_chars(&sanitize_untrusted_text(nhom_raw), 120_usize);
        loop {
            let payload = json!({
                "loi": "khong_tim_thay_nhom",
                "thong_bao": format!("Không tìm thấy nhóm sản phẩm phù hợp với '{nhom_clean}'."),
                "cac_nhom_hien_co": available,
            });
            let encoded = serde_json::to_string(&payload).unwrap_or_default();
            if encoded.chars().count() <= MAX_KB_TOOL_RESULT_CHARS || available.is_empty() {
                return serialize_capped_value(&payload);
            }
            available.pop();
        }
    }

    let total = matched.len();
    let mut priced_count: usize = 0_usize;
    let mut gia_min: Option<u64> = None;
    let mut gia_max: Option<u64> = None;
    for &(_, p) in &matched {
        if let Some(price) = p.gia {
            priced_count += 1_usize;
            gia_min = Some(gia_min.map_or(price, |m| m.min(price)));
            gia_max = Some(gia_max.map_or(price, |m| m.max(price)));
        }
    }

    let mut groups_by_idx: Vec<(&CategoryIndex, Vec<usize>)> = Vec::new();
    for &(idx, p) in &matched {
        if let Some((_, entries)) = groups_by_idx
            .iter_mut()
            .find(|(existing_idx, _)| std::ptr::eq(*existing_idx, idx))
        {
            entries.push(p.entry_idx);
        } else {
            groups_by_idx.push((idx, vec![p.entry_idx]));
        }
    }
    let hint_key = fold_search_text(nhom_raw);
    let mut precomputed_entries: Vec<&PrecomputedGroupSubcatalog> =
        Vec::with_capacity(groups_by_idx.len());
    let mut all_precomputed = true;
    for (idx, mut entry_indices) in groups_by_idx {
        entry_indices.sort_unstable();
        if let Some(pre) = idx.find_precomputed_entry(Some(&hint_key), &entry_indices) {
            precomputed_entries.push(pre);
        } else {
            all_precomputed = false;
            break;
        }
    }
    let precomputed_sub = if all_precomputed {
        if precomputed_entries.len() == 1_usize {
            Some(precomputed_entries[0_usize].subcatalog.clone())
        } else if precomputed_entries.len() > 1_usize {
            let stats_refs: Vec<&SubcatalogStats> =
                precomputed_entries.iter().map(|pre| &pre.stats).collect();
            Some(merge_precomputed_subcatalogs(&stats_refs))
        } else {
            None
        }
    } else {
        None
    };

    let nhom_clean = truncate_chars(&sanitize_untrusted_text(nhom_raw), 120_usize);
    let mut subcatalog: GroupSubcatalog = match precomputed_sub {
        Some(pre) => pre,
        None => {
            let items: Vec<(&str, Option<&str>, Option<u64>)> = matched
                .iter()
                .map(|&(_, p)| (p.ten.as_str(), p.thuong_hieu.as_deref(), p.gia))
                .collect();
            compute_subcatalog(nhom_raw, &items)
        }
    };
    sanitize_subcatalog(&mut subcatalog);
    let mut samples = pick_group_samples(&matched);

    loop {
        let mut root = Map::new();
        root.insert("nhom".to_owned(), Value::String(nhom_clean.clone()));
        root.insert("so_mau".to_owned(), json!(total));
        root.insert("co_gia".to_owned(), json!(priced_count));
        if let Some(lo) = gia_min {
            root.insert("gia_min".to_owned(), json!(lo));
        }
        if let Some(hi) = gia_max {
            root.insert("gia_max".to_owned(), json!(hi));
        }
        root.insert(
            "tang_con".to_owned(),
            serde_json::to_value(&subcatalog).unwrap_or(Value::Null),
        );
        root.insert("mau_tieu_bieu".to_owned(), Value::Array(samples.clone()));

        let encoded = serde_json::to_string(&Value::Object(root)).unwrap_or_default();
        if encoded.chars().count() <= MAX_KB_TOOL_RESULT_CHARS {
            return encoded;
        }
        if samples.len() > 2_usize {
            samples.remove(samples.len() / 2_usize);
        } else if !samples.is_empty() {
            samples.pop();
        } else if !subcatalog.dac_diem.is_empty() {
            subcatalog.dac_diem.pop();
        } else if !subcatalog.thuong_hieu.is_empty() {
            subcatalog.thuong_hieu.pop();
        } else {
            return truncate_chars(&encoded, MAX_KB_TOOL_RESULT_CHARS);
        }
    }
}

fn filter_by_keyword<'a>(
    candidates: &[ProductRef<'a>],
    indexes: &[(&str, &CategoryIndex)],
    tu_khoa: Option<&str>,
) -> Vec<ScoredProduct<'a>> {
    let q_tokens = tu_khoa.map(tokenize_topic).unwrap_or_default();
    if q_tokens.is_empty() {
        return candidates
            .iter()
            .map(|&(_, prod)| ScoredProduct {
                prod,
                score: 1.0_f64,
            })
            .collect();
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

    let mut total_docs_usize: usize = 0_usize;
    let mut global_df: HashMap<String, usize> = HashMap::new();
    for (_, idx) in indexes {
        total_docs_usize += idx.entries.len();
        for (tok, cnt) in &idx.df {
            *global_df.entry(tok.clone()).or_insert(0_usize) += *cnt;
        }
    }
    let total_docs = total_docs_usize as f64;
    let idf = |tok: &str| -> f64 {
        let df = global_df.get(tok).copied().unwrap_or(0_usize) as f64;
        ((total_docs + 1.0_f64) / (df + 1.0_f64)).ln()
    };

    let build_extra_tokens = |prod: &ProductRecord| -> Vec<(String, String)> {
        let mut extra: Vec<(String, String)> = Vec::new();
        if let Some(ref brand) = prod.thuong_hieu {
            extra.extend(tokenize_topic(brand));
        }
        if let Some(ref ma) = prod.ma {
            extra.extend(tokenize_topic(ma));
        }
        extra
    };

    // Lượt 1 (chặt): mọi token truy vấn phải khớp ở title / thương hiệu / mã / breadcrumb.
    let mut strict_matches: Vec<ScoredProduct<'a>> = Vec::new();
    for &(idx, prod) in candidates {
        let entry = &idx.entries[prod.entry_idx];
        let extra = build_extra_tokens(prod);
        let all_matched = q_unique.iter().all(|q| {
            entry
                .title_tokens
                .iter()
                .chain(&extra)
                .chain(&entry.breadcrumb_tokens)
                .any(|t| tokens_match(t, q))
        });
        if !all_matched {
            continue;
        }
        let (title_score, _) = score_field(&entry.title_tokens, &q_unique, &q_bigrams, &idf);
        let (bc_score, _) = score_field(&entry.breadcrumb_tokens, &q_unique, &q_bigrams, &idf);
        let (extra_score, _) = score_field(&extra, &q_unique, &q_bigrams, &idf);
        let score = title_score + 0.35_f64 * bc_score + 0.6_f64 * extra_score;
        strict_matches.push(ScoredProduct { prod, score });
    }
    if !strict_matches.is_empty() {
        return strict_matches;
    }

    // Lượt 2 (nới lỏng): tối thiểu 40% token truy vấn khớp trên title/breadcrumb/brand/sku/body.
    let mut relaxed: Vec<ScoredProduct<'a>> = Vec::new();
    let mut max_score = 0.0_f64;
    let mut any_strong_field = false;
    for &(idx, prod) in candidates {
        let entry = &idx.entries[prod.entry_idx];
        let extra = build_extra_tokens(prod);
        let matched_terms = q_unique
            .iter()
            .filter(|q| {
                entry
                    .title_tokens
                    .iter()
                    .chain(&extra)
                    .chain(&entry.breadcrumb_tokens)
                    .any(|t| tokens_match(t, q))
                    || entry.body_token_set.contains(&q.0)
            })
            .count();
        if matched_terms * 5_usize < q_unique.len() * 2_usize {
            continue;
        }
        let (title_score, title_strong) =
            score_field(&entry.title_tokens, &q_unique, &q_bigrams, &idf);
        let (bc_score, bc_strong) =
            score_field(&entry.breadcrumb_tokens, &q_unique, &q_bigrams, &idf);
        let (extra_score, extra_strong) = score_field(&extra, &q_unique, &q_bigrams, &idf);
        let body_score: f64 = q_unique
            .iter()
            .filter(|(qf, _)| entry.body_token_set.contains(qf))
            .map(|(qf, _)| 0.25_f64 * idf(qf))
            .sum();
        let score = title_score + 0.35_f64 * bc_score + 0.6_f64 * extra_score + body_score;
        if score > max_score {
            max_score = score;
        }
        any_strong_field |= title_strong || bc_strong || extra_strong;
        relaxed.push(ScoredProduct { prod, score });
    }

    if !any_strong_field && max_score < 0.3_f64 {
        return Vec::new();
    }
    relaxed
        .into_iter()
        .filter(|s| s.score >= max_score * 0.55_f64)
        .collect()
}

fn compute_median_price(prices: &[u64]) -> Option<u64> {
    if prices.is_empty() {
        return None;
    }
    let len = prices.len();
    if len % 2_usize == 1_usize {
        Some(prices[len / 2_usize])
    } else {
        let a = prices[len / 2_usize - 1_usize] as u128;
        let b = prices[len / 2_usize] as u128;
        Some(((a + b) / 2_u128) as u64)
    }
}

fn build_tim_page_json(
    filtered: &[ScoredProduct<'_>],
    page_start: usize,
    trang: usize,
    gioi_han: usize,
    tong_so: usize,
    co_gia: usize,
    gia_min: Option<u64>,
    gia_max: Option<u64>,
    gia_trung_vi: Option<u64>,
) -> (usize, String) {
    let mut cards: Vec<Value> = filtered
        .iter()
        .skip(page_start)
        .take(gioi_han)
        .map(|item| product_card_json(item.prod))
        .collect();

    loop {
        let returned = cards.len();
        let con_lai = tong_so.saturating_sub(page_start.saturating_add(returned));
        let vi_tri_tiep_theo = if con_lai > 0_usize {
            Some(page_start.saturating_add(returned))
        } else {
            None
        };
        let mut root = Map::new();
        root.insert("tong_so".to_owned(), json!(tong_so));
        root.insert("trang".to_owned(), json!(trang));
        root.insert("gioi_han".to_owned(), json!(gioi_han));
        root.insert("co_gia".to_owned(), json!(co_gia));
        root.insert("gia_min".to_owned(), json!(gia_min));
        root.insert("gia_max".to_owned(), json!(gia_max));
        root.insert("gia_trung_vi".to_owned(), json!(gia_trung_vi));
        root.insert("con_lai".to_owned(), json!(con_lai));
        root.insert("vi_tri_bat_dau".to_owned(), json!(page_start));
        if let Some(next_pos) = vi_tri_tiep_theo {
            root.insert("vi_tri_tiep_theo".to_owned(), json!(next_pos));
        }
        root.insert("san_pham".to_owned(), Value::Array(cards.clone()));

        let encoded = serde_json::to_string(&Value::Object(root)).unwrap_or_default();
        if encoded.chars().count() <= MAX_KB_TOOL_RESULT_CHARS || cards.is_empty() {
            let final_encoded = if encoded.chars().count() <= MAX_KB_TOOL_RESULT_CHARS {
                encoded
            } else {
                truncate_chars(&encoded, MAX_KB_TOOL_RESULT_CHARS)
            };
            return (returned, final_encoded);
        }
        cards.pop();
    }
}

fn execute_tim(args: &Value, indexes: &[(&str, &CategoryIndex)]) -> String {
    let nhom = opt_trimmed_str(args, "nhom");
    let tu_khoa = opt_trimmed_str(args, "tu_khoa");
    let gia_tu = parse_optional_u64(args.get("gia_tu"));
    let gia_den = parse_optional_u64(args.get("gia_den"));
    let con_hang = args.get("con_hang").and_then(Value::as_bool);
    let sap_xep = SortMode::parse(args.get("sap_xep").and_then(Value::as_str));
    let gioi_han = args
        .get("gioi_han")
        .and_then(Value::as_u64)
        .map(|v| usize::try_from(v).unwrap_or(usize::MAX))
        .unwrap_or(DEFAULT_KB_SEARCH_LIMIT)
        .clamp(1_usize, MAX_KB_SEARCH_LIMIT);
    let trang = args
        .get("trang")
        .and_then(Value::as_u64)
        .map(|v| usize::try_from(v).unwrap_or(usize::MAX))
        .unwrap_or(1_usize)
        .max(1_usize);
    let bat_dau = args
        .get("bat_dau")
        .and_then(Value::as_u64)
        .map(|v| usize::try_from(v).unwrap_or(usize::MAX));

    let all = collect_all_products(indexes);
    let after_group = match nhom {
        Some(n) => filter_by_group(&all, n),
        None => all,
    };

    let mut filtered = filter_by_keyword(&after_group, indexes, tu_khoa);

    if let Some(min_v) = gia_tu {
        filtered.retain(|item| item.prod.gia.is_some_and(|p| p >= min_v));
    }
    if let Some(max_v) = gia_den {
        filtered.retain(|item| item.prod.gia.is_some_and(|p| p <= max_v));
    }
    if let Some(want_in_stock) = con_hang {
        filtered.retain(|item| is_in_stock(&item.prod.tinh_trang) == want_in_stock);
    }

    // Thống kê giá tính trên TOÀN tập đã lọc (trước phân trang).
    let tong_so = filtered.len();
    let mut prices: Vec<u64> = filtered.iter().filter_map(|item| item.prod.gia).collect();
    prices.sort_unstable();
    let co_gia = prices.len();
    let gia_min = prices.first().copied();
    let gia_max = prices.last().copied();
    let gia_trung_vi = compute_median_price(&prices);

    filtered.sort_by(|a, b| match sap_xep {
        SortMode::GiaTang => match (a.prod.gia, b.prod.gia) {
            (Some(pa), Some(pb)) => pa.cmp(&pb),
            (Some(_), None) => std::cmp::Ordering::Less,
            (None, Some(_)) => std::cmp::Ordering::Greater,
            (None, None) => std::cmp::Ordering::Equal,
        }
        .then_with(|| b.score.total_cmp(&a.score))
        .then_with(|| a.prod.id.cmp(&b.prod.id)),
        SortMode::GiaGiam => match (a.prod.gia, b.prod.gia) {
            (Some(pa), Some(pb)) => pb.cmp(&pa),
            (Some(_), None) => std::cmp::Ordering::Less,
            (None, Some(_)) => std::cmp::Ordering::Greater,
            (None, None) => std::cmp::Ordering::Equal,
        }
        .then_with(|| b.score.total_cmp(&a.score))
        .then_with(|| a.prod.id.cmp(&b.prod.id)),
        SortMode::LienQuan => b
            .score
            .total_cmp(&a.score)
            .then_with(|| match (a.prod.gia, b.prod.gia) {
                (Some(_), None) => std::cmp::Ordering::Less,
                (None, Some(_)) => std::cmp::Ordering::Greater,
                _ => std::cmp::Ordering::Equal,
            })
            .then_with(|| a.prod.id.cmp(&b.prod.id)),
    });

    let page_start = if let Some(explicit_start) = bat_dau {
        explicit_start.min(tong_so)
    } else {
        let mut cursor = 0_usize;
        for p in 1_usize..trang {
            if cursor >= tong_so {
                break;
            }
            let (count, _) = build_tim_page_json(
                &filtered,
                cursor,
                p,
                gioi_han,
                tong_so,
                co_gia,
                gia_min,
                gia_max,
                gia_trung_vi,
            );
            if count == 0_usize {
                cursor = tong_so;
                break;
            }
            cursor = cursor.saturating_add(count);
        }
        cursor
    };

    let (_, encoded) = build_tim_page_json(
        &filtered,
        page_start,
        trang,
        gioi_han,
        tong_so,
        co_gia,
        gia_min,
        gia_max,
        gia_trung_vi,
    );
    encoded
}

/// Thực thi 2 công cụ đọc chỉ mục trong bộ nhớ (`kho_muc_luc`, `kho_tim`).
pub(crate) fn execute_index_tool(
    name: &str,
    args: &Value,
    indexes: &[(&str, &CategoryIndex)],
) -> String {
    match name.trim() {
        TOOL_MUC_LUC => execute_muc_luc(args, indexes),
        TOOL_TIM => execute_tim(args, indexes),
        other => {
            let safe_other = truncate_chars(&sanitize_untrusted_text(other), 120_usize);
            serialize_capped_value(&json!({
                "loi": "cong_cu_khong_ton_tai",
                "thong_bao": format!("Công cụ '{safe_other}' không tồn tại."),
            }))
        }
    }
}

pub(crate) fn format_invalid_id_error(id: &str) -> String {
    let safe_id = truncate_chars(&sanitize_untrusted_text(id), 160_usize);
    serialize_capped_value(&json!({
        "loi": "id_khong_hop_le",
        "thong_bao": format!("Mã sản phẩm '{safe_id}' không hợp lệ."),
    }))
}

pub(crate) fn format_detail_result(id: &str, found: Option<DetailPayload>) -> String {
    let Some(p) = found else {
        let safe_id = truncate_chars(&sanitize_untrusted_text(id), 160_usize);
        return serialize_capped_value(&json!({
            "loi": "khong_tim_thay_san_pham",
            "thong_bao": format!("Không tìm thấy sản phẩm có id '{safe_id}'."),
        }));
    };

    let clean_id = sanitize_untrusted_text(&p.id);
    let mut clean_ten = sanitize_untrusted_text(&p.ten);
    let mut clean_nhom = sanitize_untrusted_text(&p.nhom);
    let clean_ma = p.ma.as_deref().map(sanitize_untrusted_text);
    let clean_tinh_trang = p.tinh_trang.as_deref().map(sanitize_untrusted_text);
    let clean_thuong_hieu = p.thuong_hieu.as_deref().map(sanitize_untrusted_text);
    let clean_url = p.url.as_deref().map(sanitize_untrusted_text);
    let mut clean_body = p
        .noi_dung
        .as_deref()
        .map(sanitize_untrusted_text)
        .map(|s| truncate_chars(&s, MAX_KB_DETAIL_CHARS));

    let build_detail_json = |ten: &str, nhom: &str, body: Option<&str>| -> Value {
        let mut obj = Map::new();
        obj.insert("id".to_owned(), Value::String(clean_id.clone()));
        obj.insert("ten".to_owned(), Value::String(ten.to_owned()));
        obj.insert("nhom".to_owned(), Value::String(nhom.to_owned()));
        if let Some(ref ma) = clean_ma {
            obj.insert("ma".to_owned(), Value::String(ma.clone()));
        }
        if let Some(gia) = p.gia {
            obj.insert("gia".to_owned(), json!(gia));
            obj.insert("gia_hien_thi".to_owned(), Value::String(format_vnd(gia)));
        }
        if let Some(ref tt) = clean_tinh_trang {
            obj.insert("tinh_trang".to_owned(), Value::String(tt.clone()));
        }
        if let Some(ref th) = clean_thuong_hieu {
            obj.insert("thuong_hieu".to_owned(), Value::String(th.clone()));
        }
        if let Some(ref url) = clean_url {
            obj.insert("url".to_owned(), Value::String(url.clone()));
        }
        if let Some(noi_dung) = body {
            obj.insert("noi_dung".to_owned(), Value::String(noi_dung.to_owned()));
        } else {
            obj.insert(
                "ghi_chu".to_owned(),
                Value::String("Không có nội dung mô tả chi tiết cho sản phẩm này.".to_owned()),
            );
        }
        Value::Object(obj)
    };

    loop {
        let val = build_detail_json(&clean_ten, &clean_nhom, clean_body.as_deref());
        let encoded = serde_json::to_string(&val).unwrap_or_default();
        let cur_chars = encoded.chars().count();
        if cur_chars <= MAX_KB_TOOL_RESULT_CHARS {
            return encoded;
        }
        let excess = cur_chars - MAX_KB_TOOL_RESULT_CHARS;
        if let Some(ref mut body) = clean_body
            && !body.is_empty()
        {
            let keep = body.chars().count().saturating_sub(excess.max(16_usize));
            *body = truncate_chars(body, keep);
            continue;
        }
        if clean_ten.chars().count() > 120_usize {
            clean_ten = truncate_chars(&clean_ten, 120_usize);
            continue;
        }
        if clean_nhom.chars().count() > 80_usize {
            clean_nhom = truncate_chars(&clean_nhom, 80_usize);
            continue;
        }
        return truncate_chars(&encoded, MAX_KB_TOOL_RESULT_CHARS);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ai::kb::DocMeta;
    use crate::ai::kb_index::{
        DocIndexEntry, SubcatalogTermStat, SubgroupStat, build_category_index,
        parse_doc_index_entry,
    };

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

    fn load_tham_khao_index() -> Option<CategoryIndex> {
        let base = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tham-khao-kb");
        let docs_raw = std::fs::read_to_string(base.join("docs.json")).ok()?;
        let docs: Vec<DocMeta> = serde_json::from_str(&docs_raw).ok()?;
        let mut entries: Vec<DocIndexEntry> = Vec::new();
        for d in &docs {
            let txt_path = base.join(format!("{}.txt", d.id));
            let Ok(raw) = std::fs::read_to_string(&txt_path) else {
                continue;
            };
            entries.push(parse_doc_index_entry(
                d,
                &raw,
                std::slice::from_ref(&raw),
            ));
        }
        let refs: Vec<&DocIndexEntry> = entries.iter().collect();
        Some(build_category_index("Kinh Bắc Smarthome", &refs))
    }

    fn build_synthetic_index() -> CategoryIndex {
        let specs: Vec<(&str, &str, &str, &str, Option<&str>, &str)> = vec![
            ("p01", "Công tắc Zigbee 2 nút Zemismart mặt kính", "Công tắc - Ổ cắm", "ZS-CT2", Some("450000 VND"), "Còn hàng"),
            ("p02", "Công tắc Wifi 3 nút Tuya", "Công tắc - Ổ cắm", "TY-CT3", Some("320000 VND"), "Còn hàng"),
            ("p03", "Công tắc Zigbee 2 nút Moes viền nhôm", "Công tắc - Ổ cắm", "MO-Z2", Some("690000 VND"), "Hết hàng"),
            ("p04", "Ổ cắm thông minh Wifi 16A Tuya", "Công tắc - Ổ cắm", "TY-OC1", Some("180000 VND"), "Còn hàng"),
            ("p05", "Ổ cắm âm tường Zigbee Zemismart", "Công tắc - Ổ cắm", "ZS-OC2", Some("490000 VND"), "Còn hàng"),
            ("p06", "Ổ cắm kéo dài thông minh 4 lỗ", "Công tắc - Ổ cắm", "OC-4L", Some("750000 VND"), "Còn hàng"),
            ("p07", "Khóa cửa vân tay Philips DDL702", "Khóa thông minh", "PH-702", Some("9500000 VND"), "Còn hàng"),
            ("p08", "Khóa cửa nhận diện khuôn mặt Aqara", "Khóa thông minh", "AQ-F1", None, "Liên hệ"),
        ];
        let mut entries: Vec<DocIndexEntry> = Vec::with_capacity(specs.len());
        for (id, title, group, sku, price, stock) in specs {
            let doc = make_doc(id, "cat1", title, &format!("https://shop.example/{id}"));
            let price_line = match price {
                Some(p) => format!("- Giá: {p}"),
                None => "- Giá: Liên hệ".to_owned(),
            };
            let raw = format!(
                "Nguồn: https://shop.example/{id}\n\n- Tên: {title}\n- Mã: {sku}\n{price_line}\n- Tình trạng: {stock}\n\n[Trang chủ](https://shop.example) › [{group}](https://shop.example/g) › {title}\n\n# {title}\nMô tả chi tiết {title}."
            );
            entries.push(parse_doc_index_entry(&doc, &raw, std::slice::from_ref(&raw)));
        }
        let refs: Vec<&DocIndexEntry> = entries.iter().collect();
        build_category_index("Nhà thông minh", &refs)
    }

    #[test]
    fn test_kb_tool_defs_contract() {
        let defs = kb_tool_defs();
        assert_eq!(defs.len(), 3_usize);
        let names: Vec<&str> = defs.iter().map(|d| d.name.as_str()).collect();
        assert_eq!(names, vec![TOOL_MUC_LUC, TOOL_TIM, TOOL_CHI_TIET]);
        let chi_tiet = &defs[2_usize];
        let req = chi_tiet
            .input_schema
            .get("required")
            .and_then(Value::as_array)
            .unwrap();
        assert_eq!(req, &vec![json!("id")]);
    }

    #[test]
    fn test_parse_price_and_optional_u64() {
        assert_eq!(parse_price_vnd("709000 VND"), Some(709_000_u64));
        assert_eq!(
            parse_optional_u64(Some(&json!("709000 VND"))),
            Some(709_000_u64)
        );
        assert_eq!(
            parse_optional_u64(Some(&json!(500_000_u64))),
            Some(500_000_u64)
        );
        assert_eq!(
            parse_optional_u64(Some(&json!(500_000.0_f64))),
            Some(500_000_u64)
        );
        assert_eq!(parse_optional_u64(Some(&json!("500"))), Some(500_u64));
        assert_eq!(parse_optional_u64(Some(&json!(-10_i64))), None);
        assert_eq!(parse_optional_u64(Some(&json!("liên hệ"))), None);
    }

    #[test]
    fn test_filter_by_group_three_tiers_and_strict_miss() {
        let idx = build_synthetic_index();
        let indexes = [("cat1", &idx)];
        let all = collect_all_products(&indexes);

        // Tầng 1: khớp chính xác
        let t1 = filter_by_group(&all, "Khóa thông minh");
        assert_eq!(t1.len(), 2_usize);

        // Tầng 2: đoạn nhãn ghép ("Công tắc - Ổ cắm") + lọc tiêu đề
        let t2_ct = filter_by_group(&all, "Công tắc");
        assert_eq!(t2_ct.len(), 3_usize);
        assert!(t2_ct.iter().all(|(_, p)| p.ten.contains("Công tắc")));

        let t2_oc = filter_by_group(&all, "Ổ cắm");
        assert_eq!(t2_oc.len(), 3_usize);
        assert!(t2_oc.iter().all(|(_, p)| p.ten.contains("Ổ cắm")));

        // Tầng 3: "Khóa cửa" khớp vào "Khóa thông minh" nhờ tiêu đề chứa "khóa" + "cửa"
        let t3 = filter_by_group(&all, "Khóa cửa");
        assert_eq!(t3.len(), 2_usize);

        // Không khớp tầng nào -> trả rỗng, tuyệt đối không bỏ qua bộ lọc
        let miss = filter_by_group(&all, "Máy hút bụi");
        assert!(miss.is_empty());
    }

    #[test]
    fn test_synthetic_tools_pagination_median_and_detail() {
        let idx = build_synthetic_index();
        let indexes = [("cat1", &idx)];

        // Nhóm lạ ở kho_muc_luc
        let err_raw = execute_index_tool(TOOL_MUC_LUC, &json!({ "nhom": "Điều hòa" }), &indexes);
        assert!(err_raw.chars().count() <= MAX_KB_TOOL_RESULT_CHARS);
        let err_val: Value = serde_json::from_str(&err_raw).unwrap();
        assert_eq!(err_val["loi"], "khong_tim_thay_nhom");
        assert!(err_val["cac_nhom_hien_co"].as_array().is_some());

        // Tìm từ khóa zigbee 2 nút
        let kw_raw = execute_index_tool(TOOL_TIM, &json!({ "tu_khoa": "zigbee 2 nút" }), &indexes);
        assert!(kw_raw.chars().count() <= MAX_KB_TOOL_RESULT_CHARS);
        let kw_val: Value = serde_json::from_str(&kw_raw).unwrap();
        assert_eq!(kw_val["tong_so"], 2_usize);

        // Giới hạn kẹp 20 + phân trang + trung vị toàn tập
        let p1_raw = execute_index_tool(
            TOOL_TIM,
            &json!({ "gioi_han": 99_u64, "trang": 1_u64, "sap_xep": "gia_tang" }),
            &indexes,
        );
        let p1: Value = serde_json::from_str(&p1_raw).unwrap();
        assert_eq!(p1["gioi_han"], MAX_KB_SEARCH_LIMIT);
        assert_eq!(p1["tong_so"], 8_usize);
        assert_eq!(p1["co_gia"], 7_usize);
        assert_eq!(p1["gia_min"], 180_000_u64);
        assert_eq!(p1["gia_max"], 9_500_000_u64);
        assert_eq!(p1["gia_trung_vi"], 490_000_u64);
        let p08 = p1["san_pham"]
            .as_array()
            .unwrap()
            .iter()
            .find(|item| item["id"] == "p08")
            .unwrap();
        assert!(p08.as_object().unwrap().contains_key("gia"));
        assert!(p08["gia"].is_null());

        // Phân trang 2 mục mỗi trang -> trung vị vẫn giữ nguyên của toàn tập
        let page1: Value = serde_json::from_str(&execute_index_tool(
            TOOL_TIM,
            &json!({ "gioi_han": 2_u64, "trang": 1_u64, "sap_xep": "gia_tang" }),
            &indexes,
        ))
        .unwrap();
        let page2: Value = serde_json::from_str(&execute_index_tool(
            TOOL_TIM,
            &json!({ "gioi_han": 2_u64, "trang": 2_u64, "sap_xep": "gia_tang" }),
            &indexes,
        ))
        .unwrap();
        assert_eq!(page1["gia_trung_vi"], page2["gia_trung_vi"]);
        assert_eq!(page1["con_lai"], 6_usize);
        assert_eq!(page2["con_lai"], 4_usize);
        let first_p = page1["san_pham"][0_usize]["gia"].as_u64().unwrap();
        let second_p = page1["san_pham"][1_usize]["gia"].as_u64().unwrap();
        assert!(first_p <= second_p);

        // Công cụ lạ
        let unknown: Value =
            serde_json::from_str(&execute_index_tool("khong_ro", &json!({}), &indexes)).unwrap();
        assert_eq!(unknown["loi"], "cong_cu_khong_ton_tai");

        // Chi tiết: id không hợp lệ & không tìm thấy
        let invalid: Value = serde_json::from_str(&format_invalid_id_error("../bad")).unwrap();
        assert_eq!(invalid["loi"], "id_khong_hop_le");

        let not_found: Value =
            serde_json::from_str(&format_detail_result("khong-co", None)).unwrap();
        assert_eq!(not_found["loi"], "khong_tim_thay_san_pham");

        // Chi tiết: cắt nội dung quá dài + giữ tổng JSON <= MAX_KB_TOOL_RESULT_CHARS
        let long_detail = format_detail_result(
            "p01",
            Some(DetailPayload {
                id: "p01".to_owned(),
                ten: "Công tắc Zigbee <<<test>>>".to_owned(),
                nhom: "Công tắc - Ổ cắm".to_owned(),
                ma: Some("ZS-CT2".to_owned()),
                gia: Some(450_000_u64),
                tinh_trang: Some("Còn hàng".to_owned()),
                thuong_hieu: Some("Zemismart".to_owned()),
                url: Some("https://shop.example/p01".to_owned()),
                noi_dung: Some("đ".repeat(10_000_usize)),
            }),
        );
        assert!(long_detail.chars().count() <= MAX_KB_TOOL_RESULT_CHARS);
        let long_val: Value = serde_json::from_str(&long_detail).unwrap();
        assert!(!long_val["ten"].as_str().unwrap().contains("<<<"));
        assert!(
            long_val["noi_dung"]
                .as_str()
                .unwrap()
                .chars()
                .count()
                <= MAX_KB_DETAIL_CHARS
        );

        // Chi tiết: không có nội dung -> có ghi_chu
        let no_body = format_detail_result(
            "p08",
            Some(DetailPayload {
                id: "p08".to_owned(),
                ten: "Khóa cửa Aqara".to_owned(),
                nhom: "Khóa thông minh".to_owned(),
                ma: None,
                gia: None,
                tinh_trang: None,
                thuong_hieu: None,
                url: None,
                noi_dung: None,
            }),
        );
        let no_body_val: Value = serde_json::from_str(&no_body).unwrap();
        assert!(no_body_val["ghi_chu"].as_str().is_some());
    }

    #[test]
    fn test_tham_khao_kb_catalog_search_and_detail() {
        let Some(idx) = load_tham_khao_index() else {
            return;
        };
        let indexes = [("gia-smarthome", &idx)];

        // 1. kho_muc_luc() toàn kho: >= 8 nhóm, 146 mẫu
        let muc_luc_raw = execute_index_tool(TOOL_MUC_LUC, &json!({}), &indexes);
        assert!(muc_luc_raw.chars().count() <= MAX_KB_TOOL_RESULT_CHARS);
        let muc_luc: Value = serde_json::from_str(&muc_luc_raw).unwrap();
        assert_eq!(muc_luc["tong_san_pham"], 146_usize);
        assert!(muc_luc["so_nhom"].as_u64().unwrap() >= 8_u64);

        // 2. kho_muc_luc(nhom="Công tắc"): có tầng con & mẫu tiêu biểu
        let ct_raw = execute_index_tool(TOOL_MUC_LUC, &json!({ "nhom": "Công tắc" }), &indexes);
        assert!(ct_raw.chars().count() <= MAX_KB_TOOL_RESULT_CHARS);
        let ct: Value = serde_json::from_str(&ct_raw).unwrap();
        assert_eq!(ct["so_mau"], 53_usize);
        assert_eq!(ct["co_gia"], 50_usize);
        assert_eq!(ct["gia_min"], 130_000_u64);
        assert_eq!(ct["gia_max"], 3_099_000_u64);
        let thuong_hieu = ct["tang_con"]["thuong_hieu"].as_array().unwrap();
        assert!(
            thuong_hieu
                .iter()
                .any(|b| b["ten"] == "Moes" && b["so_mau"] == 25_usize)
        );
        let dac_diem = ct["tang_con"]["dac_diem"].as_array().unwrap();
        assert!(!dac_diem.is_empty());
        assert!(
            dac_diem
                .iter()
                .any(|d| d["ten"] == "zigbee" && d["so_mau"] == 26_usize)
        );
        assert!(
            dac_diem
                .iter()
                .any(|d| d["ten"] == "wifi" && d["so_mau"] == 24_usize)
        );
        let samples = ct["mau_tieu_bieu"].as_array().unwrap();
        assert!(!samples.is_empty() && samples.len() <= MAX_GROUP_SAMPLE_ITEMS);
        assert_eq!(samples.first().unwrap()["gia"], 130_000_u64);
        assert_eq!(samples.last().unwrap()["gia"], 3_099_000_u64);

        // 3. kho_tim(nhom="Ổ cắm"): đúng tong_so + không lẫn gateway/phụ kiện
        let oc_raw = execute_index_tool(TOOL_TIM, &json!({ "nhom": "Ổ cắm" }), &indexes);
        assert!(oc_raw.chars().count() <= MAX_KB_TOOL_RESULT_CHARS);
        let oc: Value = serde_json::from_str(&oc_raw).unwrap();
        assert_eq!(oc["tong_so"], 5_usize);
        assert_eq!(oc["co_gia"], 0_usize);
        assert!(oc["gia_min"].is_null());
        assert!(oc["gia_max"].is_null());
        assert!(oc["gia_trung_vi"].is_null());
        let oc_items = oc["san_pham"].as_array().unwrap();
        assert_eq!(oc_items.len(), 5_usize);
        for item in oc_items {
            let id_lower = item["id"].as_str().unwrap().to_lowercase();
            let ten_lower = item["ten"].as_str().unwrap().to_lowercase();
            assert!(!id_lower.contains("gateway"));
            assert!(!ten_lower.contains("gateway"));
            assert_ne!(item["gia"].as_u64(), Some(650_000_u64));
        }

        // 4. kho_tim(nhom="Ổ cắm", gia_den=500000, sap_xep="gia_tang")
        let oc_cheap_raw = execute_index_tool(
            TOOL_TIM,
            &json!({ "nhom": "Ổ cắm", "gia_den": 500_000_u64, "sap_xep": "gia_tang" }),
            &indexes,
        );
        assert!(oc_cheap_raw.chars().count() <= MAX_KB_TOOL_RESULT_CHARS);
        let oc_cheap: Value = serde_json::from_str(&oc_cheap_raw).unwrap();
        let cheap_items = oc_cheap["san_pham"].as_array().unwrap();
        let mut prev_price = 0_u64;
        for item in cheap_items {
            let price = item["gia"].as_u64().unwrap();
            assert!(price <= 500_000_u64);
            assert!(price >= prev_price);
            prev_price = price;
        }

        let ct_cheap_raw = execute_index_tool(
            TOOL_TIM,
            &json!({ "nhom": "Công tắc", "gia_den": 500_000_u64, "sap_xep": "gia_tang" }),
            &indexes,
        );
        assert!(ct_cheap_raw.chars().count() <= MAX_KB_TOOL_RESULT_CHARS);
        let ct_cheap: Value = serde_json::from_str(&ct_cheap_raw).unwrap();
        assert_eq!(ct_cheap["tong_so"], 16_usize);
        assert_eq!(ct_cheap["gia_min"], 130_000_u64);
        assert_eq!(ct_cheap["gia_max"], 500_000_u64);
        assert_eq!(ct_cheap["gia_trung_vi"], 417_000_u64);
        let ct_cheap_items = ct_cheap["san_pham"].as_array().unwrap();
        assert!(!ct_cheap_items.is_empty());
        let mut ct_prev_price = 0_u64;
        for item in ct_cheap_items {
            let price = item["gia"].as_u64().unwrap();
            assert!(price <= 500_000_u64);
            assert!(price >= ct_prev_price);
            ct_prev_price = price;
        }

        // 5. kho_tim(tu_khoa="zigbee 2 nút")
        let zig_raw =
            execute_index_tool(TOOL_TIM, &json!({ "tu_khoa": "zigbee 2 nút" }), &indexes);
        assert!(zig_raw.chars().count() <= MAX_KB_TOOL_RESULT_CHARS);
        let zig: Value = serde_json::from_str(&zig_raw).unwrap();
        assert_eq!(zig["tong_so"], 6_usize);

        let zig_ct_raw = execute_index_tool(
            TOOL_TIM,
            &json!({ "nhom": "Công tắc", "tu_khoa": "zigbee 2 nút" }),
            &indexes,
        );
        assert!(zig_ct_raw.chars().count() <= MAX_KB_TOOL_RESULT_CHARS);
        let zig_ct: Value = serde_json::from_str(&zig_ct_raw).unwrap();
        assert_eq!(zig_ct["tong_so"], 6_usize);
        for item in zig_ct["san_pham"].as_array().unwrap() {
            let folded = fold_search_text(item["ten"].as_str().unwrap());
            assert!(folded.contains("zigbee"));
            assert!(folded.contains("2"));
            assert!(folded.contains("nut"));
        }

        // 6. kho_tim giới hạn kẹp 20 & phân trang + trung vị toàn tập
        let p1_raw = execute_index_tool(
            TOOL_TIM,
            &json!({ "nhom": "Công tắc", "gioi_han": 50_u64, "trang": 1_u64 }),
            &indexes,
        );
        assert!(p1_raw.chars().count() <= MAX_KB_TOOL_RESULT_CHARS);
        let p1: Value = serde_json::from_str(&p1_raw).unwrap();
        assert_eq!(p1["gioi_han"], MAX_KB_SEARCH_LIMIT);

        let page1: Value = serde_json::from_str(&execute_index_tool(
            TOOL_TIM,
            &json!({ "nhom": "Công tắc", "gioi_han": 5_u64, "trang": 1_u64 }),
            &indexes,
        ))
        .unwrap();
        let page2: Value = serde_json::from_str(&execute_index_tool(
            TOOL_TIM,
            &json!({ "nhom": "Công tắc", "gioi_han": 5_u64, "trang": 2_u64 }),
            &indexes,
        ))
        .unwrap();
        assert_eq!(page1["tong_so"], page2["tong_so"]);
        assert_eq!(page1["gia_trung_vi"], page2["gia_trung_vi"]);

        // 7. kho_chi_tiet id lạ báo lỗi rõ
        let miss_detail = format_detail_result("url-khong-ton-tai", None);
        assert!(miss_detail.chars().count() <= MAX_KB_TOOL_RESULT_CHARS);
        let miss_val: Value = serde_json::from_str(&miss_detail).unwrap();
        assert_eq!(miss_val["loi"], "khong_tim_thay_san_pham");

        // 8. Lượt 2 (nới lỏng) trên kho đồng nhất 2 mẫu không bị idf=0 xóa sạch khi khớp tiêu đề
        let doc_a = make_doc("s1", "c-small", "Công tắc Zigbee A", "https://shop.example/s1");
        let doc_b = make_doc("s2", "c-small", "Công tắc Wifi B", "https://shop.example/s2");
        let raw_a = "- Tên: Công tắc Zigbee A\n- Giá: 200000 VND\n# Công tắc Zigbee A";
        let raw_b = "- Tên: Công tắc Wifi B\n- Giá: 300000 VND\n# Công tắc Wifi B";
        let e_a = parse_doc_index_entry(&doc_a, raw_a, &[raw_a.to_owned()]);
        let e_b = parse_doc_index_entry(&doc_b, raw_b, &[raw_b.to_owned()]);
        let small_idx = build_category_index("Nhỏ", &[&e_a, &e_b]);
        let small_res: Value = serde_json::from_str(&execute_index_tool(
            TOOL_TIM,
            &json!({ "tu_khoa": "công tắc đặc biệt" }),
            &[("c-small", &small_idx)],
        ))
        .unwrap();
        assert_eq!(small_res["tong_so"], 2_usize);

        // id quá dài vẫn trả JSON hợp lệ
        let long_err_raw = format_invalid_id_error(&"x".repeat(10_000_usize));
        assert!(long_err_raw.chars().count() <= MAX_KB_TOOL_RESULT_CHARS);
        let long_err: Value = serde_json::from_str(&long_err_raw).unwrap();
        assert_eq!(long_err["loi"], "id_khong_hop_le");
    }

    #[test]
    fn test_filter_by_group_excludes_gateway_hub_and_accessories() {
        let specs: Vec<(&str, &str, Option<&str>)> = vec![
            ("oc-1", "Ổ cắm thông minh WiFi 16A Tuya", None),
            ("oc-2", "Bộ ổ cắm âm tường Zigbee", None),
            ("oc-3", "Mặt ổ cắm đôi chuẩn EU", None),
            ("oc-4", "Tuya Ổ cắm kéo dài 4 lỗ", None),
            ("oc-5", "Công tắc ổ cắm đa năng 2 trong 1", None),
            ("gw-1", "Gateway Hub Zigbee Tuya cắm ổ cắm trực tiếp", Some("650000 VND")),
            ("ct-1", "Công tắc thông minh 1 nút WiFi", Some("300000 VND")),
            ("ct-2", "Công tắc thông minh 2 nút Zigbee", Some("350000 VND")),
            ("pk-1", "Đế âm dùng cho công tắc và ổ cắm", Some("50000 VND")),
        ];
        let mut entries: Vec<DocIndexEntry> = Vec::with_capacity(specs.len());
        for (id, title, price) in specs {
            let url = format!("https://shop.example/{id}");
            let doc = make_doc(id, "cat1", title, &url);
            let price_line = match price {
                Some(p) => format!("- Giá: {p}"),
                None => "- Giá: Liên hệ".to_owned(),
            };
            let raw = format!(
                "Nguồn: {url}\n\n- Tên: {title}\n- Mã: {id}\n{price_line}\n- Tình trạng: Còn hàng\nThương hiệu: Tuya\n\nKinh Bắc › Công tắc - Ổ cắm › {title}\n\n# {title}"
            );
            entries.push(parse_doc_index_entry(&doc, &raw, std::slice::from_ref(&raw)));
        }
        let refs: Vec<&DocIndexEntry> = entries.iter().collect();
        let idx = build_category_index("Nhà thông minh", &refs);
        let indexes = [("cat1", &idx)];

        let oc_raw = execute_index_tool(TOOL_TIM, &json!({ "nhom": "Ổ cắm" }), &indexes);
        let oc: Value = serde_json::from_str(&oc_raw).unwrap();
        assert_eq!(oc["tong_so"], 5_usize);
        assert_eq!(oc["co_gia"], 0_usize);
        assert!(oc["gia_min"].is_null());
        let mut oc_ids: Vec<String> = oc["san_pham"]
            .as_array()
            .unwrap()
            .iter()
            .map(|item| item["id"].as_str().unwrap().to_owned())
            .collect();
        oc_ids.sort();
        assert_eq!(
            oc_ids,
            vec!["oc-1", "oc-2", "oc-3", "oc-4", "oc-5"]
        );

        let ct_raw = execute_index_tool(TOOL_TIM, &json!({ "nhom": "Công tắc" }), &indexes);
        let ct: Value = serde_json::from_str(&ct_raw).unwrap();
        let mut ct_ids: Vec<String> = ct["san_pham"]
            .as_array()
            .unwrap()
            .iter()
            .map(|item| item["id"].as_str().unwrap().to_owned())
            .collect();
        ct_ids.sort();
        assert_eq!(ct_ids, vec!["ct-1", "ct-2", "oc-5"]);
    }

    #[test]
    fn test_execute_tim_pagination_no_skipped_ids_when_capped() {
        let mut entries: Vec<DocIndexEntry> = Vec::with_capacity(25_usize);
        let long_desc = "m".repeat(160_usize);
        let long_url_pad = "u".repeat(140_usize);
        for i in 1_usize..=25_usize {
            let id = format!("p{i:02}");
            let title = format!("Công tắc thông minh mẫu {i:02} {long_desc}");
            let url = format!("https://shop.example/{id}/{long_url_pad}");
            let doc = make_doc(&id, "cat1", &title, &url);
            let price = 100_000_u64 + (i as u64) * 10_000_u64;
            let raw = format!(
                "Nguồn: {url}\n\n- Tên: {title}\n- Mã: SKU-{i:02}\n- Giá: {price}\n- Tình trạng: Còn hàng\n\nKinh Bắc › Công tắc › {title}\n\n# {title}"
            );
            entries.push(parse_doc_index_entry(&doc, &raw, std::slice::from_ref(&raw)));
        }
        let refs: Vec<&DocIndexEntry> = entries.iter().collect();
        let idx = build_category_index("Nhà thông minh", &refs);
        let indexes = [("cat1", &idx)];

        let expected_ids: Vec<String> = (1_usize..=25_usize).map(|i| format!("p{i:02}")).collect();

        // Cách A: lặp theo trang = 1, 2, ... cho tới khi con_lai == 0
        let mut ids_by_page: Vec<String> = Vec::new();
        let mut trang = 1_usize;
        loop {
            let raw = execute_index_tool(
                TOOL_TIM,
                &json!({ "gioi_han": 20_u64, "trang": trang }),
                &indexes,
            );
            assert!(raw.chars().count() <= MAX_KB_TOOL_RESULT_CHARS);
            let val: Value = serde_json::from_str(&raw).unwrap();
            let items = val["san_pham"].as_array().unwrap();
            if trang == 1_usize {
                assert!(items.len() < 20_usize);
            }
            assert!(!items.is_empty());
            for item in items {
                ids_by_page.push(item["id"].as_str().unwrap().to_owned());
            }
            if val["con_lai"].as_u64().unwrap() == 0_u64 {
                break;
            }
            trang += 1_usize;
            assert!(trang <= 30_usize);
        }
        assert_eq!(ids_by_page.len(), 25_usize);
        ids_by_page.sort();
        assert_eq!(ids_by_page, expected_ids);

        // Cách B: lặp dùng bat_dau = vi_tri_tiep_theo
        let mut ids_by_cursor: Vec<String> = Vec::new();
        let mut bat_dau = 0_u64;
        let mut steps = 0_usize;
        loop {
            let raw = execute_index_tool(
                TOOL_TIM,
                &json!({ "gioi_han": 20_u64, "bat_dau": bat_dau }),
                &indexes,
            );
            assert!(raw.chars().count() <= MAX_KB_TOOL_RESULT_CHARS);
            let val: Value = serde_json::from_str(&raw).unwrap();
            let items = val["san_pham"].as_array().unwrap();
            assert!(!items.is_empty());
            for item in items {
                ids_by_cursor.push(item["id"].as_str().unwrap().to_owned());
            }
            if val["con_lai"].as_u64().unwrap() == 0_u64 {
                assert!(val.get("vi_tri_tiep_theo").is_none());
                break;
            }
            bat_dau = val["vi_tri_tiep_theo"].as_u64().unwrap();
            steps += 1_usize;
            assert!(steps <= 30_usize);
        }
        assert_eq!(ids_by_cursor.len(), 25_usize);
        ids_by_cursor.sort();
        assert_eq!(ids_by_cursor, expected_ids);
    }

    #[test]
    fn test_muc_luc_reuses_precomputed_subcatalog_from_index() {
        let mut entries: Vec<DocIndexEntry> = Vec::new();
        for i in 1_usize..=6_usize {
            let id = format!("ct-{i}");
            let title = format!("Công tắc thông minh nút cơ {i}");
            let url = format!("https://shop.example/{id}");
            let doc = make_doc(&id, "cat1", &title, &url);
            let price = 200_000_u64 + (i as u64) * 20_000_u64;
            let raw = format!(
                "Nguồn: {url}\n\n- Tên: {title}\n- Mã: {id}\n- Giá: {price}\n- Tình trạng: Còn hàng\nThương hiệu: Moes\n\nKinh Bắc › Công tắc - Ổ cắm › {title}\n\n# {title}"
            );
            entries.push(parse_doc_index_entry(&doc, &raw, std::slice::from_ref(&raw)));
        }
        for i in 1_usize..=4_usize {
            let id = format!("oc-{i}");
            let title = format!("Ổ cắm thông minh WiFi {i}");
            let url = format!("https://shop.example/{id}");
            let doc = make_doc(&id, "cat1", &title, &url);
            let price = 150_000_u64 + (i as u64) * 20_000_u64;
            let raw = format!(
                "Nguồn: {url}\n\n- Tên: {title}\n- Mã: {id}\n- Giá: {price}\n- Tình trạng: Còn hàng\nThương hiệu: Tuya\n\nKinh Bắc › Công tắc - Ổ cắm › {title}\n\n# {title}"
            );
            entries.push(parse_doc_index_entry(&doc, &raw, std::slice::from_ref(&raw)));
        }

        let refs: Vec<&DocIndexEntry> = entries.iter().collect();
        let mut idx = build_category_index("Nhà thông minh", &refs);
        idx.precomputed_subcatalogs
            .get_mut("cong tac")
            .unwrap()
            .subcatalog
            .thuong_hieu
            .push(SubgroupStat {
                ten: "__SENTINEL_MUC_LUC__".to_owned(),
                so_mau: 77_usize,
                gia_min: None,
                gia_max: None,
            });

        let raw = execute_index_tool(TOOL_MUC_LUC, &json!({ "nhom": "Công tắc" }), &[("cat1", &idx)]);
        let val: Value = serde_json::from_str(&raw).unwrap();
        assert_eq!(val["so_mau"], 6_usize);
        let brands = val["tang_con"]["thuong_hieu"].as_array().unwrap();
        assert!(
            brands
                .iter()
                .any(|b| b["ten"] == "__SENTINEL_MUC_LUC__" && b["so_mau"] == 77_usize)
        );
    }

    #[test]
    fn test_filter_by_group_returns_empty_when_compound_group_has_only_gateway() {
        let specs: Vec<(&str, &str, &str)> = vec![
            ("gw-1", "Gateway Hub Zigbee Tuya cắm ổ cắm trực tiếp", "650000 VND"),
            ("pk-1", "Đế âm dùng cho công tắc và ổ cắm", "50000 VND"),
        ];
        let mut entries: Vec<DocIndexEntry> = Vec::with_capacity(specs.len());
        for (id, title, price) in specs {
            let url = format!("https://shop.example/{id}");
            let doc = make_doc(id, "cat1", title, &url);
            let raw = format!(
                "Nguồn: {url}\n\n- Tên: {title}\n- Mã: {id}\n- Giá: {price}\n- Tình trạng: Còn hàng\nThương hiệu: Tuya\n\nKinh Bắc › Công tắc - Ổ cắm › {title}\n\n# {title}"
            );
            entries.push(parse_doc_index_entry(&doc, &raw, std::slice::from_ref(&raw)));
        }
        let refs: Vec<&DocIndexEntry> = entries.iter().collect();
        let idx = build_category_index("Nhà thông minh", &refs);
        let indexes = [("cat1", &idx)];

        for nhom in ["Ổ cắm", "Công tắc"] {
            let res_raw = execute_index_tool(TOOL_TIM, &json!({ "nhom": nhom }), &indexes);
            let res: Value = serde_json::from_str(&res_raw).unwrap();
            assert_eq!(res["tong_so"], 0_usize);
            assert!(res["san_pham"].as_array().unwrap().is_empty());
        }
    }

    #[test]
    fn test_muc_luc_merges_precomputed_subcatalog_across_two_indexes() {
        let build_idx = |cat_id: &str, specs: &[(&str, &str, &str, u64)]| -> CategoryIndex {
            let mut entries: Vec<DocIndexEntry> = Vec::with_capacity(specs.len());
            for &(id, title, brand, price) in specs {
                let url = format!("https://shop.example/{id}");
                let doc = make_doc(id, cat_id, title, &url);
                let raw = format!(
                    "Nguồn: {url}\n\n- Tên: {title}\n- Mã: {id}\n- Giá: {price}\n- Tình trạng: Còn hàng\nThương hiệu: {brand}\n\nKinh Bắc › Công tắc › {title}\n\n# {title}"
                );
                entries.push(parse_doc_index_entry(&doc, &raw, std::slice::from_ref(&raw)));
            }
            let refs: Vec<&DocIndexEntry> = entries.iter().collect();
            build_category_index(cat_id, &refs)
        };

        let mut idx1 = build_idx(
            "cat1",
            &[
                ("c1-1", "Moes Zigbee 1 nút", "Moes", 200_000_u64),
                ("c1-2", "Moes WiFi 1 nút", "Moes", 220_000_u64),
                ("c1-3", "Tuya Zigbee 2 nút", "Tuya", 260_000_u64),
            ],
        );
        let idx2 = build_idx(
            "cat2",
            &[
                ("c2-1", "Tuya WiFi 2 nút", "Tuya", 280_000_u64),
                ("c2-2", "Aqara Zigbee 3 nút", "Aqara", 350_000_u64),
                ("c2-3", "Moes WiFi 3 nút", "Moes", 300_000_u64),
            ],
        );

        let raw = execute_index_tool(
            TOOL_MUC_LUC,
            &json!({ "nhom": "Công tắc" }),
            &[("cat1", &idx1), ("cat2", &idx2)],
        );
        let val: Value = serde_json::from_str(&raw).unwrap();
        assert_eq!(val["so_mau"], 6_usize);
        let brands = val["tang_con"]["thuong_hieu"].as_array().unwrap();
        assert!(brands.iter().any(|b| {
            b["ten"] == "Moes"
                && b["so_mau"] == 3_usize
                && b["gia_min"] == 200_000_u64
                && b["gia_max"] == 300_000_u64
        }));
        let features = val["tang_con"]["dac_diem"].as_array().unwrap();
        assert!(
            features
                .iter()
                .any(|f| f["ten"] == "zigbee" && f["so_mau"] == 3_usize)
        );
        assert!(
            features
                .iter()
                .any(|f| f["ten"] == "wifi" && f["so_mau"] == 3_usize)
        );

        idx1.precomputed_subcatalogs
            .get_mut("cong tac")
            .unwrap()
            .stats
            .brands
            .insert(
                "__sentinel_multi__".to_owned(),
                SubcatalogTermStat {
                    display: "__SENTINEL_MULTI__".to_owned(),
                    word_count: 1_usize,
                    doc_indices: vec![0_usize, 1_usize],
                    gia_min: Some(111_000_u64),
                    gia_max: Some(222_000_u64),
                },
            );

        let sentinel_raw = execute_index_tool(
            TOOL_MUC_LUC,
            &json!({ "nhom": "Công tắc" }),
            &[("cat1", &idx1), ("cat2", &idx2)],
        );
        let sentinel_val: Value = serde_json::from_str(&sentinel_raw).unwrap();
        let sentinel_brands = sentinel_val["tang_con"]["thuong_hieu"].as_array().unwrap();
        assert!(sentinel_brands.iter().any(|b| {
            b["ten"] == "__SENTINEL_MULTI__"
                && b["so_mau"] == 2_usize
                && b["gia_min"] == 111_000_u64
                && b["gia_max"] == 222_000_u64
        }));
    }

    #[test]
    fn test_muc_luc_merges_precomputed_shared_segment_across_two_indexes() {
        let build_idx = |cat_id: &str, specs: &[(&str, &str, &str, &str, u64)]| -> CategoryIndex {
            let mut entries: Vec<DocIndexEntry> = Vec::with_capacity(specs.len());
            for &(group_label, id, title, brand, price) in specs {
                let url = format!("https://shop.example/{id}");
                let doc = make_doc(id, cat_id, title, &url);
                let raw = format!(
                    "Nguồn: {url}\n\n- Tên: {title}\n- Mã: {id}\n- Giá: {price}\n- Tình trạng: Còn hàng\nThương hiệu: {brand}\n\nKinh Bắc › {group_label} › {title}\n\n# {title}"
                );
                entries.push(parse_doc_index_entry(&doc, &raw, std::slice::from_ref(&raw)));
            }
            let refs: Vec<&DocIndexEntry> = entries.iter().collect();
            build_category_index(cat_id, &refs)
        };

        let mut idx1 = build_idx(
            "cat1",
            &[
                ("Công tắc - Ổ cắm", "c1-1", "Công tắc Moes Zigbee 1 nút", "Moes", 200_000_u64),
                ("Công tắc - Ổ cắm", "c1-2", "Công tắc Tuya WiFi 1 nút", "Tuya", 220_000_u64),
                ("Công tắc - Ổ cắm", "c1-oc", "Ổ cắm WiFi 1 lỗ", "Moes", 150_000_u64),
                ("Công tắc - Đèn", "c1-3", "Công tắc Moes WiFi 2 nút", "Moes", 260_000_u64),
                ("Công tắc - Đèn", "c1-4", "Công tắc Aqara Zigbee 2 nút", "Aqara", 350_000_u64),
                ("Công tắc - Đèn", "c1-den", "Đèn LED âm trần", "Tuya", 180_000_u64),
            ],
        );
        let idx2 = build_idx(
            "cat2",
            &[
                ("Công tắc - Phụ kiện", "c2-1", "Công tắc Tuya Zigbee 3 nút", "Tuya", 280_000_u64),
                ("Công tắc - Phụ kiện", "c2-2", "Công tắc Moes WiFi 3 nút", "Moes", 300_000_u64),
                ("Công tắc - Phụ kiện", "c2-pk", "Mặt che tường", "Aqara", 90_000_u64),
            ],
        );

        assert_eq!(
            idx1.precomputed_subcatalogs
                .get("cong tac")
                .unwrap()
                .entry_indices
                .len(),
            4_usize
        );
        assert_eq!(
            idx2.precomputed_subcatalogs
                .get("cong tac")
                .unwrap()
                .entry_indices
                .len(),
            2_usize
        );

        let raw = execute_index_tool(
            TOOL_MUC_LUC,
            &json!({ "nhom": "Công tắc" }),
            &[("cat1", &idx1), ("cat2", &idx2)],
        );
        let val: Value = serde_json::from_str(&raw).unwrap();
        assert_eq!(val["so_mau"], 6_usize);
        let brands = val["tang_con"]["thuong_hieu"].as_array().unwrap();
        assert!(brands.iter().any(|b| {
            b["ten"] == "Moes"
                && b["so_mau"] == 3_usize
                && b["gia_min"] == 200_000_u64
                && b["gia_max"] == 300_000_u64
        }));

        idx1.precomputed_subcatalogs
            .get_mut("cong tac")
            .unwrap()
            .stats
            .brands
            .insert(
                "__sentinel_seg_multi__".to_owned(),
                SubcatalogTermStat {
                    display: "__SENTINEL_SEG_MULTI__".to_owned(),
                    word_count: 1_usize,
                    doc_indices: vec![0_usize, 1_usize],
                    gia_min: Some(111_000_u64),
                    gia_max: Some(222_000_u64),
                },
            );

        let sentinel_raw = execute_index_tool(
            TOOL_MUC_LUC,
            &json!({ "nhom": "Công tắc" }),
            &[("cat1", &idx1), ("cat2", &idx2)],
        );
        let sentinel_val: Value = serde_json::from_str(&sentinel_raw).unwrap();
        let sentinel_brands = sentinel_val["tang_con"]["thuong_hieu"].as_array().unwrap();
        assert!(sentinel_brands.iter().any(|b| {
            b["ten"] == "__SENTINEL_SEG_MULTI__"
                && b["so_mau"] == 2_usize
                && b["gia_min"] == 111_000_u64
                && b["gia_max"] == 222_000_u64
        }));
    }
}
