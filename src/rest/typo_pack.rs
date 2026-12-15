//! Safe ZIP pack extractor, validator, downloader, and per-account disk cache for Timeline typo backgrounds.

use std::{
    collections::BTreeMap,
    io::Read as _,
    path::{Path, PathBuf},
    time::Duration,
};

use futures_util::StreamExt as _;
use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, utf8_percent_encode};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::mobile::constants::UA_UX_HTTP;

pub(super) const MAX_TYPO_ZIP_BYTES: usize = 4 * 1024 * 1024;
pub(super) const MAX_TYPO_UNZIPPED_TOTAL_BYTES: usize = 8 * 1024 * 1024;
pub(super) const MAX_TYPO_ENTRY_BYTES: usize = 4 * 1024 * 1024;
pub(super) const MAX_TYPO_ENTRIES: usize = 64;
const TYPO_ZIP_FETCH_TIMEOUT: Duration = Duration::from_secs(12);
const TYPO_HYDRATE_BUDGET: Duration = Duration::from_secs(15);
const TYPO_HYDRATE_CONCURRENCY: usize = 6;
const QUERY_SAFE: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'-')
    .remove(b'.')
    .remove(b'_')
    .remove(b'~');

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum TypoPackError {
    DisallowedUrl,
    Timeout,
    HttpStatus(u16),
    RedirectBlocked,
    Transport,
    TooLarge,
    UnsafePath,
    CorruptZip,
    UnsupportedCompression,
    EncryptedEntry,
    TooManyEntries,
    InvalidMetadata,
    Io,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub(super) struct TypoPackMeta {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url_bg: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color_hint: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bg_holder_color: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ratio: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub align: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_size: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub line_height: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_line_height: Option<f64>,
    #[serde(default)]
    pub type_bg_render: i32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub font_file: Option<String>,
}

fn read_u16_le(bytes: &[u8], offset: usize) -> Option<u16> {
    let slice = bytes.get(offset..offset.checked_add(2)?)?;
    let arr: [u8; 2] = slice.try_into().ok()?;
    Some(u16::from_le_bytes(arr))
}

fn read_u32_le(bytes: &[u8], offset: usize) -> Option<u32> {
    let slice = bytes.get(offset..offset.checked_add(4)?)?;
    let arr: [u8; 4] = slice.try_into().ok()?;
    Some(u32::from_le_bytes(arr))
}

pub(super) fn sanitize_zip_entry_path(raw: &str) -> Result<(String, bool), TypoPackError> {
    if raw.is_empty()
        || raw.starts_with('/')
        || raw
            .chars()
            .any(|c| c == '\0' || c == '\\' || c == ':' || c.is_control())
    {
        return Err(TypoPackError::UnsafePath);
    }
    let is_dir = raw.ends_with('/');
    let trimmed = raw.strip_suffix('/').unwrap_or(raw);
    let segments: Vec<&str> = trimmed.split('/').collect();
    if segments.is_empty() || segments.len() > 4 {
        return Err(TypoPackError::UnsafePath);
    }
    for seg in &segments {
        if seg.is_empty() || *seg == "." || *seg == ".." {
            return Err(TypoPackError::UnsafePath);
        }
    }
    Ok((segments.join("/"), is_dir))
}

pub(super) fn extract_zip_safe(zip_bytes: &[u8]) -> Result<BTreeMap<String, Vec<u8>>, TypoPackError> {
    if zip_bytes.len() > MAX_TYPO_ZIP_BYTES {
        return Err(TypoPackError::TooLarge);
    }
    if zip_bytes.len() < 22 {
        return Err(TypoPackError::CorruptZip);
    }

    let min_eocd = zip_bytes.len().saturating_sub(22 + 65_535);
    let max_eocd = zip_bytes.len() - 22;
    let mut eocd_off = None;
    for pos in (min_eocd..=max_eocd).rev() {
        if zip_bytes.get(pos..pos + 4) == Some(b"PK\x05\x06") {
            let comment_len =
                read_u16_le(zip_bytes, pos + 20).ok_or(TypoPackError::CorruptZip)? as usize;
            if pos + 22 + comment_len == zip_bytes.len() {
                eocd_off = Some(pos);
                break;
            }
        }
    }
    let eocd = eocd_off.ok_or(TypoPackError::CorruptZip)?;

    let disk_num = read_u16_le(zip_bytes, eocd + 4).ok_or(TypoPackError::CorruptZip)?;
    let cd_disk = read_u16_le(zip_bytes, eocd + 6).ok_or(TypoPackError::CorruptZip)?;
    let entries_on_disk = read_u16_le(zip_bytes, eocd + 8).ok_or(TypoPackError::CorruptZip)?;
    let entries_total = read_u16_le(zip_bytes, eocd + 10).ok_or(TypoPackError::CorruptZip)?;
    let cd_size = read_u32_le(zip_bytes, eocd + 12).ok_or(TypoPackError::CorruptZip)?;
    let cd_offset = read_u32_le(zip_bytes, eocd + 16).ok_or(TypoPackError::CorruptZip)?;

    if disk_num != 0
        || cd_disk != 0
        || entries_total == 0xFFFF
        || entries_on_disk != entries_total
        || cd_size == 0xFFFF_FFFF
        || cd_offset == 0xFFFF_FFFF
    {
        return Err(TypoPackError::CorruptZip);
    }
    if (entries_total as usize) > MAX_TYPO_ENTRIES {
        return Err(TypoPackError::TooManyEntries);
    }
    let cd_start = cd_offset as usize;
    let cd_end = cd_start
        .checked_add(cd_size as usize)
        .ok_or(TypoPackError::CorruptZip)?;
    if cd_end > eocd {
        return Err(TypoPackError::CorruptZip);
    }

    let mut cursor = cd_start;
    let mut total_unzipped: usize = 0;
    let mut out_map: BTreeMap<String, Vec<u8>> = BTreeMap::new();

    for _ in 0..entries_total {
        if cursor.checked_add(46).is_none_or(|end| end > cd_end) {
            return Err(TypoPackError::CorruptZip);
        }
        if zip_bytes.get(cursor..cursor + 4) != Some(b"PK\x01\x02") {
            return Err(TypoPackError::CorruptZip);
        }

        let version_made_by =
            read_u16_le(zip_bytes, cursor + 4).ok_or(TypoPackError::CorruptZip)?;
        let flags = read_u16_le(zip_bytes, cursor + 8).ok_or(TypoPackError::CorruptZip)?;
        let method = read_u16_le(zip_bytes, cursor + 10).ok_or(TypoPackError::CorruptZip)?;
        let expected_crc =
            read_u32_le(zip_bytes, cursor + 16).ok_or(TypoPackError::CorruptZip)?;
        let comp_size = read_u32_le(zip_bytes, cursor + 20).ok_or(TypoPackError::CorruptZip)?;
        let uncomp_size = read_u32_le(zip_bytes, cursor + 24).ok_or(TypoPackError::CorruptZip)?;
        let name_len =
            read_u16_le(zip_bytes, cursor + 28).ok_or(TypoPackError::CorruptZip)? as usize;
        let extra_len =
            read_u16_le(zip_bytes, cursor + 30).ok_or(TypoPackError::CorruptZip)? as usize;
        let comment_len =
            read_u16_le(zip_bytes, cursor + 32).ok_or(TypoPackError::CorruptZip)? as usize;
        let external_attrs =
            read_u32_le(zip_bytes, cursor + 38).ok_or(TypoPackError::CorruptZip)?;
        let local_hdr_offset =
            read_u32_le(zip_bytes, cursor + 42).ok_or(TypoPackError::CorruptZip)?;

        let name_start = cursor + 46;
        let name_end = name_start
            .checked_add(name_len)
            .ok_or(TypoPackError::CorruptZip)?;
        let next_cursor = name_end
            .checked_add(extra_len)
            .and_then(|v| v.checked_add(comment_len))
            .ok_or(TypoPackError::CorruptZip)?;
        if next_cursor > cd_end {
            return Err(TypoPackError::CorruptZip);
        }
        cursor = next_cursor;

        if flags & 1 != 0 {
            return Err(TypoPackError::EncryptedEntry);
        }
        if (version_made_by >> 8) == 3 && ((external_attrs >> 16) & 0o170000) == 0o120000 {
            return Err(TypoPackError::UnsafePath);
        }
        if method != 0 && method != 8 {
            return Err(TypoPackError::UnsupportedCompression);
        }

        let raw_name = std::str::from_utf8(
            zip_bytes
                .get(name_start..name_end)
                .ok_or(TypoPackError::CorruptZip)?,
        )
        .map_err(|_| TypoPackError::CorruptZip)?;
        let (norm_path, is_dir) = sanitize_zip_entry_path(raw_name)?;
        if is_dir {
            continue;
        }
        if out_map.contains_key(&norm_path) {
            return Err(TypoPackError::CorruptZip);
        }
        if (comp_size as usize) > MAX_TYPO_ZIP_BYTES || (uncomp_size as usize) > MAX_TYPO_ENTRY_BYTES
        {
            return Err(TypoPackError::TooLarge);
        }

        let lfh_off = local_hdr_offset as usize;
        if lfh_off.checked_add(30).is_none_or(|end| end > cd_start) {
            return Err(TypoPackError::CorruptZip);
        }
        if zip_bytes.get(lfh_off..lfh_off + 4) != Some(b"PK\x03\x04") {
            return Err(TypoPackError::CorruptZip);
        }
        let lfh_flags = read_u16_le(zip_bytes, lfh_off + 6).ok_or(TypoPackError::CorruptZip)?;
        if lfh_flags & 1 != 0 {
            return Err(TypoPackError::EncryptedEntry);
        }
        let lfh_name_len =
            read_u16_le(zip_bytes, lfh_off + 26).ok_or(TypoPackError::CorruptZip)? as usize;
        let lfh_extra_len =
            read_u16_le(zip_bytes, lfh_off + 28).ok_or(TypoPackError::CorruptZip)? as usize;
        let data_start = lfh_off
            .checked_add(30)
            .and_then(|v| v.checked_add(lfh_name_len))
            .and_then(|v| v.checked_add(lfh_extra_len))
            .ok_or(TypoPackError::CorruptZip)?;
        let data_end = data_start
            .checked_add(comp_size as usize)
            .ok_or(TypoPackError::CorruptZip)?;
        if data_end > cd_start {
            return Err(TypoPackError::CorruptZip);
        }
        let comp_data = zip_bytes
            .get(data_start..data_end)
            .ok_or(TypoPackError::CorruptZip)?;

        let remaining = MAX_TYPO_UNZIPPED_TOTAL_BYTES.saturating_sub(total_unzipped);
        let entry_cap = MAX_TYPO_ENTRY_BYTES.min(remaining);

        let out = match method {
            0 => {
                if comp_data.len() > entry_cap {
                    return Err(TypoPackError::TooLarge);
                }
                if comp_data.len() != uncomp_size as usize {
                    return Err(TypoPackError::CorruptZip);
                }
                comp_data.to_vec()
            }
            8 => {
                let mut decoder = flate2::read::DeflateDecoder::new(comp_data)
                    .take((entry_cap as u64).saturating_add(1));
                let mut buf = Vec::new();
                decoder
                    .read_to_end(&mut buf)
                    .map_err(|_| TypoPackError::CorruptZip)?;
                if buf.len() > entry_cap {
                    return Err(TypoPackError::TooLarge);
                }
                if buf.len() != uncomp_size as usize {
                    return Err(TypoPackError::CorruptZip);
                }
                buf
            }
            _ => return Err(TypoPackError::UnsupportedCompression),
        };

        let mut crc = flate2::Crc::new();
        crc.update(&out);
        if crc.sum() != expected_crc {
            return Err(TypoPackError::CorruptZip);
        }

        total_unzipped = total_unzipped
            .checked_add(out.len())
            .ok_or(TypoPackError::TooLarge)?;
        out_map.insert(norm_path, out);
    }

    if cursor != cd_end {
        return Err(TypoPackError::CorruptZip);
    }
    Ok(out_map)
}

pub(super) fn font_mime_for_name(name: &str) -> Option<&'static str> {
    let lower = name.to_ascii_lowercase();
    if lower.ends_with(".ttf") {
        Some("font/ttf")
    } else if lower.ends_with(".otf") {
        Some("font/otf")
    } else if lower.ends_with(".woff") {
        Some("font/woff")
    } else if lower.ends_with(".woff2") {
        Some("font/woff2")
    } else {
        None
    }
}

