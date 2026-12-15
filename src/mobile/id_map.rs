//! Ánh xạ 1-1 bền vững giữa ID hệ PC (64-bit) và ID hệ Điện thoại (32-bit)
//! cho bạn bè/người dùng và nhóm, cùng codec socket 10299/10300 và bộ đối soát đa tầng.

use std::{
    collections::{BTreeMap, BTreeSet, HashMap, HashSet},
    fs,
    io::Read,
    path::{Path, PathBuf},
    sync::{Mutex, RwLock},
};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use unicode_normalization::UnicodeNormalization;

use crate::{
    storage::{private_dir, write_private_atomic},
    store::first,
    zalo::{
        contacts::{ContactMeta, classify_contact_meta, is_valid_display_name},
        cursor::text,
    },
};

pub const FILENAME: &str = "id_map.json";
pub const SCHEMA_VERSION: u32 = 1;

pub const CMD_UID_TO_GLOBAL_ID: i16 = 10299;
pub const SUBCMD_UID_TO_GLOBAL_ID: i8 = 0;
pub const CMD_GLOBAL_ID_TO_UID: i16 = 10300;
pub const SUBCMD_GLOBAL_ID_TO_UID: i8 = 0;

const MAX_CACHE_FILE_BYTES: u64 = 2 * 1024 * 1024;
const MAX_ID_MAP_FILE_BYTES: u64 = 8 * 1024 * 1024;
const DEFAULT_AVATAR_MARKERS: [&str; 5] = [
    "default",
    "noavatar",
    "blank",
    "placeholder",
    "ic_default",
];

#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum IdKind {
    User,
    Group,
}

impl IdKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::User => "user",
            Self::Group => "group",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "user" => Some(Self::User),
            "group" => Some(Self::Group),
            _ => None,
        }
    }
}

#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MatchSource {
    Manual,
    GlobalId,
    GlobalIdSocket,
    CloudThread,
    MessageIds,
    Phone,
    AvatarHash,
    DisplayName,
    GroupMembers,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MappingEntry {
    pub kind: IdKind,
    pub pc_id: String,
    pub mobile_id: String,
    pub source: MatchSource,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub matched_msg_ids: Option<usize>,
    #[serde(default)]
    pub updated_at: f64,
    #[serde(default)]
    pub manual: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct UnmappedRecord {
    pub kind: IdKind,
    pub pc_id: String,
    pub reason: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub candidate_mobile_ids: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pc_name: Option<String>,
}

// ---------------------------------------------------------------------------
// ID classifiers & normalizers
// ---------------------------------------------------------------------------

/// Trả về `true` nếu `s` là UID hợp lệ của hệ Điện thoại (số nguyên dương 32-bit).
pub fn is_mobile_id(s: &str) -> bool {
    let t = s.trim();
    !t.is_empty() && t.bytes().all(|b| b.is_ascii_digit()) && t.parse::<u32>().is_ok_and(|n| n > 0)
}

/// Trả về `true` nếu `s` là ID hệ PC (chuỗi số tối đa 32 chữ số lớn hơn `u32::MAX`).
pub fn is_pc_id(s: &str) -> bool {
    let t = s.trim();
    !t.is_empty()
        && t.len() <= 32
        && t.bytes().all(|b| b.is_ascii_digit())
        && t.parse::<u128>().is_ok_and(|n| n > u128::from(u32::MAX))
}

/// Chuẩn hoá `globalId` 32 ký tự chữ hoa/số ASCII.
pub fn normalize_global_id(raw: &str) -> Option<String> {
    let norm = raw.trim().to_ascii_uppercase();
    if norm.len() == 32 && norm.bytes().all(|b| b.is_ascii_uppercase() || b.is_ascii_digit()) {
        Some(norm)
    } else {
        None
    }
}

/// Chuẩn hoá `globalMsgId` là số nguyên dương 64-bit dạng chuỗi chữ số ASCII.
pub fn normalize_global_msg_id(raw: &str) -> Option<String> {
    let t = raw.trim();
    if !t.is_empty() && t.bytes().all(|b| b.is_ascii_digit()) {
        t.parse::<u64>().ok().filter(|&n| n > 0).map(|n| n.to_string())
    } else {
        None
    }
}

/// Chuẩn hoá số điện thoại về dạng chữ số quốc tế (từ chối số bị che `*`).
pub fn normalize_phone(raw: &str) -> Option<String> {
    if raw.contains('*') {
        return None;
    }
    let mut digits: String = raw.chars().filter(char::is_ascii_digit).collect();
    if digits.len() > 10 && digits.starts_with("00") {
        digits = digits[2..].to_owned();
    }
    if digits.starts_with('0') && (9..=11).contains(&digits.len()) {
        digits = format!("84{}", &digits[1..]);
    }
    if (8..=15).contains(&digits.len()) && digits.bytes().any(|b| b != b'0') {
        Some(digits)
    } else {
        None
    }
}

/// Trích và chuẩn hoá phần gốc tên tệp băm ảnh đại diện từ URL CDN (bỏ host, query, fragment, phần mở rộng).
pub fn normalize_avatar_hash(raw: &str) -> Option<String> {
    let mut s = raw.trim();
    if let Some((before, _)) = s.split_once('?') {
        s = before;
    }
    if let Some((before, _)) = s.split_once('#') {
        s = before;
    }
    let lower = s.to_ascii_lowercase();
    if lower.starts_with("http://") || lower.starts_with("https://") {
        if let Some(pos) = s.find("://") {
            let after_scheme = &s[pos + 3..];
            s = match after_scheme.find('/') {
                Some(idx) => &after_scheme[idx + 1..],
                None => "",
            };
        }
    }
    let seg = s.split('/').rfind(|part| !part.is_empty())?;
    let mut stem = seg.to_ascii_lowercase();
    for ext in [".jpeg", ".jpg", ".png", ".webp", ".gif"] {
        if let Some(stripped) = stem.strip_suffix(ext) {
            stem = stripped.to_owned();
            break;
        }
    }
    if stem.is_empty() || stem.len() < 8 {
        return None;
    }
    if DEFAULT_AVATAR_MARKERS.iter().any(|pat| stem.contains(pat)) {
        return None;
    }
    if stem.len() <= 6 && stem.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    Some(stem)
}

/// Chuẩn hoá tên hiển thị theo NFC, gộp khoảng trắng, viết thường; bỏ qua tên giữ chỗ/tự trùng ID.
pub fn normalize_display_name(raw: &str, self_id: &str) -> Option<String> {
    if !is_valid_display_name(raw, self_id) {
        return None;
    }
    let nfc: String = raw.nfc().collect();
    let collapsed = nfc
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase();
    if collapsed.chars().count() >= 2 {
        Some(collapsed)
    } else {
        None
    }
}

// ---------------------------------------------------------------------------
// Mobile socket cmd=10299 & cmd=10300 pure codecs
// ---------------------------------------------------------------------------

/// Đóng gói tham số nhị phân cho lệnh socket `cmd=10299, subcmd=0` (`uid -> globalId`).
pub fn build_uid_to_global_id_params(client_type: u8, client_version: i32, uids: &[i32]) -> Vec<u8> {
    let count = uids.len().min(i16::MAX as usize);
    let mut buf = Vec::with_capacity(13 + count * 4);
    buf.push(client_type);
    buf.extend_from_slice(&client_version.to_le_bytes());
    buf.extend_from_slice(&0_i32.to_le_bytes());
    buf.extend_from_slice(&0_i16.to_le_bytes());
    buf.extend_from_slice(&(count as i16).to_le_bytes());
    for uid in &uids[..count] {
        buf.extend_from_slice(&uid.to_le_bytes());
    }
    buf
}

/// Đóng gói tham số nhị phân cho lệnh socket `cmd=10300, subcmd=0` (`globalId -> uid`).
pub fn build_global_id_to_uid_params(client_type: u8, client_version: i32, global_ids: &[String]) -> Vec<u8> {
    let count = global_ids.len().min(i16::MAX as usize);
    let mut buf = Vec::with_capacity(13 + count * 34);
    buf.push(client_type);
    buf.extend_from_slice(&client_version.to_le_bytes());
    buf.extend_from_slice(&0_i32.to_le_bytes());
    buf.extend_from_slice(&0_i16.to_le_bytes());
    buf.extend_from_slice(&(count as i16).to_le_bytes());
    for gid in &global_ids[..count] {
        let bytes = gid.as_bytes();
        let len = bytes.len().min(i16::MAX as usize);
        buf.extend_from_slice(&(len as i16).to_le_bytes());
        buf.extend_from_slice(&bytes[..len]);
    }
    buf
}

/// Đọc bảng ánh xạ chuỗi từ `val["data"]["data"]` hoặc `val["data"]` của phản hồi socket 10299/10300.
pub fn parse_global_id_map_response(val: &Value) -> HashMap<String, String> {
    let mut out = HashMap::new();
    let Some(data) = val.get("data") else {
        return out;
    };
    let Some(obj) = (match data.get("data") {
        Some(inner) => inner.as_object(),
        None => data.as_object(),
    }) else {
        return out;
    };
    for (k, v) in obj {
        let key = k.trim();
        let val_str = text(v);
        let val_trimmed = val_str.trim();
        if !key.is_empty() && !val_trimmed.is_empty() {
            out.insert(key.to_owned(), val_trimmed.to_owned());
        }
    }
    out
}

// ---------------------------------------------------------------------------
// Candidate types & pure reconciliation engine
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, Default)]
pub struct PcEntity {
    pub pc_id: String,
    pub global_id: Option<String>,
    pub is_cloud: bool,
    pub phone: Option<String>,
    pub avatar: Option<String>,
    pub names: Vec<String>,
    pub msg_ids: Vec<String>,
}

#[derive(Clone, Debug, Default)]
pub struct MobileEntity {
    pub mobile_id: String,
    pub global_id: Option<String>,
    pub is_cloud: bool,
    pub phone: Option<String>,
    pub avatar: Option<String>,
    pub names: Vec<String>,
    pub msg_ids: Vec<String>,
}

#[derive(Clone, Debug, Default)]
pub struct PcGroupEntity {
    pub pc_id: String,
    pub global_id: Option<String>,
    pub avatar: Option<String>,
    pub names: Vec<String>,
    pub sender_pc_ids: Vec<String>,
    pub msg_ids: Vec<String>,
}

#[derive(Clone, Debug, Default)]
pub struct MobileGroupEntity {
    pub mobile_id: String,
    pub global_id: Option<String>,
    pub avatar: Option<String>,
    pub names: Vec<String>,
    pub member_mobile_ids: Vec<String>,
    pub msg_ids: Vec<String>,
}

