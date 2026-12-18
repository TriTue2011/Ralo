//! Kho dữ liệu kiến thức theo phạm trù (`dir/ai_kb/`) dùng cho nối đất AI tự trả lời (P2a).
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    fs,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};
use serde::{Deserialize, Serialize};
use crate::{
    ai::mask_key,
    auth, net_guard,
    storage::{private_dir, write_private_atomic},
    store::fold_search_text,
};

use super::{kb_index, kb_tools};

pub const MAX_CATEGORIES: usize = 32;
pub const MAX_DOCS_PER_CATEGORY: usize = 50;
pub const MAX_DOC_BYTES: usize = 256 * 1024;
pub const MAX_TOTAL_KB_BYTES: usize = 8 * 1024 * 1024;
pub const MAX_ONLINE_DOCS_PER_CATEGORY: usize = 1000;
pub const MAX_ONLINE_DOC_BYTES: usize = 512 * 1024;
pub const MAX_ONLINE_TOTAL_BYTES: usize = 32 * 1024 * 1024;
pub const ONLINE_MAX_ERRORS_KEPT: usize = 5;
pub const CHUNK_MAX_CHARS: usize = 600;
pub const CHUNK_OVERLAP_CHARS: usize = 80;
pub const MAX_CHUNKS_RETURNED: usize = 16;
pub const DEFAULT_MIN_CONFIDENCE: f64 = 0.25_f64;

pub(super) const STOP_WORDS: &[&str] = &[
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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum KbSourceKind {
    #[default]
    Upload,
    Mcp,
    Drive,
    Online,
}

impl KbSourceKind {
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "upload" => Some(Self::Upload),
            "mcp" => Some(Self::Mcp),
            "drive" | "google_drive" => Some(Self::Drive),
            "online" => Some(Self::Online),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Upload => "upload",
            Self::Mcp => "mcp",
            Self::Drive => "drive",
            Self::Online => "online",
        }
    }

    pub fn supports_local_upload(self) -> bool {
        matches!(self, Self::Upload)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq, Eq)]
pub struct KbSourceConfig {
    #[serde(default)]
    pub mcp_transport: String,
    #[serde(default)]
    pub mcp_endpoint: String,
    #[serde(default)]
    pub mcp_args: Vec<String>,
    #[serde(default)]
    pub mcp_target: String,
    #[serde(default)]
    pub drive_folder_id: String,
    #[serde(default)]
    pub drive_account_hint: String,
    #[serde(default)]
    pub online_url: String,
    #[serde(default)]
    pub online_auth_type: String,
    #[serde(default)]
    pub online_auth_header: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub online_refresh_time: String,
}

#[derive(Debug, Clone, Default)]
pub struct CategorySourceInput {
    pub source_type: Option<KbSourceKind>,
    pub source_config: Option<KbSourceConfig>,
    pub auth_token: Option<String>,
    pub clear_auth: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Category {
    pub id: String,
    pub label: String,
    pub cong_khai: bool,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub source_type: KbSourceKind,
    #[serde(default)]
    pub source_config: KbSourceConfig,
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
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub source_url: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub title: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq, Eq)]
pub struct OnlinePageCache {
    pub url: String,
    pub doc_id: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub etag: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub last_modified: String,
    #[serde(default)]
    pub updated_at: u64,
}

fn is_zero_u32(v: &u32) -> bool {
    *v == 0_u32
}

fn is_zero_u64(v: &u64) -> bool {
    *v == 0_u64
}

#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq, Eq)]
pub struct OnlineSyncError {
    pub url: String,
    pub message: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub code: String,
    #[serde(default)]
    pub at: u64,
    #[serde(default, skip_serializing_if = "is_zero_u32")]
    pub attempts: u32,
    #[serde(default, skip_serializing_if = "is_zero_u64")]
    pub kept_old_at: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq, Eq)]
pub struct OnlineSyncStatus {
    #[serde(default)]
    pub syncing: bool,
    #[serde(default)]
    pub last_sync_at: u64,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub last_scheduled_date: String,
    #[serde(default)]
    pub page_count: usize,
    #[serde(default)]
    pub unchanged_count: usize,
    #[serde(default)]
    pub removed_count: usize,
    #[serde(default)]
    pub error_count: usize,
    #[serde(default)]
    pub recent_errors: Vec<OnlineSyncError>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub discovery_mode: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct OnlineCategoryState {
    #[serde(default)]
    pub status: OnlineSyncStatus,
    #[serde(default)]
    pub pages: BTreeMap<String, OnlinePageCache>,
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub catalog: Option<String>,
    #[serde(default)]
    pub catalog_only: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary: Option<String>,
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

fn split_overlong_line(
    line: &str,
    max_chars: usize,
    overlap_chars: usize,
    out: &mut Vec<String>,
) {
    let indices: Vec<usize> = line.char_indices().map(|(i, _)| i).collect();
    let total_chars = indices.len();
    let step = max_chars.saturating_sub(overlap_chars).max(1_usize);
    let mut char_start: usize = 0_usize;
    while char_start < total_chars {
        let char_end = (char_start + max_chars).min(total_chars);
        let byte_start = indices[char_start];
        let byte_end = if char_end < total_chars {
            indices[char_end]
        } else {
            line.len()
        };
        let slice = line[byte_start..byte_end].trim();
        if !slice.is_empty() {
            out.push(slice.to_owned());
        }
        if char_end >= total_chars {
            break;
        }
        char_start += step;
    }
}

fn split_oversized_paragraph(para: &str, body_budget: usize, out: &mut Vec<String>) {
    let lines: Vec<&str> = para.lines().collect();
    let is_gfm_table = lines.len() >= 3_usize
        && lines[0_usize].trim_start().starts_with('|')
        && (lines[1_usize].trim_start().starts_with("| ---")
            || lines[1_usize].trim_start().starts_with("|---"));
    if is_gfm_table {
        let table_hdr = format!("{}\n{}", lines[0_usize], lines[1_usize]);
        let hdr_chars = table_hdr.chars().count();
        let all_rows_fit = hdr_chars < body_budget
            && lines[2_usize..]
                .iter()
                .all(|row| hdr_chars + 1_usize + row.chars().count() <= body_budget);
        if all_rows_fit {
            let mut tbl_cur = table_hdr.clone();
            let mut tbl_chars = hdr_chars;
            let mut has_rows = false;
            for row in &lines[2_usize..] {
                let row_chars = row.chars().count();
                if tbl_chars + 1_usize + row_chars <= body_budget {
                    tbl_cur.push('\n');
                    tbl_cur.push_str(row);
                    tbl_chars += 1_usize + row_chars;
                    has_rows = true;
                } else {
                    if has_rows {
                        out.push(tbl_cur);
                    }
                    tbl_cur = format!("{table_hdr}\n{row}");
                    tbl_chars = hdr_chars + 1_usize + row_chars;
                    has_rows = true;
                }
            }
            if has_rows {
                out.push(tbl_cur);
            }
            return;
        }
    }

    let mut line_cur = String::new();
    let mut line_chars_acc: usize = 0_usize;
    for line in lines {
        let lc = line.chars().count();
        if lc > body_budget {
            let trimmed = line_cur.trim();
            if !trimmed.is_empty() {
                out.push(trimmed.to_owned());
            }
            line_cur.clear();
            line_chars_acc = 0_usize;
            split_overlong_line(line, body_budget, CHUNK_OVERLAP_CHARS, out);
        } else if line_cur.is_empty() {
            line_cur.push_str(line);
            line_chars_acc = lc;
        } else if line_chars_acc + 1_usize + lc <= body_budget {
            line_cur.push('\n');
            line_cur.push_str(line);
            line_chars_acc += 1_usize + lc;
        } else {
            let trimmed = line_cur.trim();
            if !trimmed.is_empty() {
                out.push(trimmed.to_owned());
            }
            line_cur = line.to_owned();
            line_chars_acc = lc;
        }
    }
    let tail = line_cur.trim();
    if !tail.is_empty() {
        out.push(tail.to_owned());
    }
}

pub fn split_chunks_with_context(text: &str, title: &str, source_url: &str) -> Vec<String> {
    let title_t = title.trim();
    let url_t = source_url.trim();
    let prefix = if !title_t.is_empty() && !url_t.is_empty() {
        format!("# {title_t}\nNguồn: {url_t}\n\n")
    } else if !title_t.is_empty() {
        format!("# {title_t}\n\n")
    } else if !url_t.is_empty() {
        format!("Nguồn: {url_t}\n\n")
    } else {
        String::new()
    };
    if prefix.is_empty() {
        return split_chunks(text);
    }

    let body_budget: usize = CHUNK_MAX_CHARS
        .saturating_sub(prefix.chars().count())
        .max(320_usize);
    let normalized = text.replace("\r\n", "\n").replace('\r', "\n");
    let mut lines_iter = normalized
        .lines()
        .skip_while(|line| line.trim().is_empty())
        .peekable();
    if lines_iter
        .peek()
        .is_some_and(|first_line| first_line.trim_start().starts_with("Nguồn:"))
    {
        lines_iter.next();
        while lines_iter
            .peek()
            .is_some_and(|next_line| next_line.trim().is_empty())
        {
            lines_iter.next();
        }
    }

    let mut paragraphs: Vec<String> = Vec::new();
    let mut buf = String::new();
    for line in lines_iter {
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

    if !title_t.is_empty() && !paragraphs.is_empty() {
        let dup_heading = format!("# {title_t}");
        if paragraphs[0_usize] == dup_heading {
            paragraphs.remove(0_usize);
        } else if let Some(rest) = paragraphs[0_usize].strip_prefix(&dup_heading)
            && let Some(after_nl) = rest.strip_prefix('\n')
        {
            let trimmed_rest = after_nl.trim();
            if trimmed_rest.is_empty() {
                paragraphs.remove(0_usize);
            } else {
                paragraphs[0_usize] = trimmed_rest.to_owned();
            }
        }
    }

    let mut body_chunks: Vec<String> = Vec::new();
    let mut cur = String::new();
    let mut cur_chars: usize = 0_usize;

    for para in paragraphs {
        let para_chars = para.chars().count();
        if para_chars > body_budget {
            if !cur.is_empty() {
                body_chunks.push(cur.clone());
                cur.clear();
                cur_chars = 0_usize;
            }
            split_oversized_paragraph(&para, body_budget, &mut body_chunks);
        } else if cur.is_empty() {
            cur = para;
            cur_chars = para_chars;
        } else if cur_chars + 2_usize + para_chars <= body_budget {
            cur.push_str("\n\n");
            cur.push_str(&para);
            cur_chars += 2_usize + para_chars;
        } else {
            body_chunks.push(cur);
            cur = para;
            cur_chars = para_chars;
        }
    }
    if !cur.is_empty() {
        body_chunks.push(cur);
    }

    if body_chunks.is_empty() {
        let trimmed_prefix = prefix.trim();
        if trimmed_prefix.is_empty() {
            return Vec::new();
        }
        return vec![trimmed_prefix.to_owned()];
    }

    body_chunks
        .into_iter()
        .map(|chunk| format!("{prefix}{chunk}").trim().to_owned())
        .filter(|chunk| !chunk.is_empty())
        .collect()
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

pub struct RetrieveContext<'a> {
    pub docs: &'a [DocMeta],
    pub chunks_by_doc: &'a HashMap<(String, String), Vec<String>>,
    pub has_secret: bool,
}

pub enum AdapterRetrieveOutcome {
    Chunks(Vec<RetrievedChunk>),
    Unavailable {
        code: &'static str,
        message: &'static str,
    },
}

pub trait KbSourceAdapter: Send + Sync {
    fn kind(&self) -> KbSourceKind;
    fn is_ready(&self) -> bool {
        true
    }
    fn status_note(&self) -> &'static str {
        ""
    }
    fn retrieve(
        &self,
        category: &Category,
        query: &str,
        ctx: &RetrieveContext<'_>,
    ) -> AdapterRetrieveOutcome;
}

pub(super) fn retrieve_from_local_chunks(
    category: &Category,
    query: &str,
    ctx: &RetrieveContext<'_>,
    ensure_source_header: bool,
) -> Vec<RetrievedChunk> {
    let query_tokens_raw = tokenize(query);
    let mut seen_qt: HashSet<String> = HashSet::new();
    let mut query_tokens: Vec<String> = Vec::new();
    for tok in &query_tokens_raw {
        if seen_qt.insert(tok.clone()) {
            query_tokens.push(tok.clone());
        }
    }
    if query_tokens.is_empty() {
        return Vec::new();
    }
    let query_token_set: HashSet<&str> = query_tokens.iter().map(String::as_str).collect();
    let query_bigrams: Vec<(&str, &str)> = query_tokens_raw
        .windows(2)
        .map(|w| (w[0].as_str(), w[1].as_str()))
        .collect();

    let label_tokens: HashSet<String> = tokenize(&category.label).into_iter().collect();
    let cat_label_matches = query_tokens
        .iter()
        .filter(|qt| label_tokens.contains(qt.as_str()))
        .count();
    let label_bonus = if cat_label_matches > 0 { 0.10_f64 } else { 0.0_f64 };

    let mut cat_chunks: Vec<RetrievedChunk> = Vec::new();
    for doc in ctx.docs {
        let doc_chunks = ctx
            .chunks_by_doc
            .get(&(category.id.clone(), doc.id.clone()))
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
            let score = (coverage * 0.70_f64 + density * 0.15_f64 + bigram_bonus + label_bonus)
                .min(1.0_f64);

            let text = if ensure_source_header
                && !doc.source_url.is_empty()
                && !chunk_text.contains("Nguồn: ")
            {
                format!("Nguồn: {}\n{}", doc.source_url, chunk_text)
            } else {
                chunk_text.clone()
            };

            cat_chunks.push(RetrievedChunk {
                category_id: category.id.clone(),
                category_label: category.label.clone(),
                doc_id: doc.id.clone(),
                filename: doc.filename.clone(),
                chunk_index: chunk_idx,
                text,
                score,
                matched_keywords,
            });
        }
    }
    cat_chunks
}

pub struct UploadAdapter;

impl KbSourceAdapter for UploadAdapter {
    fn kind(&self) -> KbSourceKind {
        KbSourceKind::Upload
    }