pub(super) fn is_safe_font_filename(name: &str) -> bool {
    if name.is_empty() || name.len() > 128 || name.starts_with('.') {
        return false;
    }
    if name.contains("..") || name.contains('/') || name.contains('\\') {
        return false;
    }
    if !name
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
    {
        return false;
    }
    font_mime_for_name(name).is_some()
}

pub(super) fn is_valid_font_bytes(bytes: &[u8]) -> bool {
    bytes.len() >= 12
        && (bytes.starts_with(b"\x00\x01\x00\x00")
            || bytes.starts_with(b"true")
            || bytes.starts_with(b"typ1")
            || bytes.starts_with(b"OTTO")
            || bytes.starts_with(b"ttcf")
            || bytes.starts_with(b"wOFF")
            || bytes.starts_with(b"wOF2"))
}

fn json_i64(v: Option<&Value>) -> Option<i64> {
    let v = v?;
    v.as_i64()
        .or_else(|| v.as_str().and_then(|s| s.trim().parse::<i64>().ok()))
}

fn json_f64(v: Option<&Value>) -> Option<f64> {
    let v = v?;
    v.as_f64()
        .or_else(|| v.as_str().and_then(|s| s.trim().parse::<f64>().ok()))
}

pub(super) fn proxy_bg_url(url_bg: &str) -> Option<String> {
    let valid = super::timeline_api::validate_zalo_image_url(url_bg).ok()?;
    Some(format!(
        "/api/timeline/image?url={}",
        utf8_percent_encode(valid.as_str(), QUERY_SAFE)
    ))
}

