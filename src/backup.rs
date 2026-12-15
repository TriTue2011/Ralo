//! Sao lưu tự động & thủ công kho SQLite tin nhắn của từng tài khoản (`VACUUM INTO`).
use std::{
    fs,
    io,
    path::{Path, PathBuf},
    sync::Mutex,
    time::UNIX_EPOCH,
};

use serde::{Deserialize, Serialize};
use serde_json::Value;

pub const DEFAULT_TIME: &str = "03:00";
pub const DEFAULT_KEEP: u64 = 7;
pub const MAX_KEEP: u64 = 30;
pub const BACKUP_PREFIX: &str = "ralo-backup-";
pub const BACKUP_SUFFIX: &str = ".db";
pub const BACKUP_CONFIG_FILE: &str = "backup.json";

static BACKUP_LOCK: Mutex<()> = Mutex::new(());

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct BackupConfig {
    pub enabled: bool,
    pub time: String,
    pub keep: u64,
    pub tz_offset_min: i32,
    pub last_run_at: f64,
    pub last_scheduled_date: String,
    pub last_status: String,
    pub last_error: String,
    pub last_file: String,
}

impl Default for BackupConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            time: DEFAULT_TIME.to_owned(),
            keep: DEFAULT_KEEP,
            tz_offset_min: 420,
            last_run_at: 0.0,
            last_scheduled_date: String::new(),
            last_status: String::new(),
            last_error: String::new(),
            last_file: String::new(),
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct BackupEntry {
    pub name: String,
    pub size_bytes: u64,
    pub created_at: f64,
}

pub fn valid_hhmm(s: &str) -> bool {
    let b = s.as_bytes();
    if b.len() != 5 || b[2] != b':' {
        return false;
    }
    if !b[0].is_ascii_digit()
        || !b[1].is_ascii_digit()
        || !b[3].is_ascii_digit()
        || !b[4].is_ascii_digit()
    {
        return false;
    }
    let hh = (b[0] - b'0') * 10_u8 + (b[1] - b'0');
    let mm = (b[3] - b'0') * 10_u8 + (b[4] - b'0');
    hh <= 23 && mm <= 59
}

fn parse_2_digits(b: &[u8]) -> Option<u32> {
    if b.len() != 2 || !b[0].is_ascii_digit() || !b[1].is_ascii_digit() {
        return None;
    }
    Some(u32::from(b[0] - b'0') * 10_u32 + u32::from(b[1] - b'0'))
}

pub fn valid_backup_name(name: &str) -> bool {
    if name.contains('/') || name.contains('\\') || name.contains("..") || name.contains('\0') {
        return false;
    }
    if !name.is_ascii() || name.len() != 32 {
        return false;
    }
    if !name.starts_with(BACKUP_PREFIX) || !name.ends_with(BACKUP_SUFFIX) {
        return false;
    }
    // Phần ngày-giờ có đúng 17 ký tự: YYYY-MM-DD-HHMMSS
    let stamp = &name.as_bytes()[12..29];
    if stamp[4] != b'-' || stamp[7] != b'-' || stamp[10] != b'-' {
        return false;
    }
    if !stamp[0..4].iter().all(u8::is_ascii_digit) {
        return false;
    }
    let Some(month) = parse_2_digits(&stamp[5..7]) else {
        return false;
    };
    let Some(day) = parse_2_digits(&stamp[8..10]) else {
        return false;
    };
    let Some(hh) = parse_2_digits(&stamp[11..13]) else {
        return false;
    };
    let Some(mm) = parse_2_digits(&stamp[13..15]) else {
        return false;
    };
    let Some(ss) = parse_2_digits(&stamp[15..17]) else {
        return false;
    };
    (1_u32..=12_u32).contains(&month)
        && (1_u32..=31_u32).contains(&day)
        && hh <= 23_u32
        && mm <= 59_u32
        && ss <= 59_u32
}