    fn retrieve(
        &self,
        category: &Category,
        query: &str,
        ctx: &RetrieveContext<'_>,
    ) -> AdapterRetrieveOutcome {
        AdapterRetrieveOutcome::Chunks(retrieve_from_local_chunks(category, query, ctx, false))
    }
}

pub struct OnlineAdapter;

impl KbSourceAdapter for OnlineAdapter {
    fn kind(&self) -> KbSourceKind {
        KbSourceKind::Online
    }

    fn is_ready(&self) -> bool {
        true
    }

    fn status_note(&self) -> &'static str {
        ""
    }

    fn retrieve(
        &self,
        category: &Category,
        query: &str,
        ctx: &RetrieveContext<'_>,
    ) -> AdapterRetrieveOutcome {
        AdapterRetrieveOutcome::Chunks(retrieve_from_local_chunks(category, query, ctx, true))
    }
}

pub struct StubConnectorAdapter {
    kind: KbSourceKind,
    message: &'static str,
}

impl StubConnectorAdapter {
    pub fn mcp() -> Self {
        Self {
            kind: KbSourceKind::Mcp,
            message: "Ket noi MCP can module dong bo o ban P2b.",
        }
    }

    pub fn drive() -> Self {
        Self {
            kind: KbSourceKind::Drive,
            message: "Ket noi Google Drive can module dong bo o ban P2b.",
        }
    }
}

impl KbSourceAdapter for StubConnectorAdapter {
    fn kind(&self) -> KbSourceKind {
        self.kind
    }

    fn is_ready(&self) -> bool {
        false
    }

    fn status_note(&self) -> &'static str {
        "nguon_nay_can_p2b"
    }

    fn retrieve(
        &self,
        _category: &Category,
        _query: &str,
        _ctx: &RetrieveContext<'_>,
    ) -> AdapterRetrieveOutcome {
        AdapterRetrieveOutcome::Unavailable {
            code: "nguon_can_p2b",
            message: self.message,
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct KbSecretsFile {
    #[serde(default)]
    keys: BTreeMap<String, String>,
}

fn has_control_chars(raw: &str) -> bool {
    raw.chars().any(char::is_control)
}

fn normalize_auth_token(raw: Option<&str>) -> Result<Option<String>, &'static str> {
    let Some(tok) = raw else {
        return Ok(None);
    };
    let trimmed = tok.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    if trimmed.len() > 1024 || has_control_chars(trimmed) {
        return Err("ai_khoa_qua_dai");
    }
    Ok(Some(trimmed.to_owned()))
}

pub fn validate_source_config(
    kind: KbSourceKind,
    cfg: &mut KbSourceConfig,
    ralo_port: u16,
) -> Result<(), &'static str> {
    match kind {
        KbSourceKind::Upload => {
            *cfg = KbSourceConfig::default();
            Ok(())
        }
        KbSourceKind::Mcp => {
            let transport_raw = cfg.mcp_transport.trim().to_ascii_lowercase();
            let transport = if transport_raw.is_empty() {
                "http".to_owned()
            } else if transport_raw == "http" || transport_raw == "stdio" {
                transport_raw
            } else {
                return Err("cau_hinh_nguon_khong_hop_le");
            };

            let raw_ep = cfg.mcp_endpoint.trim();
            if raw_ep.is_empty() || raw_ep.chars().count() > 2048 || has_control_chars(raw_ep) {
                return Err("cau_hinh_nguon_khong_hop_le");
            }
            let endpoint = if transport == "http" {
                net_guard::validate_ai_url(raw_ep, ralo_port)?;
                raw_ep.trim_end_matches('/').to_owned()
            } else {
                if raw_ep.chars().count() > 256
                    || raw_ep.chars().any(char::is_whitespace)
                    || raw_ep.contains("..")
                    || raw_ep.contains([';', '&', '|', '$', '`', '\n', '\r', '<', '>', '(', ')'])
                {
                    return Err("cau_hinh_nguon_khong_hop_le");
                }
                raw_ep.to_owned()
            };

            let args = if transport == "stdio" {
                if cfg.mcp_args.len() > 16 {
                    return Err("cau_hinh_nguon_khong_hop_le");
                }
                let mut clean_args: Vec<String> = Vec::with_capacity(cfg.mcp_args.len());
                for arg in &cfg.mcp_args {
                    let trimmed = arg.trim();
                    if trimmed.chars().count() > 256 || has_control_chars(trimmed) {
                        return Err("cau_hinh_nguon_khong_hop_le");
                    }
                    if !trimmed.is_empty() {
                        clean_args.push(trimmed.to_owned());
                    }
                }
                clean_args
            } else {
                Vec::new()
            };

            let target = cfg.mcp_target.trim();
            if target.is_empty() || target.chars().count() > 256 || has_control_chars(target) {
                return Err("cau_hinh_nguon_khong_hop_le");
            }

            *cfg = KbSourceConfig {
                mcp_transport: transport,
                mcp_endpoint: endpoint,
                mcp_args: args,
                mcp_target: target.to_owned(),
                ..KbSourceConfig::default()
            };
            Ok(())
        }
        KbSourceKind::Drive => {
            let folder_id = cfg.drive_folder_id.trim();
            if folder_id.is_empty()
                || folder_id.len() > 256
                || !folder_id
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
            {
                return Err("cau_hinh_nguon_khong_hop_le");
            }
            let hint = cfg.drive_account_hint.trim();
            if hint.chars().count() > 120 || has_control_chars(hint) {
                return Err("cau_hinh_nguon_khong_hop_le");
            }
            *cfg = KbSourceConfig {
                drive_folder_id: folder_id.to_owned(),
                drive_account_hint: hint.to_owned(),
                ..KbSourceConfig::default()
            };
            Ok(())
        }
        KbSourceKind::Online => {
            let raw_url = cfg.online_url.trim();
            if raw_url.is_empty() || has_control_chars(raw_url) {
                return Err("ai_url_khong_hop_le");
            }
            net_guard::validate_online_url(raw_url, ralo_port, false)?;
            let clean_url = raw_url.trim_end_matches('/').to_owned();

            let auth_type_raw = cfg.online_auth_type.trim().to_ascii_lowercase();
            let auth_type = if auth_type_raw.is_empty() {
                "none".to_owned()
            } else if matches!(auth_type_raw.as_str(), "none" | "bearer" | "header" | "basic") {
                auth_type_raw
            } else {
                return Err("cau_hinh_nguon_khong_hop_le");
            };

            let auth_header = if auth_type == "header" {
                let hdr = cfg.online_auth_header.trim();
                if hdr.is_empty()
                    || hdr.len() > 64
                    || !hdr
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
                {
                    return Err("cau_hinh_nguon_khong_hop_le");
                }
                hdr.to_owned()
            } else {
                String::new()
            };

            let refresh_time = cfg.online_refresh_time.trim();
            if !refresh_time.is_empty() && !crate::backup::valid_hhmm(refresh_time) {
                return Err("cau_hinh_nguon_khong_hop_le");
            }

            *cfg = KbSourceConfig {
                online_url: clean_url,
                online_auth_type: auth_type,
                online_auth_header: auth_header,
                online_refresh_time: refresh_time.to_owned(),
                ..KbSourceConfig::default()
            };
            Ok(())
        }
    }
}