pub(super) fn parse_pack_from_zip(
    zip_bytes: &[u8],
) -> Result<(TypoPackMeta, Option<(String, Vec<u8>)>), TypoPackError> {
    let entries = extract_zip_safe(zip_bytes)?;
    let (prefix, meta_bytes) = if let Some(bytes) = entries.get("metadata") {
        (String::new(), bytes)
    } else {
        let mut matches = entries
            .iter()
            .filter_map(|(k, v)| k.strip_suffix("/metadata").map(|dir| (format!("{dir}/"), v)));
        let first = matches.next().ok_or(TypoPackError::InvalidMetadata)?;
        if matches.next().is_some() {
            return Err(TypoPackError::InvalidMetadata);
        }
        first
    };

    let raw_json: Value =
        serde_json::from_slice(meta_bytes).map_err(|_| TypoPackError::InvalidMetadata)?;
    let obj = raw_json.as_object().ok_or(TypoPackError::InvalidMetadata)?;

    let url_bg = obj
        .get("url_bg")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .and_then(|s| super::timeline_api::validate_zalo_image_url(s).ok())
        .map(|u| u.to_string());

    let color = json_i64(obj.get("color"));
    let color_hint = json_i64(obj.get("color_hint"));
    let bg_holder_color = json_i64(obj.get("bg_holder_color"));
    let ratio = json_f64(obj.get("ratio_bg").or_else(|| obj.get("ratio")))
        .filter(|r| r.is_finite() && *r > 0.0 && *r <= 10.0);
    let align = json_i64(obj.get("align"))
        .filter(|a| matches!(*a, 0 | 1 | 2))
        .map(|a| a as i32);
    let size = json_i64(obj.get("size"))
        .filter(|s| (8..=96).contains(s))
        .map(|s| s as i32);
    let max_size = json_i64(obj.get("max_size"))
        .filter(|s| (8..=96).contains(s))
        .map(|s| s as i32)
        .or_else(|| size.map(|s| (s + 6).min(96)));
    let line_height = json_f64(obj.get("line_height"))
        .filter(|l| l.is_finite() && (10.0..=140.0).contains(l));
    let max_line_height = json_f64(obj.get("max_line_height"))
        .filter(|l| l.is_finite() && (10.0..=140.0).contains(l))
        .or_else(|| line_height.map(|l| (l + 6.0).min(140.0)));
    let type_bg_render = json_i64(obj.get("type_bg_render"))
        .and_then(|v| i32::try_from(v).ok())
        .unwrap_or(0);

    let mut font_file = None;
    let mut font_payload = None;
    if let Some(raw_font) = obj
        .get("name_font")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| is_safe_font_filename(s))
    {
        let exact_key = format!("{prefix}{raw_font}");
        let matched = if let Some(bytes) = entries.get(&exact_key) {
            Some((raw_font.to_owned(), bytes))
        } else {
            entries.iter().find_map(|(k, v)| {
                let base = k.strip_prefix(&prefix)?;
                (!base.contains('/')
                    && base.eq_ignore_ascii_case(raw_font)
                    && is_safe_font_filename(base))
                .then(|| (base.to_owned(), v))
            })
        };
        if let Some((safe_name, bytes)) = matched {
            if bytes.len() <= MAX_TYPO_ENTRY_BYTES && is_valid_font_bytes(bytes) {
                font_file = Some(safe_name.clone());
                font_payload = Some((safe_name, bytes.clone()));
            }
        }
    }

    let meta = TypoPackMeta {
        url_bg,
        color,
        color_hint,
        bg_holder_color,
        ratio,
        align,
        size,
        max_size,
        line_height,
        max_line_height,
        type_bg_render,
        font_file,
    };
    Ok((meta, font_payload))
}

