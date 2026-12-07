//! Kho dữ liệu kiến thức theo phạm trù (`dir/ai_kb/`) dùng cho nối đất AI tự trả lời (P2a).
use std::{
    collections::{HashMap, HashSet},
    fs,
    path::{Path, PathBuf},
    sync::Mutex,
};
use serde::{Deserialize, Serialize};
use crate::{
    auth,
    storage::{private_dir, write_private_atomic},
    store::fold_search_text,
};

pub const MAX_CATEGORIES: usize = 32;
pub const MAX_DOCS_PER_CATEGORY: usize = 50;
pub const MAX_DOC_BYTES: usize = 256 * 1024;
pub const MAX_TOTAL_KB_BYTES: usize = 8 * 1024 * 1024;
pub const CHUNK_MAX_CHARS: usize = 600;
pub const CHUNK_OVERLAP_CHARS: usize = 80;
pub const MAX_CHUNKS_RETURNED: usize = 4;
pub const DEFAULT_MIN_CONFIDENCE: f64 = 0.25_f64;

const STOP_WORDS: &[&str] = &[
    "la", "va", "cua", "cho", "voi", "co", "khong", "em", "anh", "chi", "minh", "toi", "ban",
    "oi", "nha", "nhe", "xin", "chao", "alo", "thi", "ma", "di", "ve", "den", "tai", "tu",
    "trong", "nay", "kia", "do", "ay", "duoc", "roi", "nua", "the", "is", "are", "to", "of",
    "in", "on", "for", "and", "or", "hi", "hello",
];