struct KbState {
    categories: Vec<Category>,
    docs: HashMap<String, Vec<DocMeta>>,
    chunks: HashMap<(String, String), Vec<String>>,
    doc_entries: HashMap<(String, String), kb_index::DocIndexEntry>,
    indexes: HashMap<String, kb_index::CategoryIndex>,
    secrets: BTreeMap<String, String>,
    adapters: HashMap<KbSourceKind, Arc<dyn KbSourceAdapter>>,
    online_states: HashMap<String, OnlineCategoryState>,
}

impl KbState {
    fn rebuild_category_index(&mut self, cat_id: &str) {
        let Some(cat_label) = self
            .categories
            .iter()
            .find(|c| c.id == cat_id)
            .map(|c| c.label.as_str())
        else {
            self.indexes.remove(cat_id);
            return;
        };
        let entries: Vec<&kb_index::DocIndexEntry> = self
            .docs
            .get(cat_id)
            .map(|docs| {
                docs.iter()
                    .filter_map(|d| self.doc_entries.get(&(cat_id.to_owned(), d.id.clone())))
                    .collect()
            })
            .unwrap_or_default();
        if entries.is_empty() {
            self.indexes.remove(cat_id);
        } else {
            let idx = kb_index::build_category_index(cat_label, &entries);
            self.indexes.insert(cat_id.to_owned(), idx);
        }
    }
}

fn collect_eligible_index_ids(
    st: &KbState,
    allowed_category_ids: &[String],
    public_only: bool,
) -> Vec<String> {
    let mut seen: HashSet<&str> = HashSet::new();
    let mut eligible: Vec<String> = Vec::new();
    for cid in allowed_category_ids {
        let trimmed = cid.trim();
        if trimmed.is_empty() || !seen.insert(trimmed) {
            continue;
        }
        let Some(cat) = st.categories.iter().find(|c| c.id == trimmed) else {
            continue;
        };
        if public_only && !cat.cong_khai {
            continue;
        }
        if !matches!(cat.source_type, KbSourceKind::Upload | KbSourceKind::Online) {
            continue;
        }
        eligible.push(cat.id.clone());
    }
    eligible
}

pub struct KbStore {
    kb_dir: PathBuf,
    state: Mutex<KbState>,
    syncing_cats: Mutex<HashSet<String>>,
}

pub struct OnlineSyncGuard {
    store: Arc<KbStore>,
    cat_id: String,
}

impl Drop for OnlineSyncGuard {
    fn drop(&mut self) {
        if let Ok(mut syncing) = self.store.syncing_cats.lock() {
            syncing.remove(&self.cat_id);
        }
        if let Ok(mut guard) = self.store.state.lock()
            && let Some(st) = guard.online_states.get_mut(&self.cat_id)
            && st.status.syncing
        {
            st.status.syncing = false;
        }
    }
}

