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
        let query_tokens_raw = tokenize(query);
        let mut seen_qt: HashSet<String> = HashSet::new();
        let mut query_tokens: Vec<String> = Vec::new();
        for tok in &query_tokens_raw {
            if seen_qt.insert(tok.clone()) {
                query_tokens.push(tok.clone());
            }
        }
        if query_tokens.is_empty() {
            return AdapterRetrieveOutcome::Chunks(Vec::new());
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

                cat_chunks.push(RetrievedChunk {
                    category_id: category.id.clone(),
                    category_label: category.label.clone(),
                    doc_id: doc.id.clone(),
                    filename: doc.filename.clone(),
                    chunk_index: chunk_idx,
                    text: chunk_text.clone(),
                    score,
                    matched_keywords,
                });
            }
        }
        AdapterRetrieveOutcome::Chunks(cat_chunks)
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

    pub fn online() -> Self {
        Self {
            kind: KbSourceKind::Online,
            message: "Ket noi nguon truc tuyen can module dong bo o ban P2b.",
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
            net_guard::validate_ai_url(raw_url, ralo_port)?;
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

            *cfg = KbSourceConfig {
                online_url: clean_url,
                online_auth_type: auth_type,
                online_auth_header: auth_header,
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
    secrets: BTreeMap<String, String>,
    adapters: HashMap<KbSourceKind, Arc<dyn KbSourceAdapter>>,
}

pub struct KbStore {
    kb_dir: PathBuf,
    state: Mutex<KbState>,
}

impl KbStore {
    pub fn new(dir: &Path) -> Self {
        let kb_dir = dir.join("ai_kb");
        let categories = load_categories(&kb_dir.join("categories.json"));
        let secrets = load_secrets(&kb_dir.join("secrets.json"));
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
        let mut adapters: HashMap<KbSourceKind, Arc<dyn KbSourceAdapter>> = HashMap::new();
        adapters.insert(KbSourceKind::Upload, Arc::new(UploadAdapter));
        adapters.insert(KbSourceKind::Mcp, Arc::new(StubConnectorAdapter::mcp()));
        adapters.insert(KbSourceKind::Drive, Arc::new(StubConnectorAdapter::drive()));
        adapters.insert(KbSourceKind::Online, Arc::new(StubConnectorAdapter::online()));
        Self {
            kb_dir,
            state: Mutex::new(KbState {
                categories,
                docs,
                chunks,
                secrets,
                adapters,
            }),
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
            };
        }

        if tokenize(query).is_empty() {
            return RetrievalResult {
                grounded: false,
                confidence: 0.0_f64,
                routed_category_id: None,
                routed_category_label: None,
                chunks: Vec::new(),
                reason: "khong_du_tu_khoa",
            };
        }

        let mut best_cat: Option<(Category, Vec<RetrievedChunk>, f64)> = None;
        let mut any_ready_attempted = false;
        let mut first_unavailable: Option<(Category, &'static str)> = None;

        for cat in eligible_cats {
            let Some(adapter) = st.adapters.get(&cat.source_type) else {
                first_unavailable.get_or_insert((cat, "nguon_can_p2b"));
                continue;
            };
            let cat_docs = st.docs.get(&cat.id).map(Vec::as_slice).unwrap_or(&[]);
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
                };
            }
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

fn load_secrets(path: &Path) -> BTreeMap<String, String> {
    fs::read(path)
        .ok()
        .and_then(|b| serde_json::from_slice::<KbSecretsFile>(&b).ok())
        .map(|f| f.keys)
        .unwrap_or_default()
}