pub fn local_ymd_hms(unix_secs: i64, tz_offset_min: i32) -> (i64, u32, u32, u32, u32, u32) {
    let shifted = unix_secs.saturating_add((tz_offset_min as i64).saturating_mul(60_i64));
    let days = shifted.div_euclid(86_400_i64);
    let secs_of_day = shifted.rem_euclid(86_400_i64) as u32;
    let hour = secs_of_day / 3_600_u32;
    let minute = (secs_of_day % 3_600_u32) / 60_u32;
    let second = secs_of_day % 60_u32;

    // Thuật toán Gregorian civil-from-days (khớp src/store.rs)
    let z: i64 = days + 719_468_i64;
    let era: i64 = if z >= 0_i64 { z } else { z - 146_096_i64 } / 146_097_i64;
    let doe: u64 = (z - era * 146_097_i64) as u64;
    let yoe: u64 = (doe - doe / 1_460_u64 + doe / 36_524_u64 - doe / 146_096_u64) / 365_u64;
    let y: i64 = (yoe as i64) + era * 400_i64;
    let doy: u64 = doe - (365_u64 * yoe + yoe / 4_u64 - yoe / 100_u64);
    let mp: u64 = (5_u64 * doy + 2_u64) / 153_u64;
    let d: u64 = doy - (153_u64 * mp + 2_u64) / 5_u64 + 1_u64;
    let m: u64 = if mp < 10_u64 { mp + 3_u64 } else { mp - 9_u64 };
    let year: i64 = y + if m <= 2_u64 { 1_i64 } else { 0_i64 };
    (year, m as u32, d as u32, hour, minute, second)
}

fn days_from_civil(year: i64, month: u32, day: u32) -> i64 {
    let y = year - if month <= 2_u32 { 1_i64 } else { 0_i64 };
    let era: i64 = if y >= 0_i64 { y } else { y - 399_i64 } / 400_i64;
    let yoe: u64 = (y - era * 400_i64) as u64;
    let m: u64 = u64::from(month);
    let d: u64 = u64::from(day);
    let doy: u64 =
        (153_u64 * (if m > 2_u64 { m - 3_u64 } else { m + 9_u64 }) + 2_u64) / 5_u64 + d - 1_u64;
    let doe: u64 = yoe * 365_u64 + yoe / 4_u64 - yoe / 100_u64 + doy;
    era * 146_097_i64 + (doe as i64) - 719_468_i64
}

fn parse_backup_name_unix_secs(name: &str, tz_offset_min: i32) -> Option<i64> {
    if !valid_backup_name(name) {
        return None;
    }
    let stamp = &name.as_bytes()[12..29];
    let year = std::str::from_utf8(&stamp[0..4]).ok()?.parse::<i64>().ok()?;
    let month = parse_2_digits(&stamp[5..7])?;
    let day = parse_2_digits(&stamp[8..10])?;
    let hh = parse_2_digits(&stamp[11..13])?;
    let mm = parse_2_digits(&stamp[13..15])?;
    let ss = parse_2_digits(&stamp[15..17])?;
    let days = days_from_civil(year, month, day);
    let local_secs = days
        .saturating_mul(86_400_i64)
        .saturating_add(i64::from(hh) * 3_600_i64 + i64::from(mm) * 60_i64 + i64::from(ss));
    Some(local_secs.saturating_sub(i64::from(tz_offset_min) * 60_i64))
}

fn canonical_account_pair(account_dir: &Path, data_dir: &Path) -> Result<(PathBuf, PathBuf), &'static str> {
    let canon_data = fs::canonicalize(data_dir).map_err(|_| "thu_muc_sao_luu_khong_hop_le")?;
    let canon_account = fs::canonicalize(account_dir).map_err(|_| "thu_muc_sao_luu_khong_hop_le")?;
    if !canon_account.starts_with(&canon_data) {
        return Err("thu_muc_sao_luu_khong_hop_le");
    }
    Ok((canon_data, canon_account))
}