impl KbStore {
    pub fn new(dir: &Path) -> Self {
        let kb_dir = dir.join("ai_kb");
        let categories = load_categories(&kb_dir.join("categories.json"));
        let secrets = load_secrets(&kb_dir.join("secrets.json"));
        let mut docs: HashMap<String, Vec<DocMeta>> = HashMap::new();
        let mut chunks: HashMap<(String, String), Vec<String>> = HashMap::new();
        let mut doc_entries: HashMap<(String, String), kb_index::DocIndexEntry> = HashMap::new();
        let mut indexes: HashMap<String, kb_index::CategoryIndex> = HashMap::new();
        let mut online_states: HashMap<String, OnlineCategoryState> = HashMap::new();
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
                    let doc_chunks = if cat.source_type == KbSourceKind::Online
                        || !d.source_url.is_empty()
                        || !d.title.is_empty()
                    {
                        split_chunks_with_context(&raw, &d.title, &d.source_url)
                    } else {
                        split_chunks(&raw)
                    };
                    let entry = kb_index::parse_doc_index_entry(d, &raw, &doc_chunks);
                    doc_entries.insert((cat.id.clone(), d.id.clone()), entry);
                    chunks.insert((cat.id.clone(), d.id.clone()), doc_chunks);
                } else if !d.title.trim().is_empty() {
                    let entry = kb_index::parse_doc_index_entry(d, "", &[]);
                    doc_entries.insert((cat.id.clone(), d.id.clone()), entry);
                }
            }
            let cat_entries: Vec<&kb_index::DocIndexEntry> = cat_docs
                .iter()
                .filter_map(|d| doc_entries.get(&(cat.id.clone(), d.id.clone())))
                .collect();
            if !cat_entries.is_empty() {
                indexes.insert(
                    cat.id.clone(),
                    kb_index::build_category_index(&cat.label, &cat_entries),
                );
            }
            if cat.source_type == KbSourceKind::Online {
                let mut st = load_online_state(&cat_dir.join("online_state.json"));
                st.status.syncing = false;
                if st.status.page_count == 0 && !cat_docs.is_empty() {
                    st.status.page_count = cat_docs.len();
                }
                online_states.insert(cat.id.clone(), st);
            }
            docs.insert(cat.id.clone(), cat_docs);
        }
        let mut adapters: HashMap<KbSourceKind, Arc<dyn KbSourceAdapter>> = HashMap::new();
        adapters.insert(KbSourceKind::Upload, Arc::new(UploadAdapter));
        adapters.insert(KbSourceKind::Mcp, Arc::new(StubConnectorAdapter::mcp()));
        adapters.insert(KbSourceKind::Drive, Arc::new(StubConnectorAdapter::drive()));
        adapters.insert(KbSourceKind::Online, Arc::new(OnlineAdapter));
        Self {
            kb_dir,
            state: Mutex::new(KbState {
                categories,
                docs,
                chunks,
                doc_entries,
                indexes,
                secrets,
                adapters,
                online_states,
            }),
            syncing_cats: Mutex::new(HashSet::new()),
        }
    }

    pub fn register_adapter(&self, adapter: Arc<dyn KbSourceAdapter>) {
        let mut guard = self.state.lock().unwrap();
        guard.adapters.insert(adapter.kind(), adapter);
    }

    pub fn adapter_status(&self, kind: KbSourceKind) -> (bool, &'static str) {
        let guard = self.state.lock().unwrap();
        match guard.adapters.get(&kind) {
            Some(adapter) => (adapter.is_ready(), adapter.status_note()),
            None => (false, "nguon_nay_can_p2b"),
        }
    }

    pub fn auth_summary(&self, cat_id: &str) -> (bool, String) {
        let guard = self.state.lock().unwrap();
        match guard
            .secrets
            .get(cat_id)
            .map(String::as_str)
            .filter(|s| !s.is_empty())
        {
            Some(secret) => (true, mask_key(secret)),
            None => (false, String::new()),
        }
    }

    fn save_secrets(&self, secrets: &BTreeMap<String, String>) -> Result<(), &'static str> {
        private_dir(&self.kb_dir).map_err(|_| "khong_luu_duoc_kb")?;
        let sec_bytes = serde_json::to_vec_pretty(&KbSecretsFile {
            keys: secrets.clone(),
        })
        .map_err(|_| "khong_luu_duoc_kb")?;
        write_private_atomic(&self.kb_dir.join("secrets.json"), &sec_bytes)
            .map_err(|_| "khong_luu_duoc_kb")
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
        self.create_category_with_source(
            label,
            cong_khai,
            description,
            requested_id,
            CategorySourceInput::default(),
            0_u16,
        )
    }

    pub fn create_category_with_source(
        &self,
        label: &str,
        cong_khai: bool,
        description: &str,
        requested_id: Option<&str>,
        source: CategorySourceInput,
        ralo_port: u16,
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

        let source_type = source.source_type.unwrap_or(KbSourceKind::Upload);
        let mut source_config = source.source_config.unwrap_or_default();
        validate_source_config(source_type, &mut source_config, ralo_port)?;
        let new_token = normalize_auth_token(source.auth_token.as_deref())?;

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
            source_type,
            source_config: source_config.clone(),
            created_at: now,
            updated_at: now,
        };

        let cat_dir = self.kb_dir.join(&id);
        private_dir(&self.kb_dir).map_err(|_| "khong_luu_duoc_kb")?;
        private_dir(&cat_dir).map_err(|_| "khong_luu_duoc_kb")?;
        write_private_atomic(&cat_dir.join("docs.json"), b"[]").map_err(|_| "khong_luu_duoc_kb")?;

        let clears_secret = source_type == KbSourceKind::Upload
            || (source_type == KbSourceKind::Online && source_config.online_auth_type == "none");
        let mut next_secrets = guard.secrets.clone();
        let mut secrets_changed = false;
        if !clears_secret && let Some(tok) = new_token {
            next_secrets.insert(id.clone(), tok);
            secrets_changed = true;
        }
        if secrets_changed {
            self.save_secrets(&next_secrets)?;
        }

        let mut next_cats = guard.categories.clone();
        next_cats.push(cat.clone());
        let bytes = serde_json::to_vec_pretty(&next_cats).map_err(|_| "khong_luu_duoc_kb")?;
        write_private_atomic(&self.kb_dir.join("categories.json"), &bytes)
            .map_err(|_| "khong_luu_duoc_kb")?;

        guard.categories = next_cats;
        if secrets_changed {
            guard.secrets = next_secrets;
        }
        if source_type == KbSourceKind::Online {
            guard
                .online_states
                .insert(id.clone(), OnlineCategoryState::default());
        }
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
        self.update_category_with_source(id, label, cong_khai, description, None, 0_u16)
    }

    pub fn update_category_with_source(
        &self,
        id: &str,
        label: Option<&str>,
        cong_khai: Option<bool>,
        description: Option<&str>,
        source: Option<CategorySourceInput>,
        ralo_port: u16,
    ) -> Result<Category, &'static str> {
        if !valid_category_id(id) {
            return Err("khong_tim_thay");
        }
        let mut guard = self.state.lock().unwrap();
        let Some(idx) = guard.categories.iter().position(|c| c.id == id) else {
            return Err("khong_tim_thay");
        };
        let prev_cat = guard.categories[idx].clone();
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

        let mut next_secrets = guard.secrets.clone();
        let mut secrets_changed = false;
        if let Some(src) = source {
            let prev_kind = prev_cat.source_type;
            let prev_cfg = &prev_cat.source_config;
            let new_kind = src.source_type.unwrap_or(prev_kind);
            let mut new_cfg = match src.source_config {
                Some(cfg) => cfg,
                None if new_kind == prev_kind => prev_cfg.clone(),
                None => KbSourceConfig::default(),
            };
            validate_source_config(new_kind, &mut new_cfg, ralo_port)?;

            let new_token = normalize_auth_token(src.auth_token.as_deref())?;
            let has_existing_secret = next_secrets.get(id).is_some_and(|k| !k.is_empty());
            let clears_secret_by_config = new_kind == KbSourceKind::Upload
                || (new_kind == KbSourceKind::Online && new_cfg.online_auth_type == "none");

            if !clears_secret_by_config
                && has_existing_secret
                && new_token.is_none()
                && !src.clear_auth
            {
                let endpoint_changed = new_kind != prev_kind
                    || (new_kind == KbSourceKind::Online
                        && new_cfg.online_url != prev_cfg.online_url)
                    || (new_kind == KbSourceKind::Mcp
                        && (new_cfg.mcp_transport != prev_cfg.mcp_transport
                            || new_cfg.mcp_endpoint != prev_cfg.mcp_endpoint));
                if endpoint_changed {
                    return Err("doi_url_can_nhap_lai_khoa");
                }
            }

            if clears_secret_by_config {
                if next_secrets.remove(id).is_some() {
                    secrets_changed = true;
                }
            } else if let Some(tok) = new_token {
                if next_secrets.get(id).map(String::as_str) != Some(tok.as_str()) {
                    next_secrets.insert(id.to_owned(), tok);
                    secrets_changed = true;
                }
            } else if src.clear_auth && next_secrets.remove(id).is_some() {
                secrets_changed = true;
            }

            cat.source_type = new_kind;
            cat.source_config = new_cfg;
        }

        cat.updated_at = auth::now() as u64;
        let updated = cat.clone();

        private_dir(&self.kb_dir).map_err(|_| "khong_luu_duoc_kb")?;
        if secrets_changed {
            self.save_secrets(&next_secrets)?;
        }
        let bytes = serde_json::to_vec_pretty(&next_cats).map_err(|_| "khong_luu_duoc_kb")?;
        write_private_atomic(&self.kb_dir.join("categories.json"), &bytes)
            .map_err(|_| "khong_luu_duoc_kb")?;
        guard.categories = next_cats;
        if secrets_changed {
            guard.secrets = next_secrets;
        }
        if updated.source_type == KbSourceKind::Online {
            guard.online_states.entry(id.to_owned()).or_default();
        } else {
            guard.online_states.remove(id);
        }
        if label.is_some() {
            guard.rebuild_category_index(id);
        }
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

        let mut next_secrets = guard.secrets.clone();
        let secrets_changed = next_secrets.remove(id).is_some();

        private_dir(&self.kb_dir).map_err(|_| "khong_luu_duoc_kb")?;
        if secrets_changed {
            self.save_secrets(&next_secrets)?;
        }
        let bytes = serde_json::to_vec_pretty(&next_cats).map_err(|_| "khong_luu_duoc_kb")?;
        write_private_atomic(&self.kb_dir.join("categories.json"), &bytes)
            .map_err(|_| "khong_luu_duoc_kb")?;

        guard.categories = next_cats;
        if secrets_changed {
            guard.secrets = next_secrets;
        }
        guard.docs.remove(id);
        guard.chunks.retain(|(cid, _), _| cid != id);
        guard.doc_entries.retain(|(cid, _), _| cid != id);
        guard.indexes.remove(id);
        guard.online_states.remove(id);
        drop(guard);
        self.syncing_cats.lock().unwrap().remove(id);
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
        let Some(cat) = guard.categories.iter().find(|c| c.id == cat_id) else {
            return Err("khong_tim_thay");
        };
        if !cat.source_type.supports_local_upload() {
            return Err("nguon_khong_ho_tro_tai_len");
        }
        let total_bytes: usize = guard
            .categories
            .iter()
            .filter(|c| c.source_type == KbSourceKind::Upload)
            .filter_map(|c| guard.docs.get(&c.id))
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
            source_url: String::new(),
            title: String::new(),
        };

        let entry = kb_index::parse_doc_index_entry(&meta, text, &doc_chunks);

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
            .insert((cat_id.to_owned(), doc_id.clone()), doc_chunks);
        guard
            .doc_entries
            .insert((cat_id.to_owned(), doc_id), entry);
        guard.rebuild_category_index(cat_id);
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
        guard
            .doc_entries
            .remove(&(cat_id.to_owned(), doc_id.to_owned()));
        guard.rebuild_category_index(cat_id);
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
        let st: &KbState = &guard;
        let mut seen_cats: HashSet<&str> = HashSet::new();
        let mut eligible_cats: Vec<Category> = Vec::new();
        for cid in allowed_category_ids {
            let trimmed = cid.trim();
            if trimmed.is_empty() || !seen_cats.insert(trimmed) {
                continue;
            }
            if let Some(cat) = st.categories.iter().find(|c| c.id == trimmed) {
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
                catalog: None,
                catalog_only: false,
                summary: None,
            };
        }

        if tokenize(query).is_empty() && kb_index::tokenize_topic(query).is_empty() {
            return RetrievalResult {
                grounded: false,
                confidence: 0.0_f64,
                routed_category_id: None,
                routed_category_label: None,
                chunks: Vec::new(),
                reason: "khong_du_tu_khoa",
                catalog: None,
                catalog_only: false,
                summary: None,
            };
        }

        struct CategoryCandidate {
            cat: Category,
            chunks: Vec<RetrievedChunk>,
            top_score: f64,
            catalog: Option<String>,
            catalog_only: bool,
            summary: Option<String>,
        }

        let mut best_cat: Option<CategoryCandidate> = None;
        let mut any_ready_attempted = false;
        let mut first_unavailable: Option<(Category, &'static str)> = None;

        for cat in eligible_cats {
            let cat_docs = st.docs.get(&cat.id).map(Vec::as_slice).unwrap_or(&[]);
            let (cat_chunks, top_cat_score, catalog, catalog_only, summary) =
                if matches!(cat.source_type, KbSourceKind::Upload | KbSourceKind::Online)
                    && let Some(idx) = st
                        .indexes
                        .get(&cat.id)
                        .filter(|idx| {
                            idx.doc_count() >= kb_index::MIN_DOCS_FOR_TOPIC_INDEX
                                || idx.asks_for_catalog(query)
                        })
                {
                    any_ready_attempted = true;
                    let Some(ir) = kb_index::retrieve_indexed(
                        idx,
                        &cat,
                        query,
                        cat_docs,
                        &st.chunks,
                        cat.source_type == KbSourceKind::Online,
                    ) else {
                        continue;
                    };
                    (
                        ir.chunks,
                        ir.top_score,
                        ir.catalog,
                        ir.catalog_only,
                        ir.summary,
                    )
                } else {
                    let Some(adapter) = st.adapters.get(&cat.source_type) else {
                        first_unavailable.get_or_insert((cat, "nguon_can_p2b"));
                        continue;
                    };
                    let ctx = RetrieveContext {
                        docs: cat_docs,
                        chunks_by_doc: &st.chunks,
                        has_secret: st.secrets.get(&cat.id).is_some_and(|k| !k.is_empty()),
                    };
                    let mut cat_chunks = match adapter.retrieve(&cat, query, &ctx) {
                        AdapterRetrieveOutcome::Unavailable { code, .. } => {
                            first_unavailable.get_or_insert((cat, code));
                            continue;
                        }
                        AdapterRetrieveOutcome::Chunks(chunks) => {
                            any_ready_attempted = true;
                            chunks
                        }
                    };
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
                    let catalog = st
                        .indexes
                        .get(&cat.id)
                        .map(|idx| idx.catalog_text().to_owned());
                    let budget = kb_index::MAX_RETRIEVAL_CONTEXT_CHARS
                        .saturating_sub(catalog.as_ref().map_or(0, |text| text.chars().count()));
                    let cat_chunks = kb_index::diversify_and_cap_chunks(
                        cat_chunks,
                        MAX_CHUNKS_RETURNED,
                        kb_index::MAX_CHUNKS_PER_DOC_FALLBACK,
                        budget,
                    );
                    let top_cat_score = cat_chunks.first().map_or(0.0, |chunk| chunk.score);
                    (cat_chunks, top_cat_score, catalog, false, None)
                };

            if cat_chunks.is_empty() && !catalog_only {
                continue;
            }

            let replace = match &best_cat {
                None => true,
                Some(prev) => {
                    if prev.catalog_only != catalog_only {
                        !catalog_only
                    } else {
                        top_cat_score > prev.top_score
                            || ((top_cat_score - prev.top_score).abs() < f64::EPSILON
                                && cat.id < prev.cat.id)
                    }
                }
            };
            if replace {
                best_cat = Some(CategoryCandidate {
                    cat,
                    chunks: cat_chunks,
                    top_score: top_cat_score,
                    catalog,
                    catalog_only,
                    summary,
                });
            }
        }

        let Some(best) = best_cat else {
            if !any_ready_attempted
                && let Some((u_cat, code)) = first_unavailable
            {
                return RetrievalResult {
                    grounded: false,
                    confidence: 0.0_f64,
                    routed_category_id: Some(u_cat.id),
                    routed_category_label: Some(u_cat.label),
                    chunks: Vec::new(),
                    reason: code,
                    catalog: None,
                    catalog_only: false,
                    summary: None,
                };
            }
            return RetrievalResult {
                grounded: false,
                confidence: 0.0_f64,
                routed_category_id: None,
                routed_category_label: None,
                chunks: Vec::new(),
                reason: "khong_co_du_lieu_phu_hop",
                catalog: None,
                catalog_only: false,
                summary: None,
            };
        };

        let threshold = if min_confidence.is_finite() {
            min_confidence.clamp(0.15_f64, 0.95_f64)
        } else {
            DEFAULT_MIN_CONFIDENCE
        };
        let grounded = (!best.chunks.is_empty() || best.catalog_only) && best.top_score >= threshold;
        RetrievalResult {
            grounded,
            confidence: best.top_score,
            routed_category_id: Some(best.cat.id),
            routed_category_label: Some(best.cat.label),
            chunks: best.chunks,
            reason: if grounded { "ok" } else { "do_tin_cay_thap" },
            catalog: best.catalog,
            catalog_only: best.catalog_only,
            summary: best.summary,
        }
    }

    pub(crate) fn has_structured_products(
        &self,
        allowed_category_ids: &[String],
        public_only: bool,
    ) -> bool {
        let guard = self.state.lock().unwrap();
        let eligible_ids = collect_eligible_index_ids(&guard, allowed_category_ids, public_only);
        eligible_ids.iter().any(|cid| {
            guard
                .indexes
                .get(cid)
                .is_some_and(|idx| !idx.products.is_empty())
        })
    }

    pub(crate) fn list_product_group_names(
        &self,
        allowed_category_ids: &[String],
        public_only: bool,
    ) -> Vec<String> {
        let guard = self.state.lock().unwrap();
        let eligible_ids = collect_eligible_index_ids(&guard, allowed_category_ids, public_only);
        let mut seen: HashSet<String> = HashSet::new();
        let mut out: Vec<String> = Vec::new();
        for cid in &eligible_ids {
            let Some(idx) = guard.indexes.get(cid) else {
                continue;
            };
            for pg in &idx.product_groups {
                if !pg.display_label.trim().is_empty() && seen.insert(pg.folded_key.clone()) {
                    out.push(pg.display_label.clone());
                }
            }
        }
        out
    }

    pub(crate) fn run_kb_tool(
        &self,
        name: &str,
        args: &serde_json::Value,
        allowed_category_ids: &[String],
        public_only: bool,
    ) -> String {
        if name.trim() == kb_tools::TOOL_CHI_TIET {
            let id = args
                .get("id")
                .and_then(serde_json::Value::as_str)
                .map(str::trim)
                .unwrap_or("");
            if !valid_doc_id(id) {
                return kb_tools::format_invalid_id_error(id);
            }
            let found = {
                let guard = self.state.lock().unwrap();
                let eligible_ids =
                    collect_eligible_index_ids(&guard, allowed_category_ids, public_only);
                eligible_ids.into_iter().find_map(|cat_id| {
                    let idx = guard.indexes.get(&cat_id)?;
                    let prod = idx.products.iter().find(|p| p.id == id)?;
                    Some((
                        cat_id,
                        kb_tools::DetailPayload {
                            id: prod.id.clone(),
                            ten: prod.ten.clone(),
                            nhom: prod.nhom.clone(),
                            ma: prod.ma.clone(),
                            gia: prod.gia,
                            tinh_trang: prod.tinh_trang.clone(),
                            thuong_hieu: prod.thuong_hieu.clone(),
                            url: prod.url.clone(),
                            noi_dung: None,
                        },
                    ))
                })
            };
            if let Some((cat_id, mut payload)) = found {
                if valid_category_id(&cat_id) && valid_doc_id(id) {
                    payload.noi_dung = fs::read_to_string(
                        self.kb_dir.join(&cat_id).join(format!("{id}.txt")),
                    )
                    .ok();
                }
                return kb_tools::format_detail_result(id, Some(payload));
            }
            return kb_tools::format_detail_result(id, None);
        }

        let guard = self.state.lock().unwrap();
        let eligible_ids = collect_eligible_index_ids(&guard, allowed_category_ids, public_only);
        let indexes: Vec<(&str, &kb_index::CategoryIndex)> = eligible_ids
            .iter()
            .filter_map(|cid| guard.indexes.get(cid).map(|idx| (cid.as_str(), idx)))
            .collect();
        kb_tools::execute_index_tool(name, args, &indexes)
    }

    pub fn kb_dir(&self) -> &Path {
        &self.kb_dir
    }

    pub fn get_secret(&self, cat_id: &str) -> Option<String> {
        if !valid_category_id(cat_id) {
            return None;
        }
        self.state
            .lock()
            .unwrap()
            .secrets
            .get(cat_id)
            .filter(|s| !s.is_empty())
            .cloned()
    }

    pub fn online_status(&self, cat_id: &str) -> Option<OnlineSyncStatus> {
        if !valid_category_id(cat_id) {
            return None;
        }
        let guard = self.state.lock().unwrap();
        let cat = guard.categories.iter().find(|c| c.id == cat_id)?;
        if cat.source_type != KbSourceKind::Online {
            return None;
        }
        Some(
            guard
                .online_states
                .get(cat_id)
                .map(|s| s.status.clone())
                .unwrap_or_default(),
        )
    }

    pub fn online_state_snapshot(&self, cat_id: &str) -> OnlineCategoryState {
        if !valid_category_id(cat_id) {
            return OnlineCategoryState::default();
        }
        self.state
            .lock()
            .unwrap()
            .online_states
            .get(cat_id)
            .cloned()
            .unwrap_or_default()
    }

    pub fn online_total_bytes_excluding(&self, exclude_cat_id: &str) -> usize {
        let guard = self.state.lock().unwrap();
        guard
            .categories
            .iter()
            .filter(|c| c.source_type == KbSourceKind::Online && c.id != exclude_cat_id)
            .filter_map(|c| guard.docs.get(&c.id))
            .flat_map(|docs| docs.iter())
            .map(|d| d.size_bytes)
            .sum()
    }

    pub fn try_begin_online_sync(
        self: &Arc<Self>,
        cat_id: &str,
    ) -> Result<OnlineSyncGuard, &'static str> {
        if !valid_category_id(cat_id) {
            return Err("khong_tim_thay");
        }
        let mut guard = self.state.lock().unwrap();
        let Some(cat) = guard.categories.iter().find(|c| c.id == cat_id) else {
            return Err("khong_tim_thay");
        };
        if cat.source_type != KbSourceKind::Online {
            return Err("nguon_khong_ho_tro_dong_bo");
        }
        {
            let mut syncing = self.syncing_cats.lock().unwrap();
            if !syncing.insert(cat_id.to_owned()) {
                return Err("dang_dong_bo");
            }
        }
        let st = guard.online_states.entry(cat_id.to_owned()).or_default();
        st.status.syncing = true;
        Ok(OnlineSyncGuard {
            store: Arc::clone(self),
            cat_id: cat_id.to_owned(),
        })
    }

    pub fn update_online_progress(&self, cat_id: &str, page_count: usize, error_count: usize) {
        if !valid_category_id(cat_id) {
            return;
        }
        let mut guard = self.state.lock().unwrap();
        if let Some(st) = guard.online_states.get_mut(cat_id) {
            st.status.page_count = page_count;
            st.status.error_count = error_count;
        }
    }

    pub fn commit_online_sync(
        &self,
        cat_id: &str,
        docs: Vec<DocMeta>,
        updated_texts: HashMap<String, String>,
        removed_doc_ids: Vec<String>,
        mut next_state: OnlineCategoryState,
    ) -> Result<OnlineSyncStatus, &'static str> {
        if !valid_category_id(cat_id) {
            return Err("khong_tim_thay");
        }
        next_state.status.syncing = false;
        next_state
            .status
            .recent_errors
            .truncate(ONLINE_MAX_ERRORS_KEPT);

        let doc_meta_by_id: HashMap<&str, &DocMeta> =
            docs.iter().map(|d| (d.id.as_str(), d)).collect();
        let mut new_chunks: HashMap<String, Vec<String>> = HashMap::with_capacity(updated_texts.len());
        let mut new_entries: HashMap<String, kb_index::DocIndexEntry> =
            HashMap::with_capacity(updated_texts.len());
        for (doc_id, text) in &updated_texts {
            if !valid_doc_id(doc_id) {
                return Err("khong_luu_duoc_kb");
            }
            let (doc_title, doc_url) = doc_meta_by_id
                .get(doc_id.as_str())
                .map_or(("", ""), |d| (d.title.as_str(), d.source_url.as_str()));
            let doc_chunks = split_chunks_with_context(text, doc_title, doc_url);
            if let Some(meta) = doc_meta_by_id.get(doc_id.as_str()) {
                new_entries.insert(
                    doc_id.clone(),
                    kb_index::parse_doc_index_entry(meta, text, &doc_chunks),
                );
            }
            new_chunks.insert(doc_id.clone(), doc_chunks);
        }

        {
            let guard = self.state.lock().unwrap();
            let Some(cat) = guard.categories.iter().find(|c| c.id == cat_id) else {
                return Err("khong_tim_thay");
            };
            if cat.source_type != KbSourceKind::Online {
                return Err("khong_tim_thay");
            }
        }

        let cat_dir = self.kb_dir.join(cat_id);
        private_dir(&self.kb_dir).map_err(|_| "khong_luu_duoc_kb")?;
        private_dir(&cat_dir).map_err(|_| "khong_luu_duoc_kb")?;

        for (doc_id, text) in &updated_texts {
            write_private_atomic(&cat_dir.join(format!("{doc_id}.txt")), text.as_bytes())
                .map_err(|_| "khong_luu_duoc_kb")?;
        }
        let docs_bytes = serde_json::to_vec_pretty(&docs).map_err(|_| "khong_luu_duoc_kb")?;
        let state_bytes =
            serde_json::to_vec_pretty(&next_state).map_err(|_| "khong_luu_duoc_kb")?;

        let mut guard = self.state.lock().unwrap();
        let Some(cat) = guard.categories.iter().find(|c| c.id == cat_id) else {
            return Err("khong_tim_thay");
        };
        if cat.source_type != KbSourceKind::Online {
            return Err("khong_tim_thay");
        }

        write_private_atomic(&cat_dir.join("docs.json"), &docs_bytes)
            .map_err(|_| "khong_luu_duoc_kb")?;
        write_private_atomic(&cat_dir.join("online_state.json"), &state_bytes)
            .map_err(|_| "khong_luu_duoc_kb")?;

        for rem_id in &removed_doc_ids {
            if valid_doc_id(rem_id) {
                let _ = fs::remove_file(cat_dir.join(format!("{rem_id}.txt")));
            }
        }

        let keep_ids: HashSet<String> = docs.iter().map(|d| d.id.clone()).collect();
        guard
            .chunks
            .retain(|(cid, did), _| cid != cat_id || keep_ids.contains(did));
        guard
            .doc_entries
            .retain(|(cid, did), _| cid != cat_id || keep_ids.contains(did));
        for rem_id in &removed_doc_ids {
            guard.chunks.remove(&(cat_id.to_owned(), rem_id.clone()));
            guard
                .doc_entries
                .remove(&(cat_id.to_owned(), rem_id.clone()));
        }
        for (doc_id, ch) in new_chunks {
            if keep_ids.contains(&doc_id) {
                guard.chunks.insert((cat_id.to_owned(), doc_id), ch);
            }
        }
        for (doc_id, entry) in new_entries {
            if keep_ids.contains(&doc_id) {
                guard.doc_entries.insert((cat_id.to_owned(), doc_id), entry);
            }
        }
        for doc in &docs {
            let key = (cat_id.to_owned(), doc.id.clone());
            if guard.chunks.contains_key(&key) {
                continue;
            }
            if valid_doc_id(&doc.id) && !doc.title.trim().is_empty() {
                let entry = kb_index::parse_doc_index_entry(doc, "", &[]);
                guard.doc_entries.insert(key, entry);
            } else {
                guard.doc_entries.remove(&key);
            }
        }
        guard.docs.insert(cat_id.to_owned(), docs);
        guard.rebuild_category_index(cat_id);
        let ret_status = next_state.status.clone();
        guard.online_states.insert(cat_id.to_owned(), next_state);
        Ok(ret_status)
    }

    pub fn fail_online_sync(&self, cat_id: &str, err_entry: OnlineSyncError) -> OnlineSyncStatus {
        if !valid_category_id(cat_id) {
            return OnlineSyncStatus::default();
        }
        let mut guard = self.state.lock().unwrap();
        let is_online = guard
            .categories
            .iter()
            .any(|c| c.id == cat_id && c.source_type == KbSourceKind::Online);
        if !is_online {
            return OnlineSyncStatus::default();
        }
        let next_state = {
            let st = guard.online_states.entry(cat_id.to_owned()).or_default();
            st.status.syncing = false;
            st.status.error_count = st.status.error_count.saturating_add(1);
            st.status.recent_errors.insert(0, err_entry);
            st.status.recent_errors.truncate(ONLINE_MAX_ERRORS_KEPT);
            st.clone()
        };
        let cat_dir = self.kb_dir.join(cat_id);
        if private_dir(&self.kb_dir).is_ok()
            && private_dir(&cat_dir).is_ok()
            && let Ok(bytes) = serde_json::to_vec_pretty(&next_state)
        {
            let _ = write_private_atomic(&cat_dir.join("online_state.json"), &bytes);
        }
        next_state.status
    }

    pub fn read_doc_preview(&self, cat_id: &str, doc_id: &str, max_chars: usize) -> Option<String> {
        if !valid_category_id(cat_id) || !valid_doc_id(doc_id) {
            return None;
        }
        let path = self.kb_dir.join(cat_id).join(format!("{doc_id}.txt"));
        let raw = fs::read_to_string(path).ok()?;
        let mut indices = raw.char_indices();
        if let Some((byte_idx, _)) = indices.nth(max_chars) {
            let mut out = raw[..byte_idx].to_owned();
            out.push('…');
            Some(out)
        } else {
            Some(raw)
        }
    }
}