pub(super) async fn fetch_zip_url(
    client: &reqwest::Client,
    url: reqwest::Url,
) -> Result<Vec<u8>, TypoPackError> {
    let fut = async {
        let resp = client
            .get(url)
            .header("User-Agent", UA_UX_HTTP)
            .send()
            .await
            .map_err(|e| {
                if e.is_timeout() {
                    TypoPackError::Timeout
                } else {
                    TypoPackError::Transport
                }
            })?;

        let status = resp.status();
        if status.is_redirection() {
            return Err(TypoPackError::RedirectBlocked);
        }
        if !status.is_success() {
            return Err(TypoPackError::HttpStatus(status.as_u16()));
        }
        if let Some(len) = resp.content_length() {
            if len > MAX_TYPO_ZIP_BYTES as u64 {
                return Err(TypoPackError::TooLarge);
            }
        }

        let mut buf = Vec::new();
        let mut stream = resp.bytes_stream();
        while let Some(chunk_res) = stream.next().await {
            let chunk = chunk_res.map_err(|e| {
                if e.is_timeout() {
                    TypoPackError::Timeout
                } else {
                    TypoPackError::Transport
                }
            })?;
            if buf.len().saturating_add(chunk.len()) > MAX_TYPO_ZIP_BYTES {
                return Err(TypoPackError::TooLarge);
            }
            buf.extend_from_slice(&chunk);
        }
        Ok(buf)
    };

    match tokio::time::timeout(TYPO_ZIP_FETCH_TIMEOUT, fut).await {
        Ok(res) => res,
        Err(_) => Err(TypoPackError::Timeout),
    }
}

pub(super) async fn download_zip_checked(
    client: &reqwest::Client,
    raw_url: &str,
) -> Result<Vec<u8>, TypoPackError> {
    let url = super::timeline_api::validate_zalo_image_url(raw_url)
        .map_err(|()| TypoPackError::DisallowedUrl)?;
    fetch_zip_url(client, url).await
}

fn packs_root_dir(account_dir: &Path) -> PathBuf {
    account_dir.join("typo_packs")
}