fn ensure_backups_dir(account_dir: &Path, data_dir: &Path) -> Result<PathBuf, &'static str> {
    let (canon_data, canon_account) = canonical_account_pair(account_dir, data_dir)?;
    let backups_dir = canon_account.join("backups");
    match fs::symlink_metadata(&backups_dir) {
        Ok(meta) if !meta.file_type().is_dir() => return Err("thu_muc_sao_luu_khong_hop_le"),
        Ok(_) => {}
        Err(err) if err.kind() == io::ErrorKind::NotFound => {}
        Err(_) => return Err("thu_muc_sao_luu_khong_hop_le"),
    }
    crate::storage::private_dir(&backups_dir).map_err(|_| "thu_muc_sao_luu_khong_hop_le")?;
    let canon_backups = fs::canonicalize(&backups_dir).map_err(|_| "thu_muc_sao_luu_khong_hop_le")?;
    if !canon_backups.starts_with(&canon_account) || !canon_backups.starts_with(&canon_data) {
        return Err("thu_muc_sao_luu_khong_hop_le");
    }
    Ok(canon_backups)
}

pub fn resolve_backup_file(account_dir: &Path, data_dir: &Path, name: &str) -> Result<PathBuf, &'static str> {
    if !valid_backup_name(name) {
        return Err("ten_ban_sao_luu_khong_hop_le");
    }
    let (canon_data, canon_account) = canonical_account_pair(account_dir, data_dir)?;
    let backups_dir = canon_account.join("backups");
    match fs::symlink_metadata(&backups_dir) {
        Ok(meta) if !meta.file_type().is_dir() => return Err("thu_muc_sao_luu_khong_hop_le"),
        Ok(_) => {}
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Err("khong_thay_ban_sao_luu"),
        Err(_) => return Err("thu_muc_sao_luu_khong_hop_le"),
    }
    let canon_backups = fs::canonicalize(&backups_dir).map_err(|_| "thu_muc_sao_luu_khong_hop_le")?;
    if !canon_backups.starts_with(&canon_account) || !canon_backups.starts_with(&canon_data) {
        return Err("thu_muc_sao_luu_khong_hop_le");
    }
    let candidate = canon_backups.join(name);
    match fs::symlink_metadata(&candidate) {
        Ok(meta) if !meta.file_type().is_file() => return Err("ten_ban_sao_luu_khong_hop_le"),
        Ok(_) => {}
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Err("khong_thay_ban_sao_luu"),
        Err(_) => return Err("khong_thay_ban_sao_luu"),
    }
    let resolved = fs::canonicalize(&candidate).map_err(|_| "khong_thay_ban_sao_luu")?;
    if !resolved.starts_with(&canon_backups) || resolved.parent() != Some(canon_backups.as_path()) {
        return Err("ten_ban_sao_luu_khong_hop_le");
    }
    Ok(resolved)
}

fn sanitize_config(mut cfg: BackupConfig) -> BackupConfig {
    if !valid_hhmm(&cfg.time) {
        cfg.time = DEFAULT_TIME.to_owned();
    }
    cfg.keep = cfg.keep.clamp(1_u64, MAX_KEEP);
    cfg.tz_offset_min = cfg.tz_offset_min.clamp(-720_i32, 840_i32);
    if !cfg.last_run_at.is_finite() || cfg.last_run_at < 0.0 {
        cfg.last_run_at = 0.0;
    }
    cfg
}

fn load_config_unlocked(account_dir: &Path) -> BackupConfig {
    let path = account_dir.join(BACKUP_CONFIG_FILE);
    let parsed = fs::read(path)
        .ok()
        .and_then(|bytes| serde_json::from_slice::<BackupConfig>(&bytes).ok())
        .unwrap_or_default();
    sanitize_config(parsed)
}

pub fn load_config(account_dir: &Path) -> BackupConfig {
    let _guard = BACKUP_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    load_config_unlocked(account_dir)
}

fn save_config_state(account_dir: &Path, cfg: &BackupConfig) -> Result<(), &'static str> {
    let bytes = serde_json::to_vec_pretty(cfg).map_err(|_| "khong_luu_duoc_cau_hinh")?;
    crate::storage::write_private_atomic(&account_dir.join(BACKUP_CONFIG_FILE), &bytes)
        .map_err(|_| "khong_luu_duoc_cau_hinh")
}