#[derive(Clone, Debug, Default)]
pub struct ReconcileResult {
    pub entries: Vec<MappingEntry>,
    pub unmapped: Vec<UnmappedRecord>,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct ReconcileOptions {
    pub defer_user_msg_id_matches: bool,
    pub defer_group_msg_id_matches: bool,
}

fn record_ambiguity(
    slot: &mut Option<(&'static str, Vec<String>)>,
    reason: &'static str,
    candidates: impl IntoIterator<Item = String>,
) {
    if slot.is_some() {
        return;
    }
    let unique: BTreeSet<String> = candidates
        .into_iter()
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
        .collect();
    *slot = Some((reason, unique.into_iter().collect()));
}

fn set_ambiguity(
    slot: &mut Option<(&'static str, Vec<String>)>,
    reason: &'static str,
    candidates: impl IntoIterator<Item = String>,
) {
    let unique: BTreeSet<String> = candidates
        .into_iter()
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
        .collect();
    *slot = Some((reason, unique.into_iter().collect()));
}

fn first_valid_pc_name(names: &[String], pc_id: &str) -> Option<String> {
    names
        .iter()
        .map(|s| s.trim())
        .find(|s| is_valid_display_name(s, pc_id))
        .map(str::to_owned)
}

#[allow(clippy::too_many_arguments)]
fn run_key_tier<P, M, K>(
    kind: IdKind,
    source: MatchSource,
    ambiguity_reason: &'static str,
    pc_items: &[P],
    mobile_items: &[M],
    pc_id_fn: impl Fn(&P) -> &str,
    mobile_id_fn: impl Fn(&M) -> &str,
    pc_keys_fn: impl Fn(&P) -> Vec<K>,
    mobile_keys_fn: impl Fn(&M) -> Vec<K>,
    matched_pc_indices: &mut [bool],
    blocked_pc: &[bool],
    matched_pc_ids: &mut HashSet<String>,
    matched_mobile_ids: &mut HashSet<String>,
    ambiguities: &mut [Option<(&'static str, Vec<String>)>],
    entries: &mut Vec<MappingEntry>,
    now: f64,
) where
    K: Eq + std::hash::Hash + Clone + ToString,
{
    // Kiểm tra trùng lặp trên TOÀN BỘ thực thể Điện thoại (kể cả đã ghép ở tầng trước).
    let mut all_mobile_by_key: HashMap<K, BTreeSet<String>> = HashMap::new();
    for m in mobile_items {
        let m_id = mobile_id_fn(m).trim();
        if m_id.is_empty() {
            continue;
        }
        for key in mobile_keys_fn(m) {
            all_mobile_by_key
                .entry(key)
                .or_default()
                .insert(m_id.to_owned());
        }
    }

    let mut proposals: HashMap<String, Vec<(usize, String)>> = HashMap::new();
    for (pc_idx, pc) in pc_items.iter().enumerate() {
        if matched_pc_indices[pc_idx] || blocked_pc[pc_idx] {
            continue;
        }
        let pc_id = pc_id_fn(pc).trim();
        if pc_id.is_empty() || matched_pc_ids.contains(pc_id) {
            continue;
        }
        let mut cands: BTreeSet<String> = BTreeSet::new();
        let mut matched_key_detail: Option<String> = None;
        for key in pc_keys_fn(pc) {
            if let Some(m_ids) = all_mobile_by_key.get(&key) {
                if matched_key_detail.is_none() {
                    matched_key_detail = Some(key.to_string());
                }
                for m_id in m_ids {
                    cands.insert(m_id.clone());
                }
            }
        }
        if cands.len() > 1 {
            record_ambiguity(&mut ambiguities[pc_idx], ambiguity_reason, cands);
        } else if let Some(m_id) = cands.into_iter().next() {
            if !matched_mobile_ids.contains(&m_id) {
                proposals
                    .entry(m_id)
                    .or_default()
                    .push((pc_idx, matched_key_detail.unwrap_or_default()));
            }
        }
    }

    for (m_id, proposers) in proposals {
        if proposers.len() == 1 {
            let (pc_idx, detail) = &proposers[0];
            let pc_id = pc_id_fn(&pc_items[*pc_idx]).trim().to_owned();
            matched_pc_indices[*pc_idx] = true;
            matched_pc_ids.insert(pc_id.clone());
            matched_mobile_ids.insert(m_id.clone());
            entries.push(MappingEntry {
                kind,
                pc_id,
                mobile_id: m_id,
                source,
                detail: (!detail.is_empty()).then(|| detail.clone()),
                matched_msg_ids: None,
                updated_at: now,
                manual: false,
            });
        } else {
            for (pc_idx, _) in proposers {
                record_ambiguity(
                    &mut ambiguities[pc_idx],
                    ambiguity_reason,
                    std::iter::once(m_id.clone()),
                );
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn run_message_ids_tier<P, M>(
    kind: IdKind,
    pc_items: &[P],
    mobile_items: &[M],
    pc_id_fn: impl Fn(&P) -> &str,
    mobile_id_fn: impl Fn(&M) -> &str,
    pc_msg_ids_fn: impl Fn(&P) -> &[String],
    mobile_msg_ids_fn: impl Fn(&M) -> &[String],
    matched_pc_indices: &mut [bool],
    blocked_pc: &mut [bool],
    matched_pc_ids: &mut HashSet<String>,
    matched_mobile_ids: &mut HashSet<String>,
    ambiguities: &mut [Option<(&'static str, Vec<String>)>],
    entries: &mut Vec<MappingEntry>,
    now: f64,
    defer_unique_matches: bool,
) {
    // Kiểm tra trùng lặp trên TOÀN BỘ thực thể Điện thoại (kể cả đã ghép ở tầng trước).
    let mut all_mobile_by_msg_id: HashMap<String, BTreeSet<String>> = HashMap::new();
    for m in mobile_items {
        let m_id = mobile_id_fn(m).trim();
        if m_id.is_empty() {
            continue;
        }
        for raw_msg_id in mobile_msg_ids_fn(m) {
            if let Some(msg_id) = normalize_global_msg_id(raw_msg_id) {
                all_mobile_by_msg_id
                    .entry(msg_id)
                    .or_default()
                    .insert(m_id.to_owned());
            }
        }
    }
    if all_mobile_by_msg_id.is_empty() {
        return;
    }

    let mut proposals: HashMap<String, Vec<(usize, usize)>> = HashMap::new();
    for (pc_idx, pc) in pc_items.iter().enumerate() {
        if matched_pc_indices[pc_idx] {
            continue;
        }
        let pc_id = pc_id_fn(pc).trim();
        if pc_id.is_empty() || matched_pc_ids.contains(pc_id) {
            continue;
        }
        let pc_msg_ids: BTreeSet<String> = pc_msg_ids_fn(pc)
            .iter()
            .filter_map(|raw| normalize_global_msg_id(raw))
            .collect();
        if pc_msg_ids.is_empty() {
            continue;
        }

        let mut overlap_counts: BTreeMap<String, usize> = BTreeMap::new();
        for msg_id in &pc_msg_ids {
            if let Some(m_ids) = all_mobile_by_msg_id.get(msg_id) {
                for m_id in m_ids {
                    *overlap_counts.entry(m_id.clone()).or_insert(0) += 1;
                }
            }
        }
        if overlap_counts.is_empty() {
            continue;
        }
        if overlap_counts.len() > 1 {
            blocked_pc[pc_idx] = true;
            set_ambiguity(
                &mut ambiguities[pc_idx],
                "msg_ids_ambiguous",
                overlap_counts.keys().cloned(),
            );
        } else if let Some((m_id, count)) = overlap_counts.into_iter().next() {
            if matched_mobile_ids.contains(&m_id) {
                blocked_pc[pc_idx] = true;
                set_ambiguity(
                    &mut ambiguities[pc_idx],
                    "msg_ids_ambiguous",
                    std::iter::once(m_id),
                );
            } else {
                // Mã tin toàn cục chỉ thuộc MỘT hội thoại ⇒ trùng với đúng một hội thoại ĐT là đủ để ghép, kể cả khi lịch sử
                // chưa tải hết (14/12: hoãn + chặn ở đây làm Lê Văn Thử mất cặp PC↔ĐT ⇒ hai hội thoại trùng tên, HA tự nghe hỏng).
                let _ = defer_unique_matches;
                proposals.entry(m_id).or_default().push((pc_idx, count));
            }
        }
    }

    for (m_id, proposers) in proposals {
        if proposers.len() == 1 {
            let (pc_idx, count) = proposers[0];
            let pc_id = pc_id_fn(&pc_items[pc_idx]).trim().to_owned();
            matched_pc_indices[pc_idx] = true;
            ambiguities[pc_idx] = None;
            matched_pc_ids.insert(pc_id.clone());
            matched_mobile_ids.insert(m_id.clone());
            entries.push(MappingEntry {
                kind,
                pc_id,
                mobile_id: m_id,
                source: MatchSource::MessageIds,
                detail: Some(format!("{count} msg_ids")),
                matched_msg_ids: Some(count),
                updated_at: now,
                manual: false,
            });
        } else {
            for (pc_idx, _) in proposers {
                blocked_pc[pc_idx] = true;
                set_ambiguity(
                    &mut ambiguities[pc_idx],
                    "msg_ids_ambiguous",
                    std::iter::once(m_id.clone()),
                );
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn restore_preserved_msg_id_entries<P, M>(
    kind: IdKind,
    preserved_msg_ids: &[MappingEntry],
    pc_items: &[P],
    mobile_items: &[M],
    pc_id_fn: impl Fn(&P) -> &str,
    mobile_id_fn: impl Fn(&M) -> &str,
    pc_done: &mut [bool],
    matched_pc_ids: &mut HashSet<String>,
    matched_mobile_ids: &mut HashSet<String>,
    ambiguities: &mut [Option<(&'static str, Vec<String>)>],
    entries: &mut Vec<MappingEntry>,
) {
    let mobile_present: HashSet<&str> = mobile_items
        .iter()
        .map(|m| mobile_id_fn(m).trim())
        .filter(|id| !id.is_empty())
        .collect();
    let mut pc_index_by_id: HashMap<&str, usize> = HashMap::new();
    for (idx, pc) in pc_items.iter().enumerate() {
        let id = pc_id_fn(pc).trim();
        if !id.is_empty() {
            pc_index_by_id.entry(id).or_insert(idx);
        }
    }

    for prev in preserved_msg_ids {
        if prev.kind != kind || prev.manual || prev.source != MatchSource::MessageIds {
            continue;
        }
        let pc_id = prev.pc_id.trim();
        let m_id = prev.mobile_id.trim();
        if pc_id.is_empty()
            || m_id.is_empty()
            || matched_pc_ids.contains(pc_id)
            || matched_mobile_ids.contains(m_id)
            || (!mobile_present.is_empty() && !mobile_present.contains(m_id))
        {
            continue;
        }
        if let Some(&pc_idx) = pc_index_by_id.get(pc_id) {
            if ambiguities[pc_idx]
                .as_ref()
                .is_some_and(|(r, _)| *r == "msg_ids_ambiguous")
            {
                continue;
            }
            pc_done[pc_idx] = true;
            ambiguities[pc_idx] = None;
        }
        matched_pc_ids.insert(pc_id.to_owned());
        matched_mobile_ids.insert(m_id.to_owned());
        let mut restored = prev.clone();
        restored.pc_id = pc_id.to_owned();
        restored.mobile_id = m_id.to_owned();
        entries.push(restored);
    }
}

/// Bộ đối soát thuần túy giữa danh sách thực thể PC và Điện thoại theo thứ tự ưu tiên chặt chẽ.
pub fn reconcile_candidates(
    existing_manual: &[MappingEntry],
    pc_users: &[PcEntity],
    mobile_users: &[MobileEntity],
    pc_groups: &[PcGroupEntity],
    mobile_groups: &[MobileGroupEntity],
    socket_gid_to_mobile: &HashMap<String, String>,
    now: f64,
) -> ReconcileResult {
    reconcile_candidates_with_options(
        existing_manual,
        &[],
        pc_users,
        mobile_users,
        pc_groups,
        mobile_groups,
        socket_gid_to_mobile,
        now,
        ReconcileOptions::default(),
    )
}

/// Bộ đối soát thuần túy giữa danh sách thực thể PC và Điện thoại với tuỳ chọn bảo toàn và trì hoãn `MessageIds`.
#[allow(clippy::too_many_arguments)]
pub fn reconcile_candidates_with_options(
    existing_manual: &[MappingEntry],
    preserved_msg_ids: &[MappingEntry],
    pc_users: &[PcEntity],
    mobile_users: &[MobileEntity],
    pc_groups: &[PcGroupEntity],
    mobile_groups: &[MobileGroupEntity],
    socket_gid_to_mobile: &HashMap<String, String>,
    now: f64,
    options: ReconcileOptions,
) -> ReconcileResult {
    let mut entries = Vec::new();
    let mut unmapped = Vec::new();

    let mut matched_user_pc_ids: HashSet<String> = HashSet::new();
    let mut matched_user_mobile_ids: HashSet<String> = HashSet::new();
    let mut matched_group_pc_ids: HashSet<String> = HashSet::new();
    let mut matched_group_mobile_ids: HashSet<String> = HashSet::new();

    // Bảo toàn toàn bộ ánh xạ thủ công hiện có và giữ chỗ cả hai chiều.
    for entry in existing_manual {
        let pc_id = entry.pc_id.trim();
        let mobile_id = entry.mobile_id.trim();
        if pc_id.is_empty() || mobile_id.is_empty() {
            continue;
        }
        let (pc_set, mob_set) = match entry.kind {
            IdKind::User => (&mut matched_user_pc_ids, &mut matched_user_mobile_ids),
            IdKind::Group => (&mut matched_group_pc_ids, &mut matched_group_mobile_ids),
        };
        if pc_set.contains(pc_id) || mob_set.contains(mobile_id) {
            continue;
        }
        pc_set.insert(pc_id.to_owned());
        mob_set.insert(mobile_id.to_owned());
        let mut preserved = entry.clone();
        preserved.pc_id = pc_id.to_owned();
        preserved.mobile_id = mobile_id.to_owned();
        entries.push(preserved);
    }

    // -----------------------------------------------------------------------
    // 1. Đối soát người dùng (User)
    // -----------------------------------------------------------------------
    let mut seen_pc_users: HashSet<String> = HashSet::new();
    let mut user_pc_done: Vec<bool> = pc_users
        .iter()
        .map(|pc| {
            let id = pc.pc_id.trim();
            id.is_empty() || matched_user_pc_ids.contains(id) || !seen_pc_users.insert(id.to_owned())
        })
        .collect();
    let mut user_ambiguities: Vec<Option<(&'static str, Vec<String>)>> = vec![None; pc_users.len()];
    let mut user_msg_ids_blocked: Vec<bool> = vec![false; pc_users.len()];

    // Tầng 1: GlobalId / GlobalIdSocket
    {
        let mut all_mobile_by_gid: HashMap<String, BTreeSet<String>> = HashMap::new();
        for m in mobile_users {
            let m_id = m.mobile_id.trim();
            if m_id.is_empty() {
                continue;
            }
            if let Some(gid) = m.global_id.as_deref().and_then(normalize_global_id) {
                all_mobile_by_gid
                    .entry(gid)
                    .or_default()
                    .insert(m_id.to_owned());
            }
        }
        let mut socket_gid_norm: HashMap<String, String> = HashMap::new();
        for (raw_gid, raw_mob) in socket_gid_to_mobile {
            let m_id = raw_mob.trim();
            if m_id.is_empty() {
                continue;
            }
            if let Some(gid) = normalize_global_id(raw_gid) {
                socket_gid_norm.insert(gid, m_id.to_owned());
            }
        }

        let mut proposals: HashMap<String, Vec<(usize, MatchSource, String)>> = HashMap::new();
        for (pc_idx, pc) in pc_users.iter().enumerate() {
            if user_pc_done[pc_idx] {
                continue;
            }
            let Some(gid) = pc.global_id.as_deref().and_then(normalize_global_id) else {
                continue;
            };
            if let Some(cands) = all_mobile_by_gid.get(&gid) {
                if cands.len() > 1 {
                    record_ambiguity(
                        &mut user_ambiguities[pc_idx],
                        "ambiguous_global_id",
                        cands.iter().cloned(),
                    );
                } else if let Some(m_id) = cands.iter().next() {
                    if !matched_user_mobile_ids.contains(m_id) {
                        proposals.entry(m_id.clone()).or_default().push((
                            pc_idx,
                            MatchSource::GlobalId,
                            gid,
                        ));
                    }
                }
            } else if let Some(m_id) = socket_gid_norm.get(&gid) {
                if !matched_user_mobile_ids.contains(m_id) {
                    proposals.entry(m_id.clone()).or_default().push((
                        pc_idx,
                        MatchSource::GlobalIdSocket,
                        gid,
                    ));
                }
            }
        }

        for (m_id, proposers) in proposals {
            if proposers.len() == 1 {
                let (pc_idx, source, gid) = &proposers[0];
                let pc_id = pc_users[*pc_idx].pc_id.trim().to_owned();
                user_pc_done[*pc_idx] = true;
                matched_user_pc_ids.insert(pc_id.clone());
                matched_user_mobile_ids.insert(m_id.clone());
                entries.push(MappingEntry {
                    kind: IdKind::User,
                    pc_id,
                    mobile_id: m_id,
                    source: *source,
                    detail: Some(gid.clone()),
                    matched_msg_ids: None,
                    updated_at: now,
                    manual: false,
                });
            } else {
                for (pc_idx, _, _) in proposers {
                    record_ambiguity(
                        &mut user_ambiguities[pc_idx],
                        "ambiguous_global_id",
                        std::iter::once(m_id.clone()),
                    );
                }
            }
        }
    }

    // Tầng 2: CloudThread
    {
        let all_cloud_mobiles: BTreeSet<String> = mobile_users
            .iter()
            .filter(|m| m.is_cloud)
            .map(|m| m.mobile_id.trim().to_owned())
            .filter(|id| !id.is_empty())
            .collect();
        let mut cloud_proposers: Vec<usize> = Vec::new();
        for (pc_idx, pc) in pc_users.iter().enumerate() {
            if user_pc_done[pc_idx] || !pc.is_cloud {
                continue;
            }
            if all_cloud_mobiles.len() > 1 {
                record_ambiguity(
                    &mut user_ambiguities[pc_idx],
                    "ambiguous_cloud_thread",
                    all_cloud_mobiles.iter().cloned(),
                );
            } else if all_cloud_mobiles.len() == 1 {
                cloud_proposers.push(pc_idx);
            }
        }
        if let Some(m_id) = all_cloud_mobiles.iter().next().filter(|_| all_cloud_mobiles.len() == 1)
        {
            if !matched_user_mobile_ids.contains(m_id) {
                if cloud_proposers.len() == 1 {
                    let pc_idx = cloud_proposers[0];
                    let pc_id = pc_users[pc_idx].pc_id.trim().to_owned();
                    user_pc_done[pc_idx] = true;
                    matched_user_pc_ids.insert(pc_id.clone());
                    matched_user_mobile_ids.insert(m_id.clone());
                    entries.push(MappingEntry {
                        kind: IdKind::User,
                        pc_id,
                        mobile_id: m_id.clone(),
                        source: MatchSource::CloudThread,
                        detail: Some("cloud_thread".to_owned()),
                        matched_msg_ids: None,
                        updated_at: now,
                        manual: false,
                    });
                } else if cloud_proposers.len() > 1 {
                    for pc_idx in cloud_proposers {
                        record_ambiguity(
                            &mut user_ambiguities[pc_idx],
                            "ambiguous_cloud_thread",
                            std::iter::once(m_id.clone()),
                        );
                    }
                }
            }
        }
    }

    // Tầng 3: MessageIds
    run_message_ids_tier(
        IdKind::User,
        pc_users,
        mobile_users,
        |pc| pc.pc_id.as_str(),
        |m| m.mobile_id.as_str(),
        |pc| &pc.msg_ids,
        |m| &m.msg_ids,
        &mut user_pc_done,
        &mut user_msg_ids_blocked,
        &mut matched_user_pc_ids,
        &mut matched_user_mobile_ids,
        &mut user_ambiguities,
        &mut entries,
        now,
        options.defer_user_msg_id_matches,
    );
    restore_preserved_msg_id_entries(
        IdKind::User,
        preserved_msg_ids,
        pc_users,
        mobile_users,
        |pc| pc.pc_id.as_str(),
        |m| m.mobile_id.as_str(),
        &mut user_pc_done,
        &mut matched_user_pc_ids,
        &mut matched_user_mobile_ids,
        &mut user_ambiguities,
        &mut entries,
    );

    // Tầng 4: Phone
    run_key_tier(
        IdKind::User,
        MatchSource::Phone,
        "ambiguous_phone",
        pc_users,
        mobile_users,
        |pc| pc.pc_id.as_str(),
        |m| m.mobile_id.as_str(),
        |pc| pc.phone.as_deref().and_then(normalize_phone).into_iter().collect(),
        |m| m.phone.as_deref().and_then(normalize_phone).into_iter().collect(),
        &mut user_pc_done,
        &user_msg_ids_blocked,
        &mut matched_user_pc_ids,
        &mut matched_user_mobile_ids,
        &mut user_ambiguities,
        &mut entries,
        now,
    );

    // Tầng 5: AvatarHash
    run_key_tier(
        IdKind::User,
        MatchSource::AvatarHash,
        "ambiguous_avatar_hash",
        pc_users,
        mobile_users,
        |pc| pc.pc_id.as_str(),
        |m| m.mobile_id.as_str(),
        |pc| pc.avatar.as_deref().and_then(normalize_avatar_hash).into_iter().collect(),
        |m| m.avatar.as_deref().and_then(normalize_avatar_hash).into_iter().collect(),
        &mut user_pc_done,
        &user_msg_ids_blocked,
        &mut matched_user_pc_ids,
        &mut matched_user_mobile_ids,
        &mut user_ambiguities,
        &mut entries,
        now,
    );

    // Tầng 6: DisplayName
    run_key_tier(
        IdKind::User,
        MatchSource::DisplayName,
        "ambiguous_display_name",
        pc_users,
        mobile_users,
        |pc| pc.pc_id.as_str(),
        |m| m.mobile_id.as_str(),
        |pc| {
            let pid = pc.pc_id.trim();
            pc.names
                .iter()
                .filter_map(|n| normalize_display_name(n, pid))
                .collect()
        },
        |m| {
            let mid = m.mobile_id.trim();
            m.names
                .iter()
                .filter_map(|n| normalize_display_name(n, mid))
                .collect()
        },
        &mut user_pc_done,
        &user_msg_ids_blocked,
        &mut matched_user_pc_ids,
        &mut matched_user_mobile_ids,
        &mut user_ambiguities,
        &mut entries,
        now,
    );

    // Ghi nhận người dùng PC chưa ghép được.
    for (pc_idx, pc) in pc_users.iter().enumerate() {
        if user_pc_done[pc_idx] {
            continue;
        }
        let pc_id = pc.pc_id.trim();
        if pc_id.is_empty() {
            continue;
        }
        let pc_name = first_valid_pc_name(&pc.names, pc_id);
        if let Some((reason, cands)) = user_ambiguities[pc_idx].take() {
            unmapped.push(UnmappedRecord {
                kind: IdKind::User,
                pc_id: pc_id.to_owned(),
                reason: reason.to_owned(),
                candidate_mobile_ids: cands,
                pc_name,
            });
        } else {
            let has_metadata = pc.global_id.as_deref().and_then(normalize_global_id).is_some()
                || pc.is_cloud
                || pc.msg_ids.iter().any(|m| normalize_global_msg_id(m).is_some())
                || pc.phone.as_deref().and_then(normalize_phone).is_some()
                || pc.avatar.as_deref().and_then(normalize_avatar_hash).is_some()
                || pc
                    .names
                    .iter()
                    .any(|n| normalize_display_name(n, pc_id).is_some());
            unmapped.push(UnmappedRecord {
                kind: IdKind::User,
                pc_id: pc_id.to_owned(),
                reason: if has_metadata { "no_match" } else { "no_metadata" }.to_owned(),
                candidate_mobile_ids: Vec::new(),
                pc_name,
            });
        }
    }

    // -----------------------------------------------------------------------
    // 2. Đối soát nhóm (Group) dùng bản đồ User vừa tổng hợp
    // -----------------------------------------------------------------------
    let user_pc_to_mobile: HashMap<String, String> = entries
        .iter()
        .filter(|e| e.kind == IdKind::User)
        .map(|e| (e.pc_id.clone(), e.mobile_id.clone()))
        .collect();

    let mut seen_pc_groups: HashSet<String> = HashSet::new();
    let mut group_pc_done: Vec<bool> = pc_groups
        .iter()
        .map(|pg| {
            let id = pg.pc_id.trim();
            id.is_empty()
                || matched_group_pc_ids.contains(id)
                || !seen_pc_groups.insert(id.to_owned())
        })
        .collect();
    let mut group_ambiguities: Vec<Option<(&'static str, Vec<String>)>> = vec![None; pc_groups.len()];
    let mut group_msg_ids_blocked: Vec<bool> = vec![false; pc_groups.len()];

    // Tầng 1: GlobalId
    run_key_tier(
        IdKind::Group,
        MatchSource::GlobalId,
        "ambiguous_global_id",
        pc_groups,
        mobile_groups,
        |pg| pg.pc_id.as_str(),
        |mg| mg.mobile_id.as_str(),
        |pg| pg.global_id.as_deref().and_then(normalize_global_id).into_iter().collect(),
        |mg| mg.global_id.as_deref().and_then(normalize_global_id).into_iter().collect(),
        &mut group_pc_done,
        &group_msg_ids_blocked,
        &mut matched_group_pc_ids,
        &mut matched_group_mobile_ids,
        &mut group_ambiguities,
        &mut entries,
        now,
    );

    // Tầng 2: MessageIds (ưu tiên cao hơn AvatarHash, DisplayName và GroupMembers)
    run_message_ids_tier(
        IdKind::Group,
        pc_groups,
        mobile_groups,
        |pg| pg.pc_id.as_str(),
        |mg| mg.mobile_id.as_str(),
        |pg| &pg.msg_ids,
        |mg| &mg.msg_ids,
        &mut group_pc_done,
        &mut group_msg_ids_blocked,
        &mut matched_group_pc_ids,
        &mut matched_group_mobile_ids,
        &mut group_ambiguities,
        &mut entries,
        now,
        options.defer_group_msg_id_matches,
    );
    restore_preserved_msg_id_entries(
        IdKind::Group,
        preserved_msg_ids,
        pc_groups,
        mobile_groups,
        |pg| pg.pc_id.as_str(),
        |mg| mg.mobile_id.as_str(),
        &mut group_pc_done,
        &mut matched_group_pc_ids,
        &mut matched_group_mobile_ids,
        &mut group_ambiguities,
        &mut entries,
    );

    // Tầng 3: AvatarHash
    run_key_tier(
        IdKind::Group,
        MatchSource::AvatarHash,
        "ambiguous_avatar_hash",
        pc_groups,
        mobile_groups,
        |pg| pg.pc_id.as_str(),
        |mg| mg.mobile_id.as_str(),
        |pg| pg.avatar.as_deref().and_then(normalize_avatar_hash).into_iter().collect(),
        |mg| mg.avatar.as_deref().and_then(normalize_avatar_hash).into_iter().collect(),
        &mut group_pc_done,
        &group_msg_ids_blocked,
        &mut matched_group_pc_ids,
        &mut matched_group_mobile_ids,
        &mut group_ambiguities,
        &mut entries,
        now,
    );

    // Tầng 4: DisplayName
    run_key_tier(
        IdKind::Group,
        MatchSource::DisplayName,
        "ambiguous_display_name",
        pc_groups,
        mobile_groups,
        |pg| pg.pc_id.as_str(),
        |mg| mg.mobile_id.as_str(),
        |pg| {
            let pid = pg.pc_id.trim();
            pg.names
                .iter()
                .filter_map(|n| normalize_display_name(n, pid))
                .collect()
        },
        |mg| {
            let mid = mg.mobile_id.trim();
            mg.names
                .iter()
                .filter_map(|n| normalize_display_name(n, mid))
                .collect()
        },
        &mut group_pc_done,
        &group_msg_ids_blocked,
        &mut matched_group_pc_ids,
        &mut matched_group_mobile_ids,
        &mut group_ambiguities,
        &mut entries,
        now,
    );

    // Tầng 5: GroupMembers (5a tập con >= 2, 5b đa số > 1/2 với tối thiểu 2, 5c giải mơ hồ trùng tên nhờ >= 1 thành viên)
    let mobile_member_sets: Vec<(&str, HashSet<String>)> = mobile_groups
        .iter()
        .filter_map(|mg| {
            let mid = mg.mobile_id.trim();
            if mid.is_empty() {
                return None;
            }
            let set: HashSet<String> = mg
                .member_mobile_ids
                .iter()
                .map(|s| s.trim().to_owned())
                .filter(|s| !s.is_empty())
                .collect();
            Some((mid, set))
        })
        .collect();
    {
        let mobile_member_by_id: HashMap<&str, &HashSet<String>> =
            mobile_member_sets.iter().map(|(id, set)| (*id, set)).collect();
        let mapped_senders_for = |pg: &PcGroupEntity| -> BTreeSet<&str> {
            pg.sender_pc_ids
                .iter()
                .filter_map(|sid| user_pc_to_mobile.get(sid.trim()).map(String::as_str))
                .collect()
        };

        // Lượt 4a: tập con chính xác (mapped_senders.len() >= 2)
        let mut proposals: HashMap<String, Vec<(usize, usize)>> = HashMap::new();
        for (pc_idx, pg) in pc_groups.iter().enumerate() {
            if group_pc_done[pc_idx] || group_msg_ids_blocked[pc_idx] {
                continue;
            }
            let mapped_senders = mapped_senders_for(pg);
            if mapped_senders.len() < 2 {
                continue;
            }
            let cands: BTreeSet<String> = mobile_member_sets
                .iter()
                .filter(|(_, m_set)| mapped_senders.iter().all(|id| m_set.contains(*id)))
                .map(|(mg_id, _)| (*mg_id).to_owned())
                .collect();
            if cands.len() > 1 {
                record_ambiguity(
                    &mut group_ambiguities[pc_idx],
                    "ambiguous_group_members",
                    cands,
                );
            } else if let Some(mg_id) = cands.into_iter().next() {
                if !matched_group_mobile_ids.contains(&mg_id) {
                    proposals
                        .entry(mg_id)
                        .or_default()
                        .push((pc_idx, mapped_senders.len()));
                }
            }
        }

        for (mg_id, proposers) in proposals {
            if proposers.len() == 1 {
                let (pc_idx, count) = proposers[0];
                let pc_id = pc_groups[pc_idx].pc_id.trim().to_owned();
                group_pc_done[pc_idx] = true;
                group_ambiguities[pc_idx] = None;
                matched_group_pc_ids.insert(pc_id.clone());
                matched_group_mobile_ids.insert(mg_id.clone());
                entries.push(MappingEntry {
                    kind: IdKind::Group,
                    pc_id,
                    mobile_id: mg_id,
                    source: MatchSource::GroupMembers,
                    detail: Some(format!("{count} members")),
                    matched_msg_ids: None,
                    updated_at: now,
                    manual: false,
                });
            } else {
                for (pc_idx, _) in proposers {
                    record_ambiguity(
                        &mut group_ambiguities[pc_idx],
                        "ambiguous_group_members",
                        std::iter::once(mg_id.clone()),
                    );
                }
            }
        }

        // Lượt 4b: chịu sai lệch thành viên rời nhóm khi mapped_senders.len() >= 3
        let mut proposals_4b: HashMap<String, Vec<(usize, usize, usize)>> = HashMap::new();
        for (pc_idx, pg) in pc_groups.iter().enumerate() {
            if group_pc_done[pc_idx] || group_msg_ids_blocked[pc_idx] {
                continue;
            }
            let mapped_senders = mapped_senders_for(pg);
            if mapped_senders.len() < 3 {
                continue;
            }
            let cands: BTreeSet<String> = mobile_member_sets
                .iter()
                .filter(|(_, m_set)| {
                    let overlap = mapped_senders.iter().filter(|id| m_set.contains(**id)).count();
                    overlap >= 2 && overlap * 2 > mapped_senders.len()
                })
                .map(|(mg_id, _)| (*mg_id).to_owned())
                .collect();
            if cands.len() > 1 {
                record_ambiguity(
                    &mut group_ambiguities[pc_idx],
                    "ambiguous_group_members",
                    cands,
                );
            } else if let Some(mg_id) = cands.into_iter().next() {
                if !matched_group_mobile_ids.contains(&mg_id) {
                    let overlap = mobile_member_by_id
                        .get(mg_id.as_str())
                        .map(|m_set| mapped_senders.iter().filter(|id| m_set.contains(**id)).count())
                        .unwrap_or(0);
                    proposals_4b
                        .entry(mg_id)
                        .or_default()
                        .push((pc_idx, overlap, mapped_senders.len()));
                }
            }
        }

        for (mg_id, proposers) in proposals_4b {
            if proposers.len() == 1 {
                let (pc_idx, overlap, total) = proposers[0];
                let pc_id = pc_groups[pc_idx].pc_id.trim().to_owned();
                group_pc_done[pc_idx] = true;
                group_ambiguities[pc_idx] = None;
                matched_group_pc_ids.insert(pc_id.clone());
                matched_group_mobile_ids.insert(mg_id.clone());
                entries.push(MappingEntry {
                    kind: IdKind::Group,
                    pc_id,
                    mobile_id: mg_id,
                    source: MatchSource::GroupMembers,
                    detail: Some(format!("{overlap}/{total} members")),
                    matched_msg_ids: None,
                    updated_at: now,
                    manual: false,
                });
            } else {
                for (pc_idx, _, _) in proposers {
                    record_ambiguity(
                        &mut group_ambiguities[pc_idx],
                        "ambiguous_group_members",
                        std::iter::once(mg_id.clone()),
                    );
                }
            }
        }

        // Lượt 4c: giải mơ hồ trùng tên nhóm nhờ >= 1 thành viên đã ánh xạ
        let mut proposals_4c: HashMap<String, Vec<(usize, usize)>> = HashMap::new();
        for (pc_idx, pg) in pc_groups.iter().enumerate() {
            if group_pc_done[pc_idx] || group_msg_ids_blocked[pc_idx] {
                continue;
            }
            let Some(("ambiguous_display_name", ref name_cands)) = group_ambiguities[pc_idx] else {
                continue;
            };
            let mapped_senders = mapped_senders_for(pg);
            if mapped_senders.is_empty() {
                continue;
            }
            let filtered: BTreeSet<String> = name_cands
                .iter()
                .filter(|mg_id| {
                    mobile_member_by_id
                        .get(mg_id.as_str())
                        .is_some_and(|m_set| mapped_senders.iter().all(|id| m_set.contains(*id)))
                })
                .cloned()
                .collect();
            if filtered.len() == 1 {
                let mg_id = filtered.into_iter().next().unwrap();
                if !matched_group_mobile_ids.contains(&mg_id) {
                    proposals_4c
                        .entry(mg_id)
                        .or_default()
                        .push((pc_idx, mapped_senders.len()));
                }
            }
        }

        for (mg_id, proposers) in proposals_4c {
            if proposers.len() == 1 {
                let (pc_idx, count) = proposers[0];
                let pc_id = pc_groups[pc_idx].pc_id.trim().to_owned();
                group_pc_done[pc_idx] = true;
                group_ambiguities[pc_idx] = None;
                matched_group_pc_ids.insert(pc_id.clone());
                matched_group_mobile_ids.insert(mg_id.clone());
                entries.push(MappingEntry {
                    kind: IdKind::Group,
                    pc_id,
                    mobile_id: mg_id,
                    source: MatchSource::GroupMembers,
                    detail: Some(format!("name + {count} members")),
                    matched_msg_ids: None,
                    updated_at: now,
                    manual: false,
                });
            }
        }
    }

    // Ghi nhận nhóm PC chưa ghép được.
    for (pc_idx, pg) in pc_groups.iter().enumerate() {
        if group_pc_done[pc_idx] {
            continue;
        }
        let pc_id = pg.pc_id.trim();
        if pc_id.is_empty() {
            continue;
        }
        let pc_name = first_valid_pc_name(&pg.names, pc_id);
        if let Some((reason, cands)) = group_ambiguities[pc_idx].take() {
            unmapped.push(UnmappedRecord {
                kind: IdKind::Group,
                pc_id: pc_id.to_owned(),
                reason: reason.to_owned(),
                candidate_mobile_ids: cands,
                pc_name,
            });
        } else {
            let has_group_meta = pg.global_id.as_deref().and_then(normalize_global_id).is_some()
                || pg.avatar.as_deref().and_then(normalize_avatar_hash).is_some()
                || pg
                    .names
                    .iter()
                    .any(|n| normalize_display_name(n, pc_id).is_some());
            let distinct_pc_senders: HashSet<&str> = pg
                .sender_pc_ids
                .iter()
                .map(|s| s.trim())
                .filter(|s| !s.is_empty())
                .collect();
            let mapped_senders: BTreeSet<&str> = distinct_pc_senders
                .iter()
                .filter_map(|sid| user_pc_to_mobile.get(*sid).map(String::as_str))
                .collect();
            let mobile_has_any_members = mobile_member_sets.iter().any(|(_, s)| !s.is_empty());

            let (reason, candidate_mobile_ids) = if has_group_meta || mapped_senders.len() >= 2 {
                let r = if mobile_groups.is_empty() {
                    "no_mobile_groups"
                } else if !has_group_meta && !mobile_has_any_members {
                    "mobile_group_members_unavailable"
                } else {
                    "no_match"
                };
                (r.to_owned(), Vec::new())
            } else if mapped_senders.len() == 1 {
                let only_sender = *mapped_senders.iter().next().unwrap();
                let single_cands: Vec<String> = mobile_member_sets
                    .iter()
                    .filter(|(_, m_set)| m_set.contains(only_sender))
                    .map(|(mg_id, _)| (*mg_id).to_owned())
                    .collect::<BTreeSet<String>>()
                    .into_iter()
                    .collect();
                if single_cands.is_empty() {
                    ("insufficient_senders_no_match".to_owned(), Vec::new())
                } else {
                    ("insufficient_senders".to_owned(), single_cands)
                }
            } else if !distinct_pc_senders.is_empty() {
                ("senders_unmapped".to_owned(), Vec::new())
            } else {
                ("only_self_or_no_senders".to_owned(), Vec::new())
            };
            unmapped.push(UnmappedRecord {
                kind: IdKind::Group,
                pc_id: pc_id.to_owned(),
                reason,
                candidate_mobile_ids,
                pc_name,
            });
        }
    }

    entries.sort_by(|a, b| a.kind.cmp(&b.kind).then_with(|| a.pc_id.cmp(&b.pc_id)));
    unmapped.sort_by(|a, b| a.kind.cmp(&b.kind).then_with(|| a.pc_id.cmp(&b.pc_id)));
    ReconcileResult { entries, unmapped }
}

/// Chọn tập `globalMsgId` mục tiêu của các nhóm PC chưa ghép cục bộ và xếp hạng chỉ số nhóm Điện thoại cần truy vấn lịch sử tin nhắn (có báo `truncated`).
pub fn select_group_msg_id_targets_capped(
    existing_verified: &[MappingEntry],
    pc_groups: &[PcGroupEntity],
    mobile_groups: &[MobileGroupEntity],
    user_pc_to_mobile: &HashMap<String, String>,
    max_groups: usize,
) -> (HashSet<String>, Vec<usize>, bool) {
    if max_groups == 0 || pc_groups.is_empty() || mobile_groups.is_empty() {
        return (HashSet::new(), Vec::new(), false);
    }

    let mut matched_pc_ids: HashSet<String> = HashSet::new();
    let mut matched_mobile_ids: HashSet<String> = HashSet::new();
    for entry in existing_verified {
        if entry.kind != IdKind::Group {
            continue;
        }
        let pc_id = entry.pc_id.trim();
        let mobile_id = entry.mobile_id.trim();
        if pc_id.is_empty() || mobile_id.is_empty() {
            continue;
        }
        matched_pc_ids.insert(pc_id.to_owned());
        matched_mobile_ids.insert(mobile_id.to_owned());
    }

    // Loại trừ các nhóm đã khớp chắc chắn qua GlobalId 1-1.
    let mut all_mobile_by_gid: HashMap<String, BTreeSet<String>> = HashMap::new();
    for mg in mobile_groups {
        let m_id = mg.mobile_id.trim();
        if m_id.is_empty() {
            continue;
        }
        if let Some(gid) = mg.global_id.as_deref().and_then(normalize_global_id) {
            all_mobile_by_gid
                .entry(gid)
                .or_default()
                .insert(m_id.to_owned());
        }
    }
    let mut gid_proposals: HashMap<String, Vec<String>> = HashMap::new();
    let mut seen_pc_ids: HashSet<String> = HashSet::new();
    for pg in pc_groups {
        let pc_id = pg.pc_id.trim();
        if pc_id.is_empty()
            || matched_pc_ids.contains(pc_id)
            || !seen_pc_ids.insert(pc_id.to_owned())
        {
            continue;
        }
        let Some(gid) = pg.global_id.as_deref().and_then(normalize_global_id) else {
            continue;
        };
        if let Some(cands) = all_mobile_by_gid.get(&gid) {
            if cands.len() == 1 {
                let m_id = cands.iter().next().unwrap();
                if !matched_mobile_ids.contains(m_id) {
                    gid_proposals
                        .entry(m_id.clone())
                        .or_default()
                        .push(pc_id.to_owned());
                }
            }
        }
    }
    for (m_id, proposers) in gid_proposals {
        if proposers.len() == 1 {
            matched_pc_ids.insert(proposers.into_iter().next().unwrap());
            matched_mobile_ids.insert(m_id);
        }
    }

    // Lập bản đồ msg_id -> tập mobile_id có overlap cục bộ để giữ mục tiêu chỉ mới khớp <= 1 nhóm Điện thoại.
    let mut local_mobile_by_msg_id: HashMap<String, HashSet<String>> = HashMap::new();
    for mg in mobile_groups {
        let m_id = mg.mobile_id.trim();
        if m_id.is_empty() {
            continue;
        }
        for raw in &mg.msg_ids {
            if let Some(msg_id) = normalize_global_msg_id(raw) {
                local_mobile_by_msg_id
                    .entry(msg_id)
                    .or_default()
                    .insert(m_id.to_owned());
            }
        }
    }

    let mut target_pc_msg_ids: HashSet<String> = HashSet::new();
    let mut target_mapped_senders: HashSet<String> = HashSet::new();
    let mut target_pc_local_overlaps: Vec<HashSet<String>> = Vec::new();
    let mut seen_target_pc_ids: HashSet<String> = HashSet::new();
    for pg in pc_groups {
        let pc_id = pg.pc_id.trim();
        if pc_id.is_empty()
            || matched_pc_ids.contains(pc_id)
            || !seen_target_pc_ids.insert(pc_id.to_owned())
        {
            continue;
        }
        let norm_msg_ids: Vec<String> = pg
            .msg_ids
            .iter()
            .filter_map(|raw| normalize_global_msg_id(raw))
            .collect();
        if norm_msg_ids.is_empty() {
            continue;
        }
        let mut local_overlap_mobiles: HashSet<String> = HashSet::new();
        for msg_id in &norm_msg_ids {
            if let Some(m_ids) = local_mobile_by_msg_id.get(msg_id) {
                local_overlap_mobiles.extend(m_ids.iter().cloned());
            }
        }
        if local_overlap_mobiles.len() >= 2 {
            continue;
        }
        target_pc_msg_ids.extend(norm_msg_ids);
        for raw_sid in &pg.sender_pc_ids {
            if let Some(m_uid) = user_pc_to_mobile.get(raw_sid.trim()) {
                let trimmed = m_uid.trim();
                if !trimmed.is_empty() {
                    target_mapped_senders.insert(trimmed.to_owned());
                }
            }
        }
        target_pc_local_overlaps.push(local_overlap_mobiles);
    }

    if target_pc_msg_ids.is_empty() {
        return (HashSet::new(), Vec::new(), false);
    }

    let mut candidates: Vec<(usize, usize)> = Vec::new();
    let mut seen_mobile_ids: HashSet<String> = HashSet::new();
    for (idx, mg) in mobile_groups.iter().enumerate() {
        let m_id = mg.mobile_id.trim();
        if m_id.is_empty()
            || matched_mobile_ids.contains(m_id)
            || !seen_mobile_ids.insert(m_id.to_owned())
        {
            continue;
        }
        if !target_pc_local_overlaps.is_empty()
            && target_pc_local_overlaps
                .iter()
                .all(|set| set.contains(m_id))
        {
            continue;
        }
        let overlap = if target_mapped_senders.is_empty() {
            0
        } else {
            mg.member_mobile_ids
                .iter()
                .map(|s| s.trim())
                .filter(|s| !s.is_empty() && target_mapped_senders.contains(*s))
                .collect::<HashSet<_>>()
                .len()
        };
        candidates.push((overlap, idx));
    }

    candidates.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    let truncated = candidates.len() > max_groups;
    let selected_indices = candidates
        .into_iter()
        .take(max_groups)
        .map(|(_, idx)| idx)
        .collect();
    (target_pc_msg_ids, selected_indices, truncated)
}

/// Chọn tập `globalMsgId` mục tiêu của các nhóm PC chưa ghép cục bộ và xếp hạng chỉ số nhóm Điện thoại cần truy vấn lịch sử tin nhắn.
pub fn select_group_msg_id_targets(
    existing_manual: &[MappingEntry],
    pc_groups: &[PcGroupEntity],
    mobile_groups: &[MobileGroupEntity],
    user_pc_to_mobile: &HashMap<String, String>,
    max_groups: usize,
) -> (HashSet<String>, Vec<usize>) {
    let (msg_ids, indices, _) = select_group_msg_id_targets_capped(
        existing_manual,
        pc_groups,
        mobile_groups,
        user_pc_to_mobile,
        max_groups,
    );
    (msg_ids, indices)
}

/// Chọn tập `globalMsgId` mục tiêu của các người dùng PC chưa ghép cục bộ và xếp hạng chỉ số người dùng Điện thoại cần truy vấn lịch sử 1-1 (có báo `truncated`).
pub fn select_user_msg_id_targets_capped(
    existing_verified: &[MappingEntry],
    pc_users: &[PcEntity],
    mobile_users: &[MobileEntity],
    socket_gid_to_mobile: &HashMap<String, String>,
    max_users: usize,
) -> (HashSet<String>, Vec<usize>, bool) {
    if max_users == 0 || pc_users.is_empty() || mobile_users.is_empty() {
        return (HashSet::new(), Vec::new(), false);
    }

    let mut matched_pc_ids: HashSet<String> = HashSet::new();
    let mut matched_mobile_ids: HashSet<String> = HashSet::new();
    for entry in existing_verified {
        if entry.kind != IdKind::User {
            continue;
        }
        let pc_id = entry.pc_id.trim();
        let mobile_id = entry.mobile_id.trim();
        if pc_id.is_empty() || mobile_id.is_empty() {
            continue;
        }
        matched_pc_ids.insert(pc_id.to_owned());
        matched_mobile_ids.insert(mobile_id.to_owned());
    }

    // Loại trừ các người dùng đã khớp chắc chắn qua Tier 1 (GlobalId / GlobalIdSocket).
    {
        let mut all_mobile_by_gid: HashMap<String, BTreeSet<String>> = HashMap::new();
        for m in mobile_users {
            let m_id = m.mobile_id.trim();
            if m_id.is_empty() {
                continue;
            }
            if let Some(gid) = m.global_id.as_deref().and_then(normalize_global_id) {
                all_mobile_by_gid
                    .entry(gid)
                    .or_default()
                    .insert(m_id.to_owned());
            }
        }
        let mut socket_gid_norm: HashMap<String, String> = HashMap::new();
        for (raw_gid, raw_mob) in socket_gid_to_mobile {
            let m_id = raw_mob.trim();
            if m_id.is_empty() {
                continue;
            }
            if let Some(gid) = normalize_global_id(raw_gid) {
                socket_gid_norm.insert(gid, m_id.to_owned());
            }
        }

        let mut gid_proposals: HashMap<String, Vec<String>> = HashMap::new();
        let mut seen_pc_ids: HashSet<String> = HashSet::new();
        for pc in pc_users {
            let pc_id = pc.pc_id.trim();
            if pc_id.is_empty()
                || matched_pc_ids.contains(pc_id)
                || !seen_pc_ids.insert(pc_id.to_owned())
            {
                continue;
            }
            let Some(gid) = pc.global_id.as_deref().and_then(normalize_global_id) else {
                continue;
            };
            if let Some(cands) = all_mobile_by_gid.get(&gid) {
                if cands.len() == 1 {
                    let m_id = cands.iter().next().unwrap();
                    if !matched_mobile_ids.contains(m_id) {
                        gid_proposals
                            .entry(m_id.clone())
                            .or_default()
                            .push(pc_id.to_owned());
                    }
                }
            } else if let Some(m_id) = socket_gid_norm.get(&gid) {
                if !matched_mobile_ids.contains(m_id) {
                    gid_proposals
                        .entry(m_id.clone())
                        .or_default()
                        .push(pc_id.to_owned());
                }
            }
        }
        for (m_id, proposers) in gid_proposals {
            if proposers.len() == 1 {
                matched_pc_ids.insert(proposers.into_iter().next().unwrap());
                matched_mobile_ids.insert(m_id);
            }
        }
    }

    // Loại trừ cặp CloudThread duy nhất (Tier 2).
    {
        let all_cloud_mobiles: BTreeSet<String> = mobile_users
            .iter()
            .filter(|m| m.is_cloud)
            .map(|m| m.mobile_id.trim().to_owned())
            .filter(|id| !id.is_empty())
            .collect();
        let mut cloud_proposers: Vec<String> = Vec::new();
        let mut seen_pc_ids: HashSet<String> = HashSet::new();
        for pc in pc_users {
            let pc_id = pc.pc_id.trim();
            if pc_id.is_empty()
                || matched_pc_ids.contains(pc_id)
                || !seen_pc_ids.insert(pc_id.to_owned())
                || !pc.is_cloud
            {
                continue;
            }
            if all_cloud_mobiles.len() == 1 {
                cloud_proposers.push(pc_id.to_owned());
            }
        }
        if let Some(m_id) = all_cloud_mobiles
            .iter()
            .next()
            .filter(|_| all_cloud_mobiles.len() == 1)
        {
            if !matched_mobile_ids.contains(m_id) && cloud_proposers.len() == 1 {
                matched_pc_ids.insert(cloud_proposers.into_iter().next().unwrap());
                matched_mobile_ids.insert(m_id.clone());
            }
        }
    }

    let mut local_mobile_by_msg_id: HashMap<String, HashSet<String>> = HashMap::new();
    for m in mobile_users {
        let m_id = m.mobile_id.trim();
        if m_id.is_empty() {
            continue;
        }
        for raw in &m.msg_ids {
            if let Some(msg_id) = normalize_global_msg_id(raw) {
                local_mobile_by_msg_id
                    .entry(msg_id)
                    .or_default()
                    .insert(m_id.to_owned());
            }
        }
    }

    let mut target_pc_msg_ids: HashSet<String> = HashSet::new();
    let mut target_phones: HashSet<String> = HashSet::new();
    let mut target_avatars: HashSet<String> = HashSet::new();
    let mut target_names: HashSet<String> = HashSet::new();
    let mut target_pc_local_overlaps: Vec<HashSet<String>> = Vec::new();
    let mut seen_target_pc_ids: HashSet<String> = HashSet::new();

    for pc in pc_users {
        let pc_id = pc.pc_id.trim();
        if pc_id.is_empty()
            || matched_pc_ids.contains(pc_id)
            || !seen_target_pc_ids.insert(pc_id.to_owned())
        {
            continue;
        }
        let norm_msg_ids: Vec<String> = pc
            .msg_ids
            .iter()
            .filter_map(|raw| normalize_global_msg_id(raw))
            .collect();
        if norm_msg_ids.is_empty() {
            continue;
        }
        let mut local_overlap_mobiles: HashSet<String> = HashSet::new();
        for msg_id in &norm_msg_ids {
            if let Some(m_ids) = local_mobile_by_msg_id.get(msg_id) {
                local_overlap_mobiles.extend(m_ids.iter().cloned());
            }
        }
        if local_overlap_mobiles.len() >= 2 {
            continue;
        }
        target_pc_msg_ids.extend(norm_msg_ids);
        if let Some(phone) = pc.phone.as_deref().and_then(normalize_phone) {
            target_phones.insert(phone);
        }
        if let Some(avatar) = pc.avatar.as_deref().and_then(normalize_avatar_hash) {
            target_avatars.insert(avatar);
        }
        for raw_name in &pc.names {
            if let Some(name) = normalize_display_name(raw_name, pc_id) {
                target_names.insert(name);
            }
        }
        target_pc_local_overlaps.push(local_overlap_mobiles);
    }

    if target_pc_msg_ids.is_empty() {
        return (HashSet::new(), Vec::new(), false);
    }

    let mut candidates: Vec<(usize, usize)> = Vec::new();
    let mut seen_mobile_ids: HashSet<String> = HashSet::new();
    for (idx, m) in mobile_users.iter().enumerate() {
        let m_id = m.mobile_id.trim();
        if m_id.is_empty()
            || matched_mobile_ids.contains(m_id)
            || !seen_mobile_ids.insert(m_id.to_owned())
        {
            continue;
        }
        if !target_pc_local_overlaps.is_empty()
            && target_pc_local_overlaps
                .iter()
                .all(|set| set.contains(m_id))
        {
            continue;
        }
        let mut hint_score: usize = 0;
        if m.phone
            .as_deref()
            .and_then(normalize_phone)
            .is_some_and(|p| target_phones.contains(&p))
        {
            hint_score += 1;
        }
        if m.avatar
            .as_deref()
            .and_then(normalize_avatar_hash)
            .is_some_and(|a| target_avatars.contains(&a))
        {
            hint_score += 1;
        }
        if m.names
            .iter()
            .filter_map(|n| normalize_display_name(n, m_id))
            .any(|n| target_names.contains(&n))
        {
            hint_score += 1;
        }
        candidates.push((hint_score, idx));
    }

    candidates.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    let truncated = candidates.len() > max_users;
    let selected_indices = candidates
        .into_iter()
        .take(max_users)
        .map(|(_, idx)| idx)
        .collect();
    (target_pc_msg_ids, selected_indices, truncated)
}

/// Chọn tập `globalMsgId` mục tiêu của các người dùng PC chưa ghép cục bộ và xếp hạng chỉ số người dùng Điện thoại cần truy vấn lịch sử 1-1.
pub fn select_user_msg_id_targets(
    existing_verified: &[MappingEntry],
    pc_users: &[PcEntity],
    mobile_users: &[MobileEntity],
    socket_gid_to_mobile: &HashMap<String, String>,
    max_users: usize,
) -> (HashSet<String>, Vec<usize>) {
    let (msg_ids, indices, _) = select_user_msg_id_targets_capped(
        existing_verified,
        pc_users,
        mobile_users,
        socket_gid_to_mobile,
        max_users,
    );
    (msg_ids, indices)
}

// ---------------------------------------------------------------------------
// Local PC disk cache readers & mobile contact extractor
// ---------------------------------------------------------------------------

fn read_json_capped(path: &Path, max_bytes: u64) -> Option<Value> {
    let file = fs::File::open(path).ok()?;
    let mut raw = Vec::new();
    file.take(max_bytes + 1).read_to_end(&mut raw).ok()?;
    if raw.len() as u64 > max_bytes {
        return None;
    }
    serde_json::from_slice(&raw).ok()
}

fn non_empty_field(val: &Value, keys: &[&str]) -> Option<String> {
    let s = first(val, keys);
    let trimmed = s.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_owned())
}

const MAX_ENTITY_MSG_IDS: usize = 2000;

fn push_unique_name(names: &mut Vec<String>, raw: &str) {
    let trimmed = raw.trim();
    if !trimmed.is_empty() && !names.iter().any(|existing| existing == trimmed) {
        names.push(trimmed.to_owned());
    }
}

fn push_unique_msg_id_with_set(
    dst: &mut Vec<String>,
    seen: &mut HashSet<String>,
    raw: &str,
) {
    if dst.len() >= MAX_ENTITY_MSG_IDS {
        return;
    }
    if let Some(norm) = normalize_global_msg_id(raw)
        && seen.insert(norm.clone())
    {
        dst.push(norm);
    }
}

/// Đọc `<dir>/profile_sync.json` (tối đa 2 MiB, bỏ qua nếu thiếu/hỏng) và trích các thực thể PC hợp lệ.
pub fn load_pc_profile_sync(dir: &Path) -> HashMap<String, PcEntity> {
    let mut out = HashMap::new();
    let Some(root) = read_json_capped(&dir.join("profile_sync.json"), MAX_CACHE_FILE_BYTES) else {
        return out;
    };
    let Some(snapshots) = root.get("snapshots").and_then(Value::as_object) else {
        return out;
    };
    for (raw_uid, snap) in snapshots {
        let pc_id = raw_uid.trim();
        if !is_pc_id(pc_id) || !snap.is_object() {
            continue;
        }
        let global_id = non_empty_field(snap, &["globalId", "global_id"]);
        let phone = non_empty_field(snap, &["phoneNumber", "phone", "phone_number"]);
        let avatar = non_empty_field(snap, &["avatar", "avt", "fullAvt"]);
        let mut names = Vec::new();
        for key in ["displayName", "zaloName"] {
            if let Some(v) = snap.get(key) {
                push_unique_name(&mut names, &text(v));
            }
        }
        out.insert(
            pc_id.to_owned(),
            PcEntity {
                pc_id: pc_id.to_owned(),
                global_id,
                is_cloud: false,
                phone,
                avatar,
                names,
                msg_ids: Vec::new(),
            },
        );
    }
    out
}

/// Đọc `<dir>/profile_names.json` (tối đa 2 MiB, bỏ qua nếu thiếu/hỏng) và trả về `pc_uid -> name`.
pub fn load_pc_profile_names(dir: &Path) -> HashMap<String, String> {
    let mut out = HashMap::new();
    let Some(root) = read_json_capped(&dir.join("profile_names.json"), MAX_CACHE_FILE_BYTES) else {
        return out;
    };
    let Some(root_map) = root.as_object() else {
        return out;
    };
    // Hỗ trợ cả hai dạng trên đĩa: bọc `entries` hoặc map `pc_uid -> { name }` trực tiếp.
    let map = root_map
        .get("entries")
        .and_then(Value::as_object)
        .unwrap_or(root_map);
    for (raw_uid, val) in map {
        let pc_id = raw_uid.trim();
        if !is_pc_id(pc_id) {
            continue;
        }
        let name = val
            .get("name")
            .and_then(Value::as_str)
            .or_else(|| val.as_str())
            .unwrap_or("")
            .trim();
        if is_valid_display_name(name, pc_id) {
            out.insert(pc_id.to_owned(), name.to_owned());
        }
    }
    out
}

fn collect_friend_items<'a>(raw: &'a Value, out: &mut Vec<&'a Value>) {
    if let Some(arr) = raw.as_array() {
        out.extend(arr.iter());
        return;
    }
    if let Some(obj) = raw.as_object() {
        for key in ["friends", "items", "list", "data", "rows"] {
            if let Some(v) = obj.get(key) {
                if let Some(arr) = v.as_array() {
                    out.extend(arr.iter());
                    return;
                }
            }
        }
        if let Some(data_obj) = obj.get("data").filter(|v| v.is_object()) {
            for key in ["friends", "items", "list", "rows"] {
                if let Some(arr) = data_obj.get(key).and_then(Value::as_array) {
                    out.extend(arr.iter());
                    return;
                }
            }
        }
    }
}

fn collect_group_items<'a>(raw: &'a Value, out: &mut Vec<&'a Value>) {
    if let Some(arr) = raw.as_array() {
        out.extend(arr.iter());
        return;
    }
    if let Some(obj) = raw.as_object() {
        if let Some(pages) = obj.get("pages").and_then(Value::as_array) {
            for page in pages {
                collect_group_items(page, out);
            }
            return;
        }
        for key in ["data", "groups", "list", "groupList", "rows"] {
            if let Some(arr) = obj.get(key).and_then(Value::as_array) {
                out.extend(arr.iter());
                return;
            }
        }
        if let Some(data_obj) = obj.get("data").filter(|v| v.is_object()) {
            for key in ["data", "groups", "list", "groupList", "rows"] {
                if let Some(arr) = data_obj.get(key).and_then(Value::as_array) {
                    out.extend(arr.iter());
                    return;
                }
            }
        }
    }
}

fn merge_friend_item(
    orig: &Value,
    send2me_id: &str,
    friends: &mut Vec<MobileEntity>,
    index: &mut HashMap<String, usize>,
) {
    let item = if orig.get("profile").is_some_and(Value::is_object) {
        &orig["profile"]
    } else {
        orig
    };
    let mut id = first(item, &["userId", "id", "uid"]);
    if id.is_empty() {
        id = first(orig, &["userId", "id", "uid"]);
    }
    let id = id.trim().to_owned();
    if !is_mobile_id(&id) {
        return;
    }

    let global_id = non_empty_field(item, &["globalId", "global_id"])
        .or_else(|| non_empty_field(orig, &["globalId", "global_id"]));
    let phone = non_empty_field(item, &["phoneNumber", "phone", "phone_number"])
        .or_else(|| non_empty_field(orig, &["phoneNumber", "phone", "phone_number"]));
    let avatar = non_empty_field(item, &["avatar", "avt", "fullAvt"])
        .or_else(|| non_empty_field(orig, &["avatar", "avt", "fullAvt"]));
    let is_cloud = (!send2me_id.is_empty() && id == send2me_id)
        || item.get("is_cloud").and_then(Value::as_bool) == Some(true)
        || orig.get("is_cloud").and_then(Value::as_bool) == Some(true)
        || item.get("account_kind").and_then(Value::as_str) == Some("cloud")
        || orig.get("account_kind").and_then(Value::as_str) == Some("cloud");

    let mut names = Vec::new();
    for source in [item, orig] {
        for key in [
            "displayName",
            "dName",
            "dpn",
            "zaloName",
            "name",
            "display_name",
            "zalo_name",
            "username",
            "alias",
        ] {
            if let Some(v) = source.get(key) {
                push_unique_name(&mut names, &text(v));
            }
        }
    }

    if let Some(&pos) = index.get(&id) {
        let existing = &mut friends[pos];
        if existing.global_id.is_none() {
            existing.global_id = global_id;
        }
        if existing.phone.is_none() {
            existing.phone = phone;
        }
        if existing.avatar.is_none() {
            existing.avatar = avatar;
        }
        existing.is_cloud |= is_cloud;
        for name in names {
            push_unique_name(&mut existing.names, &name);
        }
    } else {
        index.insert(id.clone(), friends.len());
        friends.push(MobileEntity {
            mobile_id: id,
            global_id,
            is_cloud,
            phone,
            avatar,
            names,
            msg_ids: Vec::new(),
        });
    }
}

fn extract_group_global_id(item: &Value) -> Option<String> {
    if let Some(gid) = non_empty_field(item, &["globalId", "global_id", "grpGlobalId"]) {
        return Some(gid);
    }
    let extra = item.get("extraInfo")?;
    match extra {
        Value::Object(_) => non_empty_field(extra, &["grpGlobalId"]),
        Value::String(s) => {
            let trimmed = s.trim();
            if trimmed.is_empty() {
                return None;
            }
            let parsed = serde_json::from_str::<Value>(trimmed).ok()?;
            non_empty_field(&parsed, &["grpGlobalId"])
        }
        _ => None,
    }
}

fn harvest_group_member_candidates(
    group_item: &Value,
    send2me_id: &str,
    friends: &mut Vec<MobileEntity>,
    friend_index: &mut HashMap<String, usize>,
) {
    for key in ["currentMems", "topMember", "top_member", "members", "admins"] {
        for raw_member in group_item[key].as_array().into_iter().flatten() {
            if !raw_member.is_object() {
                continue;
            }
            let member = if raw_member.get("profile").is_some_and(Value::is_object) {
                &raw_member["profile"]
            } else {
                raw_member
            };
            let mut id = first(member, &["uid", "userId", "id"]);
            if id.is_empty() {
                id = first(raw_member, &["uid", "userId", "id"]);
            }
            let id = id.trim().to_owned();
            if !is_mobile_id(&id) {
                continue;
            }
            let gid = non_empty_field(member, &["globalId", "global_id"])
                .or_else(|| non_empty_field(raw_member, &["globalId", "global_id"]))
                .and_then(|raw| normalize_global_id(&raw));

            let avatar = non_empty_field(member, &["avatar", "avt", "fullAvt"])
                .or_else(|| non_empty_field(raw_member, &["avatar", "avt", "fullAvt"]));
            let mut names = Vec::new();
            for source in [member, raw_member] {
                for name_key in [
                    "displayName",
                    "dName",
                    "dpn",
                    "zaloName",
                    "name",
                    "display_name",
                    "zalo_name",
                    "username",
                    "alias",
                ] {
                    if let Some(v) = source.get(name_key) {
                        push_unique_name(&mut names, &text(v));
                    }
                }
            }
            if gid.is_none() && avatar.is_none() && names.is_empty() {
                continue;
            }

            if let Some(&pos) = friend_index.get(&id) {
                let existing = &mut friends[pos];
                if existing
                    .global_id
                    .as_deref()
                    .and_then(normalize_global_id)
                    .is_none()
                {
                    if let Some(g) = gid {
                        existing.global_id = Some(g);
                    }
                }
                if existing.avatar.is_none() {
                    existing.avatar = avatar;
                }
                for name in names {
                    push_unique_name(&mut existing.names, &name);
                }
            } else {
                let is_cloud = !send2me_id.is_empty() && id == send2me_id;
                friend_index.insert(id.clone(), friends.len());
                friends.push(MobileEntity {
                    mobile_id: id,
                    global_id: gid,
                    is_cloud,
                    phone: None,
                    avatar,
                    names,
                    msg_ids: Vec::new(),
                });
            }
        }
    }
}

fn merge_group_item(
    item: &Value,
    groups: &mut Vec<MobileGroupEntity>,
    index: &mut HashMap<String, usize>,
) {
    let id = first(item, &["groupId", "id", "gid"]).trim().to_owned();
    if !is_mobile_id(&id) {
        return;
    }
    let global_id = extract_group_global_id(item);
    let avatar = non_empty_field(item, &["groupAvt", "group_avatar", "avt", "avatar", "fullAvt"]);
    let mut names = Vec::new();
    for key in ["name", "groupName", "title", "displayName"] {
        if let Some(v) = item.get(key) {
            push_unique_name(&mut names, &text(v));
        }
    }

    let mut member_ids = Vec::new();
    for key in [
        "member_ids",
        "memberIds",
        "currentMems",
        "updateMems",
        "members",
        "topMember",
        "top_member",
        "admins",
        "adminIds",
        "memVerList",
    ] {
        for v in item[key].as_array().into_iter().flatten() {
            let raw_mid = if v.is_object() {
                first(v, &["id", "userId", "uid"])
            } else {
                text(v)
            };
            let mid = if key == "memVerList" {
                raw_mid.split('_').next().unwrap_or("").trim().to_owned()
            } else {
                raw_mid.trim().to_owned()
            };
            if is_mobile_id(&mid) && !member_ids.contains(&mid) {
                member_ids.push(mid);
            }
        }
    }
    for key in ["creatorId", "owner_id", "ownerId"] {
        if let Some(v) = item.get(key) {
            let raw_mid = if v.is_object() {
                first(v, &["id", "userId", "uid"])
            } else {
                text(v)
            };
            let mid = raw_mid.trim().to_owned();
            if is_mobile_id(&mid) && !member_ids.contains(&mid) {
                member_ids.push(mid);
            }
        }
    }

    if let Some(&pos) = index.get(&id) {
        let existing = &mut groups[pos];
        if existing.global_id.is_none() {
            existing.global_id = global_id;
        }
        if existing.avatar.is_none() {
            existing.avatar = avatar;
        }
        for name in names {
            push_unique_name(&mut existing.names, &name);
        }
        for mid in member_ids {
            if !existing.member_mobile_ids.contains(&mid) {
                existing.member_mobile_ids.push(mid);
            }
        }
    } else {
        index.insert(id.clone(), groups.len());
        groups.push(MobileGroupEntity {
            mobile_id: id,
            global_id,
            avatar,
            names,
            member_mobile_ids: member_ids,
            msg_ids: Vec::new(),
        });
    }
}

/// Trích danh sách ứng viên bạn bè và nhóm Điện thoại từ dữ liệu `contacts_data` (`friends`/`groups` `raw` + `rows`).
pub fn extract_mobile_candidates(
    contacts_data: &Value,
    send2me_id: &str,
) -> (Vec<MobileEntity>, Vec<MobileGroupEntity>) {
    let send2me = send2me_id.trim();
    let mut friends = Vec::new();
    let mut friend_index = HashMap::new();
    if let Some(friends_obj) = contacts_data.get("friends") {
        let mut items = Vec::new();
        if let Some(raw) = friends_obj.get("raw") {
            collect_friend_items(raw, &mut items);
        }
        if let Some(rows) = friends_obj.get("rows").and_then(Value::as_array) {
            items.extend(rows.iter());
        }
        for item in items {
            merge_friend_item(item, send2me, &mut friends, &mut friend_index);
        }
    }

    let mut groups = Vec::new();
    let mut group_index = HashMap::new();
    if let Some(groups_obj) = contacts_data.get("groups") {
        let mut raw_items = Vec::new();
        if let Some(raw) = groups_obj.get("raw") {
            collect_group_items(raw, &mut raw_items);
        }
        for &item in &raw_items {
            harvest_group_member_candidates(item, send2me, &mut friends, &mut friend_index);
            merge_group_item(item, &mut groups, &mut group_index);
        }
        if let Some(rows) = groups_obj.get("rows").and_then(Value::as_array) {
            for item in rows {
                merge_group_item(item, &mut groups, &mut group_index);
            }
        }
    }

    (friends, groups)
}

pub fn merge_mobile_group_detail(
    group_item: &Value,
    send2me_id: &str,
    friends: &mut Vec<MobileEntity>,
    groups: &mut Vec<MobileGroupEntity>,
) {
    let mut friend_index: HashMap<String, usize> = friends
        .iter()
        .enumerate()
        .map(|(i, f)| (f.mobile_id.clone(), i))
        .collect();
    let mut group_index: HashMap<String, usize> = groups
        .iter()
        .enumerate()
        .map(|(i, g)| (g.mobile_id.clone(), i))
        .collect();
    harvest_group_member_candidates(group_item, send2me_id.trim(), friends, &mut friend_index);
    merge_group_item(group_item, groups, &mut group_index);
}

pub(crate) fn mobile_groups_needing_detail(
    contacts_data: &Value,
    mobile_groups: &[MobileGroupEntity],
    mapped_mobile_ids: &HashSet<String>,
    limit: usize,
) -> Vec<i64> {
    let mut reported_counts: HashMap<String, usize> = HashMap::new();
    let mut has_member_list: HashSet<String> = HashSet::new();
    if let Some(groups_obj) = contacts_data.get("groups") {
        let mut items = Vec::new();
        if let Some(raw) = groups_obj.get("raw") {
            collect_group_items(raw, &mut items);
        }
        if let Some(rows) = groups_obj.get("rows").and_then(Value::as_array) {
            items.extend(rows.iter());
        }
        for item in items {
            let gid = first(item, &["groupId", "id", "gid"]).trim().to_owned();
            if !is_mobile_id(&gid) {
                continue;
            }
            if ["currentMems", "memVerList", "members", "member_ids", "memberIds"]
                .iter()
                .any(|key| {
                    item.get(*key)
                        .and_then(Value::as_array)
                        .is_some_and(|a| !a.is_empty())
                })
            {
                has_member_list.insert(gid.clone());
            }
            for key in ["totalMembers", "totalMember", "numMember", "member_count"] {
                if let Some(n) = item.get(key).and_then(|v| {
                    v.as_u64()
                        .or_else(|| v.as_i64().and_then(|i| u64::try_from(i).ok()))
                        .or_else(|| v.as_str().and_then(|s| s.trim().parse::<u64>().ok()))
                }) {
                    let count = usize::try_from(n).unwrap_or(usize::MAX);
                    reported_counts
                        .entry(gid.clone())
                        .and_modify(|cur| *cur = (*cur).max(count))
                        .or_insert(count);
                }
            }
        }
    }

    let mut empty_members = Vec::new();
    let mut partial_members = Vec::new();
    for mg in mobile_groups {
        let mid = mg.mobile_id.trim();
        if mapped_mobile_ids.contains(mid) {
            continue;
        }
        let Ok(gid) = mid.parse::<i64>() else {
            continue;
        };
        if gid <= 0 {
            continue;
        }
        if mg.member_mobile_ids.is_empty() {
            empty_members.push(gid);
        } else if reported_counts
            .get(mid)
            .is_some_and(|&total| total > mg.member_mobile_ids.len())
            || (!reported_counts.contains_key(mid) && !has_member_list.contains(mid))
        {
            partial_members.push(gid);
        }
    }
    empty_members.extend(partial_members);
    empty_members.truncate(limit);
    empty_members
}

fn merge_pc_entity_from_maps(
    entity: &mut PcEntity,
    ev: Option<&crate::store::RawPcThreadEvidence>,
    sync: Option<&PcEntity>,
    profile_name: Option<&str>,
) {
    let pc_id = entity.pc_id.clone();

    if let Some(e) = ev {
        entity.is_cloud |= e.is_cloud;
    }
    if let Some(s) = sync {
        entity.is_cloud |= s.is_cloud;
    }

    if entity
        .global_id
        .as_deref()
        .and_then(normalize_global_id)
        .is_none()
    {
        let mut gid_cands: Vec<&str> = Vec::new();
        if let Some(s) = sync {
            if let Some(g) = s.global_id.as_deref() {
                gid_cands.push(g);
            }
        }
        if let Some(e) = ev {
            for g in &e.global_ids {
                gid_cands.push(g.as_str());
            }
        }
        if let Some(existing) = entity.global_id.as_deref() {
            gid_cands.push(existing);
        }
        if let Some(picked) = gid_cands
            .iter()
            .filter_map(|g| normalize_global_id(g))
            .next()
            .or_else(|| {
                gid_cands
                    .iter()
                    .map(|g| g.trim())
                    .find(|g| !g.is_empty() && *g != "0")
                    .map(str::to_owned)
            })
        {
            entity.global_id = Some(picked);
        }
    }

    if entity.phone.as_deref().and_then(normalize_phone).is_none() {
        let mut phone_cands: Vec<&str> = Vec::new();
        if let Some(s) = sync {
            if let Some(p) = s.phone.as_deref() {
                phone_cands.push(p);
            }
        }
        if let Some(e) = ev {
            for p in &e.phones {
                phone_cands.push(p.as_str());
            }
        }
        if let Some(existing) = entity.phone.as_deref() {
            phone_cands.push(existing);
        }
        if let Some(picked) = phone_cands
            .iter()
            .map(|p| p.trim())
            .find(|p| normalize_phone(p).is_some())
            .or_else(|| {
                phone_cands
                    .iter()
                    .map(|p| p.trim())
                    .find(|p| !p.is_empty() && *p != "0")
            })
        {
            entity.phone = Some(picked.to_owned());
        }
    }

    if entity
        .avatar
        .as_deref()
        .and_then(normalize_avatar_hash)
        .is_none()
    {
        let mut avatar_cands: Vec<&str> = Vec::new();
        if let Some(s) = sync {
            if let Some(a) = s.avatar.as_deref() {
                avatar_cands.push(a);
            }
        }
        if let Some(e) = ev {
            for a in &e.avatars {
                avatar_cands.push(a.as_str());
            }
        }
        if let Some(existing) = entity.avatar.as_deref() {
            avatar_cands.push(existing);
        }
        if let Some(picked) = avatar_cands
            .iter()
            .map(|a| a.trim())
            .find(|a| normalize_avatar_hash(a).is_some())
            .or_else(|| {
                avatar_cands
                    .iter()
                    .map(|a| a.trim())
                    .find(|a| !a.is_empty() && *a != "0")
            })
        {
            entity.avatar = Some(picked.to_owned());
        }
    }

    if let Some(s) = sync {
        for n in &s.names {
            if is_valid_display_name(n, &pc_id) {
                push_unique_name(&mut entity.names, n);
            }
        }
    }
    if let Some(name) = profile_name {
        if is_valid_display_name(name, &pc_id) {
            push_unique_name(&mut entity.names, name);
        }
    }
    if ev.is_some() || sync.is_some() {
        let mut seen_msg_ids: HashSet<String> = entity.msg_ids.iter().cloned().collect();
        if let Some(e) = ev {
            for n in &e.names {
                if is_valid_display_name(n, &pc_id) {
                    push_unique_name(&mut entity.names, n);
                }
            }
            for mid in &e.msg_ids {
                push_unique_msg_id_with_set(&mut entity.msg_ids, &mut seen_msg_ids, mid);
            }
        }
        if let Some(s) = sync {
            for mid in &s.msg_ids {
                push_unique_msg_id_with_set(&mut entity.msg_ids, &mut seen_msg_ids, mid);
            }
        }
    }
}

/// Tổng hợp danh sách thực thể người dùng và nhóm PC từ bằng chứng DB cùng `profile_sync` và `profile_names`.
pub fn build_pc_entities_from_evidence(
    evidence: &[crate::store::RawPcThreadEvidence],
    profile_sync: &HashMap<String, PcEntity>,
    profile_names: &HashMap<String, String>,
) -> (Vec<PcEntity>, Vec<PcGroupEntity>) {
    let mut users_map: BTreeMap<String, PcEntity> = BTreeMap::new();
    let mut groups_map: BTreeMap<String, PcGroupEntity> = BTreeMap::new();

    // Lượt 1: xử lý toàn bộ IdKind::User (chat 1-1) và IdKind::Group (nhóm) trước để tránh sender_hints từ nhóm khóa cứng user.
    for ev in evidence {
        let pc_id = ev.thread_id.trim();
        if !is_pc_id(pc_id) {
            continue;
        }
        let sync = profile_sync.get(pc_id);
        let prof_name = profile_names.get(pc_id).map(String::as_str);

        match IdKind::parse(&ev.kind) {
            Some(IdKind::User) => {
                let entry = users_map
                    .entry(pc_id.to_owned())
                    .or_insert_with(|| PcEntity {
                        pc_id: pc_id.to_owned(),
                        ..Default::default()
                    });
                merge_pc_entity_from_maps(entry, Some(ev), sync, prof_name);
            }
            Some(IdKind::Group) => {
                let entry = groups_map
                    .entry(pc_id.to_owned())
                    .or_insert_with(|| PcGroupEntity {
                        pc_id: pc_id.to_owned(),
                        ..Default::default()
                    });
                if entry
                    .global_id
                    .as_deref()
                    .and_then(normalize_global_id)
                    .is_none()
                {
                    let mut gid_cands: Vec<&str> =
                        ev.global_ids.iter().map(String::as_str).collect();
                    if let Some(s) = sync {
                        if let Some(g) = s.global_id.as_deref() {
                            gid_cands.push(g);
                        }
                    }
                    if let Some(picked) = gid_cands
                        .iter()
                        .filter_map(|g| normalize_global_id(g))
                        .next()
                        .or_else(|| {
                            gid_cands
                                .iter()
                                .map(|g| g.trim())
                                .find(|g| !g.is_empty() && *g != "0")
                                .map(str::to_owned)
                        })
                    {
                        entry.global_id = Some(picked);
                    }
                }
                if entry
                    .avatar
                    .as_deref()
                    .and_then(normalize_avatar_hash)
                    .is_none()
                {
                    let mut avatar_cands: Vec<&str> =
                        ev.avatars.iter().map(String::as_str).collect();
                    if let Some(s) = sync {
                        if let Some(a) = s.avatar.as_deref() {
                            avatar_cands.push(a);
                        }
                    }
                    if let Some(picked) = avatar_cands
                        .iter()
                        .map(|a| a.trim())
                        .find(|a| normalize_avatar_hash(a).is_some())
                        .or_else(|| {
                            avatar_cands
                                .iter()
                                .map(|a| a.trim())
                                .find(|a| !a.is_empty() && *a != "0")
                        })
                    {
                        entry.avatar = Some(picked.to_owned());
                    }
                }
                for n in &ev.names {
                    if is_valid_display_name(n, pc_id) {
                        push_unique_name(&mut entry.names, n);
                    }
                }
                if let Some(name) = prof_name {
                    if is_valid_display_name(name, pc_id) {
                        push_unique_name(&mut entry.names, name);
                    }
                }
                if let Some(s) = sync {
                    for n in &s.names {
                        if is_valid_display_name(n, pc_id) {
                            push_unique_name(&mut entry.names, n);
                        }
                    }
                }
                for raw_sid in &ev.sender_ids {
                    let sid = raw_sid.trim();
                    if is_pc_id(sid) && !entry.sender_pc_ids.iter().any(|x| x == sid) {
                        entry.sender_pc_ids.push(sid.to_owned());
                    }
                }
                for hint in &ev.sender_hints {
                    let sid = hint.sender_id.trim();
                    if is_pc_id(sid) && !entry.sender_pc_ids.iter().any(|x| x == sid) {
                        entry.sender_pc_ids.push(sid.to_owned());
                    }
                }
                let mut seen_msg_ids: HashSet<String> = entry.msg_ids.iter().cloned().collect();
                for mid in &ev.msg_ids {
                    push_unique_msg_id_with_set(&mut entry.msg_ids, &mut seen_msg_ids, mid);
                }
            }
            None => {}
        }
    }

    // Lượt 2: bổ sung sender_hints từ nhóm vào users_map sau khi chat 1-1 đã điền xong.
    for ev in evidence {
        if IdKind::parse(&ev.kind) != Some(IdKind::Group) {
            continue;
        }
        let group_pc_id = ev.thread_id.trim();
        if !is_pc_id(group_pc_id) {
            continue;
        }
        for hint in &ev.sender_hints {
            let sid = hint.sender_id.trim();
            if !is_pc_id(sid) || sid == group_pc_id {
                continue;
            }
            let hint_ev = crate::store::RawPcThreadEvidence {
                kind: "user".to_owned(),
                thread_id: sid.to_owned(),
                is_cloud: false,
                names: hint.names.clone(),
                avatars: hint.avatars.clone(),
                phones: Vec::new(),
                global_ids: hint.global_ids.clone(),
                msg_ids: Vec::new(),
                sender_ids: Vec::new(),
                sender_hints: Vec::new(),
            };
            let hint_sync = profile_sync.get(sid);
            let hint_prof = profile_names.get(sid).map(String::as_str);
            let existed = users_map.contains_key(sid);
            let mut user_entry = users_map
                .get(sid)
                .cloned()
                .unwrap_or_else(|| PcEntity {
                    pc_id: sid.to_owned(),
                    ..Default::default()
                });
            merge_pc_entity_from_maps(
                &mut user_entry,
                Some(&hint_ev),
                hint_sync,
                hint_prof,
            );
            if existed
                || user_entry.global_id.is_some()
                || user_entry.phone.is_some()
                || user_entry.avatar.is_some()
                || user_entry.is_cloud
                || !user_entry.names.is_empty()
            {
                users_map.insert(sid.to_owned(), user_entry);
            }
        }
    }

    // Bổ sung thành viên nhóm là ID PC có trong profile_sync hoặc profile_names dù chưa có chat 1-1.
    let mut extra_senders: BTreeSet<String> = BTreeSet::new();
    for group in groups_map.values() {
        for sid in &group.sender_pc_ids {
            if !users_map.contains_key(sid)
                && (profile_sync.contains_key(sid) || profile_names.contains_key(sid))
            {
                extra_senders.insert(sid.clone());
            }
        }
    }
    for sid in extra_senders {
        let sync = profile_sync.get(&sid);
        let prof_name = profile_names.get(&sid).map(String::as_str);
        let mut entry = PcEntity {
            pc_id: sid.clone(),
            ..Default::default()
        };
        merge_pc_entity_from_maps(&mut entry, None, sync, prof_name);
        if entry.global_id.is_some()
            || entry.phone.is_some()
            || entry.avatar.is_some()
            || entry.is_cloud
            || !entry.names.is_empty()
        {
            users_map.insert(sid, entry);
        }
    }

    (
        users_map.into_values().collect(),
        groups_map.into_values().collect(),
    )
}

/// Gộp các dòng hội thoại trùng lặp giữa ID hệ PC và ID hệ Điện thoại theo `IdMapStore`.
pub fn merge_conversation_rows(rows: Vec<Value>, id_map: &IdMapStore) -> Vec<Value> {
    struct Entry {
        raw_tid: String,
        row: Value,
        last_ts: f64,
        is_canonical: bool,
    }

    let mut grouped: BTreeMap<(IdKind, String), Vec<Entry>> = BTreeMap::new();
    let mut passthrough: Vec<Value> = Vec::new();

    for row in rows {
        let kind_str = row.get("thread_type").and_then(Value::as_str).unwrap_or("");
        let raw_tid = text(row.get("thread_id").unwrap_or(&Value::Null))
            .trim()
            .to_owned();
        let Some(kind) = IdKind::parse(kind_str) else {
            passthrough.push(row);
            continue;
        };
        if raw_tid.is_empty() {
            passthrough.push(row);
            continue;
        }
        let canonical = id_map.canonical_id(kind, &raw_tid);
        let last_ts = row
            .get("last_ts")
            .and_then(Value::as_f64)
            .filter(|v| v.is_finite())
            .unwrap_or(0.0);
        let is_canonical = raw_tid == canonical;
        grouped
            .entry((kind, canonical))
            .or_default()
            .push(Entry {
                raw_tid,
                row,
                last_ts,
                is_canonical,
            });
    }

    let mut out: Vec<Value> = Vec::with_capacity(grouped.len() + passthrough.len());
    for ((_kind, canonical), entries) in grouped {
        let win_idx = entries
            .iter()
            .enumerate()
            .max_by(|(_, a), (_, b)| {
                a.last_ts
                    .total_cmp(&b.last_ts)
                    .then_with(|| a.is_canonical.cmp(&b.is_canonical))
            })
            .map(|(idx, _)| idx)
            .unwrap_or(0);

        let mut total_count: u64 = 0;
        let mut total_incoming: u64 = 0;
        let mut total_unread: u64 = 0;
        let mut min_first_ts: Option<f64> = None;
        let mut max_last_ts: Option<f64> = None;
        let mut merged_meta = ContactMeta::default();
        let mut legacy_ids: BTreeSet<String> = BTreeSet::new();

        for entry in &entries {
            let row = &entry.row;
            total_count = total_count.saturating_add(
                row.get("count").and_then(Value::as_u64).unwrap_or(0),
            );
            total_incoming = total_incoming.saturating_add(
                row.get("incoming_count").and_then(Value::as_u64).unwrap_or(0),
            );
            total_unread = total_unread.saturating_add(
                row.get("unread").and_then(Value::as_u64).unwrap_or(0),
            );

            if let Some(ft) = row
                .get("first_ts")
                .and_then(Value::as_f64)
                .filter(|v| v.is_finite() && *v > 0.0)
            {
                min_first_ts = Some(match min_first_ts {
                    Some(cur) => cur.min(ft),
                    None => ft,
                });
            }
            if let Some(lt) = row
                .get("last_ts")
                .and_then(Value::as_f64)
                .filter(|v| v.is_finite())
            {
                max_last_ts = Some(match max_last_ts {
                    Some(cur) => cur.max(lt),
                    None => lt,
                });
            }

            let meta = classify_contact_meta(row, false, false);
            merged_meta.merge(&meta);

            if entry.raw_tid != canonical {
                legacy_ids.insert(entry.raw_tid.clone());
            }
            if let Some(arr) = row.get("legacy_thread_ids").and_then(Value::as_array) {
                for v in arr {
                    let s = text(v);
                    let s = s.trim();
                    if !s.is_empty() && s != canonical {
                        legacy_ids.insert(s.to_owned());
                    }
                }
            }
        }

        let valid_name = |e: &Entry| -> Option<String> {
            let n = e.row.get("name").and_then(Value::as_str)?.trim();
            if is_valid_display_name(n, &e.raw_tid) && is_valid_display_name(n, &canonical) {
                Some(n.to_owned())
            } else {
                None
            }
        };

        let chosen_name = valid_name(&entries[win_idx])
            .or_else(|| {
                entries
                    .iter()
                    .filter_map(|e| valid_name(e).map(|n| (e.last_ts, e.is_canonical, n)))
                    .max_by(|a, b| a.0.total_cmp(&b.0).then_with(|| a.1.cmp(&b.1)))
                    .map(|(_, _, n)| n)
            })
            .unwrap_or_else(|| {
                entries[win_idx]
                    .row
                    .get("name")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_owned()
            });

        let mut merged_row = entries[win_idx].row.clone();
        if let Some(obj) = merged_row.as_object_mut() {
            obj.insert("thread_id".to_owned(), json!(canonical));
            obj.insert("count".to_owned(), json!(total_count));
            if merged_meta.is_cloud {
                obj.insert("incoming_count".to_owned(), json!(0_u64));
                obj.insert("unread".to_owned(), json!(0_u64));
            } else {
                obj.insert("incoming_count".to_owned(), json!(total_incoming));
                obj.insert("unread".to_owned(), json!(total_unread));
            }
            obj.insert("first_ts".to_owned(), json!(min_first_ts.unwrap_or(0.0)));
            obj.insert("last_ts".to_owned(), json!(max_last_ts.unwrap_or(0.0)));
            obj.insert("name".to_owned(), json!(chosen_name));
            if !legacy_ids.is_empty() {
                let list: Vec<String> = legacy_ids.into_iter().collect();
                obj.insert("legacy_thread_ids".to_owned(), json!(list));
            } else {
                obj.remove("legacy_thread_ids");
            }
            if (merged_meta.is_cloud || merged_meta.is_oa || merged_meta.is_bot)
                && obj.contains_key("stranger")
            {
                obj.insert("stranger".to_owned(), json!(false));
            }
        }
        merged_meta.attach_to_value(&mut merged_row);
        out.push(merged_row);
    }

    out.extend(passthrough);
    out.sort_by(|a, b| {
        let a_ts = a
            .get("last_ts")
            .and_then(Value::as_f64)
            .filter(|v| v.is_finite())
            .unwrap_or(0.0);
        let b_ts = b
            .get("last_ts")
            .and_then(Value::as_f64)
            .filter(|v| v.is_finite())
            .unwrap_or(0.0);
        b_ts.total_cmp(&a_ts)
    });
    out
}

/// Chuẩn hoá ID và khử trùng các dòng danh bạ (`friends.rows` / `groups.rows`) theo `IdMapStore`.
pub fn canonicalize_contacts_value(mut value: Value, id_map: &IdMapStore) -> Value {
    for (section, kind) in [("friends", IdKind::User), ("groups", IdKind::Group)] {
        if let Some(rows_arr) = value
            .get_mut(section)
            .and_then(|s| s.get_mut("rows"))
            .and_then(Value::as_array_mut)
        {
            let taken = std::mem::take(rows_arr);
            let mut seen: HashMap<String, usize> = HashMap::new();
            let mut out: Vec<Value> = Vec::with_capacity(taken.len());
            for mut row in taken {
                let raw_id = text(row.get("id").unwrap_or(&Value::Null))
                    .trim()
                    .to_owned();
                if raw_id.is_empty() {
                    out.push(row);
                    continue;
                }
                let canon = id_map.canonical_id(kind, &raw_id);
                if canon != raw_id
                    && let Some(obj) = row.as_object_mut()
                {
                    obj.insert("id".to_owned(), json!(canon));
                }
                if let Some(&idx) = seen.get(&canon) {
                    let cur_name = out[idx]
                        .get("name")
                        .and_then(Value::as_str)
                        .unwrap_or("");
                    let new_name = row
                        .get("name")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .trim();
                    if !is_valid_display_name(cur_name, &canon)
                        && !new_name.is_empty()
                        && is_valid_display_name(new_name, &raw_id)
                        && is_valid_display_name(new_name, &canon)
                        && let Some(dst) = out[idx].as_object_mut()
                    {
                        dst.insert("name".to_owned(), json!(new_name));
                    }
                    let cur_avatar = out[idx]
                        .get("avatar")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .trim();
                    let new_avatar = row
                        .get("avatar")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .trim();
                    if cur_avatar.is_empty()
                        && !new_avatar.is_empty()
                        && let Some(dst) = out[idx].as_object_mut()
                    {
                        dst.insert("avatar".to_owned(), json!(new_avatar));
                    }
                    if let Some(dst) = out[idx].as_object_mut() {
                        for flag in ["is_cloud", "is_oa", "is_bot", "verified"] {
                            if dst.get(flag).and_then(Value::as_bool) != Some(true)
                                && row.get(flag).and_then(Value::as_bool) == Some(true)
                            {
                                dst.insert(flag.to_owned(), json!(true));
                            }
                        }
                    }
                } else {
                    if kind == IdKind::Group
                        && let Some(obj) = row.as_object_mut()
                    {
                        for mem_key in ["members", "member_ids"] {
                            if let Some(arr) = obj.get_mut(mem_key).and_then(Value::as_array_mut) {
                                for m in arr.iter_mut() {
                                    let raw_m = text(m);
                                    let trimmed_m = raw_m.trim();
                                    if !trimmed_m.is_empty() && trimmed_m != "0" {
                                        let canon_m = id_map.canonical_id(IdKind::User, trimmed_m);
                                        if canon_m != trimmed_m {
                                            *m = json!(canon_m);
                                        }
                                    }
                                }
                            }
                        }
                        if let Some(top_arr) =
                            obj.get_mut("top_members").and_then(Value::as_array_mut)
                        {
                            for tm in top_arr.iter_mut() {
                                if let Some(tm_obj) = tm.as_object_mut() {
                                    canonicalize_obj_id_field(tm_obj, "id", IdKind::User, id_map);
                                }
                            }
                        }
                    }
                    seen.insert(canon, out.len());
                    out.push(row);
                }
            }
            *rows_arr = out;
        }
    }
    if let Some(s2m) = value.get("send2me_id").map(text) {
        let trimmed = s2m.trim();
        if !trimmed.is_empty() {
            let canon = id_map.canonical_id(IdKind::User, trimmed);
            if canon != trimmed
                && let Some(obj) = value.as_object_mut()
            {
                obj.insert("send2me_id".to_owned(), json!(canon));
            }
        }
    }
    value
}

fn canonicalize_obj_id_field(
    obj: &mut serde_json::Map<String, Value>,
    key: &str,
    kind: IdKind,
    id_map: &IdMapStore,
) {
    if let Some(val) = obj.get(key) {
        let raw = text(val);
        let trimmed = raw.trim();
        if !trimmed.is_empty() && trimmed != "0" {
            let canon = id_map.canonical_id(kind, trimmed);
            if canon != trimmed {
                obj.insert(key.to_owned(), json!(canon));
            }
        }
    }
}

fn canonicalize_voip_data_obj(obj: &mut serde_json::Map<String, Value>, id_map: &IdMapStore) {
    // Giữ nguyên uidFrom / fromId ở dạng 32-bit để relay::incoming rút peer_session (u32).
    for key in ["callerId", "partnerId"] {
        canonicalize_obj_id_field(obj, key, IdKind::User, id_map);
    }
    for key in ["groupId", "grid"] {
        canonicalize_obj_id_field(obj, key, IdKind::Group, id_map);
    }
}

/// Chuẩn hoá ID người gọi / nhóm trong lô sự kiện VoIP trước khi đưa vào `CallService`.
pub fn canonicalize_voip_controls_batch(batch: &mut Value, id_map: &IdMapStore) {
    let Some(ctrls) = batch.get_mut("controls").and_then(Value::as_array_mut) else {
        return;
    };
    for ctrl in ctrls {
        let Some(data_val) = ctrl
            .get_mut("content")
            .and_then(Value::as_object_mut)
            .and_then(|c| c.get_mut("data"))
        else {
            continue;
        };
        match data_val {
            Value::Object(map) => canonicalize_voip_data_obj(map, id_map),
            Value::String(s) => {
                if let Ok(mut parsed) = serde_json::from_str::<Value>(s)
                    && let Some(map) = parsed.as_object_mut()
                {
                    canonicalize_voip_data_obj(map, id_map);
                    *s = parsed.to_string();
                }
            }
            _ => {}
        }
    }
}

/// Chuẩn hoá ID trong sự kiện SSE VoIP (`call_signal`) trước khi phát ra ngoài.
pub fn canonicalize_voip_sse_event(ev: &mut Value, id_map: &IdMapStore) {
    let Some(obj) = ev.as_object_mut() else {
        return;
    };
    canonicalize_obj_id_field(obj, "partner_uid", IdKind::User, id_map);
    canonicalize_obj_id_field(obj, "group_id", IdKind::Group, id_map);
    if obj.contains_key("thread_id") {
        let is_group = obj.get("group").and_then(Value::as_bool) == Some(true)
            || obj.get("thread_type").and_then(Value::as_str) == Some("group")
            || obj.get("group_id").is_some();
        let kind = if is_group {
            IdKind::Group
        } else {
            IdKind::User
        };
        canonicalize_obj_id_field(obj, "thread_id", kind, id_map);
    }
    if let Some(data_obj) = obj.get_mut("data").and_then(Value::as_object_mut) {
        for key in ["partnerId", "callerId", "uidFrom", "fromId"] {
            canonicalize_obj_id_field(data_obj, key, IdKind::User, id_map);
        }
        for key in ["groupId", "grid"] {
            canonicalize_obj_id_field(data_obj, key, IdKind::Group, id_map);
        }
    }
}

/// Chuẩn hoá `mentions[].uid` và chủ sở hữu `quote` trong tin nhắn thô từ Mobile socket.
pub fn canonicalize_mentions_and_quote(
    msg: &mut Value,
    id_map: &IdMapStore,
    session_uid: i64,
    own_uid: &str,
) {
    let sess_uid_str = if session_uid > 0 {
        session_uid.to_string()
    } else {
        String::new()
    };
    let own_trimmed = own_uid.trim();
    let canon_user = |raw: &str| -> String {
        let t = raw.trim();
        if t.is_empty() || t == "0" {
            return t.to_owned();
        }
        if !sess_uid_str.is_empty() && t == sess_uid_str && !own_trimmed.is_empty() {
            return own_trimmed.to_owned();
        }
        id_map.canonical_id(IdKind::User, t)
    };
    if let Some(mentions) = msg.get_mut("mentions").and_then(Value::as_array_mut) {
        for item in mentions {
            if let Some(obj) = item.as_object_mut()
                && let Some(uid_val) = obj.get("uid")
            {
                let raw = text(uid_val);
                let canon = canon_user(&raw);
                if !canon.is_empty() && canon != raw.trim() {
                    obj.insert("uid".to_owned(), json!(canon));
                }
            }
        }
    }
    if let Some(quote) = msg.get_mut("quote").and_then(Value::as_object_mut) {
        for key in ["ownerId", "uidFrom", "owner_id", "qmsgOwner"] {
            if let Some(val) = quote.get(key) {
                let raw = text(val);
                let canon = canon_user(&raw);
                if !canon.is_empty() && canon != raw.trim() {
                    quote.insert(key.to_owned(), json!(canon));
                }
            }
        }
    }
}

const SYSTEM_EVENT_UID_KEYS: &[&str] = &[
    "senderId",
    "sourceId",
    "actorId",
    "creatorId",
    "newOwnerId",
    "ownerId",
    "uidFrom",
    "fromU",
    "uidTo",
    "targetId",
    "uid",
    "userId",
    "memberId",
];

const SYSTEM_EVENT_RAW_UID_KEYS: &[&str] = &[
    "uidFrom",
    "fromU",
    "senderId",
    "sourceId",
    "actorId",
    "creatorId",
    "newOwnerId",
    "ownerId",
    "uidTo",
    "targetId",
];

const SYSTEM_EVENT_MEMBER_ARRAY_KEYS: &[&str] = &[
    "updateMems",
    "updateMembers",
    "currentMems",
    "members",
    "targetIds",
    "adminIds",
    "uids",
    "memberIds",
    "mems",
];

const SYSTEM_EVENT_MEMBER_OBJ_UID_KEYS: &[&str] = &["id", "uid", "userId", "memberId"];

const SYSTEM_EVENT_SUBCONTAINER_KEYS: &[&str] = &[
    "extraInfo",
    "params",
    "data",
    "customMsg",
    "paramsExt",
    "extraData",
    "propertyExt",
];

fn canon_system_uid(
    raw: &str,
    id_map: &IdMapStore,
    sess_uid_str: &str,
    own_trimmed: &str,
) -> String {
    let t = raw.trim();
    if t.is_empty() || t == "0" || t == "-1" {
        return t.to_owned();
    }
    if !sess_uid_str.is_empty() && t == sess_uid_str && !own_trimmed.is_empty() {
        return own_trimmed.to_owned();
    }
    id_map.canonical_id(IdKind::User, t)
}

fn canon_system_uid_field(
    map: &mut serde_json::Map<String, Value>,
    key: &str,
    id_map: &IdMapStore,
    sess_uid_str: &str,
    own_trimmed: &str,
) -> bool {
    let Some(val) = map.get(key) else {
        return false;
    };
    let raw = text(val);
    let canon = canon_system_uid(&raw, id_map, sess_uid_str, own_trimmed);
    if !canon.is_empty() && canon != raw.trim() {
        map.insert(key.to_owned(), json!(canon));
        return true;
    }
    false
}

fn canon_system_member_slice(
    arr: &mut [Value],
    uid_keys: &[&str],
    allow_scalar: bool,
    id_map: &IdMapStore,
    sess_uid_str: &str,
    own_trimmed: &str,
) -> bool {
    let mut changed = false;
    for item in arr {
        if let Some(item_obj) = item.as_object_mut() {
            for &id_key in uid_keys {
                changed |=
                    canon_system_uid_field(item_obj, id_key, id_map, sess_uid_str, own_trimmed);
            }
        } else if let Some(s) = item.as_str()
            && s.trim().starts_with('{')
        {
            if let Some(mut parsed) = serde_json::from_str::<Value>(s.trim())
                .ok()
                .filter(Value::is_object)
            {
                let mut item_changed = false;
                if let Some(item_obj) = parsed.as_object_mut() {
                    for &id_key in uid_keys {
                        item_changed |= canon_system_uid_field(
                            item_obj,
                            id_key,
                            id_map,
                            sess_uid_str,
                            own_trimmed,
                        );
                    }
                }
                if item_changed && let Ok(serialized) = serde_json::to_string(&parsed) {
                    *item = Value::String(serialized);
                    changed = true;
                }
            }
        } else if allow_scalar && (item.is_string() || item.is_number()) {
            let raw = text(item);
            let canon = canon_system_uid(&raw, id_map, sess_uid_str, own_trimmed);
            if !canon.is_empty() && canon != raw.trim() {
                *item = json!(canon);
                changed = true;
            }
        }
    }
    changed
}

fn canon_system_member_array(
    arr_val: &mut Value,
    uid_keys: &[&str],
    allow_scalar: bool,
    id_map: &IdMapStore,
    sess_uid_str: &str,
    own_trimmed: &str,
) -> bool {
    if let Some(arr) = arr_val.as_array_mut() {
        return canon_system_member_slice(
            arr,
            uid_keys,
            allow_scalar,
            id_map,
            sess_uid_str,
            own_trimmed,
        );
    }
    if let Some(s) = arr_val.as_str()
        && s.trim().starts_with('[')
        && let Some(mut parsed) = serde_json::from_str::<Value>(s.trim())
            .ok()
            .filter(Value::is_array)
    {
        let arr_changed = parsed.as_array_mut().is_some_and(|arr| {
            canon_system_member_slice(
                arr,
                uid_keys,
                allow_scalar,
                id_map,
                sess_uid_str,
                own_trimmed,
            )
        });
        if arr_changed && let Ok(serialized) = serde_json::to_string(&parsed) {
            *arr_val = Value::String(serialized);
            return true;
        }
    }
    false
}

fn canonicalize_system_event_value(
    val: &mut Value,
    id_map: &IdMapStore,
    sess_uid_str: &str,
    own_trimmed: &str,
    depth: usize,
) -> bool {
    if depth > 4_usize {
        return false;
    }
    if let Some(s) = val.as_str() {
        let trimmed = s.trim();
        if trimmed.starts_with('{')
            && let Some(mut parsed) = serde_json::from_str::<Value>(trimmed)
                .ok()
                .filter(Value::is_object)
        {
            if canonicalize_system_event_value(&mut parsed, id_map, sess_uid_str, own_trimmed, depth)
                && let Ok(serialized) = serde_json::to_string(&parsed)
            {
                *val = Value::String(serialized);
                return true;
            }
        }
        return false;
    }
    let Some(obj) = val.as_object_mut() else {
        return false;
    };
    let mut changed = false;
    for &key in SYSTEM_EVENT_UID_KEYS {
        changed |= canon_system_uid_field(obj, key, id_map, sess_uid_str, own_trimmed);
    }
    for &arr_key in SYSTEM_EVENT_MEMBER_ARRAY_KEYS {
        if let Some(arr_val) = obj.get_mut(arr_key) {
            changed |= canon_system_member_array(
                arr_val,
                SYSTEM_EVENT_MEMBER_OBJ_UID_KEYS,
                true,
                id_map,
                sess_uid_str,
                own_trimmed,
            );
        }
    }
    for uid_arr_key in ["highLightsV2", "simpleInfos"] {
        if let Some(arr_val) = obj.get_mut(uid_arr_key) {
            changed |= canon_system_member_array(
                arr_val,
                &["uid"],
                false,
                id_map,
                sess_uid_str,
                own_trimmed,
            );
        }
    }
    for &sub_key in SYSTEM_EVENT_SUBCONTAINER_KEYS {
        if let Some(sub_val) = obj.get_mut(sub_key) {
            // Keep `params` parsed in place as an object so existing callers/tests inspecting
            // `payload["params"].is_object()` continue to work unchanged.
            if sub_key == "params"
                && let Some(s) = sub_val.as_str()
            {
                let trimmed = s.trim();
                if trimmed.starts_with('{')
                    && let Some(parsed) = serde_json::from_str::<Value>(trimmed)
                        .ok()
                        .filter(Value::is_object)
                {
                    *sub_val = parsed;
                    changed = true;
                }
            }
            changed |= canonicalize_system_event_value(
                sub_val,
                id_map,
                sess_uid_str,
                own_trimmed,
                depth + 1_usize,
            );
        }
    }
    changed
}

/// Chuẩn hoá UID người dùng trong payload sự kiện hệ thống (`group.*`, `msginfo.actionlist`, `params.highLightsV2`, ...).
pub fn canonicalize_system_event_uids(
    content: &mut Value,
    id_map: &IdMapStore,
    session_uid: i64,
    own_uid: &str,
) {
    let sess_uid_str = if session_uid > 0 {
        session_uid.to_string()
    } else {
        String::new()
    };
    let own_trimmed = own_uid.trim();
    canonicalize_system_event_value(content, id_map, &sess_uid_str, own_trimmed, 0_usize);
}

/// Chuẩn hoá UID người dùng trong `raw` của sự kiện hệ thống (cấp gốc, mảng thành viên và các sub-container JSON).
pub fn canonicalize_system_event_raw(
    raw: &mut Value,
    id_map: &IdMapStore,
    session_uid: i64,
    own_uid: &str,
) {
    let Some(obj) = raw.as_object_mut() else {
        return;
    };
    let sess_uid_str = if session_uid > 0 {
        session_uid.to_string()
    } else {
        String::new()
    };
    let own_trimmed = own_uid.trim();
    for &key in SYSTEM_EVENT_RAW_UID_KEYS {
        canon_system_uid_field(obj, key, id_map, &sess_uid_str, own_trimmed);
    }
    for &arr_key in SYSTEM_EVENT_MEMBER_ARRAY_KEYS {
        if let Some(arr_val) = obj.get_mut(arr_key) {
            canon_system_member_array(
                arr_val,
                SYSTEM_EVENT_MEMBER_OBJ_UID_KEYS,
                true,
                id_map,
                &sess_uid_str,
                own_trimmed,
            );
        }
    }
    for uid_arr_key in ["highLightsV2", "simpleInfos"] {
        if let Some(arr_val) = obj.get_mut(uid_arr_key) {
            canon_system_member_array(
                arr_val,
                &["uid"],
                false,
                id_map,
                &sess_uid_str,
                own_trimmed,
            );
        }
    }
    for sub_key in [
        "content",
        "params",
        "paramsExt",
        "extraData",
        "propertyExt",
        "data",
        "extraInfo",
    ] {
        if let Some(sub_val) = obj.get_mut(sub_key) {
            canonicalize_system_event_uids(sub_val, id_map, session_uid, own_uid);
        }
    }
}

// ---------------------------------------------------------------------------
// Persistent IdMapStore
// ---------------------------------------------------------------------------

fn default_schema_version() -> u32 {
    SCHEMA_VERSION
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct PersistedIdMap {
    #[serde(default = "default_schema_version")]
    schema_version: u32,
    #[serde(default)]
    last_reconciled_at: f64,
    #[serde(default)]
    entries: Vec<MappingEntry>,
    #[serde(default)]
    unmapped: Vec<UnmappedRecord>,
}

impl Default for PersistedIdMap {
    fn default() -> Self {
        Self {
            schema_version: SCHEMA_VERSION,
            last_reconciled_at: 0.0,
            entries: Vec::new(),
            unmapped: Vec::new(),
        }
    }
}

#[derive(Default)]
struct InnerState {
    schema_version: u32,
    last_reconciled_at: f64,
    entries: Vec<MappingEntry>,
    unmapped: Vec<UnmappedRecord>,
    forward: HashMap<(IdKind, String), String>,
    reverse: HashMap<(IdKind, String), Vec<String>>,
}

impl InnerState {
    fn from_persisted(mut persisted: PersistedIdMap) -> Self {
        // Ưu tiên bản ghi thủ công khi khử trùng lặp nạp từ đĩa để giữ bất biến 1-1.
        persisted
            .entries
            .sort_by(|a, b| b.manual.cmp(&a.manual).then_with(|| a.kind.cmp(&b.kind)).then_with(|| a.pc_id.cmp(&b.pc_id)));

        let mut seen_pc: HashSet<(IdKind, String)> = HashSet::new();
        let mut seen_mob: HashSet<(IdKind, String)> = HashSet::new();
        let mut clean_entries = Vec::with_capacity(persisted.entries.len());
        for mut e in persisted.entries {
            e.pc_id = e.pc_id.trim().to_owned();
            e.mobile_id = e.mobile_id.trim().to_owned();
            if e.pc_id.is_empty() || e.mobile_id.is_empty() {
                continue;
            }
            if seen_pc.contains(&(e.kind, e.pc_id.clone()))
                || seen_mob.contains(&(e.kind, e.mobile_id.clone()))
            {
                continue;
            }
            seen_pc.insert((e.kind, e.pc_id.clone()));
            seen_mob.insert((e.kind, e.mobile_id.clone()));
            clean_entries.push(e);
        }
        clean_entries.sort_by(|a, b| a.kind.cmp(&b.kind).then_with(|| a.pc_id.cmp(&b.pc_id)));

        let mut unmapped = persisted.unmapped;
        unmapped.retain(|u| !seen_pc.contains(&(u.kind, u.pc_id.trim().to_owned())));
        unmapped.sort_by(|a, b| a.kind.cmp(&b.kind).then_with(|| a.pc_id.cmp(&b.pc_id)));

        let mut state = Self {
            schema_version: if persisted.schema_version == 0 {
                SCHEMA_VERSION
            } else {
                persisted.schema_version
            },
            last_reconciled_at: if persisted.last_reconciled_at.is_finite() {
                persisted.last_reconciled_at
            } else {
                0.0
            },
            entries: clean_entries,
            unmapped,
            forward: HashMap::new(),
            reverse: HashMap::new(),
        };
        state.rebuild_indexes();
        state
    }

    fn rebuild_indexes(&mut self) {
        self.forward.clear();
        self.reverse.clear();
        for e in &self.entries {
            self.forward
                .insert((e.kind, e.pc_id.clone()), e.mobile_id.clone());
            let list = self
                .reverse
                .entry((e.kind, e.mobile_id.clone()))
                .or_default();
            if !list.contains(&e.pc_id) {
                list.push(e.pc_id.clone());
            }
        }
    }

    fn to_persisted(&self) -> PersistedIdMap {
        PersistedIdMap {
            schema_version: self.schema_version,
            last_reconciled_at: self.last_reconciled_at,
            entries: self.entries.clone(),
            unmapped: self.unmapped.clone(),
        }
    }

    fn to_snapshot_value(&self) -> Value {
        let total_entries = self.entries.len();
        let user_entries = self
            .entries
            .iter()
            .filter(|e| e.kind == IdKind::User)
            .count();
        let group_entries = self
            .entries
            .iter()
            .filter(|e| e.kind == IdKind::Group)
            .count();
        let manual_entries = self.entries.iter().filter(|e| e.manual).count();
        json!({
            "schema_version": self.schema_version,
            "last_reconciled_at": self.last_reconciled_at,
            "entries": self.entries,
            "unmapped": self.unmapped,
            "summary": {
                "total_entries": total_entries,
                "user_entries": user_entries,
                "group_entries": group_entries,
                "manual_entries": manual_entries,
                "unmapped_count": self.unmapped.len(),
            }
        })
    }
}

/// Kho lưu trữ ánh xạ ID PC <-> Điện thoại an toàn luồng với ghi nguyên tử ra đĩa.
pub struct IdMapStore {
    path: PathBuf,
    inner: RwLock<InnerState>,
    save_lock: Mutex<()>,
}

impl IdMapStore {
    /// Mở `id_map.json` trong `dir`; tệp thiếu hoặc hỏng được bỏ qua an toàn.
    pub fn open(dir: &Path) -> Self {
        let path = dir.join(FILENAME);
        let persisted = read_json_capped(&path, MAX_ID_MAP_FILE_BYTES)
            .and_then(|v| serde_json::from_value::<PersistedIdMap>(v).ok())
            .unwrap_or_default();
        Self {
            path,
            inner: RwLock::new(InnerState::from_persisted(persisted)),
            save_lock: Mutex::new(()),
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn to_mobile(&self, kind: IdKind, id: &str) -> Option<String> {
        let key = id.trim();
        if key.is_empty() {
            return None;
        }
        let guard = self.inner.read().unwrap_or_else(|e| e.into_inner());
        guard.forward.get(&(kind, key.to_owned())).cloned()
    }

    pub fn to_pc(&self, kind: IdKind, id: &str) -> Option<String> {
        let key = id.trim();
        if key.is_empty() {
            return None;
        }
        let guard = self.inner.read().unwrap_or_else(|e| e.into_inner());
        guard
            .reverse
            .get(&(kind, key.to_owned()))
            .and_then(|v| v.first().cloned())
    }

    /// ID chuẩn hướng ra ngoài (mã PC nếu đã ghép, giữ nguyên đầu vào nếu chưa ghép).
    pub fn canonical_id(&self, kind: IdKind, id: &str) -> String {
        let trimmed = id.trim();
        self.to_pc(kind, trimmed)
            .unwrap_or_else(|| trimmed.to_owned())
    }

    /// ID giao thức gửi/nhận ở biên Điện thoại (mã Mobile nếu đã ghép, giữ nguyên đầu vào nếu chưa).
    pub fn wire_mobile_id(&self, kind: IdKind, id: &str) -> String {
        let trimmed = id.trim();
        self.to_mobile(kind, trimmed)
            .unwrap_or_else(|| trimmed.to_owned())
    }

    pub fn alias_ids(&self, kind: IdKind, id: &str) -> Vec<String> {
        let trimmed = id.trim();
        if trimmed.is_empty() {
            return Vec::new();
        }
        let guard = self.inner.read().unwrap_or_else(|e| e.into_inner());
        let mut out = Vec::new();
        let mut push_unique = |val: &str| {
            if !val.is_empty() && !out.iter().any(|existing| existing == val) {
                out.push(val.to_owned());
            }
        };

        if let Some(mob) = guard.forward.get(&(kind, trimmed.to_owned())) {
            push_unique(trimmed);
            if let Some(pcs) = guard.reverse.get(&(kind, mob.clone())) {
                for pc in pcs {
                    push_unique(pc);
                }
            }
            push_unique(mob);
        } else if let Some(pcs) = guard.reverse.get(&(kind, trimmed.to_owned())) {
            for pc in pcs {
                push_unique(pc);
            }
            push_unique(trimmed);
        } else {
            push_unique(trimmed);
        }
        out
    }

    pub fn manual_entries(&self) -> Vec<MappingEntry> {
        let guard = self.inner.read().unwrap_or_else(|e| e.into_inner());
        guard.entries.iter().filter(|e| e.manual).cloned().collect()
    }

    pub fn verified_entries(&self) -> Vec<MappingEntry> {
        let guard = self.inner.read().unwrap_or_else(|e| e.into_inner());
        guard
            .entries
            .iter()
            .filter(|e| e.manual || e.source == MatchSource::MessageIds)
            .cloned()
            .collect()
    }

    pub fn last_reconciled_at(&self) -> f64 {
        let guard = self.inner.read().unwrap_or_else(|e| e.into_inner());
        guard.last_reconciled_at
    }

    fn write_persisted(&self, persisted: &PersistedIdMap) -> Result<(), String> {
        if let Some(parent) = self.path.parent().filter(|p| !p.as_os_str().is_empty()) {
            private_dir(parent).map_err(|e| format!("private_dir failed: {e}"))?;
        }
        let bytes = serde_json::to_vec_pretty(persisted)
            .map_err(|e| format!("serialize id_map failed: {e}"))?;
        write_private_atomic(&self.path, &bytes)
            .map_err(|e| format!("write id_map failed: {e}"))
    }

    pub fn apply_reconcile(&self, result: ReconcileResult, now: f64) -> Result<Value, String> {
        let _save_guard = self.save_lock.lock().unwrap_or_else(|e| e.into_inner());
        let persisted = PersistedIdMap {
            schema_version: SCHEMA_VERSION,
            last_reconciled_at: if now.is_finite() { now } else { 0.0 },
            entries: result.entries,
            unmapped: result.unmapped,
        };
        let next_state = InnerState::from_persisted(persisted);
        let canonical_persisted = next_state.to_persisted();
        self.write_persisted(&canonical_persisted)?;
        let snapshot = next_state.to_snapshot_value();
        let mut guard = self.inner.write().unwrap_or_else(|e| e.into_inner());
        *guard = next_state;
        Ok(snapshot)
    }

    pub fn reconcile_with_latest_manual(
        &self,
        pc_users: &[PcEntity],
        mobile_users: &[MobileEntity],
        pc_groups: &[PcGroupEntity],
        mobile_groups: &[MobileGroupEntity],
        socket_gid_to_mobile: &HashMap<String, String>,
        now: f64,
    ) -> Result<Value, String> {
        self.reconcile_with_latest_manual_with_options(
            pc_users,
            mobile_users,
            pc_groups,
            mobile_groups,
            socket_gid_to_mobile,
            now,
            ReconcileOptions::default(),
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn reconcile_with_latest_manual_with_options(
        &self,
        pc_users: &[PcEntity],
        mobile_users: &[MobileEntity],
        pc_groups: &[PcGroupEntity],
        mobile_groups: &[MobileGroupEntity],
        socket_gid_to_mobile: &HashMap<String, String>,
        now: f64,
        options: ReconcileOptions,
    ) -> Result<Value, String> {
        let _save_guard = self.save_lock.lock().unwrap_or_else(|e| e.into_inner());
        let (manual, preserved_msg_ids) = {
            let guard = self.inner.read().unwrap_or_else(|e| e.into_inner());
            let manual = guard
                .entries
                .iter()
                .filter(|e| e.manual)
                .cloned()
                .collect::<Vec<_>>();
            let preserved_msg_ids = guard
                .entries
                .iter()
                .filter(|e| !e.manual && e.source == MatchSource::MessageIds)
                .cloned()
                .collect::<Vec<_>>();
            (manual, preserved_msg_ids)
        };
        let result = reconcile_candidates_with_options(
            &manual,
            &preserved_msg_ids,
            pc_users,
            mobile_users,
            pc_groups,
            mobile_groups,
            socket_gid_to_mobile,
            now,
            options,
        );
        let persisted = PersistedIdMap {
            schema_version: SCHEMA_VERSION,
            last_reconciled_at: if now.is_finite() { now } else { 0.0 },
            entries: result.entries,
            unmapped: result.unmapped,
        };
        let next_state = InnerState::from_persisted(persisted);
        let canonical_persisted = next_state.to_persisted();
        self.write_persisted(&canonical_persisted)?;
        let snapshot = next_state.to_snapshot_value();
        let mut guard = self.inner.write().unwrap_or_else(|e| e.into_inner());
        *guard = next_state;
        Ok(snapshot)
    }

    pub fn upsert_manual(
        &self,
        kind: IdKind,
        pc_id: &str,
        mobile_id: &str,
        detail: Option<String>,
        now: f64,
    ) -> Result<MappingEntry, &'static str> {
        if !is_pc_id(pc_id) {
            return Err("pc_id_khong_hop_le");
        }
        if !is_mobile_id(mobile_id) {
            return Err("mobile_id_khong_hop_le");
        }
        let pc_clean = pc_id.trim().to_owned();
        let mob_clean = mobile_id.trim().to_owned();
        let entry = MappingEntry {
            kind,
            pc_id: pc_clean.clone(),
            mobile_id: mob_clean.clone(),
            source: MatchSource::Manual,
            detail: detail.and_then(|d| {
                let t = d.trim().to_owned();
                (!t.is_empty()).then_some(t)
            }),
            matched_msg_ids: None,
            updated_at: if now.is_finite() { now } else { 0.0 },
            manual: true,
        };

        let _save_guard = self.save_lock.lock().unwrap_or_else(|e| e.into_inner());
        let mut persisted = {
            let guard = self.inner.read().unwrap_or_else(|e| e.into_inner());
            guard.to_persisted()
        };
        persisted
            .entries
            .retain(|e| !(e.kind == kind && (e.pc_id == pc_clean || e.mobile_id == mob_clean)));
        persisted.entries.push(entry.clone());
        persisted
            .unmapped
            .retain(|u| !(u.kind == kind && u.pc_id == pc_clean));

        let next_state = InnerState::from_persisted(persisted);
        let canonical_persisted = next_state.to_persisted();
        self.write_persisted(&canonical_persisted)
            .map_err(|_| "khong_luu_duoc_id_map")?;
        let mut guard = self.inner.write().unwrap_or_else(|e| e.into_inner());
        *guard = next_state;
        Ok(entry)
    }

    pub fn remove(&self, kind: IdKind, id: &str) -> Result<bool, &'static str> {
        let key = id.trim();
        if key.is_empty() {
            return Ok(false);
        }
        let _save_guard = self.save_lock.lock().unwrap_or_else(|e| e.into_inner());
        let mut persisted = {
            let guard = self.inner.read().unwrap_or_else(|e| e.into_inner());
            guard.to_persisted()
        };
        let before = persisted.entries.len();
        persisted
            .entries
            .retain(|e| !(e.kind == kind && (e.pc_id == key || e.mobile_id == key)));
        if persisted.entries.len() == before {
            return Ok(false);
        }
        let next_state = InnerState::from_persisted(persisted);
        let canonical_persisted = next_state.to_persisted();
        self.write_persisted(&canonical_persisted)
            .map_err(|_| "khong_luu_duoc_id_map")?;
        let mut guard = self.inner.write().unwrap_or_else(|e| e.into_inner());
        *guard = next_state;
        Ok(true)
    }

    pub fn snapshot(&self) -> Value {
        let guard = self.inner.read().unwrap_or_else(|e| e.into_inner());
        guard.to_snapshot_value()
    }

    pub fn unmapped_record(&self, kind: IdKind, pc_id: &str) -> Option<UnmappedRecord> {
        let key = pc_id.trim();
        if key.is_empty() {
            return None;
        }
        let guard = self.inner.read().unwrap_or_else(|e| e.into_inner());
        guard
            .unmapped
            .iter()
            .find(|u| u.kind == kind && u.pc_id.trim() == key)
            .cloned()
    }
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::Fixture;

    #[test]
    fn classifiers_and_normalizers_cover_edge_cases() {
        assert!(is_mobile_id("253297136"));
        assert!(is_mobile_id(" 1 "));
        assert!(!is_mobile_id("0"));
        assert!(!is_mobile_id("7156436988918976359"));
        assert!(!is_mobile_id("-5"));

        assert!(is_pc_id("7156436988918976359"));
        assert!(!is_pc_id("253297136"));
        assert!(!is_pc_id("0"));
        assert!(!is_pc_id(&"9".repeat(33)));

        assert_eq!(
            normalize_global_id("  a1b2c3d4e5f678901234567890abcdef "),
            Some("A1B2C3D4E5F678901234567890ABCDEF".to_owned())
        );
        assert_eq!(normalize_global_id("too_short"), None);
        assert_eq!(
            normalize_global_id("A1B2C3D4E5F678901234567890ABCDE!"),
            None
        );

        assert_eq!(
            normalize_phone("0912-345-678"),
            Some("84912345678".to_owned())
        );
        assert_eq!(
            normalize_phone("+84 912 345 678"),
            Some("84912345678".to_owned())
        );
        assert_eq!(
            normalize_phone("0084912345678"),
            Some("84912345678".to_owned())
        );
        assert_eq!(normalize_phone("0912***678"), None);
        assert_eq!(normalize_phone("00000000"), None);

        assert_eq!(
            normalize_avatar_hash("https://s120-ava-talk.zadn.vn/a/b/c/HashStem123456.jpg?v=2#top"),
            Some("hashstem123456".to_owned())
        );
        assert_eq!(
            normalize_avatar_hash("http://f75-zpg-r.zdn.vn/240/HashStem123456.JPEG"),
            Some("hashstem123456".to_owned())
        );
        assert_eq!(
            normalize_avatar_hash("https://s120-ava-talk.zadn.vn/default_avatar.png"),
            None
        );
        assert_eq!(normalize_avatar_hash("https://example.com/123456.jpg"), None);

        // NFD -> NFC + gom khoảng trắng + thường hoá
        let nfd = "Nguye\u{0302}\u{0303}n   Va\u{0306}n   A";
        assert_eq!(
            normalize_display_name(nfd, "1234567890123"),
            Some("nguyễn văn a".to_owned())
        );
        assert_eq!(normalize_display_name("Người lạ", "123"), None);
        assert_eq!(normalize_display_name("123", "123"), None);
        assert_eq!(normalize_display_name("A", "123"), None);
    }

    #[test]
    fn socket_10299_and_10300_codecs_and_response_parser() {
        use crate::mobile::constants::{CLIENT_TYPE_IOS, CLIENT_VERSION_IOS};

        let uids = [253_297_136_i32, 123_456_i32];
        let p_10299_ios = build_uid_to_global_id_params(CLIENT_TYPE_IOS, CLIENT_VERSION_IOS, &uids);
        assert_eq!(p_10299_ios.len(), 13 + 8);
        assert_eq!(p_10299_ios[0], CLIENT_TYPE_IOS);
        assert_eq!(
            i32::from_le_bytes(p_10299_ios[1..5].try_into().unwrap()),
            CLIENT_VERSION_IOS
        );
        assert_eq!(i32::from_le_bytes(p_10299_ios[5..9].try_into().unwrap()), 0_i32);
        assert_eq!(
            i16::from_le_bytes(p_10299_ios[9..11].try_into().unwrap()),
            0_i16
        );
        assert_eq!(
            i16::from_le_bytes(p_10299_ios[11..13].try_into().unwrap()),
            2_i16
        );
        assert_eq!(
            i32::from_le_bytes(p_10299_ios[13..17].try_into().unwrap()),
            253_297_136_i32
        );
        assert_eq!(
            i32::from_le_bytes(p_10299_ios[17..21].try_into().unwrap()),
            123_456_i32
        );

        let p_10299_android = build_uid_to_global_id_params(1_u8, 261002_i32, &uids);
        assert_eq!(p_10299_android.len(), 13 + 8);
        assert_eq!(p_10299_android[0], 1_u8);
        assert_eq!(
            i32::from_le_bytes(p_10299_android[1..5].try_into().unwrap()),
            261002_i32
        );

        let gids = vec!["AABBCCDD00112233445566778899AABB".to_owned()];
        let p_10300_ios = build_global_id_to_uid_params(CLIENT_TYPE_IOS, CLIENT_VERSION_IOS, &gids);
        assert_eq!(p_10300_ios.len(), 13 + 2 + 32);
        assert_eq!(p_10300_ios[0], CLIENT_TYPE_IOS);
        assert_eq!(
            i32::from_le_bytes(p_10300_ios[1..5].try_into().unwrap()),
            CLIENT_VERSION_IOS
        );
        assert_eq!(
            i16::from_le_bytes(p_10300_ios[11..13].try_into().unwrap()),
            1_i16
        );
        assert_eq!(
            i16::from_le_bytes(p_10300_ios[13..15].try_into().unwrap()),
            32_i16
        );
        assert_eq!(&p_10300_ios[15..47], gids[0].as_bytes());

        let p_10300_android = build_global_id_to_uid_params(1_u8, 261002_i32, &gids);
        assert_eq!(p_10300_android[0], 1_u8);
        assert_eq!(
            i32::from_le_bytes(p_10300_android[1..5].try_into().unwrap()),
            261002_i32
        );

        let nested = json!({
            "error_code": 0,
            "data": {
                "data": {
                    "253297136": "AABBCCDD00112233445566778899AABB",
                    "123456": null
                }
            }
        });
        let parsed_nested = parse_global_id_map_response(&nested);
        assert_eq!(parsed_nested.len(), 1);
        assert_eq!(
            parsed_nested.get("253297136").map(String::as_str),
            Some("AABBCCDD00112233445566778899AABB")
        );

        let flat = json!({
            "data": {
                "AABBCCDD00112233445566778899AABB": 253297136_i64
            }
        });
        let parsed_flat = parse_global_id_map_response(&flat);
        assert_eq!(
            parsed_flat
                .get("AABBCCDD00112233445566778899AABB")
                .map(String::as_str),
            Some("253297136")
        );

        let null_inner = json!({
            "error_code": 0,
            "data": {
                "data": null,
                "error_message": "Successful"
            }
        });
        assert!(parse_global_id_map_response(&null_inner).is_empty());
    }

    #[test]
    fn reconcile_prioritizes_global_id_socket_cloud_phone_avatar_and_display_name() {
        let gid1 = "11111111111111111111111111111111";
        let gid_sock = "22222222222222222222222222222222";
        let pc_users = vec![
            PcEntity {
                pc_id: "7000000000000000001".into(),
                global_id: Some(gid1.to_ascii_lowercase()),
                phone: Some("0911111111".into()),
                ..Default::default()
            },
            PcEntity {
                pc_id: "7000000000000000002".into(),
                global_id: Some(gid_sock.into()),
                ..Default::default()
            },
            PcEntity {
                pc_id: "7000000000000000003".into(),
                is_cloud: true,
                names: vec!["My Documents".into()],
                ..Default::default()
            },
            PcEntity {
                pc_id: "7000000000000000004".into(),
                phone: Some("0922222222".into()),
                avatar: Some("https://host1.zadn.vn/x/shared_avatar_hash_123.jpg".into()),
                ..Default::default()
            },
            PcEntity {
                pc_id: "7000000000000000005".into(),
                avatar: Some("https://host2.zdn.vn/y/unique_avatar_hash_456.webp?sz=120".into()),
                names: vec!["Different Name".into()],
                ..Default::default()
            },
            PcEntity {
                pc_id: "7000000000000000006".into(),
                names: vec!["Trần   Bình".into()],
                ..Default::default()
            },
        ];
        let mobile_users = vec![
            MobileEntity {
                mobile_id: "1001".into(),
                global_id: Some(gid1.into()),
                ..Default::default()
            },
            MobileEntity {
                mobile_id: "1003".into(),
                is_cloud: true,
                ..Default::default()
            },
            MobileEntity {
                mobile_id: "1004".into(),
                phone: Some("+84 922 222 222".into()),
                avatar: Some("https://host9.zadn.vn/z/shared_avatar_hash_123.png".into()),
                ..Default::default()
            },
            MobileEntity {
                mobile_id: "1005".into(),
                avatar: Some("https://cdn.zdn.vn/p/unique_avatar_hash_456.jpg".into()),
                ..Default::default()
            },
            MobileEntity {
                mobile_id: "1006".into(),
                names: vec!["trần bình".into()],
                ..Default::default()
            },
        ];
        let mut sock = HashMap::new();
        sock.insert(gid_sock.to_owned(), "1002".to_owned());

        let res = reconcile_candidates(&[], &pc_users, &mobile_users, &[], &[], &sock, 100.0);
        assert!(res.unmapped.is_empty());
        assert_eq!(res.entries.len(), 6);

        let by_pc: HashMap<&str, &MappingEntry> = res
            .entries
            .iter()
            .map(|e| (e.pc_id.as_str(), e))
            .collect();
        assert_eq!(by_pc["7000000000000000001"].mobile_id, "1001");
        assert_eq!(by_pc["7000000000000000001"].source, MatchSource::GlobalId);
        assert_eq!(by_pc["7000000000000000002"].mobile_id, "1002");
        assert_eq!(
            by_pc["7000000000000000002"].source,
            MatchSource::GlobalIdSocket
        );
        assert_eq!(by_pc["7000000000000000003"].mobile_id, "1003");
        assert_eq!(
            by_pc["7000000000000000003"].source,
            MatchSource::CloudThread
        );
        assert_eq!(by_pc["7000000000000000004"].mobile_id, "1004");
        assert_eq!(by_pc["7000000000000000004"].source, MatchSource::Phone);
        assert_eq!(by_pc["7000000000000000005"].mobile_id, "1005");
        assert_eq!(by_pc["7000000000000000005"].source, MatchSource::AvatarHash);
        assert_eq!(by_pc["7000000000000000006"].mobile_id, "1006");
        assert_eq!(
            by_pc["7000000000000000006"].source,
            MatchSource::DisplayName
        );
    }

    #[test]
    fn ambiguity_checked_against_all_mobile_entities_prevents_false_merge() {
        // Hai bạn Mobile cùng tên "Minh Anh": người 2001 đã ghép qua SĐT, người 2002 chưa ghép.
        // PC user thứ hai tên "Minh Anh" KHÔNG được ghép nhầm với 2002.
        let pc_users = vec![
            PcEntity {
                pc_id: "7000000000000000011".into(),
                phone: Some("0988888888".into()),
                names: vec!["Minh Anh".into()],
                ..Default::default()
            },
            PcEntity {
                pc_id: "7000000000000000012".into(),
                names: vec!["Minh Anh".into()],
                ..Default::default()
            },
            PcEntity {
                pc_id: "7000000000000000013".into(),
                ..Default::default()
            },
        ];
        let mobile_users = vec![
            MobileEntity {
                mobile_id: "2001".into(),
                phone: Some("84988888888".into()),
                names: vec!["Minh Anh".into()],
                ..Default::default()
            },
            MobileEntity {
                mobile_id: "2002".into(),
                names: vec!["Minh Anh".into()],
                ..Default::default()
            },
        ];

        let res = reconcile_candidates(
            &[],
            &pc_users,
            &mobile_users,
            &[],
            &[],
            &HashMap::new(),
            200.0,
        );
        assert_eq!(res.entries.len(), 1);
        assert_eq!(res.entries[0].pc_id, "7000000000000000011");
        assert_eq!(res.entries[0].mobile_id, "2001");

        assert_eq!(res.unmapped.len(), 2);
        let u12 = res
            .unmapped
            .iter()
            .find(|u| u.pc_id == "7000000000000000012")
            .unwrap();
        assert_eq!(u12.reason, "ambiguous_display_name");
        assert_eq!(u12.candidate_mobile_ids, vec!["2001", "2002"]);
        assert_eq!(u12.pc_name.as_deref(), Some("Minh Anh"));

        let u13 = res
            .unmapped
            .iter()
            .find(|u| u.pc_id == "7000000000000000013")
            .unwrap();
        assert_eq!(u13.reason, "no_metadata");
    }

    #[test]
    fn group_matching_handles_member_subsets_and_ambiguity() {
        let pc_users = vec![
            PcEntity {
                pc_id: "7000000000000000101".into(),
                phone: Some("0901000001".into()),
                ..Default::default()
            },
            PcEntity {
                pc_id: "7000000000000000102".into(),
                phone: Some("0901000002".into()),
                ..Default::default()
            },
            PcEntity {
                pc_id: "7000000000000000103".into(),
                phone: Some("0901000003".into()),
                ..Default::default()
            },
        ];
        let mobile_users = vec![
            MobileEntity {
                mobile_id: "301".into(),
                phone: Some("0901000001".into()),
                ..Default::default()
            },
            MobileEntity {
                mobile_id: "302".into(),
                phone: Some("0901000002".into()),
                ..Default::default()
            },
            MobileEntity {
                mobile_id: "303".into(),
                phone: Some("0901000003".into()),
                ..Default::default()
            },
        ];

        let pc_groups = vec![
            // Ghép duy nhất nhờ >= 2 thành viên (301, 303 chỉ cùng thuộc nhóm 901)
            PcGroupEntity {
                pc_id: "8000000000000000001".into(),
                names: vec!["Nhóm A".into()],
                sender_pc_ids: vec![
                    "7000000000000000101".into(),
                    "7000000000000000103".into(),
                ],
                ..Default::default()
            },
            // Mơ hồ vì (301, 302) thuộc cả nhóm 901 và 902
            PcGroupEntity {
                pc_id: "8000000000000000002".into(),
                names: vec!["Nhóm B".into()],
                sender_pc_ids: vec![
                    "7000000000000000101".into(),
                    "7000000000000000102".into(),
                ],
                ..Default::default()
            },
            // Chỉ có 1 người gửi (< 2): không đủ điều kiện GroupMembers
            PcGroupEntity {
                pc_id: "8000000000000000003".into(),
                sender_pc_ids: vec!["7000000000000000102".into()],
                ..Default::default()
            },
        ];
        let mobile_groups = vec![
            MobileGroupEntity {
                mobile_id: "901".into(),
                names: vec!["Mobile Group 1".into()],
                member_mobile_ids: vec!["301".into(), "302".into(), "303".into()],
                ..Default::default()
            },
            MobileGroupEntity {
                mobile_id: "902".into(),
                names: vec!["Mobile Group 2".into()],
                member_mobile_ids: vec!["301".into(), "302".into()],
                ..Default::default()
            },
        ];

        let res = reconcile_candidates(
            &[],
            &pc_users,
            &mobile_users,
            &pc_groups,
            &mobile_groups,
            &HashMap::new(),
            300.0,
        );
        let group_entries: Vec<&MappingEntry> = res
            .entries
            .iter()
            .filter(|e| e.kind == IdKind::Group)
            .collect();
        assert_eq!(group_entries.len(), 1);
        assert_eq!(group_entries[0].pc_id, "8000000000000000001");
        assert_eq!(group_entries[0].mobile_id, "901");
        assert_eq!(group_entries[0].source, MatchSource::GroupMembers);

        let u2 = res
            .unmapped
            .iter()
            .find(|u| u.pc_id == "8000000000000000002")
            .unwrap();
        assert_eq!(u2.reason, "ambiguous_group_members");
        assert_eq!(u2.candidate_mobile_ids, vec!["901", "902"]);

        let u3 = res
            .unmapped
            .iter()
            .find(|u| u.pc_id == "8000000000000000003")
            .unwrap();
        assert_eq!(u3.reason, "insufficient_senders");
        assert_eq!(u3.candidate_mobile_ids, vec!["901", "902"]);
    }

    #[test]
    fn disk_readers_and_mobile_extractor_parse_repo_formats() {
        let fix = Fixture::new();
        fs::write(
            fix.0.join("profile_sync.json"),
            serde_json::to_vec(&json!({
                "snapshots": {
                    "7156436988918976359": {
                        "globalId": "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA",
                        "phoneNumber": "0909123456",
                        "avatar": "https://ava.zdn.vn/abcdef123456.jpg",
                        "displayName": "Lan Anh",
                        "zaloName": "Lan Anh Zalo"
                    },
                    "12345": {
                        "displayName": "Mobile UID should be skipped"
                    }
                }
            }))
            .unwrap(),
        )
        .unwrap();
        fs::write(
            fix.0.join("profile_names.json"),
            serde_json::to_vec(&json!({
                "7156436988918976359": { "name": "Lan Anh Cached", "at": 10.0 },
                "253297136": { "name": "Short UID", "at": 10.0 }
            }))
            .unwrap(),
        )
        .unwrap();

        let sync_map = load_pc_profile_sync(&fix.0);
        assert_eq!(sync_map.len(), 1);
        let ent = &sync_map["7156436988918976359"];
        assert_eq!(
            ent.global_id.as_deref(),
            Some("AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA")
        );
        assert_eq!(ent.phone.as_deref(), Some("0909123456"));
        assert_eq!(
            ent.names,
            vec!["Lan Anh".to_owned(), "Lan Anh Zalo".to_owned()]
        );

        let name_map = load_pc_profile_names(&fix.0);
        assert_eq!(name_map.len(), 1);
        assert_eq!(name_map["7156436988918976359"], "Lan Anh Cached");

        let contacts_data = json!({
            "friends": {
                "raw": {
                    "items": [
                        {
                            "profile": {
                                "userId": "253297136",
                                "globalId": "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA",
                                "phoneNumber": "0909123456",
                                "avatar": "https://ava.zdn.vn/abcdef123456.jpg",
                                "displayName": "Lan Anh"
                            }
                        }
                    ]
                },
                "rows": [
                    {
                        "id": "253297136",
                        "name": "Lan Anh",
                        "avatar": "https://ava.zdn.vn/abcdef123456.jpg"
                    },
                    {
                        "id": "999888",
                        "name": "My Documents",
                        "avatar": "",
                        "is_cloud": true
                    }
                ]
            },
            "groups": {
                "raw": {
                    "data": [
                        {
                            "groupId": "555666",
                            "globalId": "BBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBB",
                            "name": "Team Dev",
                            "avt": "https://grp.zdn.vn/groupavatar1234.jpg",
                            "currentMems": ["253297136", "777888"]
                        }
                    ]
                },
                "rows": [
                    {
                        "id": "555666",
                        "name": "Team Dev",
                        "member_ids": ["253297136", "777888", "888999"]
                    }
                ]
            }
        });
        let (mob_users, mob_groups) = extract_mobile_candidates(&contacts_data, "999888");
        assert_eq!(mob_users.len(), 2);
        assert_eq!(mob_users[0].mobile_id, "253297136");
        assert_eq!(
            mob_users[0].phone.as_deref(),
            Some("0909123456")
        );
        assert!(mob_users[1].is_cloud);

        assert_eq!(mob_groups.len(), 1);
        assert_eq!(mob_groups[0].mobile_id, "555666");
        assert_eq!(
            mob_groups[0].member_mobile_ids,
            vec!["253297136", "777888", "888999"]
        );
    }

    #[test]
    fn store_persists_roundtrip_and_manual_overrides() {
        let fix = Fixture::new();
        let store = IdMapStore::open(&fix.0);

        assert_eq!(
            store.upsert_manual(IdKind::User, "123", "456", None, 1.0),
            Err("pc_id_khong_hop_le")
        );
        assert_eq!(
            store.upsert_manual(IdKind::User, "7156436988918976359", "7156436988918976359", None, 1.0),
            Err("mobile_id_khong_hop_le")
        );

        let entry = store
            .upsert_manual(
                IdKind::User,
                "7156436988918976359",
                "253297136",
                Some("xác nhận thủ công".into()),
                50.0,
            )
            .unwrap();
        assert!(entry.manual);
        assert_eq!(entry.source, MatchSource::Manual);
        assert_eq!(
            store.to_mobile(IdKind::User, "7156436988918976359").as_deref(),
            Some("253297136")
        );
        assert_eq!(
            store.to_pc(IdKind::User, "253297136").as_deref(),
            Some("7156436988918976359")
        );
        assert_eq!(
            store.canonical_id(IdKind::User, "7156436988918976359"),
            "7156436988918976359"
        );
        assert_eq!(
            store.canonical_id(IdKind::User, "253297136"),
            "7156436988918976359"
        );
        assert_eq!(
            store.wire_mobile_id(IdKind::User, "7156436988918976359"),
            "253297136"
        );
        assert_eq!(
            store.alias_ids(IdKind::User, "7156436988918976359"),
            vec!["7156436988918976359", "253297136"]
        );
        assert_eq!(
            store.alias_ids(IdKind::User, "253297136"),
            vec!["7156436988918976359", "253297136"]
        );

        // Chạy reconcile vẫn phải giữ nguyên manual override
        let pc_users = vec![PcEntity {
            pc_id: "7156436988918976359".into(),
            phone: Some("0999999999".into()),
            ..Default::default()
        }];
        let mobile_users = vec![MobileEntity {
            mobile_id: "999999".into(),
            phone: Some("0999999999".into()),
            ..Default::default()
        }];
        let reconciled = reconcile_candidates(
            &store.manual_entries(),
            &pc_users,
            &mobile_users,
            &[],
            &[],
            &HashMap::new(),
            100.0,
        );
        let snap = store.apply_reconcile(reconciled, 100.0).unwrap();
        assert_eq!(snap["schema_version"], SCHEMA_VERSION);
        assert_eq!(snap["summary"]["manual_entries"], 1);
        assert_eq!(
            store.to_mobile(IdKind::User, "7156436988918976359").as_deref(),
            Some("253297136")
        );

        // Mở lại từ đĩa phải giữ nguyên trạng thái
        let reopened = IdMapStore::open(&fix.0);
        assert_eq!(reopened.last_reconciled_at(), 100.0);
        assert_eq!(
            reopened.to_mobile(IdKind::User, "7156436988918976359").as_deref(),
            Some("253297136")
        );
        assert!(reopened.remove(IdKind::User, "253297136").unwrap());
        assert_eq!(reopened.to_mobile(IdKind::User, "7156436988918976359"), None);
        assert!(!reopened.remove(IdKind::User, "253297136").unwrap());
    }

    #[test]
    fn extract_group_global_id_supports_extra_info_and_harvests_member_global_ids() {
        let gid_grp_obj = "CCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCC";
        let gid_grp_str = "DDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDD";
        let gid_friend_missing = "EEEEEEEEEEEEEEEEEEEEEEEEEEEEEEEE";
        let gid_stranger_mem = "FFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFF";

        assert_eq!(
            extract_group_global_id(&json!({
                "groupId": "111",
                "extraInfo": { "grpGlobalId": gid_grp_obj }
            }))
            .as_deref(),
            Some(gid_grp_obj)
        );
        assert_eq!(
            extract_group_global_id(&json!({
                "groupId": "112",
                "extraInfo": serde_json::to_string(&json!({ "grpGlobalId": gid_grp_str })).unwrap()
            }))
            .as_deref(),
            Some(gid_grp_str)
        );

        let contacts_data = json!({
            "friends": {
                "rows": [
                    { "id": "253297136", "name": "Bạn Cũ", "avatar": "" }
                ]
            },
            "groups": {
                "raw": {
                    "data": [
                        {
                            "groupId": "555666",
                            "name": "Nhóm Object Extra",
                            "extraInfo": { "grpGlobalId": gid_grp_obj },
                            "currentMems": [
                                {
                                    "uid": "253297136",
                                    "globalId": gid_friend_missing
                                },
                                {
                                    "userId": "888999",
                                    "global_id": gid_stranger_mem.to_ascii_lowercase(),
                                    "dName": "Thành Viên Mới",
                                    "avatar": "https://ava.zdn.vn/newmem12345678.jpg"
                                },
                                {
                                    "id": "777666",
                                    "globalId": "invalid_short"
                                }
                            ]
                        },
                        {
                            "groupId": "555777",
                            "name": "Nhóm String Extra",
                            "extraInfo": serde_json::to_string(&json!({ "grpGlobalId": gid_grp_str })).unwrap(),
                            "topMember": [
                                {
                                    "id": "999111",
                                    "globalId": "1234567890ABCDEF1234567890ABCDEF",
                                    "displayName": "Top Member"
                                }
                            ]
                        }
                    ]
                }
            }
        });

        let (mob_users, mob_groups) = extract_mobile_candidates(&contacts_data, "");
        assert_eq!(mob_groups.len(), 2);
        assert_eq!(mob_groups[0].global_id.as_deref(), Some(gid_grp_obj));
        assert_eq!(mob_groups[1].global_id.as_deref(), Some(gid_grp_str));

        let by_id: HashMap<&str, &MobileEntity> = mob_users
            .iter()
            .map(|u| (u.mobile_id.as_str(), u))
            .collect();
        assert_eq!(by_id["253297136"].global_id.as_deref(), Some(gid_friend_missing));
        assert_eq!(by_id["888999"].global_id.as_deref(), Some(gid_stranger_mem));
        assert_eq!(
            by_id["888999"].avatar.as_deref(),
            Some("https://ava.zdn.vn/newmem12345678.jpg")
        );
        assert_eq!(by_id["888999"].names, vec!["Thành Viên Mới".to_owned()]);
        assert_eq!(
            by_id["999111"].global_id.as_deref(),
            Some("1234567890ABCDEF1234567890ABCDEF")
        );
        assert!(!by_id.contains_key("777666"));
    }

    #[test]
    fn build_pc_entities_from_evidence_merges_sources_and_adds_group_senders() {
        use crate::store::RawPcThreadEvidence;

        let pc_u1 = "7000000000000000101";
        let pc_u2_sync_only = "7000000000000000102";
        let pc_u3_name_only = "7000000000000000103";
        let pc_g1 = "8000000000000000201";

        let evidence = vec![
            RawPcThreadEvidence {
                kind: "user".into(),
                thread_id: pc_u1.into(),
                is_cloud: false,
                names: vec!["Người dùng Ralo".into(), "An Evidence".into()],
                avatars: vec!["https://ava.zdn.vn/ev_avatar_123456.jpg".into()],
                phones: vec!["0901000001".into()],
                global_ids: vec!["11111111111111111111111111111111".into()],
                msg_ids: Vec::new(),
                sender_ids: Vec::new(),
                sender_hints: Vec::new(),
            },
            RawPcThreadEvidence {
                kind: "group".into(),
                thread_id: pc_g1.into(),
                is_cloud: false,
                names: vec!["Nhóm Dự Án".into()],
                avatars: vec!["https://grp.zdn.vn/grp_avatar_123456.jpg".into()],
                phones: Vec::new(),
                global_ids: vec!["22222222222222222222222222222222".into()],
                msg_ids: Vec::new(),
                sender_ids: vec![
                    pc_u1.into(),
                    pc_u2_sync_only.into(),
                    pc_u3_name_only.into(),
                    "253297136".into(), // mobile ID should be ignored in sender_pc_ids
                ],
                sender_hints: Vec::new(),
            },
        ];

        let mut profile_sync = HashMap::new();
        profile_sync.insert(
            pc_u1.to_owned(),
            PcEntity {
                pc_id: pc_u1.to_owned(),
                global_id: Some("11111111111111111111111111111111".into()),
                phone: Some("0901000001".into()),
                names: vec!["An Sync".into()],
                ..Default::default()
            },
        );
        profile_sync.insert(
            pc_u2_sync_only.to_owned(),
            PcEntity {
                pc_id: pc_u2_sync_only.to_owned(),
                phone: Some("0902000002".into()),
                names: vec!["Bình Sync".into()],
                ..Default::default()
            },
        );

        let mut profile_names = HashMap::new();
        profile_names.insert(pc_u3_name_only.to_owned(), "Chi Name Only".to_owned());

        let (pc_users, pc_groups) =
            build_pc_entities_from_evidence(&evidence, &profile_sync, &profile_names);
        assert_eq!(pc_groups.len(), 1);
        assert_eq!(pc_groups[0].pc_id, pc_g1);
        assert_eq!(
            pc_groups[0].sender_pc_ids,
            vec![
                pc_u1.to_owned(),
                pc_u2_sync_only.to_owned(),
                pc_u3_name_only.to_owned()
            ]
        );

        let by_pc: HashMap<&str, &PcEntity> =
            pc_users.iter().map(|u| (u.pc_id.as_str(), u)).collect();
        assert_eq!(by_pc.len(), 3);
        assert_eq!(
            by_pc[pc_u1].names,
            vec!["An Sync".to_owned(), "An Evidence".to_owned()]
        );
        assert_eq!(by_pc[pc_u2_sync_only].phone.as_deref(), Some("0902000002"));
        assert_eq!(
            by_pc[pc_u3_name_only].names,
            vec!["Chi Name Only".to_owned()]
        );
    }

    #[test]
    fn merge_conversation_rows_combines_aliases_sorts_and_merges_meta() {
        let fix = Fixture::new();
        let store = IdMapStore::open(&fix.0);
        store
            .upsert_manual(IdKind::User, "7000000000000000001", "253297136", None, 10.0)
            .unwrap();
        store
            .upsert_manual(IdKind::User, "7000000000000000002", "999888", None, 10.0)
            .unwrap();

        let rows = vec![
            json!({
                "thread_type": "user",
                "thread_id": "7000000000000000001",
                "count": 5,
                "incoming_count": 3,
                "unread": 2,
                "first_ts": 50.0,
                "last_ts": 200.0,
                "last_text": "Tin mới từ PC",
                "last_out": false,
                "last_sender_name": "Lan Anh",
                "name": "Người dùng Ralo",
                "is_oa": true,
                "account_kind": "oa",
                "verified": true
            }),
            json!({
                "thread_type": "user",
                "thread_id": "253297136",
                "count": 4,
                "incoming_count": 1,
                "unread": 1,
                "first_ts": 80.0,
                "last_ts": 100.0,
                "last_text": "Tin cũ từ Mobile",
                "last_out": true,
                "last_sender_name": "Tôi",
                "name": "Lan Anh"
            }),
            json!({
                "thread_type": "user",
                "thread_id": "7000000000000000002",
                "count": 2,
                "incoming_count": 2,
                "unread": 1,
                "first_ts": 0.0,
                "last_ts": 300.0,
                "last_text": "Note cloud",
                "last_out": true,
                "last_sender_name": "",
                "name": "My Documents",
                "is_cloud": true,
                "account_kind": "cloud",
                "stranger": true
            }),
        ];

        let merged = merge_conversation_rows(rows, &store);
        assert_eq!(merged.len(), 2);

        // Sorted by last_ts descending: Cloud (300.0) then Lan Anh (200.0)
        assert_eq!(merged[0]["thread_id"], "7000000000000000002");
        assert_eq!(merged[0]["unread"], 0);
        assert_eq!(merged[0]["incoming_count"], 0);
        assert_eq!(merged[0]["is_cloud"], true);
        assert_eq!(merged[0]["stranger"], false);
        assert!(merged[0].get("legacy_thread_ids").is_none());

        assert_eq!(merged[1]["thread_id"], "7000000000000000001");
        assert_eq!(merged[1]["count"], 9);
        assert_eq!(merged[1]["incoming_count"], 4);
        assert_eq!(merged[1]["unread"], 3);
        assert_eq!(merged[1]["first_ts"], 50.0);
        assert_eq!(merged[1]["last_ts"], 200.0);
        assert_eq!(merged[1]["last_text"], "Tin mới từ PC");
        assert_eq!(merged[1]["name"], "Lan Anh");
        assert_eq!(merged[1]["is_oa"], true);
        assert_eq!(merged[1]["legacy_thread_ids"], json!(["253297136"]));
    }

    #[test]
    fn group_matching_handles_events_no_gid_members_leave_disambiguation_and_ambiguity() {
        use crate::store::{RawPcSenderHint, RawPcThreadEvidence};

        let pc_u1 = "7000000000000000301";
        let pc_u2 = "7000000000000000302";
        let pc_u3 = "7000000000000000303";
        let pc_u4 = "7000000000000000304";
        let pc_u5 = "7000000000000000305";

        let evidence = vec![
            // 1. Nhóm khớp tên từ sự kiện cũ
            RawPcThreadEvidence {
                kind: "group".into(),
                thread_id: "8000000000000000301".into(),
                names: vec!["Nhóm Sự Kiện".into()],
                ..Default::default()
            },
            // 2. Nhóm khớp ảnh nhóm
            RawPcThreadEvidence {
                kind: "group".into(),
                thread_id: "8000000000000000302".into(),
                avatars: vec!["https://grp.zadn.vn/hash_grp_avt_302.jpg".into()],
                ..Default::default()
            },
            // 3. Nhóm khớp tập người gửi từ currentMems/admins không có globalId
            RawPcThreadEvidence {
                kind: "group".into(),
                thread_id: "8000000000000000303".into(),
                sender_ids: vec![pc_u1.into(), pc_u2.into()],
                sender_hints: vec![
                    RawPcSenderHint {
                        sender_id: pc_u1.into(),
                        names: vec!["TV Không GID 1".into()],
                        ..Default::default()
                    },
                    RawPcSenderHint {
                        sender_id: pc_u2.into(),
                        avatars: vec!["https://ava.zadn.vn/tv_no_gid_2.jpg".into()],
                        ..Default::default()
                    },
                ],
                ..Default::default()
            },
            // 4. Nhóm có 3 người gửi PC, 1 người đã rời nhóm trên mobile (còn 2/3 -> khớp)
            RawPcThreadEvidence {
                kind: "group".into(),
                thread_id: "8000000000000000304".into(),
                sender_ids: vec![pc_u1.into(), pc_u3.into(), pc_u4.into()],
                sender_hints: vec![
                    RawPcSenderHint {
                        sender_id: pc_u3.into(),
                        names: vec!["TV Ba".into()],
                        ..Default::default()
                    },
                    RawPcSenderHint {
                        sender_id: pc_u4.into(),
                        names: vec!["TV Bốn Đã Rời".into()],
                        ..Default::default()
                    },
                ],
                ..Default::default()
            },
            // 5. Nhóm trùng tên được giải mơ hồ nhờ 1 người gửi
            RawPcThreadEvidence {
                kind: "group".into(),
                thread_id: "8000000000000000305".into(),
                names: vec!["Trùng Tên Nhóm".into()],
                sender_ids: vec![pc_u5.into()],
                sender_hints: vec![RawPcSenderHint {
                    sender_id: pc_u5.into(),
                    names: vec!["TV Năm".into()],
                    ..Default::default()
                }],
                ..Default::default()
            },
            // 6. Nhóm trùng tên KHÔNG phân biệt được (0 thành viên gợi ý) -> KHÔNG ghép
            RawPcThreadEvidence {
                kind: "group".into(),
                thread_id: "8000000000000000306".into(),
                names: vec!["Trùng Tên Mù".into()],
                ..Default::default()
            },
            // 7. Nhóm trùng tập người gửi -> KHÔNG ghép (ambiguous_group_members)
            RawPcThreadEvidence {
                kind: "group".into(),
                thread_id: "8000000000000000307".into(),
                sender_ids: vec![pc_u1.into(), pc_u5.into()],
                ..Default::default()
            },
            // 8. Nhóm chỉ 1 người gửi và không có tên trùng -> KHÔNG ghép
            RawPcThreadEvidence {
                kind: "group".into(),
                thread_id: "8000000000000000308".into(),
                names: vec!["Tên Không Tồn Tại".into()],
                sender_ids: vec![pc_u5.into()],
                ..Default::default()
            },
        ];

        let (pc_users, pc_groups) =
            build_pc_entities_from_evidence(&evidence, &HashMap::new(), &HashMap::new());
        let contacts = json!({
            "friends": { "rows": [] },
            "groups": {
                "raw": {
                    "data": [
                        { "groupId": "511", "name": "Nhóm Sự Kiện" },
                        { "groupId": "512", "name": "Khác", "groupAvt": "", "avt": "http://cdn.zdn.vn/hash_grp_avt_302.png" },
                        {
                            "groupId": "513",
                            "name": "Nhóm Detail",
                            "currentMems": [
                                { "id": "411", "displayName": "TV Không GID 1" }
                            ],
                            "admins": [
                                { "uid": "412", "avatar": "https://cdn.zdn.vn/tv_no_gid_2.jpg" }
                            ]
                        },
                        {
                            "groupId": "514",
                            "name": "Nhóm Mất 1 TV",
                            "currentMems": [
                                { "id": "411", "displayName": "TV Không GID 1" },
                                { "id": "413", "displayName": "TV Ba" }
                            ]
                        },
                        {
                            "groupId": "515",
                            "name": "Trùng Tên Nhóm",
                            "creatorId": "415",
                            "currentMems": [
                                { "id": "415", "displayName": "TV Năm" }
                            ]
                        },
                        {
                            "groupId": "516",
                            "name": "Trùng Tên Nhóm",
                            "currentMems": [
                                { "id": "413", "displayName": "TV Ba" }
                            ]
                        },
                        { "groupId": "517", "name": "Trùng Tên Mù" },
                        { "groupId": "518", "name": "Trùng Tên Mù" },
                        {
                            "groupId": "519",
                            "name": "Nhóm Trùng TV A",
                            "currentMems": ["411", "415"]
                        },
                        {
                            "groupId": "520",
                            "name": "Nhóm Trùng TV B",
                            "currentMems": ["411", "415"]
                        }
                    ]
                }
            }
        });
        let (mut mob_users, mut mob_groups) = extract_mobile_candidates(&contacts, "");
        // Kiểm tra merge_mobile_group_detail gộp thêm TV không globalId (414) vào group 514
        merge_mobile_group_detail(
            &json!({
                "groupId": "514",
                "admins": [{ "id": "414", "displayName": "TV Bốn Mobile" }]
            }),
            "",
            &mut mob_users,
            &mut mob_groups,
        );

        let res = reconcile_candidates(
            &[],
            &pc_users,
            &mob_users,
            &pc_groups,
            &mob_groups,
            &HashMap::new(),
            700.0_f64,
        );
        let grp_map: HashMap<&str, (&str, MatchSource, Option<&str>)> = res
            .entries
            .iter()
            .filter(|e| e.kind == IdKind::Group)
            .map(|e| (e.pc_id.as_str(), (e.mobile_id.as_str(), e.source, e.detail.as_deref())))
            .collect();

        assert_eq!(grp_map["8000000000000000301"].0, "511");
        assert_eq!(grp_map["8000000000000000301"].1, MatchSource::DisplayName);
        assert_eq!(grp_map["8000000000000000302"].0, "512");
        assert_eq!(grp_map["8000000000000000302"].1, MatchSource::AvatarHash);
        assert_eq!(grp_map["8000000000000000303"].0, "513");
        assert_eq!(grp_map["8000000000000000303"].1, MatchSource::GroupMembers);
        assert_eq!(grp_map["8000000000000000304"].0, "514");
        assert_eq!(grp_map["8000000000000000304"].1, MatchSource::GroupMembers);
        assert_eq!(grp_map["8000000000000000305"].0, "515");
        assert_eq!(grp_map["8000000000000000305"].1, MatchSource::GroupMembers);
        assert_eq!(grp_map["8000000000000000305"].2, Some("name + 1 members"));

        assert!(!grp_map.contains_key("8000000000000000306"));
        assert!(!grp_map.contains_key("8000000000000000307"));
        assert!(!grp_map.contains_key("8000000000000000308"));

        let u306 = res.unmapped.iter().find(|u| u.pc_id == "8000000000000000306").unwrap();
        assert_eq!(u306.reason, "ambiguous_display_name");
        let u307 = res.unmapped.iter().find(|u| u.pc_id == "8000000000000000307").unwrap();
        assert_eq!(u307.reason, "ambiguous_group_members");
        let u308 = res.unmapped.iter().find(|u| u.pc_id == "8000000000000000308").unwrap();
        assert_eq!(u308.reason, "no_match");
    }

    #[test]
    fn build_pc_entities_prioritizes_user_over_group_sender_hints_and_needing_detail_skips_mapped() {
        use crate::store::{RawPcSenderHint, RawPcThreadEvidence};

        let pc_u1 = "7000000000000000401";
        let pc_g1 = "8000000000000000401";
        let gid_user = "11111111111111111111111111111111";
        let gid_hint_stale = "99999999999999999999999999999999";

        // Group đứng trước User trong evidence (giống ORDER BY thread_type ASC trong SQL)
        let evidence = vec![
            RawPcThreadEvidence {
                kind: "group".into(),
                thread_id: pc_g1.into(),
                sender_ids: vec![pc_u1.into()],
                sender_hints: vec![RawPcSenderHint {
                    sender_id: pc_u1.into(),
                    names: vec!["Tên Nhóm Hint".into()],
                    avatars: vec!["https://ava.zadn.vn/hint_stale_avatar.jpg".into()],
                    global_ids: vec![gid_hint_stale.into()],
                }],
                ..Default::default()
            },
            RawPcThreadEvidence {
                kind: "user".into(),
                thread_id: pc_u1.into(),
                names: vec!["Tên Chat 1-1".into()],
                avatars: vec!["https://ava.zadn.vn/user_1on1_avatar.jpg".into()],
                global_ids: vec![gid_user.into()],
                ..Default::default()
            },
        ];

        let (pc_users, _) =
            build_pc_entities_from_evidence(&evidence, &HashMap::new(), &HashMap::new());
        let u = pc_users.iter().find(|u| u.pc_id == pc_u1).unwrap();
        assert_eq!(u.global_id.as_deref(), Some(gid_user));
        assert_eq!(
            u.avatar.as_deref(),
            Some("https://ava.zadn.vn/user_1on1_avatar.jpg")
        );
        assert_eq!(
            u.names,
            vec!["Tên Chat 1-1".to_owned(), "Tên Nhóm Hint".to_owned()]
        );

        // Kiểm tra merge_group_item đọc groupAvt / group_avatar và mobile_groups_needing_detail
        let contacts = json!({
            "friends": { "rows": [] },
            "groups": {
                "raw": {
                    "data": [
                        {
                            "groupId": "601",
                            "name": "Nhóm Đủ Nhưng Thiếu Total",
                            "totalMembers": 5,
                            "currentMems": ["101", "102"],
                            "groupAvt": "https://grp.zadn.vn/601_group_avt.jpg"
                        },
                        {
                            "groupId": "602",
                            "name": "Nhóm Đã Ghép Rỗng TV",
                            "group_avatar": "https://grp.zadn.vn/602_group_avatar.jpg"
                        },
                        {
                            "groupId": "603",
                            "name": "Nhóm Chưa Ghép Rỗng TV"
                        },
                        {
                            "groupId": "604",
                            "name": "Nhóm Đủ Thành Viên",
                            "totalMembers": 2,
                            "currentMems": ["101", "102"]
                        }
                    ]
                }
            }
        });
        let (_, mob_groups) = extract_mobile_candidates(&contacts, "");
        assert_eq!(
            mob_groups.iter().find(|g| g.mobile_id == "601").unwrap().avatar.as_deref(),
            Some("https://grp.zadn.vn/601_group_avt.jpg")
        );
        assert_eq!(
            mob_groups.iter().find(|g| g.mobile_id == "602").unwrap().avatar.as_deref(),
            Some("https://grp.zadn.vn/602_group_avatar.jpg")
        );

        let mapped: HashSet<String> = ["602".to_owned()].into_iter().collect();
        // 602 bị bỏ qua vì đã ghép; 603 (rỗng thành viên) phải đứng trước 601 (thiếu totalMembers); 604 đủ nên không lấy.
        assert_eq!(
            mobile_groups_needing_detail(&contacts, &mob_groups, &mapped, 10),
            vec![603_i64, 601_i64]
        );
        assert_eq!(
            mobile_groups_needing_detail(&contacts, &mob_groups, &mapped, 1),
            vec![603_i64]
        );
    }

    #[test]
    fn boundary_canonicalize_helpers_normalize_contacts_voip_and_mentions() {
        let fix = Fixture::new();
        let store = IdMapStore::open(&fix.0);
        store
            .upsert_manual(IdKind::User, "7100000000000008601", "900008325", None, 10.0)
            .unwrap();
        store
            .upsert_manual(IdKind::Group, "8888000000000000001", "555666", None, 10.0)
            .unwrap();

        let contacts = json!({
            "send2me_id": "900008325",
            "friends": {
                "rows": [
                    { "id": "900008325", "name": "Lê Văn Thử", "avatar": "" },
                    { "id": "7100000000000008601", "name": "", "avatar": "https://a.jpg" },
                    { "id": "999888777", "name": "Chưa Ghép" }
                ]
            },
            "groups": {
                "rows": [
                    { "id": "555666", "name": "Nhóm A" }
                ]
            }
        });
        let canon_contacts = canonicalize_contacts_value(contacts, &store);
        assert_eq!(canon_contacts["send2me_id"], "7100000000000008601");
        let friends = canon_contacts["friends"]["rows"].as_array().unwrap();
        assert_eq!(friends.len(), 2);
        assert_eq!(friends[0]["id"], "7100000000000008601");
        assert_eq!(friends[0]["name"], "Lê Văn Thử");
        assert_eq!(friends[0]["avatar"], "https://a.jpg");
        assert_eq!(friends[1]["id"], "999888777");
        assert_eq!(
            canon_contacts["groups"]["rows"][0]["id"],
            "8888000000000000001"
        );

        let mut batch = json!({
            "controls": [
                {
                    "content": {
                        "act_type": "voip",
                        "data": { "callerId": "900008325", "uidFrom": "900008325", "groupId": "555666" }
                    }
                },
                {
                    "content": {
                        "act_type": "voip",
                        "data": serde_json::to_string(&json!({"callerId": "999888777"})).unwrap()
                    }
                }
            ]
        });
        canonicalize_voip_controls_batch(&mut batch, &store);
        assert_eq!(
            batch["controls"][0]["content"]["data"]["callerId"],
            "7100000000000008601"
        );
        assert_eq!(
            batch["controls"][0]["content"]["data"]["groupId"],
            "8888000000000000001"
        );
        let second_data: Value = serde_json::from_str(
            batch["controls"][1]["content"]["data"].as_str().unwrap(),
        )
        .unwrap();
        assert_eq!(second_data["callerId"], "999888777");

        let mut sse_ev = json!({
            "type": "call_signal",
            "partner_uid": 900008325_i64,
            "data": { "partnerId": "900008325" }
        });
        canonicalize_voip_sse_event(&mut sse_ev, &store);
        assert_eq!(sse_ev["partner_uid"], "7100000000000008601");
        assert_eq!(sse_ev["data"]["partnerId"], "7100000000000008601");

        let mut msg = json!({
            "mentions": [{ "uid": "900008325", "pos": 0, "len": 5 }, { "uid": 100_i64, "pos": 6, "len": 3 }],
            "quote": { "ownerId": "900008325", "uidFrom": 100_i64 }
        });
        canonicalize_mentions_and_quote(&mut msg, &store, 100, "7000000000000000100");
        assert_eq!(msg["mentions"][0]["uid"], "7100000000000008601");
        assert_eq!(msg["mentions"][1]["uid"], "7000000000000000100");
        assert_eq!(msg["quote"]["ownerId"], "7100000000000008601");
        assert_eq!(msg["quote"]["uidFrom"], "7000000000000000100");
    }

    #[test]
    fn group_matches_by_senders_without_name_and_refuses_ambiguous_or_single_sender() {
        let pc_users = vec![
            PcEntity { pc_id: "7000000000000000501".into(), phone: Some("0905000001".into()), ..Default::default() },
            PcEntity { pc_id: "7000000000000000502".into(), phone: Some("0905000002".into()), ..Default::default() },
            PcEntity { pc_id: "7000000000000000503".into(), phone: Some("0905000003".into()), ..Default::default() },
        ];
        let mobile_users = vec![
            MobileEntity { mobile_id: "501".into(), phone: Some("0905000001".into()), ..Default::default() },
            MobileEntity { mobile_id: "502".into(), phone: Some("0905000002".into()), ..Default::default() },
            MobileEntity { mobile_id: "503".into(), phone: Some("0905000003".into()), ..Default::default() },
        ];
        let pc_groups = vec![
            // Không tên, không avatar, nhưng 2 người gửi (501, 503) chỉ cùng thuộc nhóm 951 -> ghép GroupMembers
            PcGroupEntity {
                pc_id: "8000000000000000501".into(),
                sender_pc_ids: vec!["7000000000000000501".into(), "7000000000000000503".into()],
                ..Default::default()
            },
            // Không tên, không avatar, (501, 502) thuộc cả 951 & 952 -> ambiguous_group_members
            PcGroupEntity {
                pc_id: "8000000000000000502".into(),
                sender_pc_ids: vec!["7000000000000000501".into(), "7000000000000000502".into()],
                ..Default::default()
            },
            // Chỉ 1 người gửi mapped (503) -> không auto-match, trả insufficient_senders + candidates
            PcGroupEntity {
                pc_id: "8000000000000000503".into(),
                sender_pc_ids: vec!["7000000000000000503".into()],
                ..Default::default()
            },
        ];
        let mobile_groups = vec![
            MobileGroupEntity {
                mobile_id: "951".into(),
                names: vec!["Alpha".into()],
                member_mobile_ids: vec!["501".into(), "502".into(), "503".into()],
                ..Default::default()
            },
            MobileGroupEntity {
                mobile_id: "952".into(),
                names: vec!["Beta".into()],
                member_mobile_ids: vec!["501".into(), "502".into()],
                ..Default::default()
            },
        ];

        let res = reconcile_candidates(&[], &pc_users, &mobile_users, &pc_groups, &mobile_groups, &HashMap::new(), 500.0);
        let e1 = res.entries.iter().find(|e| e.kind == IdKind::Group && e.pc_id == "8000000000000000501").unwrap();
        assert_eq!(e1.mobile_id, "951");
        assert_eq!(e1.source, MatchSource::GroupMembers);

        let u2 = res.unmapped.iter().find(|u| u.pc_id == "8000000000000000502").unwrap();
        assert_eq!(u2.reason, "ambiguous_group_members");
        assert_eq!(u2.candidate_mobile_ids, vec!["951", "952"]);

        let u3 = res.unmapped.iter().find(|u| u.pc_id == "8000000000000000503").unwrap();
        assert_eq!(u3.reason, "insufficient_senders");
        assert_eq!(u3.candidate_mobile_ids, vec!["951"]);
    }

    #[test]
    fn group_unmapped_diagnostic_reasons_are_specific() {
        let pc_users = vec![
            PcEntity { pc_id: "7000000000000000601".into(), phone: Some("0906000001".into()), ..Default::default() },
            PcEntity { pc_id: "7000000000000000602".into(), phone: Some("0906000002".into()), ..Default::default() },
        ];
        let mobile_users = vec![
            MobileEntity { mobile_id: "601".into(), phone: Some("0906000001".into()), ..Default::default() },
            MobileEntity { mobile_id: "602".into(), phone: Some("0906000002".into()), ..Default::default() },
        ];
        let pc_groups = vec![
            PcGroupEntity { pc_id: "8000000000000000601".into(), ..Default::default() },
            PcGroupEntity {
                pc_id: "8000000000000000602".into(),
                sender_pc_ids: vec!["7000000000000000699".into()],
                ..Default::default()
            },
            PcGroupEntity {
                pc_id: "8000000000000000603".into(),
                sender_pc_ids: vec!["7000000000000000601".into()],
                ..Default::default()
            },
            PcGroupEntity {
                pc_id: "8000000000000000604".into(),
                sender_pc_ids: vec!["7000000000000000602".into()],
                ..Default::default()
            },
        ];
        let mobile_groups = vec![MobileGroupEntity {
            mobile_id: "961".into(),
            names: vec!["Mob".into()],
            member_mobile_ids: vec!["601".into()],
            ..Default::default()
        }];

        let res = reconcile_candidates(&[], &pc_users, &mobile_users, &pc_groups, &mobile_groups, &HashMap::new(), 600.0);
        let reason_of = |pc_id: &str| {
            res.unmapped
                .iter()
                .find(|u| u.pc_id == pc_id)
                .unwrap()
                .clone()
        };
        assert_eq!(reason_of("8000000000000000601").reason, "only_self_or_no_senders");
        assert_eq!(reason_of("8000000000000000602").reason, "senders_unmapped");
        let u603 = reason_of("8000000000000000603");
        assert_eq!(u603.reason, "insufficient_senders");
        assert_eq!(u603.candidate_mobile_ids, vec!["961"]);
        let u604 = reason_of("8000000000000000604");
        assert_eq!(u604.reason, "insufficient_senders_no_match");
        assert!(u604.candidate_mobile_ids.is_empty());

        // Trường hợp mobile_groups tồn tại nhưng chưa nhóm nào có member_mobile_ids và PC group cũng thiếu tên/avatar -> mobile_group_members_unavailable
        let pc_two_senders = vec![PcGroupEntity {
            pc_id: "8000000000000000605".into(),
            sender_pc_ids: vec!["7000000000000000601".into(), "7000000000000000602".into()],
            ..Default::default()
        }];
        let mob_no_members = vec![MobileGroupEntity {
            mobile_id: "962".into(),
            names: vec!["Empty Members".into()],
            member_mobile_ids: Vec::new(),
            ..Default::default()
        }];
        let res_unavail = reconcile_candidates(&[], &pc_users, &mobile_users, &pc_two_senders, &mob_no_members, &HashMap::new(), 600.0);
        let u605 = res_unavail.unmapped.iter().find(|u| u.pc_id == "8000000000000000605").unwrap();
        assert_eq!(u605.reason, "mobile_group_members_unavailable");
    }

    #[test]
    fn mobile_groups_needing_detail_catches_creator_only_groups_and_skips_complete() {
        let contacts = json!({
            "friends": { "rows": [] },
            "groups": {
                "raw": {
                    "data": [
                        {
                            "groupId": "701",
                            "name": "Chỉ Có CreatorId",
                            "creatorId": "101"
                        },
                        {
                            "groupId": "702",
                            "name": "Đủ Thành Viên Và Total",
                            "totalMembers": 2,
                            "currentMems": ["101", "102"]
                        }
                    ]
                }
            }
        });
        let (_, mob_groups) = extract_mobile_candidates(&contacts, "");
        assert_eq!(
            mob_groups.iter().find(|g| g.mobile_id == "701").unwrap().member_mobile_ids,
            vec!["101".to_owned()]
        );
        let mapped: HashSet<String> = HashSet::new();
        assert_eq!(
            mobile_groups_needing_detail(&contacts, &mob_groups, &mapped, 10),
            vec![701_i64]
        );
    }

    #[test]
    fn normalize_global_msg_id_and_evidence_copy_msg_ids() {
        use crate::store::RawPcSenderHint;
        use crate::store::RawPcThreadEvidence;

        assert_eq!(normalize_global_msg_id(" 6123456789 "), Some("6123456789".to_owned()));
        assert_eq!(normalize_global_msg_id("0"), None);
        assert_eq!(normalize_global_msg_id(""), None);
        assert_eq!(normalize_global_msg_id("123abc"), None);
        assert_eq!(normalize_global_msg_id("-5"), None);

        let evidence = vec![
            RawPcThreadEvidence {
                kind: "user".into(),
                thread_id: "7000000000000000701".into(),
                msg_ids: vec!["0".into(), " 555001 ".into(), "555001".into(), "bad".into()],
                ..Default::default()
            },
            RawPcThreadEvidence {
                kind: "group".into(),
                thread_id: "8000000000000000701".into(),
                msg_ids: vec!["666001".into(), "666002".into(), "666001".into()],
                sender_ids: vec!["7000000000000000701".into()],
                sender_hints: vec![RawPcSenderHint {
                    sender_id: "7000000000000000701".into(),
                    names: vec!["Hint User".into()],
                    ..Default::default()
                }],
                ..Default::default()
            },
        ];
        let (pc_users, pc_groups) =
            build_pc_entities_from_evidence(&evidence, &HashMap::new(), &HashMap::new());
        let u = pc_users.iter().find(|u| u.pc_id == "7000000000000000701").unwrap();
        assert_eq!(u.msg_ids, vec!["555001".to_owned()]);
        let g = pc_groups.iter().find(|g| g.pc_id == "8000000000000000701").unwrap();
        assert_eq!(g.msg_ids, vec!["666001".to_owned(), "666002".to_owned()]);
    }

    #[test]
    fn group_matches_by_message_ids_among_identical_member_groups_and_beats_display_name() {
        let pc_users = vec![
            PcEntity { pc_id: "7000000000000000711".into(), phone: Some("0907000001".into()), ..Default::default() },
            PcEntity { pc_id: "7000000000000000712".into(), phone: Some("0907000002".into()), ..Default::default() },
        ];
        let mobile_users = vec![
            MobileEntity { mobile_id: "711".into(), phone: Some("0907000001".into()), ..Default::default() },
            MobileEntity { mobile_id: "712".into(), phone: Some("0907000002".into()), ..Default::default() },
        ];
        let pc_groups = vec![PcGroupEntity {
            pc_id: "8000000000000000711".into(),
            // Tên trùng với nhóm 971 nhưng msg_ids khớp duy nhất với nhóm 974
            names: vec!["Tên Trùng Nhóm 971".into()],
            sender_pc_ids: vec!["7000000000000000711".into(), "7000000000000000712".into()],
            msg_ids: vec!["900000001".into(), "900000002".into(), "999999999".into()],
            ..Default::default()
        }];
        let mobile_groups = vec![
            MobileGroupEntity {
                mobile_id: "971".into(),
                names: vec!["Tên Trùng Nhóm 971".into()],
                member_mobile_ids: vec!["711".into(), "712".into()],
                msg_ids: vec!["910000001".into()],
                ..Default::default()
            },
            MobileGroupEntity {
                mobile_id: "972".into(),
                names: vec!["Nhóm B".into()],
                member_mobile_ids: vec!["711".into(), "712".into()],
                ..Default::default()
            },
            MobileGroupEntity {
                mobile_id: "973".into(),
                names: vec!["Nhóm C".into()],
                member_mobile_ids: vec!["711".into(), "712".into()],
                ..Default::default()
            },
            MobileGroupEntity {
                mobile_id: "974".into(),
                names: vec!["Tên Khác Hoàn Toàn".into()],
                member_mobile_ids: vec!["711".into(), "712".into()],
                msg_ids: vec!["900000001".into(), "900000002".into()],
                ..Default::default()
            },
            MobileGroupEntity {
                mobile_id: "975".into(),
                names: vec!["Nhóm E".into()],
                member_mobile_ids: vec!["711".into(), "712".into()],
                ..Default::default()
            },
            MobileGroupEntity {
                mobile_id: "976".into(),
                names: vec!["Nhóm F".into()],
                member_mobile_ids: vec!["711".into(), "712".into()],
                ..Default::default()
            },
        ];

        let res = reconcile_candidates(
            &[],
            &pc_users,
            &mobile_users,
            &pc_groups,
            &mobile_groups,
            &HashMap::new(),
            700.0,
        );
        let grp = res
            .entries
            .iter()
            .find(|e| e.kind == IdKind::Group && e.pc_id == "8000000000000000711")
            .unwrap();
        assert_eq!(grp.mobile_id, "974");
        assert_eq!(grp.source, MatchSource::MessageIds);
        assert_eq!(grp.matched_msg_ids, Some(2));
        assert_eq!(grp.detail.as_deref(), Some("2 msg_ids"));
        assert!(res.unmapped.iter().all(|u| u.kind != IdKind::Group));
    }

    #[test]
    fn group_msg_ids_ambiguous_across_two_mobile_groups_blocks_weaker_tiers() {
        let pc_users = vec![
            PcEntity { pc_id: "7000000000000000721".into(), phone: Some("0907000011".into()), ..Default::default() },
            PcEntity { pc_id: "7000000000000000722".into(), phone: Some("0907000012".into()), ..Default::default() },
        ];
        let mobile_users = vec![
            MobileEntity { mobile_id: "721".into(), phone: Some("0907000011".into()), ..Default::default() },
            MobileEntity { mobile_id: "722".into(), phone: Some("0907000012".into()), ..Default::default() },
        ];
        let pc_groups = vec![PcGroupEntity {
            pc_id: "8000000000000000721".into(),
            // Dù DisplayName và GroupMembers trỏ duy nhất vào 981, msg_ids trùng cả 981 và 982 nên phải chặn
            names: vec!["Duy Nhất 981".into()],
            sender_pc_ids: vec!["7000000000000000721".into(), "7000000000000000722".into()],
            msg_ids: vec!["920000001".into()],
            ..Default::default()
        }];
        let mobile_groups = vec![
            MobileGroupEntity {
                mobile_id: "981".into(),
                names: vec!["Duy Nhất 981".into()],
                member_mobile_ids: vec!["721".into(), "722".into()],
                msg_ids: vec!["920000001".into()],
                ..Default::default()
            },
            MobileGroupEntity {
                mobile_id: "982".into(),
                names: vec!["Nhóm Khác".into()],
                member_mobile_ids: Vec::new(),
                msg_ids: vec!["920000001".into()],
                ..Default::default()
            },
        ];

        let res = reconcile_candidates(
            &[],
            &pc_users,
            &mobile_users,
            &pc_groups,
            &mobile_groups,
            &HashMap::new(),
            710.0,
        );
        assert!(res.entries.iter().all(|e| e.kind != IdKind::Group));
        let u = res
            .unmapped
            .iter()
            .find(|u| u.kind == IdKind::Group && u.pc_id == "8000000000000000721")
            .unwrap();
        assert_eq!(u.reason, "msg_ids_ambiguous");
        assert_eq!(u.candidate_mobile_ids, vec!["981".to_owned(), "982".to_owned()]);
    }

    #[test]
    fn two_pc_groups_sharing_msg_ids_with_one_mobile_group_are_both_unmapped() {
        let pc_groups = vec![
            PcGroupEntity {
                pc_id: "8000000000000000731".into(),
                names: vec!["PC Group 1".into()],
                msg_ids: vec!["930000001".into()],
                ..Default::default()
            },
            PcGroupEntity {
                pc_id: "8000000000000000732".into(),
                names: vec!["PC Group 2".into()],
                msg_ids: vec!["930000001".into()],
                ..Default::default()
            },
        ];
        let mobile_groups = vec![MobileGroupEntity {
            mobile_id: "985".into(),
            names: vec!["PC Group 1".into()],
            msg_ids: vec!["930000001".into()],
            ..Default::default()
        }];

        let res = reconcile_candidates(&[], &[], &[], &pc_groups, &mobile_groups, &HashMap::new(), 720.0);
        assert!(res.entries.is_empty());
        assert_eq!(res.unmapped.len(), 2);
        for pc_id in ["8000000000000000731", "8000000000000000732"] {
            let u = res.unmapped.iter().find(|u| u.pc_id == pc_id).unwrap();
            assert_eq!(u.reason, "msg_ids_ambiguous");
            assert_eq!(u.candidate_mobile_ids, vec!["985".to_owned()]);
        }
    }

    #[test]
    fn user_matches_by_message_ids_and_records_msg_ids_ambiguous() {
        let pc_users = vec![
            PcEntity {
                pc_id: "7000000000000000741".into(),
                phone: Some("0907000042".into()), // cố tình trùng sđt người khác để kiểm tra MessageIds ưu tiên hơn Phone
                msg_ids: vec!["940000001".into(), "940000002".into()],
                ..Default::default()
            },
            PcEntity {
                pc_id: "7000000000000000742".into(),
                phone: Some("0907000043".into()),
                msg_ids: vec!["940000099".into()],
                ..Default::default()
            },
        ];
        let mobile_users = vec![
            MobileEntity {
                mobile_id: "741".into(),
                msg_ids: vec!["940000001".into(), "940000002".into()],
                ..Default::default()
            },
            MobileEntity {
                mobile_id: "742".into(),
                phone: Some("0907000042".into()),
                msg_ids: vec!["940000099".into()],
                ..Default::default()
            },
            MobileEntity {
                mobile_id: "743".into(),
                phone: Some("0907000043".into()),
                msg_ids: vec!["940000099".into()],
                ..Default::default()
            },
        ];

        let res = reconcile_candidates(&[], &pc_users, &mobile_users, &[], &[], &HashMap::new(), 730.0);
        assert_eq!(res.entries.len(), 1);
        assert_eq!(res.entries[0].pc_id, "7000000000000000741");
        assert_eq!(res.entries[0].mobile_id, "741");
        assert_eq!(res.entries[0].source, MatchSource::MessageIds);
        assert_eq!(res.entries[0].matched_msg_ids, Some(2));
        assert_eq!(res.entries[0].detail.as_deref(), Some("2 msg_ids"));

        assert_eq!(res.unmapped.len(), 1);
        assert_eq!(res.unmapped[0].pc_id, "7000000000000000742");
        assert_eq!(res.unmapped[0].reason, "msg_ids_ambiguous");
        assert_eq!(
            res.unmapped[0].candidate_mobile_ids,
            vec!["742".to_owned(), "743".to_owned()]
        );
    }

    #[test]
    fn store_json_roundtrip_preserves_message_ids_source_and_count() {
        let fix = Fixture::new();
        let store = IdMapStore::open(&fix.0);
        let pc_groups = vec![PcGroupEntity {
            pc_id: "8000000000000000751".into(),
            msg_ids: vec!["950000001".into(), "950000002".into(), "950000003".into()],
            ..Default::default()
        }];
        let mobile_groups = vec![MobileGroupEntity {
            mobile_id: "991".into(),
            msg_ids: vec!["950000001".into(), "950000003".into()],
            ..Default::default()
        }];

        let snap = store
            .reconcile_with_latest_manual(&[], &[], &pc_groups, &mobile_groups, &HashMap::new(), 740.0)
            .unwrap();
        assert_eq!(snap["entries"][0]["source"], "message_ids");
        assert_eq!(snap["entries"][0]["matched_msg_ids"], 2);

        let raw = fs::read_to_string(fix.0.join(FILENAME)).unwrap();
        let on_disk: Value = serde_json::from_str(&raw).unwrap();
        assert_eq!(on_disk["entries"][0]["source"], "message_ids");
        assert_eq!(on_disk["entries"][0]["matched_msg_ids"], 2);

        let reopened = IdMapStore::open(&fix.0);
        let reopened_snap = reopened.snapshot();
        assert_eq!(reopened_snap["entries"][0]["source"], "message_ids");
        assert_eq!(reopened_snap["entries"][0]["matched_msg_ids"], 2);
        assert_eq!(
            reopened.to_mobile(IdKind::Group, "8000000000000000751").as_deref(),
            Some("991")
        );
    }

    #[test]
    fn select_group_msg_id_targets_skips_resolved_and_prioritizes_shared_senders() {
        let gid = "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA";
        let manual = vec![MappingEntry {
            kind: IdKind::Group,
            pc_id: "8000000000000000761".into(),
            mobile_id: "961".into(),
            source: MatchSource::Manual,
            detail: None,
            matched_msg_ids: None,
            updated_at: 1.0,
            manual: true,
        }];
        let pc_groups = vec![
            // Đã có manual -> bỏ qua
            PcGroupEntity {
                pc_id: "8000000000000000761".into(),
                msg_ids: vec!["960000001".into()],
                ..Default::default()
            },
            // Đã khớp GlobalId -> bỏ qua
            PcGroupEntity {
                pc_id: "8000000000000000762".into(),
                global_id: Some(gid.into()),
                msg_ids: vec!["960000002".into()],
                ..Default::default()
            },
            // Đã có overlap msg_ids cục bộ với mobile -> bỏ qua
            PcGroupEntity {
                pc_id: "8000000000000000763".into(),
                msg_ids: vec!["960000003".into()],
                ..Default::default()
            },
            // Cần truy vấn; có sender mapped tới "101"
            PcGroupEntity {
                pc_id: "8000000000000000764".into(),
                sender_pc_ids: vec!["7000000000000000761".into()],
                msg_ids: vec!["960000004".into(), "0".into()],
                ..Default::default()
            },
        ];
        let mobile_groups = vec![
            MobileGroupEntity {
                mobile_id: "961".into(), // manual -> skip
                ..Default::default()
            },
            MobileGroupEntity {
                mobile_id: "962".into(), // global_id match -> skip
                global_id: Some(gid.into()),
                ..Default::default()
            },
            MobileGroupEntity {
                mobile_id: "963".into(),
                msg_ids: vec!["960000003".into()],
                member_mobile_ids: vec!["102".into()],
                ..Default::default()
            },
            MobileGroupEntity {
                mobile_id: "964".into(),
                member_mobile_ids: vec!["101".into()], // chia sẻ sender 101 -> ưu tiên lên đầu
                ..Default::default()
            },
        ];
        let mut user_pc_to_mobile = HashMap::new();
        user_pc_to_mobile.insert("7000000000000000761".to_owned(), "101".to_owned());

        let (msg_ids, indices) =
            select_group_msg_id_targets(&manual, &pc_groups, &mobile_groups, &user_pc_to_mobile, 2);
        assert_eq!(
            msg_ids,
            HashSet::from(["960000003".to_owned(), "960000004".to_owned()])
        );
        assert_eq!(indices, vec![3, 2]);
    }

    #[test]
    fn select_group_msg_id_targets_keeps_single_local_overlap_and_checks_remaining_candidates() {
        let pc_groups_single = vec![PcGroupEntity {
            pc_id: "8000000000000000801".into(),
            msg_ids: vec!["970000001".into()],
            ..Default::default()
        }];
        let mobile_groups_single = vec![
            MobileGroupEntity {
                mobile_id: "971".into(),
                msg_ids: vec!["970000001".into()],
                ..Default::default()
            },
            MobileGroupEntity {
                mobile_id: "972".into(),
                ..Default::default()
            },
        ];
        let (msg_ids, indices, truncated) = select_group_msg_id_targets_capped(
            &[],
            &pc_groups_single,
            &mobile_groups_single,
            &HashMap::new(),
            10,
        );
        assert_eq!(msg_ids, HashSet::from(["970000001".to_owned()]));
        assert_eq!(indices, vec![1]);
        assert!(!truncated);

        let pc_groups_two = vec![PcGroupEntity {
            pc_id: "8000000000000000802".into(),
            msg_ids: vec!["970000002".into()],
            ..Default::default()
        }];
        let mobile_groups_two = vec![
            MobileGroupEntity {
                mobile_id: "973".into(),
                msg_ids: vec!["970000002".into()],
                ..Default::default()
            },
            MobileGroupEntity {
                mobile_id: "974".into(),
                msg_ids: vec!["970000002".into()],
                ..Default::default()
            },
        ];
        let (msg_ids_two, indices_two, truncated_two) = select_group_msg_id_targets_capped(
            &[],
            &pc_groups_two,
            &mobile_groups_two,
            &HashMap::new(),
            10,
        );
        assert!(msg_ids_two.is_empty());
        assert!(indices_two.is_empty());
        assert!(!truncated_two);
    }

    #[test]
    fn reconcile_preserves_verified_message_ids_and_defers_new_match_when_incomplete() {
        let fix = Fixture::new();
        let store = IdMapStore::open(&fix.0);
        let pc_users = vec![
            PcEntity {
                pc_id: "7000000000000000801".into(),
                phone: Some("0908000001".into()),
                ..Default::default()
            },
            PcEntity {
                pc_id: "7000000000000000802".into(),
                phone: Some("0908000002".into()),
                ..Default::default()
            },
        ];
        let mobile_users = vec![
            MobileEntity {
                mobile_id: "801".into(),
                phone: Some("0908000001".into()),
                ..Default::default()
            },
            MobileEntity {
                mobile_id: "802".into(),
                phone: Some("0908000002".into()),
                ..Default::default()
            },
        ];
        let initial_pc_groups = vec![PcGroupEntity {
            pc_id: "8000000000000000801".into(),
            msg_ids: vec!["980000001".into()],
            ..Default::default()
        }];
        let initial_mobile_groups = vec![MobileGroupEntity {
            mobile_id: "901".into(),
            msg_ids: vec!["980000001".into()],
            ..Default::default()
        }];
        store
            .reconcile_with_latest_manual(
                &pc_users,
                &mobile_users,
                &initial_pc_groups,
                &initial_mobile_groups,
                &HashMap::new(),
                800.0,
            )
            .unwrap();
        let verified = store.verified_entries();
        assert!(verified.iter().any(|e| {
            e.kind == IdKind::Group
                && e.pc_id == "8000000000000000801"
                && e.mobile_id == "901"
                && e.source == MatchSource::MessageIds
        }));

        // Re-reconcile với mobile_groups rỗng vẫn bảo toàn ánh xạ MessageIds đã xác minh.
        let empty_res = reconcile_candidates_with_options(
            &[],
            &verified,
            &[],
            &[],
            &initial_pc_groups,
            &[],
            &HashMap::new(),
            805.0,
            ReconcileOptions {
                defer_user_msg_id_matches: false,
                defer_group_msg_id_matches: true,
            },
        );
        assert!(empty_res.entries.iter().any(|e| {
            e.kind == IdKind::Group
                && e.pc_id == "8000000000000000801"
                && e.mobile_id == "901"
                && e.source == MatchSource::MessageIds
        }));

        // Re-reconcile khi lịch sử chưa đầy đủ: 801 được giữ lại, nhóm mới 802 trùng mã tin duy nhất với 902 ⇒ ghép ngay.
        let incomplete_pc_groups = vec![
            PcGroupEntity {
                pc_id: "8000000000000000801".into(),
                ..Default::default()
            },
            PcGroupEntity {
                pc_id: "8000000000000000802".into(),
                names: vec!["Nhom Ten Trung".into()],
                sender_pc_ids: vec![
                    "7000000000000000801".into(),
                    "7000000000000000802".into(),
                ],
                msg_ids: vec!["980000002".into()],
                ..Default::default()
            },
        ];
        let incomplete_mobile_groups = vec![
            MobileGroupEntity {
                mobile_id: "901".into(),
                ..Default::default()
            },
            MobileGroupEntity {
                mobile_id: "902".into(),
                names: vec!["Nhom Ten Trung".into()],
                member_mobile_ids: vec!["801".into(), "802".into()],
                msg_ids: vec!["980000002".into()],
                ..Default::default()
            },
        ];
        store
            .reconcile_with_latest_manual_with_options(
                &pc_users,
                &mobile_users,
                &incomplete_pc_groups,
                &incomplete_mobile_groups,
                &HashMap::new(),
                810.0,
                ReconcileOptions {
                    defer_user_msg_id_matches: false,
                    defer_group_msg_id_matches: true,
                },
            )
            .unwrap();
        assert_eq!(
            store.to_mobile(IdKind::Group, "8000000000000000801").as_deref(),
            Some("901")
        );
        // 14/12: mã tin toàn cục trùng DUY NHẤT một nhóm ĐT ⇒ ghép ngay dù lịch sử chưa đủ (không hoãn).
        assert_eq!(
            store.to_mobile(IdKind::Group, "8000000000000000802").as_deref(),
            Some("902")
        );

        // Nếu bằng chứng MessageIds mới lại mơ hồ trên 901 và 903, msg_ids_ambiguous phải ghi đè mục cũ.
        let ambiguous_pc_groups = vec![PcGroupEntity {
            pc_id: "8000000000000000801".into(),
            msg_ids: vec!["980000099".into()],
            ..Default::default()
        }];
        let ambiguous_mobile_groups = vec![
            MobileGroupEntity {
                mobile_id: "901".into(),
                msg_ids: vec!["980000099".into()],
                ..Default::default()
            },
            MobileGroupEntity {
                mobile_id: "903".into(),
                msg_ids: vec!["980000099".into()],
                ..Default::default()
            },
        ];
        store
            .reconcile_with_latest_manual_with_options(
                &pc_users,
                &mobile_users,
                &ambiguous_pc_groups,
                &ambiguous_mobile_groups,
                &HashMap::new(),
                820.0,
                ReconcileOptions {
                    defer_user_msg_id_matches: false,
                    defer_group_msg_id_matches: true,
                },
            )
            .unwrap();
        assert_eq!(store.to_mobile(IdKind::Group, "8000000000000000801"), None);
        let snap_amb = store.snapshot();
        let u801 = snap_amb["unmapped"]
            .as_array()
            .unwrap()
            .iter()
            .find(|u| u["kind"] == "group" && u["pc_id"] == "8000000000000000801")
            .unwrap();
        assert_eq!(u801["reason"], "msg_ids_ambiguous");
        assert_eq!(u801["candidate_mobile_ids"], json!(["901", "903"]));
    }

    #[test]
    fn unmapped_group_with_unmatched_msg_ids_keeps_sender_reason() {
        let pc_users = vec![PcEntity {
            pc_id: "7000000000000000811".into(),
            phone: Some("0908110001".into()),
            ..Default::default()
        }];
        let mobile_users = vec![MobileEntity {
            mobile_id: "811".into(),
            phone: Some("0908110001".into()),
            ..Default::default()
        }];
        let pc_groups = vec![
            PcGroupEntity {
                pc_id: "8000000000000000811".into(),
                msg_ids: vec!["990000001".into()],
                ..Default::default()
            },
            PcGroupEntity {
                pc_id: "8000000000000000812".into(),
                sender_pc_ids: vec!["7000000000000000811".into()],
                msg_ids: vec!["990000002".into()],
                ..Default::default()
            },
        ];
        let mobile_groups = vec![MobileGroupEntity {
            mobile_id: "911".into(),
            member_mobile_ids: vec!["811".into()],
            ..Default::default()
        }];

        let res = reconcile_candidates(
            &[],
            &pc_users,
            &mobile_users,
            &pc_groups,
            &mobile_groups,
            &HashMap::new(),
            830.0,
        );
        let u1 = res
            .unmapped
            .iter()
            .find(|u| u.kind == IdKind::Group && u.pc_id == "8000000000000000811")
            .unwrap();
        assert_eq!(u1.reason, "only_self_or_no_senders");
        let u2 = res
            .unmapped
            .iter()
            .find(|u| u.kind == IdKind::Group && u.pc_id == "8000000000000000812")
            .unwrap();
        assert_eq!(u2.reason, "insufficient_senders");
        assert_eq!(u2.candidate_mobile_ids, vec!["911".to_owned()]);
    }

    #[test]
    fn msg_ids_ambiguous_overrides_prior_global_id_ambiguity() {
        let gid = "BBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBB";
        let pc_groups = vec![PcGroupEntity {
            pc_id: "8000000000000000821".into(),
            global_id: Some(gid.into()),
            msg_ids: vec!["991000001".into()],
            ..Default::default()
        }];
        let mobile_groups = vec![
            MobileGroupEntity {
                mobile_id: "M1".into(),
                global_id: Some(gid.into()),
                ..Default::default()
            },
            MobileGroupEntity {
                mobile_id: "M2".into(),
                global_id: Some(gid.into()),
                ..Default::default()
            },
            MobileGroupEntity {
                mobile_id: "M3".into(),
                msg_ids: vec!["991000001".into()],
                ..Default::default()
            },
            MobileGroupEntity {
                mobile_id: "M4".into(),
                msg_ids: vec!["991000001".into()],
                ..Default::default()
            },
        ];

        let res = reconcile_candidates(
            &[],
            &[],
            &[],
            &pc_groups,
            &mobile_groups,
            &HashMap::new(),
            840.0,
        );
        assert!(res.entries.is_empty());
        assert_eq!(res.unmapped.len(), 1);
        assert_eq!(res.unmapped[0].reason, "msg_ids_ambiguous");
        assert_eq!(
            res.unmapped[0].candidate_mobile_ids,
            vec!["M3".to_owned(), "M4".to_owned()]
        );
    }

    #[test]
    fn select_user_msg_id_targets_skips_resolved_and_keeps_single_local_overlap() {
        let gid = "CCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCC";
        let socket_gid = "DDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDD";
        let verified = vec![MappingEntry {
            kind: IdKind::User,
            pc_id: "7000000000000000831".into(),
            mobile_id: "831".into(),
            source: MatchSource::Manual,
            detail: None,
            matched_msg_ids: None,
            updated_at: 1.0,
            manual: true,
        }];
        let pc_users = vec![
            PcEntity {
                pc_id: "7000000000000000831".into(),
                msg_ids: vec!["992000001".into()],
                ..Default::default()
            },
            PcEntity {
                pc_id: "7000000000000000832".into(),
                global_id: Some(gid.into()),
                msg_ids: vec!["992000002".into()],
                ..Default::default()
            },
            PcEntity {
                pc_id: "7000000000000000833".into(),
                global_id: Some(socket_gid.into()),
                msg_ids: vec!["992000003".into()],
                ..Default::default()
            },
            PcEntity {
                pc_id: "7000000000000000834".into(),
                is_cloud: true,
                msg_ids: vec!["992000004".into()],
                ..Default::default()
            },
            // Overlap cục bộ 1 mobile (835) -> vẫn giữ để kiểm tra 836, 837; có gợi ý SĐT với 836
            PcEntity {
                pc_id: "7000000000000000835".into(),
                phone: Some("0908350001".into()),
                msg_ids: vec!["992000005".into()],
                ..Default::default()
            },
            // Overlap cục bộ >= 2 mobile (836, 837) -> bỏ qua
            PcEntity {
                pc_id: "7000000000000000836".into(),
                msg_ids: vec!["992000006".into()],
                ..Default::default()
            },
        ];
        let mobile_users = vec![
            MobileEntity {
                mobile_id: "831".into(),
                ..Default::default()
            },
            MobileEntity {
                mobile_id: "832".into(),
                global_id: Some(gid.into()),
                ..Default::default()
            },
            MobileEntity {
                mobile_id: "833".into(),
                ..Default::default()
            },
            MobileEntity {
                mobile_id: "834".into(),
                is_cloud: true,
                ..Default::default()
            },
            MobileEntity {
                mobile_id: "835".into(),
                msg_ids: vec!["992000005".into()],
                ..Default::default()
            },
            MobileEntity {
                mobile_id: "837".into(),
                msg_ids: vec!["992000006".into()],
                ..Default::default()
            },
            MobileEntity {
                mobile_id: "836".into(),
                phone: Some("0908350001".into()),
                msg_ids: vec!["992000006".into()],
                ..Default::default()
            },
        ];
        let mut socket_gid_to_mobile = HashMap::new();
        socket_gid_to_mobile.insert(socket_gid.to_owned(), "833".to_owned());

        let (msg_ids, indices) = select_user_msg_id_targets(
            &verified,
            &pc_users,
            &mobile_users,
            &socket_gid_to_mobile,
            10,
        );
        assert_eq!(msg_ids, HashSet::from(["992000005".to_owned()]));
        // 836 (index 6) có gợi ý SĐT nên đứng trước 837 (index 5); 835 đã overlap mọi mục tiêu nên bị loại.
        assert_eq!(indices, vec![6, 5]);
    }

    #[test]
    fn canonicalize_system_event_uids_maps_root_members_and_params_json() {
        let fix = Fixture::new();
        let store = IdMapStore::open(&fix.0);
        store
            .upsert_manual(IdKind::User, "7000000000000000202", "202", None, 10.0)
            .unwrap();
        store
            .upsert_manual(IdKind::User, "7000000000000000303", "303", None, 10.0)
            .unwrap();

        let mut payload = json!({
            "senderId": 100,
            "sourceId": "202",
            "actorId": "0",
            "creatorId": -1,
            "updateMems": [
                { "id": 202, "dName": "B" },
                { "id": 100, "dName": "Me" }
            ],
            "updateMembers": [{ "id": "303" }],
            "currentMems": [{ "id": "" }],
            "members": [{ "id": "0" }, { "id": 202 }],
            "params": json!({
                "title": "keep-me",
                "highLightsV2": [
                    { "uid": 100, "type": 1 },
                    { "uid": "202", "type": 1 },
                    { "uid": "-1", "type": 0 }
                ],
                "simpleInfos": [
                    { "uid": 303, "name": "C" },
                    { "uid": "0", "name": "System" }
                ],
                "customMsg": {
                    "msg": "custom",
                    "highLightsV2": [
                        { "uid": 202 }
                    ]
                }
            }).to_string()
        });

        canonicalize_system_event_uids(&mut payload, &store, 100, "7000000000000000100");

        assert_eq!(payload["senderId"], "7000000000000000100");
        assert_eq!(payload["sourceId"], "7000000000000000202");
        assert_eq!(payload["actorId"], "0");
        assert_eq!(payload["creatorId"], -1);
        assert_eq!(payload["updateMems"][0]["id"], "7000000000000000202");
        assert_eq!(payload["updateMems"][0]["dName"], "B");
        assert_eq!(payload["updateMems"][1]["id"], "7000000000000000100");
        assert_eq!(payload["updateMembers"][0]["id"], "7000000000000000303");
        assert_eq!(payload["currentMems"][0]["id"], "");
        assert_eq!(payload["members"][0]["id"], "0");
        assert_eq!(payload["members"][1]["id"], "7000000000000000202");

        assert!(payload["params"].is_object());
        assert_eq!(payload["params"]["title"], "keep-me");
        assert_eq!(payload["params"]["highLightsV2"][0]["uid"], "7000000000000000100");
        assert_eq!(payload["params"]["highLightsV2"][1]["uid"], "7000000000000000202");
        assert_eq!(payload["params"]["highLightsV2"][2]["uid"], "-1");
        assert_eq!(payload["params"]["simpleInfos"][0]["uid"], "7000000000000000303");
        assert_eq!(payload["params"]["simpleInfos"][1]["uid"], "0");
        assert_eq!(payload["params"]["customMsg"]["msg"], "custom");
        assert_eq!(
            payload["params"]["customMsg"]["highLightsV2"][0]["uid"],
            "7000000000000000202"
        );
    }

    #[test]
    fn canonicalize_system_event_raw_maps_uid_from_params_ext_and_content_members() {
        let fix = Fixture::new();
        let store = IdMapStore::open(&fix.0);
        store
            .upsert_manual(IdKind::User, "7000000000000000111", "111222333", None, 10.0)
            .unwrap();
        store
            .upsert_manual(IdKind::User, "7000000000000000222", "222333444", None, 10.0)
            .unwrap();
        store
            .upsert_manual(IdKind::User, "7000000000000000333", "333444555", None, 10.0)
            .unwrap();

        let mut raw_obj_ext = json!({
            "id": 111222333,
            "uidFrom": "111222333",
            "paramsExt": {
                "senderId": 444555666_i64,
                "targetIds": ["222333444", 444555666_i64]
            },
            "content": {
                "params": {
                    "updateMems": [
                        { "id": "333444555", "dName": "Peer" },
                        { "memberId": 444555666_i64, "dName": "Me" }
                    ]
                }
            }
        });

        canonicalize_system_event_raw(&mut raw_obj_ext, &store, 444555666_i64, "7000000000000000444");

        assert_eq!(raw_obj_ext["id"], 111222333);
        assert_eq!(raw_obj_ext["uidFrom"], "7000000000000000111");
        assert_eq!(raw_obj_ext["paramsExt"]["senderId"], "7000000000000000444");
        assert_eq!(raw_obj_ext["paramsExt"]["targetIds"][0], "7000000000000000222");
        assert_eq!(raw_obj_ext["paramsExt"]["targetIds"][1], "7000000000000000444");
        assert_eq!(
            raw_obj_ext["content"]["params"]["updateMems"][0]["id"],
            "7000000000000000333"
        );
        assert_eq!(
            raw_obj_ext["content"]["params"]["updateMems"][1]["memberId"],
            "7000000000000000444"
        );

        let mut raw_str_ext = json!({
            "uidFrom": 444555666_i64,
            "paramsExt": json!({
                "actorId": "111222333",
                "ownerId": 444555666_i64,
                "uids": ["222333444", "0"]
            }).to_string(),
            "content": {
                "params": json!({
                    "updateMems": [
                        json!({ "id": "333444555" }).to_string(),
                        "444555666"
                    ]
                }).to_string()
            }
        });

        canonicalize_system_event_raw(&mut raw_str_ext, &store, 444555666_i64, "7000000000000000444");

        assert_eq!(raw_str_ext["uidFrom"], "7000000000000000444");
        let parsed_ext: Value =
            serde_json::from_str(raw_str_ext["paramsExt"].as_str().expect("paramsExt remains JSON string"))
                .unwrap();
        assert_eq!(parsed_ext["actorId"], "7000000000000000111");
        assert_eq!(parsed_ext["ownerId"], "7000000000000000444");
        assert_eq!(parsed_ext["uids"][0], "7000000000000000222");
        assert_eq!(parsed_ext["uids"][1], "0");

        let nested_mem: Value = serde_json::from_str(
            raw_str_ext["content"]["params"]["updateMems"][0]
                .as_str()
                .expect("stringified member item remains string"),
        )
        .unwrap();
        assert_eq!(nested_mem["id"], "7000000000000000333");
        assert_eq!(
            raw_str_ext["content"]["params"]["updateMems"][1],
            "7000000000000000444"
        );
    }
}