fn pack_dir(account_dir: &Path, id: i64, version: i64) -> PathBuf {
    packs_root_dir(account_dir).join(format!("{id}_v{version}"))
}

pub(super) async fn load_cached_meta(
    account_dir: &Path,
    id: i64,
    version: i64,
) -> Option<TypoPackMeta> {
    if id <= 0 || version < 0 {
        return None;
    }
    let path = pack_dir(account_dir, id, version).join("metadata.json");
    let bytes = tokio::fs::read(&path).await.ok()?;
    let meta = serde_json::from_slice::<TypoPackMeta>(&bytes).ok()?;
    if let Some(ref f) = meta.font_file {
        if !is_safe_font_filename(f) {
            return None;
        }
        let font_path = pack_dir(account_dir, id, version).join(f);
        if tokio::fs::metadata(&font_path).await.is_err() {
            return None;
        }
    }
    Some(meta)
}

pub(super) async fn save_pack_to_cache(
    account_dir: &Path,
    id: i64,
    version: i64,
    meta: &TypoPackMeta,
    font: Option<&(String, Vec<u8>)>,
) -> Result<(), TypoPackError> {
    if id <= 0 || version < 0 {
        return Err(TypoPackError::InvalidMetadata);
    }
    let packs_root = packs_root_dir(account_dir);
    let dir = pack_dir(account_dir, id, version);
    let packs_root_mkdir = packs_root.clone();
    let dir_mkdir = dir.clone();
    tokio::task::spawn_blocking(move || -> std::io::Result<()> {
        crate::storage::private_dir(&packs_root_mkdir)?;
        crate::storage::private_dir(&dir_mkdir)
    })
    .await
    .map_err(|_| TypoPackError::Io)?
    .map_err(|_| TypoPackError::Io)?;

    if let Some((font_name, font_bytes)) = font {
        if !is_safe_font_filename(font_name) {
            return Err(TypoPackError::UnsafePath);
        }
        crate::storage::write_private_atomic_async(&dir.join(font_name), font_bytes)
            .await
            .map_err(|_| TypoPackError::Io)?;
    }

    let meta_bytes = serde_json::to_vec(meta).map_err(|_| TypoPackError::InvalidMetadata)?;
    crate::storage::write_private_atomic_async(&dir.join("metadata.json"), &meta_bytes)
        .await
        .map_err(|_| TypoPackError::Io)?;

    let current_name = format!("{id}_v{version}");
    let prefix = format!("{id}_v");
    if let Ok(mut rd) = tokio::fs::read_dir(&packs_root).await {
        while let Ok(Some(entry)) = rd.next_entry().await {
            let name = entry.file_name();
            let name_str = name.to_string_lossy();
            let suffix = name_str.strip_prefix(&prefix);
            if name_str.as_ref() != current_name
                && suffix.is_some_and(|s| !s.is_empty() && s.chars().all(|c| c.is_ascii_digit()))
            {
                let _ = tokio::fs::remove_dir_all(entry.path()).await;
            }
        }
    }
    Ok(())
}

pub(super) async fn read_cached_font(
    account_dir: &Path,
    id: i64,
    version: i64,
) -> Option<(&'static str, Vec<u8>)> {
    let meta = load_cached_meta(account_dir, id, version).await?;
    let font_name = meta.font_file?;
    if !is_safe_font_filename(&font_name) {
        return None;
    }
    let mime = font_mime_for_name(&font_name)?;
    let bytes = tokio::fs::read(pack_dir(account_dir, id, version).join(&font_name))
        .await
        .ok()?;
    if bytes.len() > MAX_TYPO_ENTRY_BYTES || !is_valid_font_bytes(&bytes) {
        return None;
    }
    Some((mime, bytes))
}

pub(super) fn apply_meta_to_item(item: &mut Value, id: i64, version: i64, meta: &TypoPackMeta) {
    let Some(obj) = item.as_object_mut() else {
        return;
    };
    if let Some(bg_url) = meta.url_bg.as_deref().and_then(proxy_bg_url) {
        obj.insert("bg_url".into(), json!(bg_url));
    }
    if let Some(c) = meta.color {
        obj.insert("color".into(), json!(c));
    }
    if let Some(c) = meta.color_hint {
        obj.insert("color_hint".into(), json!(c));
    }
    if let Some(c) = meta.bg_holder_color {
        obj.insert("bg_holder_color".into(), json!(c));
    }
    if let Some(r) = meta.ratio {
        obj.insert("ratio".into(), json!(r));
    }
    if let Some(a) = meta.align {
        obj.insert("align".into(), json!(a));
    }
    if let Some(s) = meta.size {
        obj.insert("size".into(), json!(s));
    }
    if let Some(s) = meta.max_size {
        obj.insert("max_size".into(), json!(s));
    }
    if let Some(l) = meta.line_height {
        obj.insert("line_height".into(), json!(l));
    }
    if let Some(l) = meta.max_line_height {
        obj.insert("max_line_height".into(), json!(l));
    }
    obj.insert("type_bg_render".into(), json!(meta.type_bg_render));
    if let Some(ref f) = meta.font_file {
        if is_safe_font_filename(f) {
            obj.insert(
                "font_url".into(),
                json!(format!("/api/timeline/typo_font/{id}/{version}")),
            );
            obj.insert("font_file".into(), json!(f));
        }
    }
}