pub fn save_config_patch(account_dir: &Path, patch: &Value) -> Result<BackupConfig, &'static str> {
    let Some(obj) = patch.as_object() else {
        return Err("cau_hinh_phai_la_object");
    };
    let _guard = BACKUP_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut cfg = load_config_unlocked(account_dir);
    for (key, value) in obj {
        match key.as_str() {
            "enabled" => {
                cfg.enabled = value.as_bool().ok_or("enabled_phai_la_bool")?;
            }
            "time" => {
                let s = value.as_str().ok_or("time_khong_hop_le")?;
                if !valid_hhmm(s) {
                    return Err("time_khong_hop_le");
                }
                cfg.time = s.to_owned();
            }
            "keep" => {
                let keep = value
                    .as_u64()
                    .filter(|&n| (1_u64..=MAX_KEEP).contains(&n))
                    .ok_or("keep_khong_hop_le")?;
                cfg.keep = keep;
            }
            "tz_offset_min" => {
                let tz = value
                    .as_i64()
                    .filter(|&m| (-720_i64..=840_i64).contains(&m))
                    .ok_or("tz_offset_khong_hop_le")?;
                cfg.tz_offset_min = tz as i32;
            }
            _ => return Err("truong_cau_hinh_khong_hop_le"),
        }
    }
    save_config_state(account_dir, &cfg)?;
    Ok(cfg)
}

fn scan_backup_entries(canon_backups: &Path) -> Vec<BackupEntry> {
    let mut out = Vec::new();
    for entry in fs::read_dir(canon_backups).into_iter().flatten().flatten() {
        let Ok(name) = entry.file_name().into_string() else {
            continue;
        };
        if !valid_backup_name(&name) {
            continue;
        }
        let path = canon_backups.join(&name);
        let Ok(meta) = fs::symlink_metadata(&path) else {
            continue;
        };
        if !meta.file_type().is_file() {
            continue;
        }
        let created_at = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map(|d| d.as_secs_f64())
            .unwrap_or(0.0);
        out.push(BackupEntry {
            name,
            size_bytes: meta.len(),
            created_at,
        });
    }
    out.sort_by(|a, b| b.name.cmp(&a.name));
    out
}

fn random_tmp_backup_path(canon_backups: &Path) -> Result<PathBuf, &'static str> {
    let mut rand_bytes = [0_u8; 16];
    getrandom::fill(&mut rand_bytes).map_err(|_| "loi_sao_luu_csdl")?;
    let mut hex = String::with_capacity(32);
    for b in rand_bytes {
        hex.push_str(&format!("{b:02x}"));
    }
    Ok(canon_backups.join(format!(".zrs-bak-{hex}.tmp")))
}

fn max_existing_backup_name(canon_backups: &Path) -> Option<String> {
    fs::read_dir(canon_backups)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| entry.file_name().into_string().ok())
        .filter(|name| valid_backup_name(name))
        .max()
}

fn rotate_backups(canon_backups: &Path, keep: usize) -> usize {
    let entries = scan_backup_entries(canon_backups);
    let mut pruned: usize = 0_usize;
    for old in entries.iter().skip(keep) {
        if fs::remove_file(canon_backups.join(&old.name)).is_ok() {
            pruned += 1_usize;
        }
    }
    pruned
}

fn record_backup_error(account_dir: &Path, now: f64) {
    let mut cfg = load_config_unlocked(account_dir);
    cfg.last_run_at = now;
    cfg.last_status = "error".to_owned();
    cfg.last_error = "loi_sao_luu_csdl".to_owned();
    let _ = save_config_state(account_dir, &cfg);
}