fn valid_id(id: &str) -> bool {
    let bytes = id.as_bytes();
    !bytes.is_empty()
        && bytes.len() <= 64
        && (bytes[0].is_ascii_lowercase() || bytes[0].is_ascii_digit())
        && bytes
            .iter()
            .all(|&b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_')
}

pub fn valid_category_id(id: &str) -> bool {
    valid_id(id)
}

pub fn valid_doc_id(id: &str) -> bool {
    valid_id(id)
}

pub fn slugify_category_id(label: &str) -> String {
    let folded = fold_search_text(label);
    let mut slug = String::new();
    let mut prev_dash = true;
    for c in folded.chars() {
        if c.is_ascii_lowercase() || c.is_ascii_digit() {
            slug.push(c);
            prev_dash = false;
        } else if !prev_dash {
            slug.push('-');
            prev_dash = true;
        }
    }
    while slug.ends_with('-') {
        slug.pop();
    }
    if slug.len() > 48 {
        slug.truncate(48);
        while slug.ends_with('-') {
            slug.pop();
        }
    }
    if slug.is_empty() {
        let tok = auth::random_token().unwrap_or_else(|_| "kb000000".to_owned());
        let hex: String = tok.bytes().take(8).map(|b| format!("{b:02x}")).collect();
        return format!("cat-{hex}");
    }
    slug
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Category {
    pub id: String,
    pub label: String,
    pub cong_khai: bool,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub created_at: u64,
    #[serde(default)]
    pub updated_at: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DocMeta {
    pub id: String,
    pub category_id: String,
    pub filename: String,
    pub size_bytes: usize,
    pub chunk_count: usize,
    pub uploaded_at: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RetrievedChunk {
    pub category_id: String,
    pub category_label: String,
    pub doc_id: String,
    pub filename: String,
    pub chunk_index: usize,
    pub text: String,
    pub score: f64,
    pub matched_keywords: Vec<String>,
}

fn default_reason() -> &'static str {
    ""
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RetrievalResult {
    pub grounded: bool,
    pub confidence: f64,
    pub routed_category_id: Option<String>,
    pub routed_category_label: Option<String>,
    pub chunks: Vec<RetrievedChunk>,
    #[serde(skip_deserializing, default = "default_reason")]
    pub reason: &'static str,
}

fn is_markdown_heading(line: &str) -> bool {
    let trimmed = line.trim_start();
    let hashes = trimmed.bytes().take_while(|&b| b == b'#').count();
    (1..=6).contains(&hashes) && trimmed.as_bytes().get(hashes) == Some(&b' ')
}

pub fn split_chunks(text: &str) -> Vec<String> {
    let normalized = text.replace("\r\n", "\n").replace('\r', "\n");
    let mut paragraphs: Vec<String> = Vec::new();
    let mut buf = String::new();

    for line in normalized.lines() {
        if line.trim().is_empty() {
            let trimmed = buf.trim();
            if !trimmed.is_empty() {
                paragraphs.push(trimmed.to_owned());
            }
            buf.clear();
            continue;
        }
        if is_markdown_heading(line) {
            let trimmed = buf.trim();
            if !trimmed.is_empty() {
                paragraphs.push(trimmed.to_owned());
            }
            buf.clear();
            buf.push_str(line.trim());
            continue;
        }
        if !buf.is_empty() {
            buf.push('\n');
        }
        buf.push_str(line);
    }
    let tail = buf.trim();
    if !tail.is_empty() {
        paragraphs.push(tail.to_owned());
    }

    let mut chunks: Vec<String> = Vec::new();
    let mut cur = String::new();
    let mut cur_chars: usize = 0;

    for para in paragraphs {
        let para_chars = para.chars().count();
        if para_chars > CHUNK_MAX_CHARS {
            if !cur.is_empty() {
                chunks.push(cur.clone());
                cur.clear();
                cur_chars = 0;
            }
            let indices: Vec<usize> = para.char_indices().map(|(i, _)| i).collect();
            let total_chars = indices.len();
            let step = CHUNK_MAX_CHARS.saturating_sub(CHUNK_OVERLAP_CHARS).max(1);
            let mut char_start: usize = 0;
            while char_start < total_chars {
                let char_end = (char_start + CHUNK_MAX_CHARS).min(total_chars);
                let byte_start = indices[char_start];
                let byte_end = if char_end < total_chars {
                    indices[char_end]
                } else {
                    para.len()
                };
                let slice = para[byte_start..byte_end].trim();
                if !slice.is_empty() {
                    chunks.push(slice.to_owned());
                }
                if char_end >= total_chars {
                    break;
                }
                char_start += step;
            }
        } else if cur.is_empty() {
            cur = para;
            cur_chars = para_chars;
        } else if cur_chars + 2 + para_chars <= CHUNK_MAX_CHARS {
            cur.push_str("\n\n");
            cur.push_str(&para);
            cur_chars += 2 + para_chars;
        } else {
            chunks.push(cur);
            cur = para;
            cur_chars = para_chars;
        }
    }
    if !cur.is_empty() {
        chunks.push(cur);
    }
    chunks
}

fn sanitize_filename(raw: &str) -> String {
    let base: String = raw
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or("")
        .chars()
        .filter(|c| !c.is_control() && *c != '/' && *c != '\\')
        .collect();
    let trimmed = base.trim();
    if trimmed.chars().count() <= 120 {
        return trimmed.to_owned();
    }
    if let Some((stem, ext)) = trimmed.rsplit_once('.') {
        let ext_chars = ext.chars().count() + 1;
        if ext_chars < 120 {
            let keep = 120 - ext_chars;
            let short_stem: String = stem.chars().take(keep).collect();
            return format!("{short_stem}.{ext}");
        }
    }
    trimmed.chars().take(120).collect()
}

fn tokenize(text: &str) -> Vec<String> {
    let folded = fold_search_text(text);
    folded
        .split(|c: char| !c.is_alphanumeric())
        .filter(|tok| tok.chars().count() >= 2 && !STOP_WORDS.contains(tok))
        .map(str::to_owned)
        .collect()
}

struct KbState {
    categories: Vec<Category>,
    docs: HashMap<String, Vec<DocMeta>>,
    chunks: HashMap<(String, String), Vec<String>>,
}

pub struct KbStore {
    kb_dir: PathBuf,
    state: Mutex<KbState>,
}

impl KbStore {
    pub fn new(dir: &Path) -> Self {
        let kb_dir = dir.join("ai_kb");
        let categories = load_categories(&kb_dir.join("categories.json"));
        let mut docs: HashMap<String, Vec<DocMeta>> = HashMap::new();
        let mut chunks: HashMap<(String, String), Vec<String>> = HashMap::new();
        for cat in &categories {
            if !valid_category_id(&cat.id) {
                continue;
            }
            let cat_dir = kb_dir.join(&cat.id);
            let cat_docs = load_docs(&cat_dir.join("docs.json"));
            for d in &cat_docs {
                if !valid_doc_id(&d.id) {
                    continue;
                }
                let txt_path = cat_dir.join(format!("{}.txt", d.id));
                if let Ok(raw) = fs::read_to_string(&txt_path) {
                    chunks.insert((cat.id.clone(), d.id.clone()), split_chunks(&raw));
                }
            }
            docs.insert(cat.id.clone(), cat_docs);
        }
        Self {
            kb_dir,
            state: Mutex::new(KbState {
                categories,
                docs,
                chunks,
            }),
        }
    }

    pub fn list_categories(&self) -> Vec<Category> {
        self.state.lock().unwrap().categories.clone()
    }

    pub fn get_category(&self, id: &str) -> Option<Category> {
        if !valid_category_id(id) {
            return None;
        }
        self.state
            .lock()
            .unwrap()
            .categories
            .iter()
            .find(|c| c.id == id)
            .cloned()
    }

    pub fn is_public_category(&self, id: &str) -> bool {
        self.get_category(id).is_some_and(|c| c.cong_khai)
    }

    pub fn category_stats(&self, cat_id: &str) -> (usize, usize) {
        let guard = self.state.lock().unwrap();
        let Some(list) = guard.docs.get(cat_id) else {
            return (0, 0);
        };
        let count = list.len();
        let bytes: usize = list.iter().map(|d| d.size_bytes).sum();
        (count, bytes)
    }

    pub fn create_category(
        &self,
        label: &str,
        cong_khai: bool,
        description: &str,
        requested_id: Option<&str>,
    ) -> Result<Category, &'static str> {
        let clean_label: String = label
            .chars()
            .filter(|c| !c.is_control())
            .collect::<String>()
            .trim()
            .chars()
            .take(80)
            .collect();
        if clean_label.is_empty() {
            return Err("ten_pham_tru_khong_hop_le");
        }
        let clean_desc: String = description
            .chars()
            .filter(|c| !c.is_control() || *c == '\n')
            .collect::<String>()
            .trim()
            .chars()
            .take(300)
            .collect();

        let mut guard = self.state.lock().unwrap();
        if guard.categories.len() >= MAX_CATEGORIES {
            return Err("qua_nhieu_pham_tru");
        }

        let id = match requested_id.map(str::trim).filter(|s| !s.is_empty()) {
            Some(req) => {
                if !valid_category_id(req) {
                    return Err("pham_tru_id_khong_hop_le");
                }
                if guard.categories.iter().any(|c| c.id == req) {
                    return Err("pham_tru_da_ton_tai");
                }
                req.to_owned()
            }
            None => {
                let base = slugify_category_id(&clean_label);
                if !guard.categories.iter().any(|c| c.id == base) {
                    base
                } else {
                    let mut chosen = String::new();
                    for idx in 2_usize..=200_usize {
                        let suffix = format!("-{idx}");
                        let max_prefix = 64_usize.saturating_sub(suffix.len());
                        let prefix: String = base.chars().take(max_prefix).collect();
                        let cand = format!("{prefix}{suffix}");
                        if !guard.categories.iter().any(|c| c.id == cand) {
                            chosen = cand;
                            break;
                        }
                    }
                    if chosen.is_empty() {
                        return Err("pham_tru_da_ton_tai");
                    }
                    chosen
                }
            }
        };

        let now = auth::now() as u64;
        let cat = Category {
            id: id.clone(),
            label: clean_label,
            cong_khai,
            description: clean_desc,
            created_at: now,
            updated_at: now,
        };

        let cat_dir = self.kb_dir.join(&id);
        private_dir(&self.kb_dir).map_err(|_| "khong_luu_duoc_kb")?;
        private_dir(&cat_dir).map_err(|_| "khong_luu_duoc_kb")?;
        write_private_atomic(&cat_dir.join("docs.json"), b"[]").map_err(|_| "khong_luu_duoc_kb")?;

        let mut next_cats = guard.categories.clone();
        next_cats.push(cat.clone());
        let bytes = serde_json::to_vec_pretty(&next_cats).map_err(|_| "khong_luu_duoc_kb")?;
        write_private_atomic(&self.kb_dir.join("categories.json"), &bytes)
            .map_err(|_| "khong_luu_duoc_kb")?;

        guard.categories = next_cats;
        guard.docs.insert(id, Vec::new());
        Ok(cat)
    }

    pub fn update_category(
        &self,
        id: &str,
        label: Option<&str>,
        cong_khai: Option<bool>,
        description: Option<&str>,
    ) -> Result<Category, &'static str> {
        if !valid_category_id(id) {
            return Err("khong_tim_thay");
        }
        let mut guard = self.state.lock().unwrap();
        let Some(idx) = guard.categories.iter().position(|c| c.id == id) else {
            return Err("khong_tim_thay");
        };
        let mut next_cats = guard.categories.clone();
        let cat = &mut next_cats[idx];
        if let Some(raw_label) = label {
            let clean_label: String = raw_label
                .chars()
                .filter(|c| !c.is_control())
                .collect::<String>()
                .trim()
                .chars()
                .take(80)
                .collect();
            if clean_label.is_empty() {
                return Err("ten_pham_tru_khong_hop_le");
            }
            cat.label = clean_label;
        }
        if let Some(pub_flag) = cong_khai {
            cat.cong_khai = pub_flag;
        }
        if let Some(raw_desc) = description {
            cat.description = raw_desc
                .chars()
                .filter(|c| !c.is_control() || *c == '\n')
                .collect::<String>()
                .trim()
                .chars()
                .take(300)
                .collect();
        }
        cat.updated_at = auth::now() as u64;
        let updated = cat.clone();

        private_dir(&self.kb_dir).map_err(|_| "khong_luu_duoc_kb")?;
        let bytes = serde_json::to_vec_pretty(&next_cats).map_err(|_| "khong_luu_duoc_kb")?;
        write_private_atomic(&self.kb_dir.join("categories.json"), &bytes)
            .map_err(|_| "khong_luu_duoc_kb")?;
        guard.categories = next_cats;
        Ok(updated)
    }

    pub fn delete_category(&self, id: &str) -> Result<(), &'static str> {
        if !valid_category_id(id) {
            return Err("khong_tim_thay");
        }
        let mut guard = self.state.lock().unwrap();
        let Some(idx) = guard.categories.iter().position(|c| c.id == id) else {
            return Err("khong_tim_thay");
        };
        let mut next_cats = guard.categories.clone();
        next_cats.remove(idx);

        private_dir(&self.kb_dir).map_err(|_| "khong_luu_duoc_kb")?;
        let bytes = serde_json::to_vec_pretty(&next_cats).map_err(|_| "khong_luu_duoc_kb")?;
        write_private_atomic(&self.kb_dir.join("categories.json"), &bytes)
            .map_err(|_| "khong_luu_duoc_kb")?;

        guard.categories = next_cats;
        guard.docs.remove(id);
        guard.chunks.retain(|(cid, _), _| cid != id);
        let _ = fs::remove_dir_all(self.kb_dir.join(id));
        Ok(())
    }

    pub fn list_docs(&self, cat_id: &str) -> Result<Vec<DocMeta>, &'static str> {
        if !valid_category_id(cat_id) {
            return Err("khong_tim_thay");
        }
        let guard = self.state.lock().unwrap();
        if !guard.categories.iter().any(|c| c.id == cat_id) {
            return Err("khong_tim_thay");
        }
        Ok(guard.docs.get(cat_id).cloned().unwrap_or_default())
    }

    pub fn add_doc(
        &self,
        cat_id: &str,
        filename: &str,
        bytes: &[u8],
    ) -> Result<DocMeta, &'static str> {
        if !valid_category_id(cat_id) {
            return Err("khong_tim_thay");
        }
        let clean_name = sanitize_filename(filename);
        let lower = clean_name.to_ascii_lowercase();
        if clean_name.is_empty()
            || !(lower.ends_with(".txt") || lower.ends_with(".md"))
            || lower == ".txt"
            || lower == ".md"
        {
            return Err("dinh_dang_khong_ho_tro");
        }
        if bytes.len() > MAX_DOC_BYTES {
            return Err("tai_lieu_qua_lon");
        }
        if bytes.contains(&0_u8) {
            return Err("tai_lieu_khong_phai_van_ban");
        }
        let text = std::str::from_utf8(bytes).map_err(|_| "tai_lieu_khong_phai_van_ban")?;
        if text.trim().is_empty() {
            return Err("tai_lieu_rong");
        }

        let mut guard = self.state.lock().unwrap();
        if !guard.categories.iter().any(|c| c.id == cat_id) {
            return Err("khong_tim_thay");
        }
        let total_bytes: usize = guard
            .docs
            .values()
            .flat_map(|v| v.iter())
            .map(|d| d.size_bytes)
            .sum();
        if total_bytes.saturating_add(bytes.len()) > MAX_TOTAL_KB_BYTES {
            return Err("kho_du_lieu_day");
        }
        let existing_docs = guard.docs.get(cat_id).map(Vec::as_slice).unwrap_or(&[]);
        if existing_docs.len() >= MAX_DOCS_PER_CATEGORY {
            return Err("qua_nhieu_tai_lieu");
        }

        let doc_chunks = split_chunks(text);
        if doc_chunks.is_empty() {
            return Err("tai_lieu_rong");
        }

        let mut doc_id = String::new();
        for _ in 0..8 {
            let tok = auth::random_token().map_err(|_| "khong_luu_duoc_kb")?;
            let hex: String = tok.bytes().take(12).map(|b| format!("{b:02x}")).collect();
            let cand = format!("doc-{hex}");
            if valid_doc_id(&cand) && !existing_docs.iter().any(|d| d.id == cand) {
                doc_id = cand;
                break;
            }
        }
        if doc_id.is_empty() {
            return Err("khong_luu_duoc_kb");
        }

        let meta = DocMeta {
            id: doc_id.clone(),
            category_id: cat_id.to_owned(),
            filename: clean_name,
            size_bytes: bytes.len(),
            chunk_count: doc_chunks.len(),
            uploaded_at: auth::now() as u64,
        };

        let cat_dir = self.kb_dir.join(cat_id);
        private_dir(&self.kb_dir).map_err(|_| "khong_luu_duoc_kb")?;
        private_dir(&cat_dir).map_err(|_| "khong_luu_duoc_kb")?;
        write_private_atomic(&cat_dir.join(format!("{doc_id}.txt")), text.as_bytes())
            .map_err(|_| "khong_luu_duoc_kb")?;

        let mut next_docs = existing_docs.to_vec();
        next_docs.push(meta.clone());
        let docs_bytes = serde_json::to_vec_pretty(&next_docs).map_err(|_| "khong_luu_duoc_kb")?;
        write_private_atomic(&cat_dir.join("docs.json"), &docs_bytes)
            .map_err(|_| "khong_luu_duoc_kb")?;

        guard.docs.insert(cat_id.to_owned(), next_docs);
        guard
            .chunks
            .insert((cat_id.to_owned(), doc_id), doc_chunks);
        Ok(meta)
    }

    pub fn delete_doc(&self, cat_id: &str, doc_id: &str) -> Result<(), &'static str> {
        if !valid_category_id(cat_id) || !valid_doc_id(doc_id) {
            return Err("khong_tim_thay");
        }
        let mut guard = self.state.lock().unwrap();
        if !guard.categories.iter().any(|c| c.id == cat_id) {
            return Err("khong_tim_thay");
        }
        let existing_docs = guard.docs.get(cat_id).cloned().unwrap_or_default();
        let Some(pos) = existing_docs.iter().position(|d| d.id == doc_id) else {
            return Err("khong_tim_thay");
        };
        let mut next_docs = existing_docs;
        next_docs.remove(pos);

        let cat_dir = self.kb_dir.join(cat_id);
        private_dir(&cat_dir).map_err(|_| "khong_luu_duoc_kb")?;
        let docs_bytes = serde_json::to_vec_pretty(&next_docs).map_err(|_| "khong_luu_duoc_kb")?;
        write_private_atomic(&cat_dir.join("docs.json"), &docs_bytes)
            .map_err(|_| "khong_luu_duoc_kb")?;

        guard.docs.insert(cat_id.to_owned(), next_docs);
        guard.chunks.remove(&(cat_id.to_owned(), doc_id.to_owned()));
        let _ = fs::remove_file(cat_dir.join(format!("{doc_id}.txt")));
        Ok(())
    }

    pub fn retrieve(
        &self,
        query: &str,
        allowed_category_ids: &[String],
        public_only: bool,
        min_confidence: f64,
    ) -> RetrievalResult {
        let guard = self.state.lock().unwrap();
        let mut seen_cats: HashSet<&str> = HashSet::new();
        let mut eligible_cats: Vec<Category> = Vec::new();
        for cid in allowed_category_ids {
            let trimmed = cid.trim();
            if trimmed.is_empty() || !seen_cats.insert(trimmed) {
                continue;
            }
            if let Some(cat) = guard.categories.iter().find(|c| c.id == trimmed) {
                if public_only && !cat.cong_khai {
                    continue;
                }
                eligible_cats.push(cat.clone());
            }
        }
        if eligible_cats.is_empty() {
            return RetrievalResult {
                grounded: false,
                confidence: 0.0_f64,
                routed_category_id: None,
                routed_category_label: None,
                chunks: Vec::new(),
                reason: "khong_co_pham_tru_hop_le",
            };
        }

        let query_tokens_raw = tokenize(query);
        let mut seen_qt: HashSet<String> = HashSet::new();
        let mut query_tokens: Vec<String> = Vec::new();
        for tok in &query_tokens_raw {
            if seen_qt.insert(tok.clone()) {
                query_tokens.push(tok.clone());
            }
        }
        if query_tokens.is_empty() {
            return RetrievalResult {
                grounded: false,
                confidence: 0.0_f64,
                routed_category_id: None,
                routed_category_label: None,
                chunks: Vec::new(),
                reason: "khong_du_tu_khoa",
            };
        }
        let query_token_set: HashSet<&str> = query_tokens.iter().map(String::as_str).collect();
        let query_bigrams: Vec<(&str, &str)> = query_tokens_raw
            .windows(2)
            .map(|w| (w[0].as_str(), w[1].as_str()))
            .collect();

        let mut best_cat: Option<(Category, Vec<RetrievedChunk>, f64)> = None;

        for cat in eligible_cats {
            let label_tokens: HashSet<String> = tokenize(&cat.label).into_iter().collect();
            let cat_label_matches = query_tokens
                .iter()
                .filter(|qt| label_tokens.contains(qt.as_str()))
                .count();
            let label_bonus = if cat_label_matches > 0 { 0.10_f64 } else { 0.0_f64 };

            let mut cat_chunks: Vec<RetrievedChunk> = Vec::new();
            let cat_docs = guard.docs.get(&cat.id).map(Vec::as_slice).unwrap_or(&[]);
            for doc in cat_docs {
                let doc_chunks = guard
                    .chunks
                    .get(&(cat.id.clone(), doc.id.clone()))
                    .map(Vec::as_slice)
                    .unwrap_or(&[]);
                for (chunk_idx, chunk_text) in doc_chunks.iter().enumerate() {
                    let chunk_tokens = tokenize(chunk_text);
                    if chunk_tokens.is_empty() {
                        continue;
                    }
                    let mut matched_set: HashSet<&str> = HashSet::new();
                    let mut matched_occurrences: usize = 0;
                    for ct in &chunk_tokens {
                        if query_token_set.contains(ct.as_str()) {
                            matched_occurrences += 1;
                            matched_set.insert(ct.as_str());
                        }
                    }
                    let matched_unique = matched_set.len();
                    if matched_unique == 0 {
                        continue;
                    }
                    let matched_keywords: Vec<String> = query_tokens
                        .iter()
                        .filter(|qt| matched_set.contains(qt.as_str()))
                        .cloned()
                        .collect();
                    let max_matched_token_len = matched_keywords
                        .iter()
                        .map(|k| k.chars().count())
                        .max()
                        .unwrap_or(0);
                    let coverage = (matched_unique as f64) / (query_tokens.len() as f64);

                    let eligible = matched_unique >= 1
                        && (query_tokens.len() == 1
                            || matched_unique >= 2
                            || (matched_unique == 1
                                && max_matched_token_len >= 4
                                && coverage >= 0.34_f64));
                    if !eligible {
                        continue;
                    }

                    let matched_bigram = !query_bigrams.is_empty()
                        && chunk_tokens.windows(2).any(|w| {
                            query_bigrams
                                .iter()
                                .any(|&(b0, b1)| w[0] == b0 && w[1] == b1)
                        });
                    let bigram_bonus = if matched_bigram { 0.15_f64 } else { 0.0_f64 };
                    let density = ((matched_occurrences as f64).min(6.0_f64)) / 6.0_f64;
                    let score =
                        (coverage * 0.70_f64 + density * 0.15_f64 + bigram_bonus + label_bonus)
                            .min(1.0_f64);

                    cat_chunks.push(RetrievedChunk {
                        category_id: cat.id.clone(),
                        category_label: cat.label.clone(),
                        doc_id: doc.id.clone(),
                        filename: doc.filename.clone(),
                        chunk_index: chunk_idx,
                        text: chunk_text.clone(),
                        score,
                        matched_keywords,
                    });
                }
            }

            if cat_chunks.is_empty() {
                continue;
            }
            cat_chunks.sort_by(|a, b| {
                b.score
                    .total_cmp(&a.score)
                    .then_with(|| b.matched_keywords.len().cmp(&a.matched_keywords.len()))
                    .then_with(|| a.doc_id.cmp(&b.doc_id))
                    .then_with(|| a.chunk_index.cmp(&b.chunk_index))
            });
            let top_cat_score = cat_chunks[0].score;
            cat_chunks.truncate(MAX_CHUNKS_RETURNED);

            let replace = match &best_cat {
                None => true,
                Some((prev_cat, _, prev_score)) => {
                    top_cat_score > *prev_score
                        || ((top_cat_score - *prev_score).abs() < f64::EPSILON
                            && cat.id < prev_cat.id)
                }
            };
            if replace {
                best_cat = Some((cat, cat_chunks, top_cat_score));
            }
        }

        let Some((routed_cat, chunks, top_score)) = best_cat else {
            return RetrievalResult {
                grounded: false,
                confidence: 0.0_f64,
                routed_category_id: None,
                routed_category_label: None,
                chunks: Vec::new(),
                reason: "khong_co_du_lieu_phu_hop",
            };
        };

        let threshold = if min_confidence.is_finite() {
            min_confidence.clamp(0.15_f64, 0.95_f64)
        } else {
            DEFAULT_MIN_CONFIDENCE
        };
        let grounded = !chunks.is_empty() && top_score >= threshold;
        RetrievalResult {
            grounded,
            confidence: top_score,
            routed_category_id: Some(routed_cat.id),
            routed_category_label: Some(routed_cat.label),
            chunks,
            reason: if grounded { "ok" } else { "do_tin_cay_thap" },
        }
    }
}

fn load_categories(path: &Path) -> Vec<Category> {
    fs::read(path)
        .ok()
        .and_then(|b| serde_json::from_slice::<Vec<Category>>(&b).ok())
        .unwrap_or_default()
}

fn load_docs(path: &Path) -> Vec<DocMeta> {
    fs::read(path)
        .ok()
        .and_then(|b| serde_json::from_slice::<Vec<DocMeta>>(&b).ok())
        .unwrap_or_default()
}