pub(super) async fn hydrate_catalog_items<F>(
    account_dir: &Path,
    make_client: F,
    items: &mut [Value],
) -> bool
where
    F: FnOnce() -> Option<reqwest::Client>,
{
    let mut changed = false;
    let mut pending: Vec<(usize, i64, i64, String)> = Vec::new();

    for (idx, item) in items.iter_mut().enumerate() {
        let Some(id) = item.get("id").and_then(Value::as_i64).filter(|v| *v > 0) else {
            continue;
        };
        let version = item
            .get("version")
            .and_then(Value::as_i64)
            .filter(|v| *v >= 0)
            .unwrap_or(0);
        if let Some(meta) = load_cached_meta(account_dir, id, version).await {
            let before = item.clone();
            apply_meta_to_item(item, id, version, &meta);
            if *item != before {
                changed = true;
            }
        } else if let Some(att) = item
            .get("attachment")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            pending.push((idx, id, version, att.to_owned()));
        }
    }

    if pending.is_empty() {
        return changed;
    }
    let Some(client) = make_client() else {
        return changed;
    };

    let deadline = tokio::time::Instant::now() + TYPO_HYDRATE_BUDGET;
    let client_ref = &client;
    let stream = futures_util::stream::iter(pending)
        .map(|(idx, id, version, url)| async move {
            let zip_bytes = download_zip_checked(client_ref, &url).await?;
            let (meta, font) = parse_pack_from_zip(&zip_bytes)?;
            save_pack_to_cache(account_dir, id, version, &meta, font.as_ref()).await?;
            Ok::<(usize, i64, i64, TypoPackMeta), TypoPackError>((idx, id, version, meta))
        })
        .buffer_unordered(TYPO_HYDRATE_CONCURRENCY);
    tokio::pin!(stream);

    while let Ok(Some(res)) = tokio::time::timeout_at(deadline, stream.next()).await {
        if let Ok((idx, id, version, meta)) = res {
            if let Some(item) = items.get_mut(idx) {
                let before = item.clone();
                apply_meta_to_item(item, id, version, &meta);
                if *item != before {
                    changed = true;
                }
            }
        }
    }

    changed
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write as _;

    fn build_test_zip(entries: &[(&str, &[u8], bool)]) -> Vec<u8> {
        let mut out = Vec::new();
        let mut cd = Vec::new();

        for (name, data, deflate) in entries {
            let mut crc = flate2::Crc::new();
            crc.update(data);
            let crc_sum = crc.sum();

            let (method, compressed) = if *deflate {
                let mut enc = flate2::write::DeflateEncoder::new(
                    Vec::new(),
                    flate2::Compression::default(),
                );
                enc.write_all(data).unwrap();
                (8_u16, enc.finish().unwrap())
            } else {
                (0_u16, data.to_vec())
            };

            let lfh_offset = out.len() as u32;
            let name_bytes = name.as_bytes();

            out.extend_from_slice(b"PK\x03\x04");
            out.extend_from_slice(&20_u16.to_le_bytes());
            out.extend_from_slice(&0_u16.to_le_bytes());
            out.extend_from_slice(&method.to_le_bytes());
            out.extend_from_slice(&0_u16.to_le_bytes());
            out.extend_from_slice(&0_u16.to_le_bytes());
            out.extend_from_slice(&crc_sum.to_le_bytes());
            out.extend_from_slice(&(compressed.len() as u32).to_le_bytes());
            out.extend_from_slice(&(data.len() as u32).to_le_bytes());
            out.extend_from_slice(&(name_bytes.len() as u16).to_le_bytes());
            out.extend_from_slice(&0_u16.to_le_bytes());
            out.extend_from_slice(name_bytes);
            out.extend_from_slice(&compressed);

            cd.extend_from_slice(b"PK\x01\x02");
            cd.extend_from_slice(&20_u16.to_le_bytes());
            cd.extend_from_slice(&20_u16.to_le_bytes());
            cd.extend_from_slice(&0_u16.to_le_bytes());
            cd.extend_from_slice(&method.to_le_bytes());
            cd.extend_from_slice(&0_u16.to_le_bytes());
            cd.extend_from_slice(&0_u16.to_le_bytes());
            cd.extend_from_slice(&crc_sum.to_le_bytes());
            cd.extend_from_slice(&(compressed.len() as u32).to_le_bytes());
            cd.extend_from_slice(&(data.len() as u32).to_le_bytes());
            cd.extend_from_slice(&(name_bytes.len() as u16).to_le_bytes());
            cd.extend_from_slice(&0_u16.to_le_bytes());
            cd.extend_from_slice(&0_u16.to_le_bytes());
            cd.extend_from_slice(&0_u16.to_le_bytes());
            cd.extend_from_slice(&0_u16.to_le_bytes());
            cd.extend_from_slice(&0_u32.to_le_bytes());
            cd.extend_from_slice(&lfh_offset.to_le_bytes());
            cd.extend_from_slice(name_bytes);
        }

        let cd_offset = out.len() as u32;
        let cd_size = cd.len() as u32;
        out.extend_from_slice(&cd);

        out.extend_from_slice(b"PK\x05\x06");
        out.extend_from_slice(&0_u16.to_le_bytes());
        out.extend_from_slice(&0_u16.to_le_bytes());
        out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
        out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
        out.extend_from_slice(&cd_size.to_le_bytes());
        out.extend_from_slice(&cd_offset.to_le_bytes());
        out.extend_from_slice(&0_u16.to_le_bytes());

        out
    }

    #[test]
    fn valid_zip_with_metadata_and_ttf_font_parses_cleanly() {
        let meta_json = serde_json::to_vec(&json!({
            "url_bg": "https://zpsocial.zadn.vn/bg.jpg",
            "color": -1,
            "color_hint": -2130706433_i64,
            "bg_holder_color": -14079703_i64,
            "ratio_bg": 0.85,
            "align": 1,
            "size": 24,
            "line_height": 32.0,
            "type_bg_render": 2,
            "name_font": "CoolFont.ttf"
        }))
        .unwrap();
        let mut ttf = b"\x00\x01\x00\x00".to_vec();
        ttf.extend_from_slice(&[0x11_u8; 24]);

        let zip = build_test_zip(&[
            ("pack/metadata", &meta_json, true),
            ("pack/coolfont.ttf", &ttf, false),
        ]);
        let (meta, font) = parse_pack_from_zip(&zip).unwrap();

        assert_eq!(meta.url_bg.as_deref(), Some("https://zpsocial.zadn.vn/bg.jpg"));
        assert_eq!(meta.color, Some(-1));
        assert_eq!(meta.color_hint, Some(-2130706433_i64));
        assert_eq!(meta.bg_holder_color, Some(-14079703_i64));
        assert_eq!(meta.ratio, Some(0.85));
        assert_eq!(meta.align, Some(1));
        assert_eq!(meta.size, Some(24));
        assert_eq!(meta.max_size, Some(30));
        assert_eq!(meta.line_height, Some(32.0));
        assert_eq!(meta.max_line_height, Some(38.0));
        assert_eq!(meta.type_bg_render, 2);
        assert_eq!(meta.font_file.as_deref(), Some("coolfont.ttf"));
        assert_eq!(font, Some(("coolfont.ttf".to_owned(), ttf)));
    }

    #[test]
    fn zip_rejects_path_traversal_and_unsafe_paths() {
        for bad in [
            "../evil.ttf",
            "a/../../x",
            "/etc/passwd",
            "a\\..\\b",
            "C:/foo",
        ] {
            assert_eq!(sanitize_zip_entry_path(bad), Err(TypoPackError::UnsafePath), "{bad}");
            let zip = build_test_zip(&[(bad, b"hello", false)]);
            assert_eq!(extract_zip_safe(&zip), Err(TypoPackError::UnsafePath), "{bad}");
        }
    }

    #[test]
    fn zip_rejects_oversized_and_deflate_bomb() {
        let too_big_zip = vec![0_u8; MAX_TYPO_ZIP_BYTES + 1];
        assert_eq!(extract_zip_safe(&too_big_zip), Err(TypoPackError::TooLarge));

        let bomb_payload = vec![0_u8; MAX_TYPO_ENTRY_BYTES + 1024];
        let bomb_zip = build_test_zip(&[("metadata", &bomb_payload, true)]);
        assert!(bomb_zip.len() < 32 * 1024);
        assert_eq!(extract_zip_safe(&bomb_zip), Err(TypoPackError::TooLarge));
    }

    #[test]
    fn disallowed_url_bg_is_stripped_and_invalid_font_bytes_ignored() {
        let meta_json = serde_json::to_vec(&json!({
            "url_bg": "https://evil.example/bg.png",
            "color": -1,
            "name_font": "bad.ttf"
        }))
        .unwrap();
        let zip = build_test_zip(&[
            ("metadata", &meta_json, false),
            ("bad.ttf", b"NOT_A_VALID_FONT_FILE", false),
        ]);
        let (meta, font) = parse_pack_from_zip(&zip).unwrap();
        assert_eq!(meta.url_bg, None);
        assert_eq!(meta.font_file, None);
        assert_eq!(font, None);
    }

    #[tokio::test]
    async fn download_zip_checked_rejects_disallowed_urls() {
        let client = reqwest::Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .unwrap();
        for bad in [
            "http://127.0.0.1/pack.zip",
            "https://evil.example/pack.zip",
            "https://zadn.vn.evil.example/pack.zip",
        ] {
            assert_eq!(
                download_zip_checked(&client, bad).await,
                Err(TypoPackError::DisallowedUrl),
                "{bad}"
            );
        }
    }

    #[tokio::test]
    async fn fetch_zip_url_local_mock_server_handles_valid_oversized_and_redirect() {
        use axum::{Router, http::StatusCode, response::IntoResponse, routing::get};

        let sample_zip = build_test_zip(&[("metadata", b"{}", false)]);
        let expected_zip = sample_zip.clone();

        let router = Router::new()
            .route(
                "/ok.zip",
                get(move || {
                    let body = sample_zip.clone();
                    async move { (StatusCode::OK, body) }
                }),
            )
            .route(
                "/big.zip",
                get(|| async move { (StatusCode::OK, vec![b'A'; MAX_TYPO_ZIP_BYTES + 1]) }),
            )
            .route(
                "/redir",
                get(|| async move {
                    (
                        StatusCode::FOUND,
                        [(axum::http::header::LOCATION, "https://evil.example/pack.zip")],
                        "",
                    )
                        .into_response()
                }),
            );

        let srv = crate::test_support::FakeZalo::spawn(router).await;
        let client = reqwest::Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .unwrap();

        let ok_url = reqwest::Url::parse(&format!("http://{}/ok.zip", srv.addr)).unwrap();
        assert_eq!(fetch_zip_url(&client, ok_url).await, Ok(expected_zip));

        let big_url = reqwest::Url::parse(&format!("http://{}/big.zip", srv.addr)).unwrap();
        assert_eq!(
            fetch_zip_url(&client, big_url).await,
            Err(TypoPackError::TooLarge)
        );

        let redir_url = reqwest::Url::parse(&format!("http://{}/redir", srv.addr)).unwrap();
        assert_eq!(
            fetch_zip_url(&client, redir_url).await,
            Err(TypoPackError::RedirectBlocked)
        );
    }

    #[tokio::test]
    async fn cache_versioning_stale_cleanup_and_apply_meta_to_item() {
        let root = crate::test_support::Fixture::new();
        let mut ttf = b"\x00\x01\x00\x00".to_vec();
        ttf.extend_from_slice(&[0x22_u8; 16]);
        let meta_v1 = TypoPackMeta {
            url_bg: Some("https://zpsocial.zadn.vn/v1.jpg".into()),
            color: Some(-1),
            type_bg_render: 0,
            font_file: Some("FontV1.ttf".into()),
            ..Default::default()
        };
        save_pack_to_cache(&root.0, 42, 1, &meta_v1, Some(&("FontV1.ttf".into(), ttf.clone())))
            .await
            .unwrap();
        assert!(pack_dir(&root.0, 42, 1).exists());
        assert_eq!(
            read_cached_font(&root.0, 42, 1).await,
            Some(("font/ttf", ttf))
        );

        let mut woff2 = b"wOF2".to_vec();
        woff2.extend_from_slice(&[0x33_u8; 16]);
        let meta_v2 = TypoPackMeta {
            url_bg: Some("https://zpsocial.zadn.vn/v2.jpg".into()),
            color: Some(-16777216_i64),
            color_hint: Some(-1),
            bg_holder_color: Some(-100),
            ratio: Some(1.25),
            align: Some(2),
            size: Some(20),
            max_size: Some(26),
            line_height: Some(28.0),
            max_line_height: Some(34.0),
            type_bg_render: 1,
            font_file: Some("FontV2.woff2".into()),
        };
        save_pack_to_cache(
            &root.0,
            42,
            2,
            &meta_v2,
            Some(&("FontV2.woff2".into(), woff2.clone())),
        )
        .await
        .unwrap();

        assert!(!pack_dir(&root.0, 42, 1).exists());
        assert!(pack_dir(&root.0, 42, 2).exists());
        assert_eq!(load_cached_meta(&root.0, 42, 2).await, Some(meta_v2.clone()));
        assert_eq!(
            read_cached_font(&root.0, 42, 2).await,
            Some(("font/woff2", woff2))
        );

        let mut item = json!({
            "id": 42,
            "version": 2,
            "preview": "https://zpsocial.zadn.vn/prev.jpg"
        });
        apply_meta_to_item(&mut item, 42, 2, &meta_v2);
        assert_eq!(
            item["bg_url"].as_str(),
            Some("/api/timeline/image?url=https%3A%2F%2Fzpsocial.zadn.vn%2Fv2.jpg")
        );
        assert_eq!(
            item["font_url"].as_str(),
            Some("/api/timeline/typo_font/42/2")
        );
        assert_eq!(item["font_file"].as_str(), Some("FontV2.woff2"));
        assert_eq!(item["color"], -16777216_i64);
        assert_eq!(item["color_hint"], -1);
        assert_eq!(item["bg_holder_color"], -100);
        assert_eq!(item["ratio"], 1.25);
        assert_eq!(item["align"], 2);
        assert_eq!(item["size"], 20);
        assert_eq!(item["max_size"], 26);
        assert_eq!(item["line_height"], 28.0);
        assert_eq!(item["max_line_height"], 34.0);
        assert_eq!(item["type_bg_render"], 1);
    }
}