fn run_backup_locked(
    store: &crate::store::Store,
    data_dir: &Path,
    now: f64,
) -> Result<(BackupEntry, usize), &'static str> {
    let canon_backups = ensure_backups_dir(store.dir(), data_dir)?;
    let cfg = load_config_unlocked(store.dir());
    let tmp_path = random_tmp_backup_path(&canon_backups)?;

    if store.backup_into(&tmp_path).is_err() {
        let _ = fs::remove_file(&tmp_path);
        record_backup_error(store.dir(), now);
        return Err("loi_sao_luu_csdl");
    }

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if fs::set_permissions(&tmp_path, fs::Permissions::from_mode(0o600)).is_err() {
            let _ = fs::remove_file(&tmp_path);
            record_backup_error(store.dir(), now);
            return Err("loi_sao_luu_csdl");
        }
    }

    let base_secs = if now.is_finite() && now >= 0.0 {
        now as i64
    } else {
        0_i64
    };
    let mut candidate_secs = base_secs;
    let max_existing = max_existing_backup_name(&canon_backups);
    if let Some(ref max_name) = max_existing {
        if let Some(max_secs) = parse_backup_name_unix_secs(max_name, cfg.tz_offset_min) {
            if max_secs >= candidate_secs {
                candidate_secs = max_secs.saturating_add(1_i64);
            }
        }
    }
    let mut chosen: Option<(String, PathBuf)> = None;
    for step in 0_i64..1_000_i64 {
        let (y, m, d, hh, mm, ss) =
            local_ymd_hms(candidate_secs.saturating_add(step), cfg.tz_offset_min);
        let name =
            format!("{BACKUP_PREFIX}{y:04}-{m:02}-{d:02}-{hh:02}{mm:02}{ss:02}{BACKUP_SUFFIX}");
        if max_existing
            .as_deref()
            .is_some_and(|max_name| name.as_str() <= max_name)
        {
            continue;
        }
        let candidate = canon_backups.join(&name);
        if fs::symlink_metadata(&candidate).is_err() {
            chosen = Some((name, candidate));
            break;
        }
    }
    let Some((final_name, final_path)) = chosen else {
        let _ = fs::remove_file(&tmp_path);
        record_backup_error(store.dir(), now);
        return Err("loi_sao_luu_csdl");
    };

    if fs::rename(&tmp_path, &final_path).is_err() {
        let _ = fs::remove_file(&tmp_path);
        record_backup_error(store.dir(), now);
        return Err("loi_sao_luu_csdl");
    }

    let Ok(meta) = fs::symlink_metadata(&final_path) else {
        record_backup_error(store.dir(), now);
        return Err("loi_sao_luu_csdl");
    };
    let size_bytes = meta.len();
    let created_at = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_secs_f64())
        .unwrap_or(now);

    let cfg = load_config_unlocked(store.dir());
    let keep = cfg.keep.clamp(1_u64, MAX_KEEP) as usize;
    let pruned = rotate_backups(&canon_backups, keep);

    let mut cfg = load_config_unlocked(store.dir());
    cfg.last_run_at = now;
    cfg.last_status = "ok".to_owned();
    cfg.last_error.clear();
    cfg.last_file = final_name.clone();
    let _ = save_config_state(store.dir(), &cfg);

    Ok((
        BackupEntry {
            name: final_name,
            size_bytes,
            created_at,
        },
        pruned,
    ))
}

pub fn run_backup(
    store: &crate::store::Store,
    data_dir: &Path,
    now: f64,
) -> Result<(BackupEntry, usize), &'static str> {
    let _guard = BACKUP_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    run_backup_locked(store, data_dir, now)
}

pub fn list_backups(account_dir: &Path, data_dir: &Path) -> Result<Vec<BackupEntry>, &'static str> {
    let (canon_data, canon_account) = canonical_account_pair(account_dir, data_dir)?;
    let backups_dir = canon_account.join("backups");
    match fs::symlink_metadata(&backups_dir) {
        Ok(meta) if !meta.file_type().is_dir() => return Err("thu_muc_sao_luu_khong_hop_le"),
        Ok(_) => {}
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(_) => return Err("thu_muc_sao_luu_khong_hop_le"),
    }
    let canon_backups = fs::canonicalize(&backups_dir).map_err(|_| "thu_muc_sao_luu_khong_hop_le")?;
    if !canon_backups.starts_with(&canon_account) || !canon_backups.starts_with(&canon_data) {
        return Err("thu_muc_sao_luu_khong_hop_le");
    }
    Ok(scan_backup_entries(&canon_backups))
}