fn load_online_state(path: &Path) -> OnlineCategoryState {
    fs::read(path)
        .ok()
        .and_then(|b| serde_json::from_slice::<OnlineCategoryState>(&b).ok())
        .unwrap_or_default()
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

fn load_secrets(path: &Path) -> BTreeMap<String, String> {
    fs::read(path)
        .ok()
        .and_then(|b| serde_json::from_slice::<KbSecretsFile>(&b).ok())
        .map(|f| f.keys)
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn split_chunks_with_context_empty_prefix_delegates_to_split_chunks() {
        let text = "# Tieu de\n\nDoan van 1.\n\nDoan van 2.";
        assert_eq!(split_chunks_with_context(text, "   ", ""), split_chunks(text));
    }

    #[test]
    fn split_chunks_with_context_strips_leading_source_and_duplicate_title() {
        let title = "Máy lọc nước ABC";
        let url = "https://shop.example.com/may-loc-nuoc";
        let text = "Nguồn: https://shop.example.com/may-loc-nuoc\n\n# Máy lọc nước ABC\n\nMô tả chi tiết sản phẩm.";
        let chunks = split_chunks_with_context(text, title, url);
        assert_eq!(chunks.len(), 1_usize);
        assert_eq!(
            chunks[0_usize],
            "# Máy lọc nước ABC\nNguồn: https://shop.example.com/may-loc-nuoc\n\nMô tả chi tiết sản phẩm."
        );
    }

    #[test]
    fn split_chunks_with_context_preserves_gfm_table_headers_and_context() {
        let title = "Bảng giá dịch vụ";
        let url = "https://example.com/bang-gia";
        let mut table = String::from("| Gói | Giá | Ghi chú |\n| --- | --- | --- |\n");
        for i in 1_usize..=25_usize {
            table.push_str(&format!(
                "| Gói dịch vụ số {i:02} | {i}00.000đ | Bảo hành 12 tháng tận nơi |\n"
            ));
        }
        let chunks = split_chunks_with_context(&table, title, url);
        assert!(chunks.len() >= 2_usize, "expected table to split into multiple chunks");
        for chunk in &chunks {
            assert!(chunk.starts_with("# Bảng giá dịch vụ\nNguồn: https://example.com/bang-gia\n\n"));
            assert!(chunk.contains("| Gói | Giá | Ghi chú |\n| --- | --- | --- |"));
        }
    }

    #[test]
    fn split_chunks_with_context_overlong_utf8_line_splits_safely() {
        let long_line = "Tiếng Việt có dấu rất dài ".repeat(40_usize);
        let chunks = split_chunks_with_context(&long_line, "Sản phẩm", "https://example.com/sp");
        assert!(chunks.len() >= 2_usize);
        for chunk in &chunks {
            assert!(chunk.starts_with("# Sản phẩm\nNguồn: https://example.com/sp\n\n"));
        }
    }

    #[test]
    fn split_chunks_with_context_empty_body_returns_prefix() {
        let chunks = split_chunks_with_context(
            "Nguồn: https://example.com/empty\n\n",
            "Trang trống",
            "https://example.com/empty",
        );
        assert_eq!(
            chunks,
            vec!["# Trang trống\nNguồn: https://example.com/empty".to_owned()]
        );
    }

    #[test]
    fn diversify_and_cap_limits_per_doc_and_preserves_multi_doc_coverage() {
        let make_chunk = |doc_id: &str, chunk_index: usize, score: f64, text: String| RetrievedChunk {
            category_id: "c1".to_owned(),
            category_label: "Sản phẩm".to_owned(),
            doc_id: doc_id.to_owned(),
            filename: format!("{doc_id}.txt"),
            chunk_index,
            text,
            score,
            matched_keywords: vec!["cong".to_owned(), "tac".to_owned()],
        };

        let sorted_chunks = vec![
            make_chunk("doc-a", 0_usize, 0.99_f64, "Công tắc A đoạn 0".to_owned()),
            make_chunk("doc-a", 1_usize, 0.98_f64, "Công tắc A đoạn 1".to_owned()),
            make_chunk("doc-a", 2_usize, 0.97_f64, "Công tắc A đoạn 2".to_owned()),
            make_chunk("doc-a", 3_usize, 0.96_f64, "Công tắc A đoạn 3".to_owned()),
            make_chunk("doc-b", 0_usize, 0.90_f64, "Công tắc B đoạn 0".to_owned()),
            make_chunk("doc-b", 1_usize, 0.89_f64, "Công tắc B đoạn 1".to_owned()),
            make_chunk("doc-b", 2_usize, 0.88_f64, "Công tắc B đoạn 2".to_owned()),
            make_chunk("doc-c", 0_usize, 0.85_f64, "Công tắc C đoạn 0".to_owned()),
            make_chunk("doc-c", 1_usize, 0.84_f64, "Công tắc C đoạn 1".to_owned()),
        ];

        let capped = kb_index::diversify_and_cap_chunks(sorted_chunks, 6_usize, 2_usize, 10_000_usize);
        assert_eq!(capped.len(), 6_usize);

        let mut per_doc: HashMap<&str, usize> = HashMap::new();
        for ch in &capped {
            *per_doc.entry(ch.doc_id.as_str()).or_insert(0_usize) += 1_usize;
        }
        assert_eq!(per_doc.len(), 3_usize);
        assert!(per_doc.values().all(|&count| count <= 2_usize));

        let sized_chunks = vec![
            make_chunk("doc-1", 0_usize, 0.95_f64, "a".repeat(300_usize)),
            make_chunk("doc-2", 0_usize, 0.94_f64, "b".repeat(300_usize)),
            make_chunk("doc-3", 0_usize, 0.93_f64, "c".repeat(300_usize)),
        ];
        let char_capped = kb_index::diversify_and_cap_chunks(sized_chunks, 16_usize, 2_usize, 700_usize);
        let total_chars: usize = char_capped.iter().map(|c| c.text.chars().count()).sum();
        assert!(char_capped.len() <= 2_usize);
        assert!(total_chars <= 700_usize);
    }

    #[test]
    fn public_only_never_leaks_private_catalog_or_chunks() {
        let fx = crate::test_support::Fixture::new();
        let kb = KbStore::new(&fx.0);

        let private_cat = kb
            .create_category("Noi bo mat", false, "Tai lieu noi bo", Some("noi-bo"))
            .unwrap();
        let public_cat = kb
            .create_category("San pham cong khai", true, "Danh muc cong khai", Some("cong-khai"))
            .unwrap();

        let doc_target = kb_index::MIN_DOCS_FOR_TOPIC_INDEX
            .max(4_usize)
            .min(MAX_DOCS_PER_CATEGORY);

        for i in 0_usize..doc_target {
            let priv_body = format!(
                "# Cong tac bi mat so {i}\n\n- Ten: Cong tac bi mat so {i}\n- Gia: {}000 VND\n\nChi tiet noi bo bi mat danh rieng cho nhan vien ky thuat.",
                100_usize + i
            );
            kb.add_doc(
                &private_cat.id,
                &format!("priv-{i}.md"),
                priv_body.as_bytes(),
            )
            .unwrap();

            let pub_body = format!(
                "# Bong den led so {i}\n\n- Ten: Bong den led so {i}\n- Gia: {}000 VND\n\nBong den chieu sang gia dinh.",
                50_usize + i
            );
            kb.add_doc(
                &public_cat.id,
                &format!("pub-{i}.md"),
                pub_body.as_bytes(),
            )
            .unwrap();
        }

        {
            let guard = kb.state.lock().unwrap();
            assert!(
                guard
                    .indexes
                    .get(&private_cat.id)
                    .is_some_and(|idx| idx.doc_count() >= kb_index::MIN_DOCS_FOR_TOPIC_INDEX)
            );
        }

        let priv_only_res = kb.retrieve(
            "cong tac bi mat",
            std::slice::from_ref(&private_cat.id),
            true,
            DEFAULT_MIN_CONFIDENCE,
        );
        assert!(!priv_only_res.grounded);
        assert!(priv_only_res.chunks.is_empty());
        assert!(priv_only_res.catalog.is_none());
        assert!(!priv_only_res.catalog_only);
        assert!(priv_only_res.summary.is_none());
        assert_eq!(priv_only_res.reason, "khong_co_pham_tru_hop_le");

        let mixed_ids = vec![private_cat.id.clone(), public_cat.id.clone()];
        for q in ["cong tac bi mat", "co nhung thiet bi gi", "ban gi"] {
            let res = kb.retrieve(q, &mixed_ids, true, DEFAULT_MIN_CONFIDENCE);
            assert_ne!(res.routed_category_id.as_deref(), Some(private_cat.id.as_str()));
            for ch in &res.chunks {
                assert_ne!(ch.category_id, private_cat.id);
                assert!(!ch.text.contains("noi bo bi mat"));
            }
            if let Some(cat_text) = &res.catalog {
                assert!(!cat_text.contains("Cong tac bi mat"));
                assert!(!cat_text.contains("noi bo bi mat"));
            }
            if let Some(sum_text) = &res.summary {
                assert!(!sum_text.contains("Cong tac bi mat"));
                assert!(!sum_text.contains("noi bo bi mat"));
            }
        }

        let staff_res = kb.retrieve(
            "cong tac bi mat",
            &mixed_ids,
            false,
            DEFAULT_MIN_CONFIDENCE,
        );
        assert!(staff_res.grounded);
        assert_eq!(staff_res.routed_category_id.as_deref(), Some(private_cat.id.as_str()));
    }

    #[test]
    fn small_kb_answers_catalog_questions() {
        let fx = crate::test_support::Fixture::new();
        let kb = KbStore::new(&fx.0);
        let cat = kb.create_category("Kho nhỏ", true, "", Some("kho-nho")).unwrap();
        for (name, body) in [
            ("Đèn LED.md", "Đèn LED âm trần."),
            ("Ổ cắm.md", "Ổ cắm WiFi."),
            ("Khóa cửa.md", "Khóa cửa vân tay."),
            ("Cảm biến.md", "Cảm biến chuyển động."),
        ] {
            kb.add_doc(&cat.id, name, body.as_bytes()).unwrap();
            let result = kb.retrieve(
                "bán gì",
                std::slice::from_ref(&cat.id),
                true,
                DEFAULT_MIN_CONFIDENCE,
            );
            assert!(result.grounded && result.catalog_only);
            assert!(result.catalog.as_deref().unwrap().contains("MỤC LỤC KHO"));
        }
    }

    #[test]
    fn reload_indexes_titles_without_text_files() {
        let fx = crate::test_support::Fixture::new();
        let kb = KbStore::new(&fx.0);
        let cat_id = "kho-online";
        kb.create_category_with_source(
            "Kho online",
            true,
            "",
            Some(cat_id),
            CategorySourceInput {
                source_type: Some(KbSourceKind::Online),
                source_config: Some(KbSourceConfig {
                    online_url: "https://shop.example/products".to_owned(),
                    ..KbSourceConfig::default()
                }),
                auth_token: None,
                clear_auth: false,
            },
            0,
        )
        .unwrap();
        let titles = ["Ổ cắm WiFi", "Ổ cắm Zigbee", "Ổ cắm kép", "Đèn LED", "Khóa cửa"];
        let docs: Vec<_> = titles
            .iter()
            .enumerate()
            .map(|(i, title)| DocMeta {
                id: format!("p{i}"),
                title: (*title).to_owned(),
                category_id: cat_id.to_owned(),
                filename: format!("p{i}.txt"),
                source_url: format!("https://shop.example/p{i}"),
                size_bytes: 0,
                chunk_count: 0,
                uploaded_at: 0,
            })
            .collect();
        let updated_texts = HashMap::from([(
            "p0".to_owned(),
            "- Tên: Ổ cắm WiFi\n- Giá: 200000".to_owned(),
        )]);
        kb.commit_online_sync(cat_id, docs, updated_texts, Vec::new(), OnlineCategoryState::default())
            .unwrap();
        let reloaded = KbStore::new(&fx.0);
        for store in [&kb, &reloaded] {
            let result = store.retrieve("Giá ổ cắm", &[cat_id.to_owned()], true, DEFAULT_MIN_CONFIDENCE);
            assert!(result.grounded && !result.catalog_only);
            assert_eq!(result.chunks.len(), 3);
            assert!(result.chunks.iter().any(|chunk| chunk.text.contains("- Tên: Ổ cắm Zigbee")
                && !chunk.text.contains("- Giá:")));
            assert!(result.catalog.as_deref().unwrap().contains("5 tài liệu"));
        }
        assert!(!kb.kb_dir.join(cat_id).join("p1.txt").exists());
    }

    #[test]
    fn measure_tham_khao_kb_before_and_after() {
        let tham_khao_dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tham-khao-kb");
        let docs_bytes = match fs::read(tham_khao_dir.join("docs.json")) {
            Ok(bytes) => bytes,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                eprintln!("[measure_tham_khao_kb] chưa đo: thiếu tham-khao-kb/docs.json");
                return;
            }
            Err(e) => panic!("không đọc được docs.json mẫu: {e}"),
        };
        let raw_docs: Vec<DocMeta> = serde_json::from_slice(&docs_bytes).unwrap();
        assert_eq!(raw_docs.len(), 702);

        let cat_id = "gia-smarthome";
        let fx = crate::test_support::Fixture::new();
        let kb = KbStore::new(&fx.0);
        kb.create_category_with_source(
            "Kinh Bắc Smarthome",
            true,
            "Danh mục tham khảo",
            Some(cat_id),
            CategorySourceInput {
                source_type: Some(KbSourceKind::Online),
                source_config: Some(KbSourceConfig {
                    online_url: "https://app.kinhbacsys.io.vn".to_owned(),
                    online_auth_type: "none".to_owned(),
                    ..KbSourceConfig::default()
                }),
                auth_token: None,
                clear_auth: false,
            },
            0_u16,
        )
        .unwrap();

        let mut loaded_docs: Vec<DocMeta> = Vec::with_capacity(raw_docs.len());
        let mut updated_texts: HashMap<String, String> = HashMap::with_capacity(raw_docs.len());

        for mut doc in raw_docs {
            doc.category_id = cat_id.to_owned();
            let txt_path = tham_khao_dir.join(format!("{}.txt", doc.id));
            match fs::read_to_string(&txt_path) {
                Ok(raw) => {
                    updated_texts.insert(doc.id.clone(), raw);
                }
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => panic!("khong doc duoc {}: {e}", txt_path.display()),
            }
            loaded_docs.push(doc);
        }

        let total_loaded = loaded_docs.len();
        let real_txt_count = updated_texts.len();
        assert_eq!(real_txt_count, 150);
        kb.commit_online_sync(
            cat_id,
            loaded_docs,
            updated_texts,
            Vec::new(),
            OnlineCategoryState::default(),
        )
        .unwrap();
        let kb = KbStore::new(&fx.0);
        assert_eq!(kb.list_docs(cat_id).unwrap().len(), total_loaded);
        assert_eq!(kb.state.lock().unwrap().indexes[cat_id].doc_count(), total_loaded);
        let socket_ids: HashSet<String> = kb
            .list_docs(cat_id)
            .unwrap()
            .into_iter()
            .filter(|doc| doc.title.to_lowercase().contains("ổ cắm"))
            .map(|doc| doc.id)
            .collect();

        eprintln!(
            "[measure_tham_khao_kb] tong_doc={total_loaded}, txt_that={real_txt_count}"
        );

        let queries = [
            ("Giá công tắc khoảng nào", 12),
            ("Giá ổ cắm", 20),
            ("Có những thiết bị gì", 0),
            ("giá đèn", 2),
            ("giá camera", 2),
            ("khóa cửa vân tay giá", 2),
            ("bán gì", 0),
            ("có loại nào", 0),
        ];

        for (query, min_docs) in queries {
            let before_chunks = {
                let guard = kb.state.lock().unwrap();
                let cat = guard.categories.iter().find(|c| c.id == cat_id).unwrap();
                let cat_docs = guard.docs.get(cat_id).map(Vec::as_slice).unwrap_or(&[]);
                let ctx = RetrieveContext {
                    docs: cat_docs,
                    chunks_by_doc: &guard.chunks,
                    has_secret: false,
                };
                let mut raw = retrieve_from_local_chunks(cat, query, &ctx, true);
                raw.sort_by(|a, b| {
                    b.score
                        .total_cmp(&a.score)
                        .then_with(|| b.matched_keywords.len().cmp(&a.matched_keywords.len()))
                        .then_with(|| a.doc_id.cmp(&b.doc_id))
                        .then_with(|| a.chunk_index.cmp(&b.chunk_index))
                });
                raw.truncate(4_usize);
                raw
            };
            let before_docs: HashSet<&str> =
                before_chunks.iter().map(|c| c.doc_id.as_str()).collect();
            let before_chars: usize = before_chunks.iter().map(|c| c.text.chars().count()).sum();

            let after = kb.retrieve(
                query,
                &[cat_id.to_owned()],
                true,
                DEFAULT_MIN_CONFIDENCE,
            );
            let after_docs: HashSet<&str> =
                after.chunks.iter().map(|c| c.doc_id.as_str()).collect();
            let after_chunk_chars: usize = after.chunks.iter().map(|c| c.text.chars().count()).sum();
            let after_catalog_chars: usize =
                after.catalog.as_ref().map_or(0_usize, |s| s.chars().count());
            let after_summary_chars: usize =
                after.summary.as_ref().map_or(0_usize, |s| s.chars().count());
            let after_chars = after_chunk_chars + after_catalog_chars + after_summary_chars;
            assert!(
                after_chars <= kb_index::MAX_RETRIEVAL_CONTEXT_CHARS,
                "after_chars={after_chars} vuot ngan sach cho {query:?}"
            );

            eprintln!(
                "query={query:?} | before: docs={}, chunks={}, chars={before_chars}, has_catalog=false | after: docs={}, chunks={}, chars={after_chars} (chunks_chars={after_chunk_chars}, catalog_chars={after_catalog_chars}), has_catalog={}, catalog_only={}, summary={:?}, grounded={}",
                before_docs.len(),
                before_chunks.len(),
                after_docs.len(),
                after.chunks.len(),
                after.catalog.is_some(),
                after.catalog_only,
                after.summary,
                after.grounded,
            );
            assert!(after.grounded && after.catalog.is_some(), "{query:?}");
            assert_eq!(after.catalog_only, min_docs == 0, "{query:?}");
            assert!(after_docs.len() >= min_docs, "{query:?}: {}", after_docs.len());
            if query == "Giá ổ cắm" {
                let matched_sockets = after_docs.iter().filter(|&&id| socket_ids.contains(id)).count();
                assert!(matched_sockets >= min_docs, "{query:?}: {matched_sockets} tiêu đề ổ cắm");
            }
        }
    }

    #[test]
    fn kb_tools_respect_public_only_and_structured_detection() {
        let fx = crate::test_support::Fixture::new();
        let kb = KbStore::new(&fx.0);

        let private_cat = kb
            .create_category("Nội bộ riêng tư", false, "Kho nội bộ", Some("rieng-tu"))
            .unwrap();
        let public_cat = kb
            .create_category("Sản phẩm công khai", true, "Kho công khai", Some("cong-khai"))
            .unwrap();
        let plain_cat = kb
            .create_category("Văn bản thường", true, "Tài liệu văn bản", Some("van-ban"))
            .unwrap();

        let priv_body = "# Khóa bí mật X1\n\n- Tên: Khóa bí mật X1\n- Mã: BM-X1\n- Giá: 990000 VND\n- Nhóm: Khóa nội bộ\n\nMô tả chi tiết nội bộ bí mật cho sản phẩm X1.";
        let priv_doc = kb
            .add_doc(&private_cat.id, "priv-x1.md", priv_body.as_bytes())
            .unwrap();

        let pub_body = "# Đèn thông minh A1\n\n- Tên: Đèn thông minh A1\n- Mã: CK-A1\n- Giá: 250000 VND\n- Nhóm: Đèn chiếu sáng\n\nMô tả công khai đèn thông minh A1 tiết kiệm điện.";
        let pub_doc = kb
            .add_doc(&public_cat.id, "pub-a1.md", pub_body.as_bytes())
            .unwrap();

        let plain_body = "# Hướng dẫn bảo hành chung\n\nSản phẩm được bảo hành 12 tháng tại trung tâm chính hãng.";
        kb.add_doc(&plain_cat.id, "bao-hanh.md", plain_body.as_bytes())
            .unwrap();

        assert!(!kb.has_structured_products(std::slice::from_ref(&plain_cat.id), true));
        assert!(!kb.has_structured_products(std::slice::from_ref(&plain_cat.id), false));
        assert!(!kb.has_structured_products(std::slice::from_ref(&private_cat.id), true));
        assert!(kb.has_structured_products(std::slice::from_ref(&private_cat.id), false));
        assert!(kb.has_structured_products(std::slice::from_ref(&public_cat.id), true));

        let mixed_ids = vec![private_cat.id.clone(), public_cat.id.clone()];

        let muc_luc_pub = kb.run_kb_tool(
            "kho_muc_luc",
            &serde_json::json!({}),
            &mixed_ids,
            true,
        );
        assert!(!muc_luc_pub.contains("Khóa bí mật"));
        assert!(!muc_luc_pub.contains("BM-X1"));
        assert!(!muc_luc_pub.contains(&priv_doc.id));
        assert!(!muc_luc_pub.contains("Khóa nội bộ"));

        let muc_luc_staff = kb.run_kb_tool(
            "kho_muc_luc",
            &serde_json::json!({}),
            std::slice::from_ref(&private_cat.id),
            false,
        );
        assert!(muc_luc_staff.contains("Nội bộ") || muc_luc_staff.contains("Khóa"));

        let search_args = serde_json::json!({
            "tu_khoa": "Khóa bí mật",
            "query": "Khóa bí mật",
            "q": "Khóa bí mật",
        });
        let tim_pub = kb.run_kb_tool("kho_tim", &search_args, &mixed_ids, true);
        assert!(!tim_pub.contains("Khóa bí mật"));
        assert!(!tim_pub.contains("BM-X1"));
        assert!(!tim_pub.contains(&priv_doc.id));

        let tim_staff = kb.run_kb_tool("kho_tim", &search_args, &mixed_ids, false);
        assert!(tim_staff.contains("Khóa bí mật X1"));
        assert!(tim_staff.contains(&priv_doc.id));

        let chi_tiet_priv_blocked = kb.run_kb_tool(
            kb_tools::TOOL_CHI_TIET,
            &serde_json::json!({ "id": priv_doc.id }),
            &mixed_ids,
            true,
        );
        assert!(chi_tiet_priv_blocked.contains("khong_tim_thay_san_pham"));
        assert!(!chi_tiet_priv_blocked.contains("Khóa bí mật"));
        assert!(!chi_tiet_priv_blocked.contains("Mô tả chi tiết nội bộ bí mật"));

        let chi_tiet_priv_ok = kb.run_kb_tool(
            kb_tools::TOOL_CHI_TIET,
            &serde_json::json!({ "id": priv_doc.id }),
            &mixed_ids,
            false,
        );
        assert!(chi_tiet_priv_ok.contains(&priv_doc.id));
        assert!(chi_tiet_priv_ok.contains("Khóa bí mật X1"));
        assert!(chi_tiet_priv_ok.contains("BM-X1"));
        assert!(chi_tiet_priv_ok.contains("Mô tả chi tiết nội bộ bí mật cho sản phẩm X1."));

        let chi_tiet_pub = kb.run_kb_tool(
            kb_tools::TOOL_CHI_TIET,
            &serde_json::json!({ "id": pub_doc.id }),
            &mixed_ids,
            true,
        );
        assert!(chi_tiet_pub.contains(&pub_doc.id));
        assert!(chi_tiet_pub.contains("Đèn thông minh A1"));
        assert!(chi_tiet_pub.contains("Mô tả công khai đèn thông minh A1 tiết kiệm điện."));

        let chi_tiet_invalid = kb.run_kb_tool(
            kb_tools::TOOL_CHI_TIET,
            &serde_json::json!({ "id": "../bad" }),
            &mixed_ids,
            true,
        );
        assert!(chi_tiet_invalid.contains("id_khong_hop_le"));

        let chi_tiet_missing = kb.run_kb_tool(
            kb_tools::TOOL_CHI_TIET,
            &serde_json::json!({ "id": "khong-ton-tai" }),
            &mixed_ids,
            true,
        );
        assert!(chi_tiet_missing.contains("khong_tim_thay_san_pham"));
    }
}