pub fn maybe_run_scheduled(
    store: &crate::store::Store,
    data_dir: &Path,
    now: f64,
) -> Option<Result<BackupEntry, &'static str>> {
    // Drive owns the daily full snapshot when enabled: avoid a second persistent local archive.
    if crate::drive_backup::Config::load(store.dir()).enabled { return None; }
    let _guard = BACKUP_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let cfg = load_config_unlocked(store.dir());
    if !cfg.enabled {
        return None;
    }
    let secs = if now.is_finite() && now >= 0.0 {
        now as i64
    } else {
        0_i64
    };
    let (y, m, d, hh, mm, _ss) = local_ymd_hms(secs, cfg.tz_offset_min);
    let today = format!("{y:04}-{m:02}-{d:02}");
    let hhmm = format!("{hh:02}:{mm:02}");
    if cfg.last_scheduled_date == today || hhmm.as_str() < cfg.time.as_str() {
        return None;
    }
    let res = run_backup_locked(store, data_dir, now);
    if res.is_ok() {
        let mut updated = load_config_unlocked(store.dir());
        updated.last_scheduled_date = today;
        let _ = save_config_state(store.dir(), &updated);
    }
    Some(res.map(|(entry, _)| entry))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{storage, store::Store, test_support::Fixture};
    use serde_json::json;

    #[test]
    fn valid_hhmm_and_backup_name_checks() {
        assert!(valid_hhmm("00:00"));
        assert!(valid_hhmm("03:00"));
        assert!(valid_hhmm("23:59"));
        assert!(!valid_hhmm("24:00"));
        assert!(!valid_hhmm("03:60"));
        assert!(!valid_hhmm("3:00"));
        assert!(!valid_hhmm("03:00:00"));

        assert!(valid_backup_name("ralo-backup-2026-12-06-030000.db"));
        assert!(!valid_backup_name("../ralo-backup-2026-12-06-030000.db"));
        assert!(!valid_backup_name("ralo-backup-2026-13-06-030000.db"));
        assert!(!valid_backup_name("ralo-backup-2026-12-32-030000.db"));
        assert!(!valid_backup_name("ralo-backup-2026-12-06-240000.db"));
        assert!(!valid_backup_name("ralo-backup-2026-12-06-03000.db"));
        assert!(!valid_backup_name("ralo-backup-2026-12-06-030000.db\0"));
        assert!(!valid_backup_name("ralo-backup-2026-12-06/030000.db"));
    }

    #[test]
    fn backup_produces_readable_sqlite_with_0600_perms_and_rotates_keep_7() {
        let root = Fixture::new();
        let store = Store::open(&root.0, "fake-uid-1").unwrap();
        store
            .record(
                "user",
                "peer-1",
                &json!({
                    "id": "m-1",
                    "sender_id": "peer-1",
                    "text": "xin chao backup",
                    "time": 1_700_000_000,
                    "kind": "text",
                    "raw": {"msgId": "m-1", "msgType": "webchat"}
                }),
            )
            .unwrap();

        let base_ts = 1_765_000_000.0;
        let mut last_pruned: usize = 0_usize;
        for idx in 0_u64..9_u64 {
            let (entry, pruned) = run_backup(&store, &root.0, base_ts + (idx as f64) * 10.0).unwrap();
            last_pruned = pruned;
            let resolved = resolve_backup_file(&root.0, &root.0, &entry.name).unwrap();
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                assert_eq!(fs::metadata(&resolved).unwrap().permissions().mode() & 0o777, 0o600);
            }
            let conn = rusqlite::Connection::open(&resolved).unwrap();
            let count: i64 = conn
                .query_row("SELECT COUNT(*) FROM messages", [], |r| r.get(0))
                .unwrap();
            assert_eq!(count, 1);
            let uid: String = conn
                .query_row("SELECT value FROM meta WHERE key='account_uid'", [], |r| r.get(0))
                .unwrap();
            assert_eq!(uid, "fake-uid-1");
        }
        assert_eq!(last_pruned, 1);

        let listed = list_backups(&root.0, &root.0).unwrap();
        assert_eq!(listed.len(), 7);
        for pair in listed.windows(2) {
            assert!(pair[0].name > pair[1].name);
        }
    }

    #[test]
    fn rejects_path_traversal_outside_data_dir_and_symlinks() {
        let root = Fixture::new();
        let outside = Fixture::new();
        let store = Store::open(&root.0, "fake-uid-2").unwrap();
        let (entry, _) = run_backup(&store, &root.0, 1_765_000_000.0).unwrap();

        assert_eq!(
            resolve_backup_file(&root.0, &root.0, "../messages.db"),
            Err("ten_ban_sao_luu_khong_hop_le")
        );
        assert_eq!(
            resolve_backup_file(&root.0, &root.0, "ralo-backup-2026-12-06-030000.db"),
            Err("khong_thay_ban_sao_luu")
        );
        assert_eq!(
            list_backups(&outside.0, &root.0).unwrap_err(),
            "thu_muc_sao_luu_khong_hop_le"
        );

        #[cfg(unix)]
        {
            let target_file = outside.0.join("secret.db");
            storage::write_private_atomic(&target_file, b"secret").unwrap();
            let link_name = "ralo-backup-2026-12-06-040000.db";
            let link_path = root.0.join("backups").join(link_name);
            std::os::unix::fs::symlink(&target_file, &link_path).unwrap();
            assert_eq!(
                resolve_backup_file(&root.0, &root.0, link_name),
                Err("ten_ban_sao_luu_khong_hop_le")
            );
            // Symlink bị bỏ qua khỏi danh sách
            let listed = list_backups(&root.0, &root.0).unwrap();
            assert_eq!(listed.len(), 1);
            assert_eq!(listed[0].name, entry.name);

            // Symlink thay cho thư mục backups bị từ chối
            let sub_acct = root.0.join("accounts").join("u-link");
            storage::private_dir(&sub_acct).unwrap();
            std::os::unix::fs::symlink(&outside.0, sub_acct.join("backups")).unwrap();
            assert_eq!(
                list_backups(&sub_acct, &root.0).unwrap_err(),
                "thu_muc_sao_luu_khong_hop_le"
            );
            assert_eq!(
                ensure_backups_dir(&sub_acct, &root.0),
                Err("thu_muc_sao_luu_khong_hop_le")
            );
        }
    }

    #[test]
    fn scheduled_backup_respects_window_and_runs_once_per_local_day() {
        let root = Fixture::new();
        let store = Store::open(&root.0, "fake-uid-3").unwrap();
        // 2026-12-06 02:59:00 UTC+7 == 2026-12-05 19:59:00 UTC
        // 2026-12-06 00:00:00 UTC = 1796515200
        let utc_midnight_2026_12_06: f64 = 1_796_515_200.0;
        let local_02_59 = utc_midnight_2026_12_06 - (4_i64 * 3_600_i64 + 60_i64) as f64;
        let local_03_00 = utc_midnight_2026_12_06 - (4_i64 * 3_600_i64) as f64;
        let local_03_05 = local_03_00 + 300.0;
        let next_day_03_00 = local_03_00 + 86_400.0;

        let (y, m, d, hh, mm, _) = local_ymd_hms(local_02_59 as i64, 420);
        assert_eq!((y, m, d, hh, mm), (2026, 12, 6, 2, 59));
        let (y2, m2, d2, hh2, mm2, _) = local_ymd_hms(local_03_00 as i64, 420);
        assert_eq!((y2, m2, d2, hh2, mm2), (2026, 12, 6, 3, 0));

        assert!(maybe_run_scheduled(&store, &root.0, local_02_59).is_none());
        let first = maybe_run_scheduled(&store, &root.0, local_03_00).unwrap();
        assert!(first.is_ok());
        assert!(maybe_run_scheduled(&store, &root.0, local_03_05).is_none());

        let second = maybe_run_scheduled(&store, &root.0, next_day_03_00).unwrap();
        assert!(second.is_ok());
        assert_eq!(list_backups(&root.0, &root.0).unwrap().len(), 2);
    }
}
