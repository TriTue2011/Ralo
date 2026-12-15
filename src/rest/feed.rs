use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    sync::{Arc, Mutex, Weak},
    time::{Duration, Instant},
};

use axum::{
    Json,
    body::Bytes,
    extract::State,
    http::{HeaderMap, HeaderValue, StatusCode, Uri, header},
    response::{IntoResponse, Response},
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::{App, authenticated, error};
use crate::{
    accounts::SessionMode,
    mobile::{
        login::MobileError,
        personal::{
            CMD_AVATAR_LIST, SUBCMD_AVATAR_LIST, build_avatar_list_params, normalize_avatar_list,
            unwrap_socket_value,
        },
        session::MobileSession,
    },
    receive::Receive,
    storage::write_private_atomic_async,
    zalo::{
        chat::Error as ChatError,
        cursor::text as json_text,
        file_inbox::{Error as FileInboxError, FileInbox},
        image_size,
    },
};

const FEED_CACHE_TTL: Duration = Duration::from_secs(300);
const PROFILE_HOST: &str = "https://profile-wpa.zalo.me";
const MAX_FEED_FRIENDS: usize = 120;
const PROFILE_BATCH_SIZE: usize = 40;
const MAX_FEED_IMAGE_BYTES: usize = 15 * 1024 * 1024;
/// Tên tệp lịch sử trong thư mục của từng tài khoản (tài khoản tách biệt).
const FEED_HISTORY_FILE: &str = "feed_history.json";
/// Giữ tối đa 500 sự kiện biến động gần nhất.
const FEED_HISTORY_MAX_EVENTS: usize = 500;
/// Sự kiện biến động giữ 90 ngày; snapshot không thấy lại sau 180 ngày thì dọn.
const FEED_HISTORY_RETENTION_MS: i64 = 90 * 24 * 3600 * 1000;
const FEED_SNAPSHOT_RETENTION_MS: i64 = 180 * 24 * 3600 * 1000;
/// Khoảng debounce ghi đĩa khi chỉ có `seen_ms` đổi (không có biến động/baseline mới).
const FEED_SEEN_PERSIST_INTERVAL_MS: i64 = 5 * 60 * 1000;

struct CachedFeed {
    mode: SessionMode,
    uid: String,
    at: Instant,
    #[allow(dead_code)]
    fetched_at: u64,
    payload: Value,
}

pub(super) struct FeedCache {
    fetch_lock: tokio::sync::Mutex<()>,
    entry: Mutex<Option<CachedFeed>>,
}

impl FeedCache {
    pub(super) fn new() -> Self {
        Self {
            fetch_lock: tokio::sync::Mutex::new(()),
            entry: Mutex::new(None),
        }
    }

    pub(super) fn clear(&self) {
        // Khóa poison (một lần panic khác đang giữ khóa) thì lấy lại dữ liệu cũ
        // thay vì panic theo — mẫu `.lock().unwrap_or_else(|e| e.into_inner())`
        // đã dùng ở src/calls/video.rs, source.rs. Cache chỉ mất nội dung,
        // lần tải sau tải lại; đăng xuất/đổi tài khoản vẫn xoá được cache.
        *self.entry.lock().unwrap_or_else(|e| e.into_inner()) = None;
    }
}

/// Một lần nhìn thấy hồ sơ của một người: chỉ giữ giá trị khác rỗng để lần sau so sánh.
/// Giá trị rỗng nghĩa là «máy chủ không trả field đó lần này», không phải «người đó xoá field».
#[derive(Debug, Clone, Serialize, Deserialize)]
struct ProfileSnapshot {
    avatar_url: String,
    cover_url: String,
    status: String,
    display_name: String,
    seen_ms: i64,
}

/// Một biến động hồ sơ đã ghi nhận: chỉ tạo khi giá trị cũ và mới đều khác rỗng và khác nhau.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct ProfileChange {
    uid: String,
    display_name: String,
    kind: String,
    old_value: String,
    new_value: String,
    at_ms: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    last_action_time_ms: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    time_source: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct FeedHistoryData {
    #[serde(default)]
    snapshots: HashMap<String, ProfileSnapshot>,
    #[serde(default)]
    changes: Vec<ProfileChange>,
}

struct FeedHistoryState {
    data: FeedHistoryData,
    last_saved_at_ms: i64,
    latest_seen_ms: i64,
    has_unsaved_changes: bool,
    has_unsaved_seen: bool,
    flush_scheduled: bool,
    revision: u64,
}

struct FeedHistoryInner {
    dir: PathBuf,
    seen_persist_interval: Duration,
    state: Mutex<FeedHistoryState>,
    save_lock: Arc<tokio::sync::Mutex<()>>,
    flush_task: Mutex<Option<tokio::task::JoinHandle<()>>>,
}

/// Lịch sử biến động hồ sơ bền theo tài khoản: một tệp JSON trong thư mục tài khoản.
/// Không xoá khi đăng xuất/đăng nhập lại (lịch sử là dữ liệu của tài khoản đó);
/// tài khoản khác dùng thư mục khác nên không lẫn nhau.
pub(super) struct FeedHistory {
    inner: Arc<FeedHistoryInner>,
}

impl Drop for FeedHistory {
    fn drop(&mut self) {
        if let Some(handle) = self
            .inner
            .flush_task
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take()
        {
            handle.abort();
        }
    }
}

fn change_kind_label(kind: &str) -> &'static str {
    match kind {
        "avatar" => "Đổi ảnh đại diện",
        "cover" => "Đổi ảnh bìa",
        "status" => "Đổi trạng thái",
        "display_name" => "Đổi tên hiển thị",
        _ => "Thay đổi hồ sơ",
    }
}

impl FeedHistoryInner {
    /// Ghi bất đồng bộ (tokio::fs): `record` chạy trong đường async `fetch_feed`
    /// nên không ghi tệp đồng bộ chặn executor. Chỉ gọi sau khi đã nhả khóa
    /// `state` — không giữ `MutexGuard` đồng bộ qua điểm `.await`.
    async fn save_bytes_async(&self, bytes: &[u8]) -> bool {
        match write_private_atomic_async(&self.dir.join(FEED_HISTORY_FILE), bytes).await {
            Ok(()) => true,
            Err(err) => {
                eprintln!("[feed_history] khong luu duoc: {err}");
                false
            }
        }
    }

    /// Ghi đĩa có kiểm tra `save_lock` (giữ `OwnedMutexGuard` qua `.await`);
    /// nếu ghi thành công và `revision` chưa đổi thì xoá cờ dirty.
    async fn flush_if_needed(&self, now_ms: Option<i64>, force_seen: bool) {
        // Tuần tự hoá ghi đĩa qua save_lock để hai lượt ghi đồng thời không ghi đè ngược thứ tự.
        let _save_guard = Arc::clone(&self.save_lock).lock_owned().await;
        let pending_save = {
            let st = self.state.lock().unwrap_or_else(|e| e.into_inner());
            let interval_ms =
                i64::try_from(self.seen_persist_interval.as_millis()).unwrap_or(i64::MAX);
            let effective_now = now_ms.unwrap_or(st.latest_seen_ms);
            let seen_due = st.has_unsaved_seen
                && (force_seen
                    || st.last_saved_at_ms == 0
                    || effective_now.saturating_sub(st.last_saved_at_ms).abs() >= interval_ms);
            if st.has_unsaved_changes || seen_due {
                serde_json::to_vec(&st.data)
                    .ok()
                    .map(|bytes| (bytes, st.revision, effective_now))
            } else {
                None
            }
        };
        if let Some((bytes, saved_rev, saved_ts_ms)) = pending_save {
            if self.save_bytes_async(&bytes).await {
                let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
                st.last_saved_at_ms = st.last_saved_at_ms.max(saved_ts_ms);
                if st.revision == saved_rev {
                    st.has_unsaved_changes = false;
                    st.has_unsaved_seen = false;
                }
            }
        }
    }

    /// Đặt lịch ghi nền sau khoảng `seen_persist_interval` khi chỉ có `seen_ms` dirty;
    /// giữ `Weak` để không ngăn giải phóng khi tài khoản/ứng dụng đóng.
    fn schedule_seen_flush(inner: &Arc<Self>) {
        let weak: Weak<FeedHistoryInner> = Arc::downgrade(inner);
        let delay = inner.seen_persist_interval;
        let handle = tokio::spawn(async move {
            tokio::time::sleep(delay).await;
            let Some(inner) = weak.upgrade() else {
                return;
            };
            {
                let mut st = inner.state.lock().unwrap_or_else(|e| e.into_inner());
                st.flush_scheduled = false;
            }
            inner.flush_if_needed(None, true).await;
            let reschedule = {
                let mut st = inner.state.lock().unwrap_or_else(|e| e.into_inner());
                if st.has_unsaved_seen && !st.flush_scheduled {
                    st.flush_scheduled = true;
                    true
                } else {
                    false
                }
            };
            if reschedule {
                FeedHistoryInner::schedule_seen_flush(&inner);
            }
        });
        *inner
            .flush_task
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = Some(handle);
    }
}

impl FeedHistory {
    pub(super) fn new(dir: &Path) -> Self {
        Self::with_seen_debounce(
            dir,
            Duration::from_millis(FEED_SEEN_PERSIST_INTERVAL_MS as u64),
        )
    }

    fn with_seen_debounce(dir: &Path, seen_persist_interval: Duration) -> Self {
        let _ = std::fs::create_dir_all(dir);
        let mut data = std::fs::read_to_string(dir.join(FEED_HISTORY_FILE))
            .ok()
            .and_then(|text| serde_json::from_str::<FeedHistoryData>(&text).ok())
            .unwrap_or_default();
        for (uid, snap) in &mut data.snapshots {
            if snap.display_name.trim() == uid.trim() {
                snap.display_name.clear();
            }
        }
        let last_saved_at_ms = data.snapshots.values().map(|s| s.seen_ms).max().unwrap_or(0);
        Self {
            inner: Arc::new(FeedHistoryInner {
                dir: dir.into(),
                seen_persist_interval,
                state: Mutex::new(FeedHistoryState {
                    data,
                    last_saved_at_ms,
                    latest_seen_ms: last_saved_at_ms,
                    has_unsaved_changes: false,
                    has_unsaved_seen: false,
                    flush_scheduled: false,
                    revision: 0,
                }),
                save_lock: Arc::new(tokio::sync::Mutex::new(())),
                flush_task: Mutex::new(None),
            }),
        }
    }

    fn schedule_seen_flush(&self) {
        FeedHistoryInner::schedule_seen_flush(&self.inner);
    }

    fn changes(&self) -> Vec<ProfileChange> {
        self.inner
            .state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .data
            .changes
            .clone()
    }

    /// So từng hồ sơ vừa tải với snapshot đã lưu, ghi sự kiện cho field thật sự đổi,
    /// rồi lưu snapshot mới. Trả về các sự kiện mới ghi trong lần này.
    /// Lần thấy đầu tiên chỉ lưu snapshot, không tạo sự kiện (chưa có «trước đó» để so).
    async fn record(&self, profiles: &[SocialUserProfile], now_ms: i64) -> Vec<ProfileChange> {
        let interval_ms =
            i64::try_from(self.inner.seen_persist_interval.as_millis()).unwrap_or(i64::MAX);
        // Khối khóa riêng: MutexGuard đồng bộ (`!Send`) chết ở cuối khối,
        // không bao giờ sống qua điểm `.await` ghi tệp bên dưới.
        let (fresh, should_save, schedule_bg) = {
            let mut st = self.inner.state.lock().unwrap_or_else(|e| e.into_inner());
            let last_saved_at_ms = st.last_saved_at_ms;
            let mut content_dirty = false;
            let mut seen_dirty = false;
            let mut fresh = Vec::new();
            {
                let data = &mut st.data;
                let changes_before = data.changes.len();
                let snapshots_before = data.snapshots.len();
                for prof in profiles {
                    if prof.uid.is_empty() {
                        continue;
                    }
                    let last_action_time_ms = prof
                        .last_action_time
                        .map(normalize_ts_ms_u64)
                        .filter(|ts| *ts > 0);
                    let seen = data.snapshots.get(&prof.uid).cloned();
                    let change_display_name = {
                        let cur = prof.display_name.trim();
                        if !cur.is_empty() {
                            cur
                        } else {
                            seen.as_ref()
                                .map(|s| s.display_name.trim())
                                .filter(|s| !s.is_empty())
                                .unwrap_or(prof.uid.as_str())
                        }
                    };
                    let fields: [(&str, &str, &str); 4] = [
                        ("avatar", seen.as_ref().map(|s| s.avatar_url.as_str()).unwrap_or(""), &prof.avatar_url),
                        ("cover", seen.as_ref().map(|s| s.cover_url.as_str()).unwrap_or(""), &prof.cover_url),
                        ("status", seen.as_ref().map(|s| s.status.as_str()).unwrap_or(""), &prof.status),
                        ("display_name", seen.as_ref().map(|s| s.display_name.as_str()).unwrap_or(""), &prof.display_name),
                    ];
                    if seen.is_some() {
                        for (kind, old_value, new_value) in fields {
                            let old_value = old_value.trim();
                            let new_value = new_value.trim();
                            if kind == "display_name"
                                && (old_value == prof.uid.trim() || new_value == prof.uid.trim())
                            {
                                continue;
                            }
                            if !old_value.is_empty() && !new_value.is_empty() && old_value != new_value {
                                fresh.push(ProfileChange {
                                    uid: prof.uid.clone(),
                                    display_name: change_display_name.to_owned(),
                                    kind: kind.to_owned(),
                                    old_value: old_value.to_owned(),
                                    new_value: new_value.to_owned(),
                                    at_ms: now_ms,
                                    last_action_time_ms,
                                    time_source: Some("observed".to_owned()),
                                });
                            }
                        }
                    } else {
                        content_dirty = true;
                    }
                    let snap = data.snapshots.entry(prof.uid.clone()).or_insert(ProfileSnapshot {
                        avatar_url: String::new(),
                        cover_url: String::new(),
                        status: String::new(),
                        display_name: String::new(),
                        seen_ms: now_ms,
                    });
                    // Chỉ ghi đè bằng giá trị khác rỗng: field vắng lần này không xoá ký ức lần trước.
                    if !prof.avatar_url.trim().is_empty() && snap.avatar_url != prof.avatar_url {
                        snap.avatar_url = prof.avatar_url.clone();
                        content_dirty = true;
                    }
                    if !prof.cover_url.trim().is_empty() && snap.cover_url != prof.cover_url {
                        snap.cover_url = prof.cover_url.clone();
                        content_dirty = true;
                    }
                    if !prof.status.trim().is_empty() && snap.status != prof.status {
                        snap.status = prof.status.clone();
                        content_dirty = true;
                    }
                    if !prof.display_name.trim().is_empty()
                        && prof.display_name.trim() != prof.uid.trim()
                        && snap.display_name != prof.display_name
                    {
                        snap.display_name = prof.display_name.clone();
                        content_dirty = true;
                    }
                    if snap.seen_ms != now_ms {
                        snap.seen_ms = now_ms;
                        seen_dirty = true;
                    }
                }
                if !fresh.is_empty() {
                    data.changes.extend(fresh.iter().cloned());
                }
                // Dọn theo retention: sự kiện quá 90 ngày bỏ; chỉ giữ 500 sự kiện mới nhất.
                data.changes.retain(|c| now_ms - c.at_ms <= FEED_HISTORY_RETENTION_MS);
                data.changes.sort_by(|a, b| b.at_ms.cmp(&a.at_ms).then_with(|| a.uid.cmp(&b.uid)));
                data.changes.truncate(FEED_HISTORY_MAX_EVENTS);
                data.snapshots.retain(|_, s| now_ms - s.seen_ms <= FEED_SNAPSHOT_RETENTION_MS);
                if !fresh.is_empty()
                    || data.changes.len() != changes_before
                    || data.snapshots.len() != snapshots_before
                {
                    content_dirty = true;
                }
            }
            if content_dirty {
                st.has_unsaved_changes = true;
            }
            if seen_dirty {
                st.has_unsaved_seen = true;
                st.latest_seen_ms = st.latest_seen_ms.max(now_ms);
            }
            if content_dirty || seen_dirty {
                st.revision = st.revision.wrapping_add(1);
            }
            let seen_due = st.has_unsaved_seen
                && (last_saved_at_ms == 0
                    || now_ms.saturating_sub(last_saved_at_ms).abs() >= interval_ms);
            let should_save = st.has_unsaved_changes || seen_due;
            let schedule_bg = if !should_save && st.has_unsaved_seen && !st.flush_scheduled {
                st.flush_scheduled = true;
                true
            } else {
                false
            };
            (fresh, should_save, schedule_bg)
        };
        if should_save {
            self.inner.flush_if_needed(Some(now_ms), false).await;
        } else if schedule_bg {
            self.schedule_seen_flush();
        }
        fresh
    }
}

#[derive(Debug, Clone, Serialize)]
struct FeedAuthor {
    uid: String,
    display_name: String,
    avatar_url: String,
}

#[derive(Debug, Clone, Serialize)]
struct FeedMedia {
    photo_id: String,
    media_type: String,
    url: String,
    thumbnail: String,
    width: u32,
    height: u32,
}

#[derive(Debug, Clone, Serialize)]
struct FeedItem {
    feed_id: String,
    kind: String,
    is_self: bool,
    author: FeedAuthor,
    date_str: String,
    timestamp_ms: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    time_source: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    time_label: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    observed_at_ms: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    last_action_time_ms: Option<i64>,
    content: String,
    status_badge: Option<String>,
    media_list: Vec<FeedMedia>,
}

#[derive(Debug, Clone)]
#[allow(dead_code)]
struct SocialUserProfile {
    uid: String,
    username: String,
    display_name: String,
    zalo_name: String,
    avatar_url: String,
    cover_url: String,
    gender: i32,
    sdob: String,
    status: String,
    is_friend: bool,
    last_action_time: Option<u64>,
}

fn parse_u64_any(val: Option<&Value>) -> Option<u64> {
    let v = val?;
    v.as_u64()
        .or_else(|| v.as_i64().and_then(|n| u64::try_from(n).ok()))
        .or_else(|| v.as_str().and_then(|s| s.trim().parse::<u64>().ok()))
}

fn first_non_empty_str<'a>(obj: &'a serde_json::Map<String, Value>, keys: &[&str]) -> Option<&'a str> {
    keys.iter()
        .filter_map(|k| obj.get(*k))
        .filter_map(Value::as_str)
        .map(str::trim)
        .find(|s| !s.is_empty())
}

fn first_non_empty_id(obj: &serde_json::Map<String, Value>, keys: &[&str]) -> Option<String> {
    keys.iter()
        .filter_map(|k| obj.get(*k))
        .map(|v| json_text(v).trim().to_owned())
        .find(|s| !s.is_empty())
}

impl SocialUserProfile {
    fn display_label(&self) -> &str {
        let name = self.display_name.trim();
        if name.is_empty() {
            &self.uid
        } else {
            name
        }
    }

    fn from_json(uid: &str, val: &Value) -> Option<Self> {
        let obj = val.as_object()?;
        let fallback_uid = crate::zalo::contacts::profile_sync::split_version_key(uid.trim()).0;
        let resolved_uid = first_non_empty_id(obj, &["userId", "uid", "id"]).unwrap_or(fallback_uid);
        let display_name = first_non_empty_str(obj, &["displayName", "dpn", "dName", "name"])
            .unwrap_or("")
            .to_owned();
        let zalo_name = first_non_empty_str(obj, &["zaloName"])
            .unwrap_or(if display_name.is_empty() {
                resolved_uid.as_str()
            } else {
                display_name.as_str()
            })
            .to_owned();
        let username = first_non_empty_str(obj, &["username"]).unwrap_or("").to_owned();
        let avatar_url = first_non_empty_str(
            obj,
            &["avatar", "avt", "fullAvt", "avatarUrl", "avatar_url"],
        )
        .unwrap_or("")
        .to_owned();
        let cover_url = first_non_empty_str(
            obj,
            &["cover", "bgavatar", "coverUrl", "cover_url", "bgCover"],
        )
        .or_else(|| {
            obj.get("cover")
                .and_then(|c| c.as_object())
                .and_then(|c| first_non_empty_str(c, &["coverUrl", "url"]))
        })
        .unwrap_or("")
        .to_owned();
        let gender = obj.get("gender").and_then(Value::as_i64).unwrap_or(0) as i32;
        let sdob = first_non_empty_str(obj, &["sdob", "dob", "birthday"])
            .unwrap_or("")
            .to_owned();
        let status = first_non_empty_str(obj, &["status", "statusMsg", "bio", "stt"])
            .unwrap_or("")
            .to_owned();
        let is_friend = obj
            .get("isFr")
            .and_then(|v| v.as_i64().or_else(|| v.as_str()?.trim().parse::<i64>().ok()))
            .map(|v| v == 1)
            .unwrap_or(true);
        let last_action_time = parse_u64_any(obj.get("lastActionTime"))
            .or_else(|| parse_u64_any(obj.get("lastUpdateTime")))
            .or_else(|| parse_u64_any(obj.get("lastUpdate")));

        Some(Self {
            uid: resolved_uid,
            username,
            display_name,
            zalo_name,
            avatar_url,
            cover_url,
            gender,
            sdob,
            status,
            is_friend,
            last_action_time,
        })
    }
}

/// Thuật toán Howard Hinnant `civil_from_days` chuyển số ngày kể từ Unix epoch (1970-01-01) thành `(năm, tháng, ngày)`.
fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = (yoe as i64) + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = y + if m <= 2 { 1 } else { 0 };
    (y, m as u32, d as u32)
}

fn normalize_ts_ms_u64(ts: u64) -> i64 {
    let ms = if ts < 100_000_000_000 {
        ts.saturating_mul(1000)
    } else {
        ts
    };
    i64::try_from(ms).unwrap_or(i64::MAX)
}

fn format_vn_timestamp_ms(ts_ms: i64) -> String {
    if ts_ms <= 0 {
        return String::new();
    }
    let normalized_ms = if ts_ms < 100_000_000_000 {
        ts_ms.saturating_mul(1000)
    } else {
        ts_ms
    };
    let total_secs = normalized_ms.div_euclid(1000).saturating_add(7 * 3600);
    let days = total_secs.div_euclid(86_400);
    let secs_of_day = total_secs.rem_euclid(86_400);
    let hour = secs_of_day / 3600;
    let minute = (secs_of_day % 3600) / 60;
    let second = secs_of_day % 60;
    let (year, month, day) = civil_from_days(days);
    format!("{day:02}/{month:02}/{year:04} lúc {hour:02}:{minute:02}:{second:02}")
}

fn account_or_observed_time(
    last_action_ms: Option<i64>,
    now_ms: i64,
) -> (Option<String>, Option<String>, Option<i64>, Option<i64>) {
    if let Some(ts) = last_action_ms {
        (
            Some("account_last_action".to_owned()),
            Some(format!(
                "Hoạt động tài khoản gần nhất: {}",
                format_vn_timestamp_ms(ts)
            )),
            Some(now_ms),
            Some(ts),
        )
    } else {
        (
            Some("observed".to_owned()),
            if now_ms > 0 {
                Some(format!("Quan sát lúc: {}", format_vn_timestamp_ms(now_ms)))
            } else {
                None
            },
            Some(now_ms),
            None,
        )
    }
}

fn normalize_social_media_url(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.len() > 4 && trimmed[trimmed.len() - 4..].eq_ignore_ascii_case(".jxl") {
        format!("{}.jpg", &trimmed[..trimmed.len() - 4])
    } else {
        trimmed.to_owned()
    }
}

fn proxy_image_url(raw: &str) -> String {
    let norm = normalize_social_media_url(raw);
    if norm.starts_with("https://") || norm.starts_with("http://") {
        format!(
            "/api/feed/image?url={}",
            percent_encoding::utf8_percent_encode(&norm, percent_encoding::NON_ALPHANUMERIC)
        )
    } else {
        String::new()
    }
}

fn query_param(uri: &Uri, key: &str) -> Option<String> {
    let q = uri.query()?;
    reqwest::Url::parse(&format!("http://local.invalid/?{q}"))
        .ok()?
        .query_pairs()
        .find(|(k, _)| k == key)
        .map(|(_, v)| v.into_owned())
}

fn fresh_cached(cache: &FeedCache, mode: SessionMode, uid: &str) -> Option<Value> {
    let guard = cache.entry.lock().unwrap_or_else(|e| e.into_inner());
    let cached = guard.as_ref()?;
    if cached.mode != mode || cached.uid != uid {
        return None;
    }
    let elapsed = cached.at.elapsed();
    if elapsed >= FEED_CACHE_TTL {
        return None;
    }
    let mut payload = cached.payload.clone();
    payload["cached"] = json!(true);
    payload["stale"] = json!(false);
    payload["age_seconds"] = json!(elapsed.as_secs());
    Some(payload)
}

fn stale_cached(cache: &FeedCache, mode: SessionMode, uid: &str) -> Option<Value> {
    let guard = cache.entry.lock().unwrap_or_else(|e| e.into_inner());
    let cached = guard.as_ref()?;
    if cached.mode != mode || cached.uid != uid {
        return None;
    }
    let mut payload = cached.payload.clone();
    payload["cached"] = json!(true);
    payload["stale"] = json!(true);
    payload["age_seconds"] = json!(cached.at.elapsed().as_secs());
    Some(payload)
}

enum FeedFetchError {
    LoggedOut,
    Upstream,
}

fn parse_avatar_list(val: &Value) -> Vec<FeedMedia> {
    let photo_arr = val
        .get("photos")
        .or_else(|| val.get("items"))
        .and_then(Value::as_array)
        .or_else(|| val.as_array())
        .or_else(|| {
            val.get("data").and_then(|d| {
                d.get("photos")
                    .or_else(|| d.get("items"))
                    .and_then(Value::as_array)
                    .or_else(|| d.as_array())
            })
        });
    let mut out = Vec::new();
    for p in photo_arr.into_iter().flatten() {
        let photo_id = p
            .get("photoId")
            .or_else(|| p.get("id"))
            .map(json_text)
            .unwrap_or_default();
        let raw_url = p
            .get("url")
            .or_else(|| p.get("photoUrl"))
            .and_then(Value::as_str)
            .unwrap_or("");
        let url = proxy_image_url(raw_url);
        if url.is_empty() {
            continue;
        }
        let raw_thumb = p
            .get("thumbnail")
            .or_else(|| p.get("thumbUrl"))
            .or_else(|| p.get("thumb"))
            .and_then(Value::as_str)
            .unwrap_or("");
        let thumb_proxy = proxy_image_url(raw_thumb);
        let thumbnail = if thumb_proxy.is_empty() {
            url.clone()
        } else {
            thumb_proxy
        };
        let width = p.get("width").and_then(Value::as_u64).unwrap_or(0) as u32;
        let height = p.get("height").and_then(Value::as_u64).unwrap_or(0) as u32;
        out.push(FeedMedia {
            photo_id,
            media_type: "image".to_owned(),
            url,
            thumbnail,
            width,
            height,
        });
    }
    out
}

fn merge_non_empty(dst: &mut String, src: &str) {
    if dst.trim().is_empty() && !src.trim().is_empty() {
        *dst = src.to_owned();
    }
}

fn push_or_merge_profile(
    p: SocialUserProfile,
    seen_uids: &mut HashSet<String>,
    out: &mut Vec<SocialUserProfile>,
) {
    if p.uid.is_empty() {
        return;
    }
    if seen_uids.insert(p.uid.clone()) {
        out.push(p);
        return;
    }
    if let Some(existing) = out.iter_mut().find(|item| item.uid == p.uid) {
        merge_non_empty(&mut existing.avatar_url, &p.avatar_url);
        merge_non_empty(&mut existing.cover_url, &p.cover_url);
        merge_non_empty(&mut existing.status, &p.status);
        merge_non_empty(&mut existing.display_name, &p.display_name);
        if (existing.zalo_name.trim().is_empty() || existing.zalo_name.trim() == existing.uid.trim())
            && !p.zalo_name.trim().is_empty()
            && p.zalo_name.trim() != p.uid.trim()
        {
            existing.zalo_name = p.zalo_name;
        }
        merge_non_empty(&mut existing.username, &p.username);
        merge_non_empty(&mut existing.sdob, &p.sdob);
        if existing.last_action_time.is_none() && p.last_action_time.is_some() {
            existing.last_action_time = p.last_action_time;
        }
    }
}

fn collect_profiles_container(
    container: &Value,
    seen_uids: &mut HashSet<String>,
    out: &mut Vec<SocialUserProfile>,
) {
    if let Some(arr) = container.as_array() {
        for item in arr {
            if let Some(p) = SocialUserProfile::from_json("", item) {
                push_or_merge_profile(p, seen_uids, out);
            }
        }
    } else if let Some(map) = container.as_object() {
        for (uid, item) in map {
            if let Some(p) = SocialUserProfile::from_json(uid, item) {
                push_or_merge_profile(p, seen_uids, out);
            }
        }
    }
}

fn parse_profiles_response(val: &Value, seen_uids: &mut HashSet<String>, out: &mut Vec<SocialUserProfile>) {
    let has_top_pair = val.get("changed_profiles").is_some() || val.get("unchanged_profiles").is_some();
    let data_obj = val.get("data").filter(|v| v.is_object());
    let has_data_pair = !has_top_pair
        && data_obj.is_some_and(|d| {
            d.get("changed_profiles").is_some() || d.get("unchanged_profiles").is_some()
        });

    if has_top_pair {
        if let Some(c) = val.get("changed_profiles") {
            collect_profiles_container(c, seen_uids, out);
        }
        if let Some(u) = val.get("unchanged_profiles") {
            collect_profiles_container(u, seen_uids, out);
        }
    } else if has_data_pair {
        if let Some(d) = data_obj {
            if let Some(c) = d.get("changed_profiles") {
                collect_profiles_container(c, seen_uids, out);
            }
            if let Some(u) = d.get("unchanged_profiles") {
                collect_profiles_container(u, seen_uids, out);
            }
        }
    } else {
        let container = val
            .get("profiles")
            .or_else(|| val.get("rows"))
            .or_else(|| val.get("data").and_then(|d| d.get("profiles")))
            .or_else(|| val.get("data").and_then(|d| d.get("rows")))
            .or_else(|| val.get("data"))
            .filter(|v| v.is_object() || v.is_array())
            .unwrap_or(val);
        collect_profiles_container(container, seen_uids, out);
    }
}

async fn fetch_feed(receive: &Receive, history: &FeedHistory) -> Result<(u64, Value), FeedFetchError> {
    let chat = &receive.chat;
    let my_uid = chat.own();
    let imei = chat.device();

    let mut attempt_count = 0usize;
    let mut logged_out_count = 0usize;
    let mut any_success = false;

    attempt_count += 1;
    let my_profile = match chat
        .request(
            false,
            PROFILE_HOST,
            "/api/social/profile/me-v2",
            json!({"avatar_size": 240, "imei": imei}),
        )
        .await
    {
        Ok(data) => {
            any_success = true;
            let target_obj = data
                .get(&my_uid)
                .or_else(|| data.get("profile"))
                .unwrap_or(&data);
            SocialUserProfile::from_json(&my_uid, target_obj)
        }
        Err(ChatError::LoggedOut) => {
            logged_out_count += 1;
            None
        }
        Err(_) => None,
    };

    attempt_count += 1;
    let my_avatars = match chat
        .request(
            false,
            PROFILE_HOST,
            "/api/social/avatar-list",
            json!({"page": 1, "albumId": "0", "count": 20, "imei": imei}),
        )
        .await
    {
        Ok(data) => {
            any_success = true;
            parse_avatar_list(&data)
        }
        Err(ChatError::LoggedOut) => {
            logged_out_count += 1;
            Vec::new()
        }
        Err(_) => Vec::new(),
    };

    let mut friend_set = receive.contacts.book().friend_ids();
    if friend_set.is_none() {
        if let Ok(contacts_val) = receive.contacts.get(false).await {
            friend_set = receive.contacts.book().friend_ids().or_else(|| {
                contacts_val["friends"]["rows"].as_array().map(|rows| {
                    rows.iter()
                        .filter_map(|r| {
                            let id = json_text(&r["id"]).trim().to_owned();
                            (!id.is_empty()).then_some(id)
                        })
                        .collect()
                })
            });
        }
    }

    let mut friend_uids: Vec<String> = friend_set
        .unwrap_or_default()
        .into_iter()
        .map(|u| u.trim().to_owned())
        .filter(|u| !u.is_empty() && u != &my_uid)
        .collect();
    friend_uids.sort();
    friend_uids.dedup();
    friend_uids.truncate(MAX_FEED_FRIENDS);

    let mut profiles = Vec::new();
    let mut seen_uids = HashSet::new();
    for chunk in friend_uids.chunks(PROFILE_BATCH_SIZE) {
        let pversion_map: Vec<String> = chunk
            .iter()
            .map(|u| if u.contains('_') { u.clone() } else { format!("{u}_0") })
            .collect();
        attempt_count += 1;
        let body = json!({
            "phonebook_version": 0,
            "friend_pversion_map": pversion_map,
            "avatar_size": 240,
            "language": "vi",
            "show_online_status": 1,
            "imei": imei,
        });
        match chat
            .request(true, PROFILE_HOST, "/api/social/friend/getprofiles/v2", body)
            .await
        {
            Ok(data) => {
                any_success = true;
                parse_profiles_response(&data, &mut seen_uids, &mut profiles);
            }
            Err(ChatError::LoggedOut) => {
                logged_out_count += 1;
            }
            Err(_) => {}
        }
    }

    if !any_success {
        if attempt_count > 0 && logged_out_count == attempt_count {
            return Err(FeedFetchError::LoggedOut);
        }
        return Err(FeedFetchError::Upstream);
    }

    Ok(build_feed_payload(
        my_uid,
        my_profile,
        my_avatars,
        profiles,
        history,
        "Tổng hợp hoạt động hồ sơ mạng xã hội bạn bè và kho ảnh đại diện (phiên Web/PC không cung cấp API dòng thời gian đầy đủ như di động).",
    )
    .await)
}

async fn build_feed_payload(
    my_uid: String,
    my_profile: Option<SocialUserProfile>,
    my_avatars: Vec<FeedMedia>,
    mut profiles: Vec<SocialUserProfile>,
    history: &FeedHistory,
    note: &str,
) -> (u64, Value) {
    let now_f = crate::auth::now();
    let fetched_at = now_f as u64;
    let now_ms = (now_f * 1000.0) as i64;

    let my_name = my_profile
        .as_ref()
        .map(|p| p.display_name.trim().to_owned())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "Tôi".to_owned());
    let my_ava_proxy = my_profile
        .as_ref()
        .map(|p| proxy_image_url(&p.avatar_url))
        .unwrap_or_default();

    let mut items = Vec::new();
    if !my_avatars.is_empty() {
        let my_last_action_ms = my_profile
            .as_ref()
            .and_then(|p| p.last_action_time)
            .map(normalize_ts_ms_u64)
            .filter(|ts| *ts > 0);
        let my_ts_ms = my_last_action_ms.unwrap_or(now_ms);
        let date_str = if my_ts_ms > 0 {
            format_vn_timestamp_ms(my_ts_ms)
        } else {
            "Kho ảnh cá nhân".to_owned()
        };
        let (time_source, time_label, observed_at_ms, last_action_time_ms) =
            account_or_observed_time(my_last_action_ms, now_ms);
        let content = my_profile
            .as_ref()
            .filter(|p| !p.status.trim().is_empty())
            .map(|p| p.status.clone())
            .unwrap_or_else(|| format!("Album ảnh đại diện mạng xã hội ({} ảnh)", my_avatars.len()));
        items.push(FeedItem {
            feed_id: format!("my_album_{my_uid}"),
            kind: "my_album".to_owned(),
            is_self: true,
            author: FeedAuthor {
                uid: my_uid.clone(),
                display_name: my_name,
                avatar_url: my_ava_proxy,
            },
            date_str,
            timestamp_ms: my_ts_ms,
            time_source,
            time_label,
            observed_at_ms,
            last_action_time_ms,
            content,
            status_badge: Some("Album ảnh".to_owned()),
            media_list: my_avatars.clone(),
        });
    }

    for prof in &profiles {
        if prof.uid == my_uid {
            continue;
        }
        let has_status = !prof.status.trim().is_empty();
        let cover_proxy = proxy_image_url(&prof.cover_url);
        let has_cover = !cover_proxy.is_empty();
        let avatar_proxy = proxy_image_url(&prof.avatar_url);
        let has_avatar = !avatar_proxy.is_empty();
        let has_recent_avatar = has_avatar && prof.last_action_time.unwrap_or(0) > 0;
        if !has_status && !has_cover && !has_recent_avatar {
            continue;
        }

        let mut media_list = Vec::new();
        if has_cover {
            media_list.push(FeedMedia {
                photo_id: format!("cover_{}", prof.uid),
                media_type: "image".to_owned(),
                url: cover_proxy.clone(),
                thumbnail: cover_proxy,
                width: 0,
                height: 0,
            });
        } else if !has_status && has_avatar {
            media_list.push(FeedMedia {
                photo_id: format!("avatar_{}", prof.uid),
                media_type: "image".to_owned(),
                url: avatar_proxy.clone(),
                thumbnail: avatar_proxy.clone(),
                width: 0,
                height: 0,
            });
        }

        let status_badge = if has_status && has_cover {
            Some("Tiểu sử & Ảnh bìa".to_owned())
        } else if has_status {
            Some("Trạng thái".to_owned())
        } else if has_cover {
            Some("Ảnh bìa".to_owned())
        } else {
            Some("Ảnh đại diện".to_owned())
        };

        let last_action_ms = prof
            .last_action_time
            .map(normalize_ts_ms_u64)
            .filter(|ts| *ts > 0);
        let ts_ms = last_action_ms.unwrap_or(0);
        let date_str = if ts_ms > 0 {
            format_vn_timestamp_ms(ts_ms)
        } else {
            "Hoạt động gần đây".to_owned()
        };
        let (time_source, time_label, observed_at_ms, last_action_time_ms) =
            account_or_observed_time(last_action_ms, now_ms);

        items.push(FeedItem {
            feed_id: format!("profile_activity_{}", prof.uid),
            kind: "profile_activity".to_owned(),
            is_self: false,
            author: FeedAuthor {
                uid: prof.uid.clone(),
                display_name: prof.display_label().to_owned(),
                avatar_url: avatar_proxy,
            },
            date_str,
            timestamp_ms: ts_ms,
            time_source,
            time_label,
            observed_at_ms,
            last_action_time_ms,
            content: prof.status.clone(),
            status_badge,
            media_list,
        });
    }

    if let Some(mp) = my_profile {
        if !profiles.iter().any(|p| p.uid == mp.uid) {
            profiles.push(mp);
        }
    }

    // Ghi biến động từ snapshot local: lần thấy đầu chỉ lưu snapshot, field thật sự
    // đổi mới thành sự kiện; mất field/không đổi không tạo bài giả.
    history.record(&profiles, now_ms).await;
    let stored_changes = history.changes();
    let avatar_by_uid: HashMap<&str, &str> = profiles
        .iter()
        .map(|p| (p.uid.as_str(), p.avatar_url.as_str()))
        .collect();
    for change in &stored_changes {
        let author_avatar = avatar_by_uid
            .get(change.uid.as_str())
            .copied()
            .unwrap_or("")
            .to_owned();
        let (content, media_list) = match change.kind.as_str() {
            "avatar" => {
                let url = proxy_image_url(&change.new_value);
                (
                    String::new(),
                    if url.is_empty() {
                        Vec::new()
                    } else {
                        vec![FeedMedia {
                            photo_id: format!("change_avatar_{}", change.uid),
                            media_type: "image".to_owned(),
                            url: url.clone(),
                            thumbnail: url,
                            width: 0,
                            height: 0,
                        }]
                    },
                )
            }
            "cover" => {
                let url = proxy_image_url(&change.new_value);
                (
                    String::new(),
                    if url.is_empty() {
                        Vec::new()
                    } else {
                        vec![FeedMedia {
                            photo_id: format!("change_cover_{}", change.uid),
                            media_type: "image".to_owned(),
                            url: url.clone(),
                            thumbnail: url,
                            width: 0,
                            height: 0,
                        }]
                    },
                )
            }
            _ => (change.new_value.clone(), Vec::new()),
        };
        let date_str = format_vn_timestamp_ms(change.at_ms);
        let (time_source, time_label, observed_at_ms) =
            if change.time_source.as_deref() == Some("observed") {
                (
                    Some("observed".to_owned()),
                    (!date_str.is_empty()).then(|| format!("Quan sát thay đổi lúc: {date_str}")),
                    Some(change.at_ms),
                )
            } else {
                (
                    None,
                    (!date_str.is_empty()).then(|| format!("Mốc thời gian đã lưu: {date_str}")),
                    None,
                )
            };
        items.push(FeedItem {
            feed_id: format!("change_{}_{}_{}", change.uid, change.kind, change.at_ms),
            kind: "profile_change".to_owned(),
            is_self: change.uid == my_uid,
            author: FeedAuthor {
                uid: change.uid.clone(),
                display_name: if change.display_name.trim().is_empty() {
                    change.uid.clone()
                } else {
                    change.display_name.clone()
                },
                avatar_url: proxy_image_url(&author_avatar),
            },
            date_str,
            timestamp_ms: change.at_ms,
            time_source,
            time_label,
            observed_at_ms,
            last_action_time_ms: change.last_action_time_ms,
            content,
            status_badge: Some(change_kind_label(&change.kind).to_owned()),
            media_list,
        });
    }

    items.sort_by(|a, b| {
        b.timestamp_ms
            .cmp(&a.timestamp_ms)
            .then_with(|| b.feed_id.cmp(&a.feed_id))
    });

    let payload = json!({
        "ok": true,
        "cached": false,
        "stale": false,
        "fetched_at": fetched_at,
        "age_seconds": 0,
        "cache_ttl_seconds": FEED_CACHE_TTL.as_secs(),
        "note": note,
        "my_uid": my_uid,
        "my_avatars": my_avatars,
        "items": items,
        "changes": stored_changes,
        "history_retention_days": 90,
        "history_max_events": FEED_HISTORY_MAX_EVENTS,
        "profiles_count": profiles.len(),
    });
    (fetched_at, payload)
}

async fn fetch_feed_mobile(
    app: &App,
    session_gen: u64,
    session: &MobileSession,
    history: &FeedHistory,
) -> Result<(u64, Value), FeedFetchError> {
    let my_uid = session.uid.to_string();

    let mut attempt_count = 0usize;
    let mut logged_out_count = 0usize;
    let mut any_success = false;

    attempt_count += 1;
    let mut my_profile = match app.zalo.mobile.get_user_info(session.uid).await {
        Ok(data) => {
            any_success = true;
            let target_obj = data
                .get(&my_uid)
                .or_else(|| data.get("profile"))
                .or_else(|| data.get("changed_profiles").and_then(|c| c.get(&my_uid)))
                .unwrap_or(&data);
            SocialUserProfile::from_json(&my_uid, target_obj)
        }
        Err(MobileError::SessionExpired { .. }) => {
            logged_out_count += 1;
            None
        }
        Err(_) => None,
    };

    let zcid = (!session.zcid.is_empty()).then_some(session.zcid.as_str());
    let my_avatars = if let Ok(own_uid_i32) = u32::try_from(session.uid).map(|u| u as i32) {
        attempt_count += 1;
        let params = build_avatar_list_params(own_uid_i32, 1, 20);
        match app
            .zalo
            .mobile
            .send_socket_command(CMD_AVATAR_LIST, SUBCMD_AVATAR_LIST, params)
            .await
        {
            Ok(val) => {
                match unwrap_socket_value(val, zcid) {
                    Ok(unwrapped) => {
                        any_success = true;
                        let normalized = normalize_avatar_list(&unwrapped);
                        let parsed = parse_avatar_list(&normalized);
                        if parsed.is_empty() {
                            parse_avatar_list(&unwrapped)
                        } else {
                            parsed
                        }
                    }
                    Err(MobileError::SessionExpired { code, message }) => {
                        app.zalo
                            .mobile
                            .mark_session_expired_for_gen(session_gen, code, &message)
                            .await;
                        logged_out_count += 1;
                        Vec::new()
                    }
                    Err(_) => Vec::new(),
                }
            }
            Err(MobileError::SessionExpired { code, message }) => {
                app.zalo
                    .mobile
                    .mark_session_expired_for_gen(session_gen, code, &message)
                    .await;
                logged_out_count += 1;
                Vec::new()
            }
            Err(_) => Vec::new(),
        }
    } else {
        Vec::new()
    };

    let mut friend_set = app.zalo.mobile.contact_book().friend_ids();
    if friend_set.is_none() {
        match app.zalo.mobile.get_contacts(false).await {
            Ok(contacts_val) => {
                friend_set = app.zalo.mobile.contact_book().friend_ids().or_else(|| {
                    contacts_val["friends"]["rows"].as_array().map(|rows| {
                        rows.iter()
                            .filter_map(|r| {
                                let id = json_text(&r["id"]).trim().to_owned();
                                (!id.is_empty()).then_some(id)
                            })
                            .collect()
                    })
                });
            }
            Err(MobileError::SessionExpired { .. }) => {
                attempt_count += 1;
                logged_out_count += 1;
            }
            Err(_) => {}
        }
    }

    let send2me_uid = if session.send_to_me_id > 0 {
        session.send_to_me_id.to_string()
    } else {
        app.zalo.mobile.contact_book().send2me_id()
    };
    let mut friend_uids: Vec<String> = friend_set
        .unwrap_or_default()
        .into_iter()
        .map(|u| u.trim().to_owned())
        .filter(|u| {
            !u.is_empty()
                && u != &my_uid
                && (send2me_uid.is_empty() || u != &send2me_uid)
        })
        .collect();
    friend_uids.sort();
    friend_uids.dedup();
    friend_uids.truncate(MAX_FEED_FRIENDS);

    let numeric_friend_uids: Vec<i32> = friend_uids
        .iter()
        .filter_map(|u| {
            u.trim()
                .parse::<u32>()
                .ok()
                .filter(|&n| n > 0_u32)
                .map(|n| n as i32)
        })
        .collect();
    let mut profiles = Vec::new();
    let mut seen_uids = HashSet::new();
    for uid_chunk in numeric_friend_uids.chunks(200) {
        attempt_count += 1;
        let params = crate::mobile::contacts::build_batch_profiles_socket_params(
            crate::mobile::constants::CLIENT_TYPE_IOS,
            crate::mobile::constants::CLIENT_VERSION_IOS,
            uid_chunk,
        );
        match app
            .zalo
            .mobile
            .send_socket_command(
                crate::mobile::contacts::CMD_BATCH_PROFILES,
                crate::mobile::contacts::SUBCMD_BATCH_PROFILES,
                params,
            )
            .await
        {
            Ok(val) => match unwrap_socket_value(val, zcid) {
                Ok(unwrapped) => {
                    any_success = true;
                    parse_profiles_response(&unwrapped, &mut seen_uids, &mut profiles);
                }
                Err(MobileError::SessionExpired { code, message }) => {
                    app.zalo
                        .mobile
                        .mark_session_expired_for_gen(session_gen, code, &message)
                        .await;
                    logged_out_count += 1;
                }
                Err(_) => {}
            },
            Err(MobileError::SessionExpired { code, message }) => {
                app.zalo
                    .mobile
                    .mark_session_expired_for_gen(session_gen, code, &message)
                    .await;
                logged_out_count += 1;
            }
            Err(_) => {}
        }
    }

    if !any_success {
        if attempt_count > 0 && logged_out_count == attempt_count {
            return Err(FeedFetchError::LoggedOut);
        }
        return Err(FeedFetchError::Upstream);
    }

    if my_profile.is_none()
        && (!session.display_name.trim().is_empty() || !session.avatar_url.trim().is_empty())
    {
        let dn = session.display_name.trim().to_owned();
        let zalo_name = if dn.is_empty() {
            my_uid.clone()
        } else {
            dn.clone()
        };
        my_profile = Some(SocialUserProfile {
            uid: my_uid.clone(),
            username: String::new(),
            display_name: dn,
            zalo_name,
            avatar_url: session.avatar_url.trim().to_owned(),
            cover_url: String::new(),
            gender: 0,
            sdob: String::new(),
            status: String::new(),
            is_friend: true,
            last_action_time: None,
        });
    }

    Ok(build_feed_payload(
        my_uid,
        my_profile,
        my_avatars,
        profiles,
        history,
        "Tổng hợp hoạt động hồ sơ mạng xã hội bạn bè và kho ảnh đại diện qua giao thức Điện thoại.",
    )
    .await)
}

fn require_receive(app: &App, headers: &HeaderMap) -> Result<Arc<Receive>, Response> {
    if !authenticated(app, headers) {
        return Err(error(StatusCode::UNAUTHORIZED, "chua_dang_nhap_app"));
    }
    if !app.zalo.has_session() {
        return Err(error(StatusCode::UNAUTHORIZED, "chua_dang_nhap"));
    }
    app.zalo
        .receive()
        .ok_or_else(|| error(StatusCode::SERVICE_UNAVAILABLE, "kho_nhan_tin_chua_san_sang"))
}

enum FeedSource {
    Pc(Arc<Receive>),
    Mobile(u64, MobileSession),
}

pub(super) async fn get_feed(State(app): State<Arc<App>>, headers: HeaderMap, uri: Uri) -> Response {
    let mode = app.zalo.mode();
    let (source, cache_uid) = if mode == SessionMode::Mobile {
        if !authenticated(&app, &headers) {
            return error(StatusCode::UNAUTHORIZED, "chua_dang_nhap_app");
        }
        let Some((session_gen, session)) = app
            .zalo
            .mobile
            .session_with_gen()
            .filter(|(_, s)| !s.is_expired())
        else {
            return error(StatusCode::UNAUTHORIZED, "chua_dang_nhap");
        };
        let uid = session.uid.to_string();
        (FeedSource::Mobile(session_gen, session), uid)
    } else {
        match require_receive(&app, &headers) {
            Ok(value) => {
                let uid = value.chat.own().to_owned();
                (FeedSource::Pc(value), uid)
            }
            Err(resp) => return resp,
        }
    };

    let force = query_param(&uri, "force").is_some_and(|v| v == "1");
    if !force {
        if let Some(cached) = fresh_cached(&app.zalo.feed_cache, mode, &cache_uid) {
            return Json(cached).into_response();
        }
    }

    let _guard = app.zalo.feed_cache.fetch_lock.lock().await;
    if !force {
        if let Some(cached) = fresh_cached(&app.zalo.feed_cache, mode, &cache_uid) {
            return Json(cached).into_response();
        }
    }

    let result = match source {
        FeedSource::Pc(receive) => fetch_feed(&receive, &app.zalo.feed_history).await,
        FeedSource::Mobile(session_gen, session) => {
            fetch_feed_mobile(&app, session_gen, &session, &app.zalo.feed_history).await
        }
    };

    match result {
        Ok((fetched_at, payload)) => {
            {
                let mut entry = app.zalo.feed_cache.entry.lock().unwrap_or_else(|e| e.into_inner());
                *entry = Some(CachedFeed {
                    mode,
                    uid: cache_uid,
                    at: Instant::now(),
                    fetched_at,
                    payload: payload.clone(),
                });
            }
            Json(payload).into_response()
        }
        Err(FeedFetchError::LoggedOut) => error(StatusCode::UNAUTHORIZED, "chua_dang_nhap"),
        Err(FeedFetchError::Upstream) => {
            if let Some(stale) = stale_cached(&app.zalo.feed_cache, mode, &cache_uid) {
                return Json(stale).into_response();
            }
            error(StatusCode::BAD_GATEWAY, "khong_tai_duoc_nhat_ky")
        }
    }
}

pub(super) async fn image(State(app): State<Arc<App>>, headers: HeaderMap, uri: Uri) -> Response {
    let inbox: Arc<FileInbox> = if app.zalo.mode() == SessionMode::Mobile {
        if !authenticated(&app, &headers) {
            return error(StatusCode::UNAUTHORIZED, "chua_dang_nhap_app");
        }
        if !app.zalo.is_logged_in() {
            return error(StatusCode::UNAUTHORIZED, "chua_dang_nhap");
        }
        let Some(inbox) = app.zalo.local_file_inbox() else {
            return error(StatusCode::UNAUTHORIZED, "chua_dang_nhap");
        };
        inbox
    } else {
        match require_receive(&app, &headers) {
            Ok(receive) => Arc::clone(&receive.file_inbox),
            Err(resp) => return resp,
        }
    };

    let target = query_param(&uri, "url").unwrap_or_default();
    let target = target.trim();
    if target.is_empty() {
        return error(StatusCode::BAD_REQUEST, "thieu_url");
    }

    let fetched = match inbox.fetch(target, None, Duration::from_secs(20)).await {
        Ok(value) => value,
        Err(err) => {
            let status = match err {
                FileInboxError::Blocked => StatusCode::FORBIDDEN,
                FileInboxError::Upstream(410) => StatusCode::GONE,
                FileInboxError::Upstream(500..=599)
                | FileInboxError::Network
                | FileInboxError::Timeout
                | FileInboxError::Integrity
                | FileInboxError::Local => StatusCode::BAD_GATEWAY,
                FileInboxError::Upstream(_) => StatusCode::NOT_FOUND,
                FileInboxError::TooLarge => StatusCode::PAYLOAD_TOO_LARGE,
            };
            return error(status, &err.message());
        }
    };

    if fetched.data.len() > MAX_FEED_IMAGE_BYTES {
        return error(StatusCode::PAYLOAD_TOO_LARGE, "anh_qua_lon");
    }

    let upstream_mime = fetched
        .headers
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .split(';')
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    let candidate = if matches!(
        upstream_mime.as_str(),
        "" | "application/octet-stream" | "binary/octet-stream"
    ) {
        match image_size::format(&fetched.data) {
            Some("jpg") => "image/jpeg",
            Some("png") => "image/png",
            Some("gif") => "image/gif",
            Some("webp") => "image/webp",
            _ => "",
        }
    } else {
        upstream_mime.as_str()
    };

    let mime: &'static str = match candidate {
        "image/jpeg" => "image/jpeg",
        "image/png" => "image/png",
        "image/gif" => "image/gif",
        "image/webp" => "image/webp",
        "image/avif" => "image/avif",
        _ => return error(StatusCode::UNSUPPORTED_MEDIA_TYPE, "khong_phai_anh"),
    };

    let mut out_headers = HeaderMap::new();
    out_headers.insert(header::CONTENT_TYPE, HeaderValue::from_static(mime));
    out_headers.insert(header::CONTENT_DISPOSITION, HeaderValue::from_static("inline"));
    out_headers.insert(header::X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff"));
    out_headers.insert(header::REFERRER_POLICY, HeaderValue::from_static("no-referrer"));
    out_headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("private, max-age=3600"));
    (StatusCode::OK, out_headers, Bytes::from(fetched.data)).into_response()
}

#[cfg(test)]
mod tests {
    use std::{
        collections::BTreeMap,
        sync::atomic::{AtomicUsize, Ordering},
    };

    use axum::{
        Router,
        body::{Body, to_bytes},
        extract::Request,
        http::{Method, Request as HttpRequest},
        routing::{get, post},
    };
    use tower::ServiceExt;

    use super::*;
    use crate::{
        mobile::contacts::{
            CMD_BATCH_PROFILES, CMD_SINGLE_PROFILE, SUBCMD_BATCH_PROFILES, SUBCMD_SINGLE_PROFILE,
        },
        rest::{
            mobile_test_harness::{
                FakeSocketReply, seed_mobile_account, session_with_fake_socket_and_http,
                spawn_fake_mobile_http, spawn_fake_mobile_socket,
            },
            mobile_timeline_tests::sample_mobile_session,
            router, router_with_endpoints,
            tests::{login_ok, send},
        },
        storage::write_private_atomic,
        test_support::{FakeZalo, Fixture},
        zalo::{crypto, http::ZaloEndpoints},
    };

    const TEST_KEY: &str = "MDEyMzQ1Njc4OWFiY2RlZg==";

    fn envelope(data: Value) -> Json<Value> {
        Json(json!({
            "error_code": 0,
            "data": crypto::session_encrypt(TEST_KEY, &json!({"error_code": 0, "data": data})).unwrap()
        }))
    }

    async fn decode_params(req: Request) -> Value {
        let encoded = if req.method() == Method::GET {
            let parsed = reqwest::Url::parse(&format!("http://fake.invalid{}", req.uri())).unwrap();
            parsed
                .query_pairs()
                .find(|(k, _)| k == "params")
                .unwrap()
                .1
                .into_owned()
        } else {
            let raw = to_bytes(req.into_body(), 1024 * 1024).await.unwrap();
            let form = reqwest::Url::parse(&format!(
                "http://fake.invalid/?{}",
                String::from_utf8(raw.to_vec()).unwrap()
            ))
            .unwrap();
            form.query_pairs()
                .find(|(k, _)| k == "params")
                .unwrap()
                .1
                .into_owned()
        };
        crypto::postlogin(&json!({"data": encoded}), TEST_KEY).unwrap()
    }

    async fn get_bytes(app: &Router, uri: &str, cookie: &str) -> (StatusCode, HeaderMap, Bytes) {
        let req = HttpRequest::builder()
            .uri(uri)
            .header(header::COOKIE, cookie)
            .body(Body::empty())
            .unwrap();
        let (parts, body) = app.clone().oneshot(req).await.unwrap().into_parts();
        (parts.status, parts.headers, to_bytes(body, 64 * 1024).await.unwrap())
    }

    #[tokio::test]
    async fn feed_requires_app_login_and_zalo_session() {
        let root = Fixture::new();
        let app = router(root.config(&[("ZALO_PC_WS", "0")]).unwrap());

        // send() ở cây này trả header thật (axum gắn content-type cho Json) nên chỉ
        // so mã trạng thái + thân JSON, không so toàn bộ HeaderMap như bản 27/11.
        let (code, _, body) = send(&app, "GET", "/api/feed", "", "").await;
        assert_eq!((code, body), (401, json!({"error": "chua_dang_nhap_app"})));
        let img_uri = "/api/feed/image?url=https%3A%2F%2Fs120.ava.talk.zdn.vn%2Fa.jpg";
        assert_eq!(send(&app, "GET", img_uri, "", "").await.0, 401);
        assert_eq!(
            send(&app, "GET", img_uri, "", "").await.2,
            json!({"error": "chua_dang_nhap_app"})
        );

        let cookie = login_ok(&app).await;
        assert_eq!(send(&app, "GET", "/api/feed", &cookie, "").await.0, 401);
        assert_eq!(
            send(&app, "GET", "/api/feed", &cookie, "").await.2,
            json!({"error": "chua_dang_nhap"})
        );
        assert_eq!(send(&app, "GET", img_uri, &cookie, "").await.0, 401);
        assert_eq!(
            send(&app, "GET", img_uri, &cookie, "").await.2,
            json!({"error": "chua_dang_nhap"})
        );

        assert_eq!(
            send(&app, "GET", "/api/feed?account=unknown", &cookie, "").await.0,
            404
        );
        assert_eq!(
            send(&app, "GET", "/api/feed?account=unknown", &cookie, "").await.2,
            json!({"error": "khong_ro_tai_khoan"})
        );
        assert_eq!(
            send(&app, "GET", &format!("{img_uri}&account=unknown"), &cookie, "")
                .await
                .0,
            404
        );
    }

    #[tokio::test]
    async fn feed_fetches_profiles_and_avatars_uses_proxy_urls_and_caches_five_minutes() {
        let me_hits = Arc::new(AtomicUsize::new(0));
        let avatar_hits = Arc::new(AtomicUsize::new(0));
        let profiles_hits = Arc::new(AtomicUsize::new(0));

        let fake = FakeZalo::spawn(
            Router::new()
                .route(
                    "/api/social/friend/getfriends",
                    get(|headers: HeaderMap| async move {
                        assert_eq!(headers[header::COOKIE], "zpw_sek=fake-cookie");
                        envelope(json!({
                            "friends": [
                                {"userId": "435550501", "displayName": "Nguyễn Thành"}
                            ]
                        }))
                    }),
                )
                .route(
                    "/api/group/getlg/v4",
                    get(|| async { envelope(json!({"gridVerMap": {}})) }),
                )
                .route(
                    "/api/social/profile/me-v2",
                    get({
                        let me_hits = me_hits.clone();
                        move |headers: HeaderMap, req: Request| {
                            let me_hits = me_hits.clone();
                            async move {
                                assert_eq!(headers[header::COOKIE], "zpw_sek=fake-cookie");
                                let params = decode_params(req).await;
                                assert_eq!(params["avatar_size"], 240);
                                me_hits.fetch_add(1, Ordering::Relaxed);
                                envelope(json!({
                                    "displayName": "Tài khoản của tôi",
                                    "avatar": "https://s120.ava.talk.zdn.vn/me.jxl",
                                    "status": "Chào buổi sáng",
                                    "lastActionTime": 1762958400000u64
                                }))
                            }
                        }
                    }),
                )
                .route(
                    "/api/social/avatar-list",
                    get({
                        let avatar_hits = avatar_hits.clone();
                        move |headers: HeaderMap, req: Request| {
                            let avatar_hits = avatar_hits.clone();
                            async move {
                                assert_eq!(headers[header::COOKIE], "zpw_sek=fake-cookie");
                                let params = decode_params(req).await;
                                assert_eq!(params["count"], 20);
                                avatar_hits.fetch_add(1, Ordering::Relaxed);
                                envelope(json!({
                                    "photos": [
                                        {
                                            "photoId": "p1",
                                            "url": "https://s120.ava.talk.zdn.vn/album1.JXL",
                                            "thumbnail": "https://s120.ava.talk.zdn.vn/album1_thumb.jxl",
                                            "width": 640,
                                            "height": 640
                                        }
                                    ]
                                }))
                            }
                        }
                    }),
                )
                .route(
                    "/api/social/friend/getprofiles/v2",
                    post({
                        let profiles_hits = profiles_hits.clone();
                        move |headers: HeaderMap, req: Request| {
                            let profiles_hits = profiles_hits.clone();
                            async move {
                                assert_eq!(headers[header::COOKIE], "zpw_sek=fake-cookie");
                                let params = decode_params(req).await;
                                assert_eq!(params["friend_pversion_map"], json!(["435550501_0"]));
                                profiles_hits.fetch_add(1, Ordering::Relaxed);
                                envelope(json!({
                                    "changed_profiles": {
                                        "435550501": {
                                            "displayName": "Nguyễn Thành",
                                            "zaloName": "Thanh",
                                            "avatar": "https://s120.ava.talk.zdn.vn/a.jpg",
                                            "cover": "https://cover-talk.zadn.vn/c.jpg",
                                            "gender": 0,
                                            "sdob": "01/01/2000",
                                            "status": "Zalo Rust",
                                            "isFr": 1,
                                            "lastActionTime": 1762958439000u64
                                        }
                                    }
                                }))
                            }
                        }
                    }),
                ),
        )
        .await;

        let root = Fixture::new();
        write_private_atomic(
            &root.0.join("session.json"),
            &serde_json::to_vec(&json!({
                "zpw_sek": "fake-cookie",
                "uid": "999999",
                "client": "pc",
                "device_id": "fake-device",
                "zpw_enk": TEST_KEY
            }))
            .unwrap(),
        )
        .unwrap();

        let app = router_with_endpoints(
            root.config(&[("ZALO_PC_WS", "0")]).unwrap(),
            ZaloEndpoints::loopback(fake.addr),
        );
        let cookie = login_ok(&app).await;

        let (code, _, body) = send(&app, "GET", "/api/feed", &cookie, "").await;
        assert_eq!(code, 200);
        assert_eq!(body["ok"], true);
        assert_eq!(body["cached"], false);
        assert_eq!(body["stale"], false);
        assert_eq!(body["cache_ttl_seconds"], 300);
        assert_eq!(body["my_uid"], "999999");

        let my_avatars = body["my_avatars"].as_array().unwrap();
        assert_eq!(my_avatars.len(), 1);
        assert_eq!(my_avatars[0]["url"], proxy_image_url("https://s120.ava.talk.zdn.vn/album1.jpg"));
        assert_eq!(
            my_avatars[0]["thumbnail"],
            proxy_image_url("https://s120.ava.talk.zdn.vn/album1_thumb.jpg")
        );

        let items = body["items"].as_array().unwrap();
        assert_eq!(items.len(), 2);
        assert_eq!(items[0]["feed_id"], "profile_activity_435550501");
        assert_eq!(items[0]["kind"], "profile_activity");
        assert_eq!(items[0]["is_self"], false);
        assert_eq!(items[0]["author"]["display_name"], "Nguyễn Thành");
        assert_eq!(
            items[0]["author"]["avatar_url"],
            proxy_image_url("https://s120.ava.talk.zdn.vn/a.jpg")
        );
        assert_eq!(items[0]["content"], "Zalo Rust");
        assert_eq!(items[0]["status_badge"], "Tiểu sử & Ảnh bìa");
        assert_eq!(items[0]["timestamp_ms"], 1762958439000i64);
        assert_eq!(items[0]["date_str"], "12/11/2025 lúc 21:40:39");
        assert_eq!(
            items[0]["media_list"][0]["url"],
            proxy_image_url("https://cover-talk.zadn.vn/c.jpg")
        );

        assert_eq!(items[1]["feed_id"], "my_album_999999");
        assert_eq!(items[1]["kind"], "my_album");
        assert_eq!(items[1]["is_self"], true);
        assert_eq!(
            items[1]["author"]["avatar_url"],
            proxy_image_url("https://s120.ava.talk.zdn.vn/me.jpg")
        );

        for item in items {
            let av = item["author"]["avatar_url"].as_str().unwrap();
            assert!(av.starts_with("/api/feed/image?url="));
            assert!(!av.to_ascii_lowercase().contains(".jxl"));
            for media in item["media_list"].as_array().unwrap() {
                let u = media["url"].as_str().unwrap();
                let t = media["thumbnail"].as_str().unwrap();
                assert!(u.starts_with("/api/feed/image?url="));
                assert!(t.starts_with("/api/feed/image?url="));
                assert!(!u.to_ascii_lowercase().contains("jxl"));
                assert!(!t.to_ascii_lowercase().contains("jxl"));
            }
        }

        assert_eq!(me_hits.load(Ordering::Relaxed), 1);
        assert_eq!(avatar_hits.load(Ordering::Relaxed), 1);
        assert_eq!(profiles_hits.load(Ordering::Relaxed), 1);

        let (code2, _, body2) = send(&app, "GET", "/api/feed", &cookie, "").await;
        assert_eq!(code2, 200);
        assert_eq!(body2["cached"], true);
        assert_eq!(body2["stale"], false);
        assert_eq!(me_hits.load(Ordering::Relaxed), 1);
        assert_eq!(avatar_hits.load(Ordering::Relaxed), 1);
        assert_eq!(profiles_hits.load(Ordering::Relaxed), 1);

        let (code3, _, body3) = send(&app, "GET", "/api/feed?force=1", &cookie, "").await;
        assert_eq!(code3, 200);
        assert_eq!(body3["cached"], false);
        assert_eq!(body3["stale"], false);
        assert_eq!(me_hits.load(Ordering::Relaxed), 2);
        assert_eq!(avatar_hits.load(Ordering::Relaxed), 2);
        assert_eq!(profiles_hits.load(Ordering::Relaxed), 2);
    }

    #[tokio::test]
    async fn feed_image_proxy_serves_images_and_blocks_foreign_or_svg() {
        const JPG_BYTES: &[u8] = b"\xff\xd8\xff\xe0fake-jpg";
        const PNG_BYTES: &[u8] = b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR\0\0\0\x01\0\0\0\x01";

        let fake = FakeZalo::spawn(
            Router::new()
                .route(
                    "/a.jpg",
                    get(|headers: HeaderMap| async move {
                        assert_eq!(headers[header::COOKIE], "zpw_sek=fake-cookie");
                        ([(header::CONTENT_TYPE, "image/jpeg")], JPG_BYTES).into_response()
                    }),
                )
                .route(
                    "/octet.png",
                    get(|| async {
                        ([(header::CONTENT_TYPE, "application/octet-stream")], PNG_BYTES).into_response()
                    }),
                )
                .route(
                    "/bad.svg",
                    get(|| async {
                        ([(header::CONTENT_TYPE, "image/svg+xml")], "<svg></svg>").into_response()
                    }),
                ),
        )
        .await;

        let root = Fixture::new();
        write_private_atomic(
            &root.0.join("session.json"),
            &serde_json::to_vec(&json!({
                "zpw_sek": "fake-cookie",
                "uid": "999999",
                "client": "pc",
                "device_id": "fake-device",
                "zpw_enk": TEST_KEY
            }))
            .unwrap(),
        )
        .unwrap();

        let app = router_with_endpoints(
            root.config(&[("ZALO_PC_WS", "0")]).unwrap(),
            ZaloEndpoints::loopback(fake.addr),
        );
        let cookie = login_ok(&app).await;

        let jpg_target = format!("http://{}/a.jpg", fake.addr);
        let jpg_uri = proxy_image_url(&jpg_target);
        assert_eq!(get_bytes(&app, &jpg_uri, "").await.0, StatusCode::UNAUTHORIZED);

        let (code, _, body) = send(&app, "GET", "/api/feed/image?url=", &cookie, "").await;
        assert_eq!((code, body), (400, json!({"error": "thieu_url"})));

        let foreign_uri = proxy_image_url("https://example.invalid/a.jpg");
        assert_eq!(send(&app, "GET", &foreign_uri, &cookie, "").await.0, 403);

        let svg_uri = proxy_image_url(&format!("http://{}/bad.svg", fake.addr));
        let (code, _, body) = send(&app, "GET", &svg_uri, &cookie, "").await;
        assert_eq!((code, body), (415, json!({"error": "khong_phai_anh"})));

        let (status, headers, data) = get_bytes(&app, &jpg_uri, &cookie).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(headers[header::CONTENT_TYPE], "image/jpeg");
        assert_eq!(headers[header::CONTENT_DISPOSITION], "inline");
        assert_eq!(headers[header::X_CONTENT_TYPE_OPTIONS], "nosniff");
        assert_eq!(headers[header::REFERRER_POLICY], "no-referrer");
        assert_eq!(headers[header::CACHE_CONTROL], "private, max-age=3600");
        assert_eq!(data.as_ref(), JPG_BYTES);

        let png_uri = proxy_image_url(&format!("http://{}/octet.png", fake.addr));
        let (status, headers, data) = get_bytes(&app, &png_uri, &cookie).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(headers[header::CONTENT_TYPE], "image/png");
        assert_eq!(data.as_ref(), PNG_BYTES);
    }

    #[test]
    fn format_vn_timestamp_and_jxl_normalization_work() {
        assert_eq!(format_vn_timestamp_ms(0), "");
        assert_eq!(format_vn_timestamp_ms(-100), "");
        assert_eq!(format_vn_timestamp_ms(1_762_958_439_000), "12/11/2025 lúc 21:40:39");
        assert_eq!(format_vn_timestamp_ms(1_762_958_439), "12/11/2025 lúc 21:40:39");
        assert_eq!(format_vn_timestamp_ms(1_000), "01/01/1970 lúc 07:16:40");

        assert_eq!(
            normalize_social_media_url("  https://s120.ava.talk.zdn.vn/a.jxl  "),
            "https://s120.ava.talk.zdn.vn/a.jpg"
        );
        assert_eq!(
            normalize_social_media_url("https://s120.ava.talk.zdn.vn/a.JXL"),
            "https://s120.ava.talk.zdn.vn/a.jpg"
        );
        assert_eq!(
            normalize_social_media_url("https://s120.ava.talk.zdn.vn/a.png"),
            "https://s120.ava.talk.zdn.vn/a.png"
        );
        assert_eq!(normalize_social_media_url(".jxl"), ".jxl");

        assert_eq!(
            proxy_image_url("https://s120.ava.talk.zdn.vn/a.jxl"),
            "/api/feed/image?url=https%3A%2F%2Fs120%2Eava%2Etalk%2Ezdn%2Evn%2Fa%2Ejpg"
        );
        assert_eq!(proxy_image_url("javascript:alert(1)"), "");
        assert_eq!(proxy_image_url(""), "");
    }

    #[tokio::test]
    async fn profile_history_records_only_real_changes_and_persists() {
        let root = Fixture::new();
        let history = FeedHistory::new(&root.0);
        let now_ms = 1_764_000_000_000i64;
        let prof = |avatar: &str, cover: &str, status: &str, name: &str| {
            SocialUserProfile::from_json(
                "111",
                &json!({
                    "userId": "111",
                    "displayName": name,
                    "avatar": avatar,
                    "cover": cover,
                    "status": status,
                    "lastActionTime": 1_762_958_439_000u64
                }),
            )
            .unwrap()
        };
        // Lần thấy đầu: chỉ lưu snapshot, không tạo sự kiện.
        assert!(
            history
                .record(
                    &[prof("https://x/a1.jpg", "https://x/c1.jpg", "Chào", "An")],
                    now_ms
                )
                .await
                .is_empty()
        );
        assert!(history.changes().is_empty());
        // Không đổi: không sự kiện.
        assert!(
            history
                .record(
                    &[prof("https://x/a1.jpg", "https://x/c1.jpg", "Chào", "An")],
                    now_ms
                )
                .await
                .is_empty()
        );
        // Mất field (rỗng): không sự kiện, snapshot giữ giá trị cũ.
        assert!(history.record(&[prof("", "", "", "An")], now_ms).await.is_empty());
        assert!(history.changes().is_empty());
        // Đổi avatar + trạng thái: 2 sự kiện, ghi đúng cũ/mới.
        let fresh = history
            .record(
                &[prof("https://x/a2.jpg", "https://x/c1.jpg", "Chào buổi sáng", "An")],
                now_ms,
            )
            .await;
        assert_eq!(fresh.len(), 2);
        assert!(
            fresh
                .iter()
                .any(|c| c.kind == "avatar" && c.old_value == "https://x/a1.jpg" && c.new_value == "https://x/a2.jpg")
        );
        assert!(
            fresh
                .iter()
                .any(|c| c.kind == "status" && c.new_value == "Chào buổi sáng")
        );
        // Đổi lại đúng giá trị cũ vẫn là biến động so với snapshot hiện tại.
        let fresh = history
            .record(
                &[prof("https://x/a1.jpg", "https://x/c1.jpg", "Chào buổi sáng", "An")],
                now_ms,
            )
            .await;
        assert_eq!(fresh.len(), 1);
        assert_eq!(fresh[0].kind, "avatar");
        // Bền: mở lại cùng thư mục tài khoản vẫn thấy đủ 3 sự kiện.
        assert_eq!(FeedHistory::new(&root.0).changes().len(), 3);
        // Retention: sự kiện quá 90 ngày bị dọn ở lần ghi sau.
        let later = now_ms + 91 * 24 * 3600 * 1000;
        assert!(
            history
                .record(
                    &[prof("https://x/a1.jpg", "https://x/c1.jpg", "Chào buổi sáng", "An")],
                    later
                )
                .await
                .is_empty()
        );
        assert!(history.changes().is_empty());
    }

    #[test]
    fn feed_cache_clear_recovers_from_poisoned_lock() {
        let cache = FeedCache::new();
        // Làm poison khóa: một lần panic khác đang giữ khóa entry.
        let poisoned = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _guard = cache.entry.lock().unwrap();
            panic!("giữ khóa rồi panic");
        }));
        assert!(poisoned.is_err());
        // clear() không được panic theo, và cache vẫn dùng được sau đó.
        cache.clear();
        assert!(fresh_cached(&cache, SessionMode::Pc, "100").is_none());
        assert!(stale_cached(&cache, SessionMode::Pc, "100").is_none());
        cache.clear();
    }

    #[tokio::test]
    async fn profile_history_uses_observed_time_even_when_last_action_time_is_older_than_retention() {
        let root = Fixture::new();
        let history = FeedHistory::new(&root.0);
        let observed_t1: i64 = 1_796_000_000_000;
        let old_last_action: u64 = (observed_t1 - 100_i64 * 24 * 3600 * 1000) as u64;
        let make_prof = |status: &str| {
            SocialUserProfile::from_json(
                "111",
                &json!({
                    "userId": "111",
                    "displayName": "An",
                    "avatar": "https://x/a1.jpg",
                    "cover": "https://x/c1.jpg",
                    "status": status,
                    "lastActionTime": old_last_action
                }),
            )
            .unwrap()
        };

        assert!(history.record(&[make_prof("A")], observed_t1).await.is_empty());

        let observed_t2 = observed_t1 + 1_000;
        let fresh = history.record(&[make_prof("B")], observed_t2).await;
        assert_eq!(fresh.len(), 1);
        assert_eq!(fresh[0].at_ms, observed_t2);
        assert_eq!(history.changes().len(), 1);

        let reopened = FeedHistory::new(&root.0);
        assert_eq!(reopened.changes().len(), 1);
        assert_eq!(reopened.changes()[0].at_ms, observed_t2);
    }

    #[tokio::test]
    async fn profile_history_keeps_last_action_time_ms_as_separate_metadata() {
        let root = Fixture::new();
        let history = FeedHistory::new(&root.0);
        let observed_t1: i64 = 1_796_000_000_000;
        let old_last_action: u64 = (observed_t1 - 100_i64 * 24 * 3600 * 1000) as u64;
        let make_prof = |status: &str| {
            SocialUserProfile::from_json(
                "111",
                &json!({
                    "userId": "111",
                    "displayName": "An",
                    "avatar": "https://x/a1.jpg",
                    "cover": "https://x/c1.jpg",
                    "status": status,
                    "lastActionTime": old_last_action
                }),
            )
            .unwrap()
        };

        assert!(history.record(&[make_prof("A")], observed_t1).await.is_empty());

        let observed_t2 = observed_t1 + 1_000;
        let fresh = history.record(&[make_prof("B")], observed_t2).await;
        assert_eq!(fresh.len(), 1);
        assert_eq!(fresh[0].last_action_time_ms, Some(old_last_action as i64));

        let reopened = FeedHistory::new(&root.0);
        assert_eq!(reopened.changes().len(), 1);
        assert_eq!(reopened.changes()[0].last_action_time_ms, Some(old_last_action as i64));
    }

    #[tokio::test]
    async fn profile_history_persists_empty_to_filled_baseline_and_seen_ms_across_restart() {
        let root = Fixture::new();
        let history = FeedHistory::new(&root.0);
        let t0 = 1_764_000_000_000i64;
        let make_prof = |uid: &str, avatar: &str, cover: &str, status: &str, name: &str| {
            SocialUserProfile::from_json(
                uid,
                &json!({
                    "userId": uid,
                    "displayName": name,
                    "avatar": avatar,
                    "cover": cover,
                    "status": status
                }),
            )
            .unwrap()
        };

        assert!(
            history
                .record(&[make_prof("222", "", "", "", "Binh")], t0)
                .await
                .is_empty()
        );

        let t1 = t0 + 1_000;
        assert!(
            history
                .record(
                    &[make_prof(
                        "222",
                        "https://x/b1.jpg",
                        "https://x/c1.jpg",
                        "Xin chao",
                        "Binh",
                    )],
                    t1,
                )
                .await
                .is_empty()
        );

        let raw = std::fs::read_to_string(root.0.join(FEED_HISTORY_FILE)).unwrap();
        let on_disk: FeedHistoryData = serde_json::from_str(&raw).unwrap();
        assert_eq!(on_disk.snapshots["222"].avatar_url, "https://x/b1.jpg");
        assert_eq!(on_disk.snapshots["222"].cover_url, "https://x/c1.jpg");
        assert_eq!(on_disk.snapshots["222"].status, "Xin chao");

        let history2 = FeedHistory::new(&root.0);
        let t2 = t1 + 1_000;
        let fresh = history2
            .record(
                &[make_prof(
                    "222",
                    "https://x/b2.jpg",
                    "https://x/c1.jpg",
                    "Xin chao",
                    "Binh",
                )],
                t2,
            )
            .await;
        assert_eq!(fresh.len(), 1);
        assert_eq!(fresh[0].kind, "avatar");
        assert_eq!(fresh[0].old_value, "https://x/b1.jpg");
        assert_eq!(fresh[0].new_value, "https://x/b2.jpg");

        let t3 = t2 + 10_i64 * 24 * 3600 * 1000;
        assert!(
            history2
                .record(
                    &[make_prof(
                        "222",
                        "https://x/b2.jpg",
                        "https://x/c1.jpg",
                        "Xin chao",
                        "Binh",
                    )],
                    t3,
                )
                .await
                .is_empty()
        );

        let raw_t3 = std::fs::read_to_string(root.0.join(FEED_HISTORY_FILE)).unwrap();
        let on_disk_t3: FeedHistoryData = serde_json::from_str(&raw_t3).unwrap();
        assert_eq!(on_disk_t3.snapshots["222"].seen_ms, t3);

        let history3 = FeedHistory::new(&root.0);
        let t4 = t3 + 175_i64 * 24 * 3600 * 1000;
        assert!(
            history3
                .record(
                    &[make_prof(
                        "333",
                        "https://x/d1.jpg",
                        "https://x/e1.jpg",
                        "Chao",
                        "Chi",
                    )],
                    t4,
                )
                .await
                .is_empty()
        );
        let raw_t4 = std::fs::read_to_string(root.0.join(FEED_HISTORY_FILE)).unwrap();
        let on_disk_t4: FeedHistoryData = serde_json::from_str(&raw_t4).unwrap();
        assert!(on_disk_t4.snapshots.contains_key("222"));

        let t5 = t4 + 1_000;
        let fresh_t5 = history3
            .record(
                &[make_prof(
                    "222",
                    "https://x/b2.jpg",
                    "https://x/c1.jpg",
                    "Moi",
                    "Binh",
                )],
                t5,
            )
            .await;
        assert_eq!(fresh_t5.len(), 1);
        assert_eq!(fresh_t5[0].kind, "status");
    }

    #[tokio::test]
    async fn profile_history_flushes_deferred_seen_ms_after_5_min_without_expired_events() {
        let root = Fixture::new();
        let history = FeedHistory::new(&root.0);
        let t0 = 1_764_000_000_000_i64;
        let make_prof = |uid: &str, avatar: &str, cover: &str, status: &str, name: &str| {
            SocialUserProfile::from_json(
                uid,
                &json!({
                    "userId": uid,
                    "displayName": name,
                    "avatar": avatar,
                    "cover": cover,
                    "status": status
                }),
            )
            .unwrap()
        };

        assert!(
            history
                .record(
                    &[make_prof(
                        "222",
                        "https://x/b1.jpg",
                        "https://x/c1.jpg",
                        "Ban dau",
                        "Binh",
                    )],
                    t0,
                )
                .await
                .is_empty()
        );
        let raw_t0 = std::fs::read_to_string(root.0.join(FEED_HISTORY_FILE)).unwrap();
        let on_disk_t0: FeedHistoryData = serde_json::from_str(&raw_t0).unwrap();
        assert_eq!(on_disk_t0.snapshots["222"].seen_ms, t0);
        assert!(on_disk_t0.changes.is_empty());

        let t1 = t0 + 60_000;
        assert!(
            history
                .record(
                    &[make_prof(
                        "222",
                        "https://x/b1.jpg",
                        "https://x/c1.jpg",
                        "Ban dau",
                        "Binh",
                    )],
                    t1,
                )
                .await
                .is_empty()
        );
        let raw_t1 = std::fs::read_to_string(root.0.join(FEED_HISTORY_FILE)).unwrap();
        let on_disk_t1: FeedHistoryData = serde_json::from_str(&raw_t1).unwrap();
        assert_eq!(on_disk_t1.snapshots["222"].seen_ms, t0);

        let t2 = t0 + 6 * 60_000;
        assert!(history.record(&[], t2).await.is_empty());
        let raw_t2 = std::fs::read_to_string(root.0.join(FEED_HISTORY_FILE)).unwrap();
        let on_disk_t2: FeedHistoryData = serde_json::from_str(&raw_t2).unwrap();
        assert_eq!(on_disk_t2.snapshots["222"].seen_ms, t1);
        assert!(on_disk_t2.changes.is_empty());

        let history2 = FeedHistory::new(&root.0);
        let t3 = t0 + 180_i64 * 24 * 3600 * 1000 + 30_000;
        assert!(
            history2
                .record(
                    &[make_prof(
                        "333",
                        "https://x/d1.jpg",
                        "https://x/e1.jpg",
                        "Chao",
                        "Chi",
                    )],
                    t3,
                )
                .await
                .is_empty()
        );
        let raw_t3 = std::fs::read_to_string(root.0.join(FEED_HISTORY_FILE)).unwrap();
        let on_disk_t3: FeedHistoryData = serde_json::from_str(&raw_t3).unwrap();
        assert!(on_disk_t3.snapshots.contains_key("222"));

        let t4 = t3 + 1_000;
        let fresh = history2
            .record(
                &[make_prof(
                    "222",
                    "https://x/b1.jpg",
                    "https://x/c1.jpg",
                    "Moi",
                    "Binh",
                )],
                t4,
            )
            .await;
        assert_eq!(fresh.len(), 1);
        assert_eq!(fresh[0].kind, "status");
    }

    #[tokio::test]
    async fn feed_items_label_last_action_time_as_account_activity_for_my_album_and_profile_activity() {
        let old_last_action_ms = ((crate::auth::now() * 1000.0) as u64)
            .saturating_sub(100_u64 * 24 * 3600 * 1000);
        let fake = FakeZalo::spawn(
            Router::new()
                .route(
                    "/api/social/friend/getfriends",
                    get(|| async {
                        envelope(json!({
                            "friends": [
                                {"userId": "435550501", "displayName": "Nguyễn Thành"},
                                {"userId": "435550502", "displayName": "Lê Hoa"}
                            ]
                        }))
                    }),
                )
                .route(
                    "/api/group/getlg/v4",
                    get(|| async { envelope(json!({"gridVerMap": {}})) }),
                )
                .route(
                    "/api/social/profile/me-v2",
                    get(move || async move {
                        envelope(json!({
                            "displayName": "Tài khoản của tôi",
                            "avatar": "https://s120.ava.talk.zdn.vn/me.jpg",
                            "lastActionTime": old_last_action_ms
                        }))
                    }),
                )
                .route(
                    "/api/social/avatar-list",
                    get(|| async {
                        envelope(json!({
                            "photos": [
                                {
                                    "photoId": "p1",
                                    "url": "https://s120.ava.talk.zdn.vn/album1.jpg",
                                    "thumbnail": "https://s120.ava.talk.zdn.vn/album1_thumb.jpg",
                                    "width": 640,
                                    "height": 640
                                }
                            ]
                        }))
                    }),
                )
                .route(
                    "/api/social/friend/getprofiles/v2",
                    post(move || async move {
                        envelope(json!({
                            "changed_profiles": {
                                "435550501": {
                                    "displayName": "Nguyễn Thành",
                                    "avatar": "https://s120.ava.talk.zdn.vn/a.jpg",
                                    "status": "Hoạt động cũ 100 ngày",
                                    "isFr": 1,
                                    "lastActionTime": old_last_action_ms
                                },
                                "435550502": {
                                    "displayName": "Lê Hoa",
                                    "avatar": "https://s120.ava.talk.zdn.vn/b.jpg",
                                    "status": "Không có lastActionTime",
                                    "isFr": 1
                                }
                            }
                        }))
                    }),
                ),
        )
        .await;

        let root = Fixture::new();
        write_private_atomic(
            &root.0.join("session.json"),
            &serde_json::to_vec(&json!({
                "zpw_sek": "fake-cookie",
                "uid": "999999",
                "client": "pc",
                "device_id": "fake-device",
                "zpw_enk": TEST_KEY
            }))
            .unwrap(),
        )
        .unwrap();

        let app = router_with_endpoints(
            root.config(&[("ZALO_PC_WS", "0")]).unwrap(),
            ZaloEndpoints::loopback(fake.addr),
        );
        let cookie = login_ok(&app).await;

        let (code, _, body) = send(&app, "GET", "/api/feed", &cookie, "").await;
        assert_eq!(code, 200);
        let items = body["items"].as_array().unwrap();

        let my_album = items
            .iter()
            .find(|it| it["feed_id"] == "my_album_999999")
            .expect("phải có my_album_999999");
        assert_eq!(my_album["time_source"], "account_last_action");
        assert!(
            my_album["time_label"]
                .as_str()
                .unwrap()
                .starts_with("Hoạt động tài khoản gần nhất: ")
        );
        assert_eq!(my_album["last_action_time_ms"], old_last_action_ms as i64);
        assert!(
            my_album["observed_at_ms"].as_i64().unwrap()
                > my_album["last_action_time_ms"].as_i64().unwrap()
        );

        let friend_with_ts = items
            .iter()
            .find(|it| it["feed_id"] == "profile_activity_435550501")
            .expect("phải có profile_activity_435550501");
        assert_eq!(friend_with_ts["time_source"], "account_last_action");
        assert!(
            friend_with_ts["time_label"]
                .as_str()
                .unwrap()
                .starts_with("Hoạt động tài khoản gần nhất: ")
        );
        assert_eq!(friend_with_ts["last_action_time_ms"], old_last_action_ms as i64);
        assert!(
            friend_with_ts["observed_at_ms"].as_i64().unwrap()
                > friend_with_ts["last_action_time_ms"].as_i64().unwrap()
        );

        let friend_observed = items
            .iter()
            .find(|it| it["feed_id"] == "profile_activity_435550502")
            .expect("phải có profile_activity_435550502");
        assert_eq!(friend_observed["time_source"], "observed");
        assert!(
            friend_observed["time_label"]
                .as_str()
                .unwrap()
                .starts_with("Quan sát lúc: ")
        );
        assert!(friend_observed["observed_at_ms"].as_i64().unwrap() > 0);
        assert!(friend_observed.get("last_action_time_ms").is_none());
    }

    #[tokio::test]
    async fn profile_history_missing_name_then_fill_then_missing_does_not_emit_fake_rename() {
        let root = Fixture::new();
        let history = FeedHistory::new(&root.0);
        let t0 = 1_764_000_000_000_i64;

        let p_missing_1 = SocialUserProfile::from_json("222", &json!({"userId": "222"})).unwrap();
        assert_eq!(p_missing_1.display_name, "");
        assert_eq!(p_missing_1.display_label(), "222");
        assert!(history.record(&[p_missing_1], t0).await.is_empty());

        let t1 = t0 + 1_000;
        let p_named = SocialUserProfile::from_json(
            "222",
            &json!({"userId": "222", "displayName": "Bình"}),
        )
        .unwrap();
        assert!(history.record(&[p_named], t1).await.is_empty());

        let t2 = t1 + 1_000;
        let p_missing_2 = SocialUserProfile::from_json("222", &json!({"userId": "222"})).unwrap();
        assert!(history.record(&[p_missing_2], t2).await.is_empty());
        assert!(history.changes().is_empty());

        let raw_t2 = std::fs::read_to_string(root.0.join(FEED_HISTORY_FILE)).unwrap();
        let on_disk_t2: FeedHistoryData = serde_json::from_str(&raw_t2).unwrap();
        assert_eq!(on_disk_t2.snapshots["222"].display_name, "Bình");

        let reopened = FeedHistory::new(&root.0);
        let t3 = t2 + 1_000;
        let p_renamed = SocialUserProfile::from_json(
            "222",
            &json!({"userId": "222", "displayName": "Bình Mới"}),
        )
        .unwrap();
        let fresh = reopened.record(&[p_renamed], t3).await;
        assert_eq!(fresh.len(), 1);
        assert_eq!(fresh[0].kind, "display_name");
        assert_eq!(fresh[0].old_value, "Bình");
        assert_eq!(fresh[0].new_value, "Bình Mới");
    }

    #[tokio::test]
    async fn profile_history_auto_flushes_dirty_seen_ms_after_debounce_without_new_record() {
        let root = Fixture::new();
        let history = FeedHistory::with_seen_debounce(&root.0, Duration::from_millis(50));
        let t0 = 1_764_000_000_000_i64;
        let make_prof = |uid: &str, avatar: &str, cover: &str, status: &str, name: &str| {
            SocialUserProfile::from_json(
                uid,
                &json!({
                    "userId": uid,
                    "displayName": name,
                    "avatar": avatar,
                    "cover": cover,
                    "status": status
                }),
            )
            .unwrap()
        };

        assert!(
            history
                .record(
                    &[make_prof(
                        "222",
                        "https://x/b1.jpg",
                        "https://x/c1.jpg",
                        "Ban dau",
                        "Binh",
                    )],
                    t0,
                )
                .await
                .is_empty()
        );
        let raw_t0 = std::fs::read_to_string(root.0.join(FEED_HISTORY_FILE)).unwrap();
        let on_disk_t0: FeedHistoryData = serde_json::from_str(&raw_t0).unwrap();
        assert_eq!(on_disk_t0.snapshots["222"].seen_ms, t0);

        let t1 = t0 + 10;
        assert!(
            history
                .record(
                    &[make_prof(
                        "222",
                        "https://x/b1.jpg",
                        "https://x/c1.jpg",
                        "Ban dau",
                        "Binh",
                    )],
                    t1,
                )
                .await
                .is_empty()
        );
        let raw_t1 = std::fs::read_to_string(root.0.join(FEED_HISTORY_FILE)).unwrap();
        let on_disk_t1: FeedHistoryData = serde_json::from_str(&raw_t1).unwrap();
        assert_eq!(on_disk_t1.snapshots["222"].seen_ms, t0);

        let deadline = Instant::now() + Duration::from_secs(2);
        let mut flushed = false;
        while Instant::now() < deadline {
            if let Ok(raw) = std::fs::read_to_string(root.0.join(FEED_HISTORY_FILE)) {
                if let Ok(on_disk) = serde_json::from_str::<FeedHistoryData>(&raw) {
                    if on_disk.snapshots.get("222").map(|s| s.seen_ms) == Some(t1) {
                        flushed = true;
                        break;
                    }
                }
            }
            tokio::time::sleep(Duration::from_millis(15)).await;
        }
        assert!(flushed, "seen_ms phải tự ghi nền về đĩa sau debounce");

        let reopened = FeedHistory::new(&root.0);
        let reopened_seen_ms = reopened
            .inner
            .state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .data
            .snapshots
            .get("222")
            .map(|s| s.seen_ms);
        assert_eq!(reopened_seen_ms, Some(t1));
    }

    #[tokio::test]
    async fn legacy_feed_history_change_without_time_source_uses_neutral_label_not_observed() {
        let now_ms = (crate::auth::now() * 1000.0) as i64;
        let legacy_at_ms = now_ms - 30_i64 * 24 * 3600 * 1000;
        let last_action_ms = legacy_at_ms as u64;

        let fake = FakeZalo::spawn(
            Router::new()
                .route(
                    "/api/social/friend/getfriends",
                    get(|| async {
                        envelope(json!({
                            "friends": [
                                {"userId": "435550501", "displayName": "Nguyễn Thành"}
                            ]
                        }))
                    }),
                )
                .route(
                    "/api/group/getlg/v4",
                    get(|| async { envelope(json!({"gridVerMap": {}})) }),
                )
                .route(
                    "/api/social/profile/me-v2",
                    get(|| async { envelope(json!({"displayName": "Tôi"})) }),
                )
                .route(
                    "/api/social/avatar-list",
                    get(|| async { envelope(json!({"photos": []})) }),
                )
                .route(
                    "/api/social/friend/getprofiles/v2",
                    post(move || async move {
                        envelope(json!({
                            "changed_profiles": {
                                "435550501": {
                                    "userId": "435550501",
                                    "displayName": "Nguyễn Thành",
                                    "status": "Moi",
                                    "isFr": 1,
                                    "lastActionTime": last_action_ms
                                }
                            }
                        }))
                    }),
                ),
        )
        .await;

        let root = Fixture::new();
        write_private_atomic(
            &root.0.join("session.json"),
            &serde_json::to_vec(&json!({
                "zpw_sek": "fake-cookie",
                "uid": "999999",
                "client": "pc",
                "device_id": "fake-device",
                "zpw_enk": TEST_KEY
            }))
            .unwrap(),
        )
        .unwrap();
        write_private_atomic(
            &root.0.join(FEED_HISTORY_FILE),
            &serde_json::to_vec(&json!({
                "snapshots": {
                    "435550501": {
                        "avatar_url": "",
                        "cover_url": "",
                        "status": "Cu",
                        "display_name": "Nguyễn Thành",
                        "seen_ms": legacy_at_ms
                    }
                },
                "changes": [
                    {
                        "uid": "435550501",
                        "display_name": "Nguyễn Thành",
                        "kind": "status",
                        "old_value": "Rat cu",
                        "new_value": "Cu",
                        "at_ms": legacy_at_ms
                    }
                ]
            }))
            .unwrap(),
        )
        .unwrap();

        let app = router_with_endpoints(
            root.config(&[("ZALO_PC_WS", "0")]).unwrap(),
            ZaloEndpoints::loopback(fake.addr),
        );
        let cookie = login_ok(&app).await;

        let (code, _, body) = send(&app, "GET", "/api/feed", &cookie, "").await;
        assert_eq!(code, 200);
        let items = body["items"].as_array().unwrap();

        let legacy_item = items
            .iter()
            .find(|it| it["kind"] == "profile_change" && it["content"] == "Cu")
            .expect("phải có profile_change cũ");
        assert!(legacy_item.get("time_source").is_none());
        assert!(legacy_item.get("observed_at_ms").is_none());
        let legacy_label = legacy_item["time_label"].as_str().unwrap();
        assert!(legacy_label.starts_with("Mốc thời gian đã lưu: "));
        assert!(!legacy_label.contains("Quan sát"));

        let new_item = items
            .iter()
            .find(|it| it["kind"] == "profile_change" && it["content"] == "Moi")
            .expect("phải có profile_change mới");
        let new_at_ms = new_item["timestamp_ms"].as_i64().unwrap();
        assert_eq!(new_item["time_source"], "observed");
        assert_eq!(new_item["observed_at_ms"], new_at_ms);
        assert!(
            new_item["time_label"]
                .as_str()
                .unwrap()
                .starts_with("Quan sát thay đổi lúc: ")
        );
    }

    #[tokio::test]
    async fn feed_api_persists_avatar_from_unchanged_profiles_and_detects_next_change_after_restart() {
        let step = Arc::new(AtomicUsize::new(0));
        let fake = FakeZalo::spawn(
            Router::new()
                .route(
                    "/api/social/friend/getfriends",
                    get(|| async {
                        envelope(json!({
                            "friends": [
                                {"userId": "222", "displayName": "Binh"}
                            ]
                        }))
                    }),
                )
                .route(
                    "/api/group/getlg/v4",
                    get(|| async { envelope(json!({"gridVerMap": {}})) }),
                )
                .route(
                    "/api/social/profile/me-v2",
                    get(|| async { envelope(json!({"displayName": "Tôi"})) }),
                )
                .route(
                    "/api/social/avatar-list",
                    get(|| async { envelope(json!({"photos": []})) }),
                )
                .route(
                    "/api/social/friend/getprofiles/v2",
                    post({
                        let step = step.clone();
                        move || {
                            let step = step.clone();
                            async move {
                                match step.fetch_add(1, Ordering::SeqCst) {
                                    0 => envelope(json!({
                                        "changed_profiles": {
                                            "222": {
                                                "userId": "222",
                                                "displayName": "Binh"
                                            }
                                        }
                                    })),
                                    1 => envelope(json!({
                                        "changed_profiles": {},
                                        "unchanged_profiles": {
                                            "222": {
                                                "avatar": "https://s120.ava.talk.zdn.vn/a.jpg"
                                            }
                                        }
                                    })),
                                    _ => envelope(json!({
                                        "changed_profiles": {},
                                        "unchanged_profiles": {
                                            "222": {
                                                "avatar": "https://s120.ava.talk.zdn.vn/b.jpg"
                                            }
                                        }
                                    })),
                                }
                            }
                        }
                    }),
                ),
        )
        .await;

        let root = Fixture::new();
        write_private_atomic(
            &root.0.join("session.json"),
            &serde_json::to_vec(&json!({
                "zpw_sek": "fake-cookie",
                "uid": "999999",
                "client": "pc",
                "device_id": "fake-device",
                "zpw_enk": TEST_KEY
            }))
            .unwrap(),
        )
        .unwrap();

        let app1 = router_with_endpoints(
            root.config(&[("ZALO_PC_WS", "0")]).unwrap(),
            ZaloEndpoints::loopback(fake.addr),
        );
        let cookie1 = login_ok(&app1).await;

        let (code1, _, _) = send(&app1, "GET", "/api/feed", &cookie1, "").await;
        assert_eq!(code1, 200);

        let (code2, _, _) = send(&app1, "GET", "/api/feed?force=1", &cookie1, "").await;
        assert_eq!(code2, 200);

        let raw = std::fs::read_to_string(root.0.join(FEED_HISTORY_FILE)).unwrap();
        let on_disk: FeedHistoryData = serde_json::from_str(&raw).unwrap();
        assert_eq!(
            on_disk.snapshots["222"].avatar_url,
            "https://s120.ava.talk.zdn.vn/a.jpg"
        );
        assert!(on_disk.changes.is_empty());

        drop(app1);

        let app2 = router_with_endpoints(
            root.config(&[("ZALO_PC_WS", "0")]).unwrap(),
            ZaloEndpoints::loopback(fake.addr),
        );
        let cookie2 = login_ok(&app2).await;

        let (code3, _, body3) = send(&app2, "GET", "/api/feed", &cookie2, "").await;
        assert_eq!(code3, 200);

        let changes = body3["changes"].as_array().unwrap();
        assert_eq!(changes.len(), 1);
        assert_eq!(changes[0]["uid"], "222");
        assert_eq!(changes[0]["kind"], "avatar");
        assert_eq!(changes[0]["old_value"], "https://s120.ava.talk.zdn.vn/a.jpg");
        assert_eq!(changes[0]["new_value"], "https://s120.ava.talk.zdn.vn/b.jpg");

        let change_items: Vec<&Value> = body3["items"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|it| it["kind"] == "profile_change")
            .collect();
        assert_eq!(change_items.len(), 1);
        assert_eq!(
            change_items[0]["media_list"][0]["url"],
            proxy_image_url("https://s120.ava.talk.zdn.vn/b.jpg")
        );
    }

    #[tokio::test]
    async fn versioned_profile_keys_without_user_id_share_single_snapshot_and_emit_change() {
        let root = Fixture::new();
        let history = FeedHistory::new(&root.0);
        let t0 = 1_764_000_000_000_i64;
        let t1 = t0 + 1_000;

        let mut p1 = Vec::new();
        let mut seen1 = HashSet::new();
        parse_profiles_response(
            &json!({"changed_profiles": {"222_4": {"avatar": "https://x/a.jpg"}}}),
            &mut seen1,
            &mut p1,
        );
        assert_eq!(p1.len(), 1);
        assert_eq!(p1[0].uid, "222");
        assert!(history.record(&p1, t0).await.is_empty());

        let mut p2 = Vec::new();
        let mut seen2 = HashSet::new();
        parse_profiles_response(
            &json!({"changed_profiles": {"222_5": {"avatar": "https://x/b.jpg"}}}),
            &mut seen2,
            &mut p2,
        );
        assert_eq!(p2.len(), 1);
        assert_eq!(p2[0].uid, "222");
        let fresh = history.record(&p2, t1).await;
        assert_eq!(fresh.len(), 1);
        assert_eq!(fresh[0].uid, "222");
        assert_eq!(fresh[0].kind, "avatar");
        assert_eq!(fresh[0].old_value, "https://x/a.jpg");
        assert_eq!(fresh[0].new_value, "https://x/b.jpg");

        let raw = std::fs::read_to_string(root.0.join(FEED_HISTORY_FILE)).unwrap();
        let on_disk: FeedHistoryData = serde_json::from_str(&raw).unwrap();
        assert_eq!(on_disk.snapshots.len(), 1);
        assert!(on_disk.snapshots.contains_key("222"));
        assert!(!on_disk.snapshots.contains_key("222_4"));
        assert!(!on_disk.snapshots.contains_key("222_5"));
        assert_eq!(on_disk.snapshots["222"].avatar_url, "https://x/b.jpg");
    }

    #[tokio::test]
    async fn legacy_snapshot_with_uid_fallback_display_name_does_not_emit_fake_rename_on_upgrade() {
        let root = Fixture::new();
        let t0 = 1_764_000_000_000_i64;
        write_private_atomic(
            &root.0.join(FEED_HISTORY_FILE),
            &serde_json::to_vec(&json!({
                "snapshots": {
                    "222": {
                        "avatar_url": "https://x/a.jpg",
                        "cover_url": "",
                        "status": "",
                        "display_name": "222",
                        "seen_ms": t0
                    }
                },
                "changes": []
            }))
            .unwrap(),
        )
        .unwrap();

        let history = FeedHistory::new(&root.0);
        let t1 = t0 + 1_000;
        let p_named = SocialUserProfile::from_json(
            "222",
            &json!({"userId": "222", "displayName": "Bình", "avatar": "https://x/a.jpg"}),
        )
        .unwrap();
        let fresh1 = history.record(&[p_named], t1).await;
        assert!(fresh1.is_empty());
        assert!(history.changes().is_empty());

        let raw = std::fs::read_to_string(root.0.join(FEED_HISTORY_FILE)).unwrap();
        let on_disk: FeedHistoryData = serde_json::from_str(&raw).unwrap();
        assert_eq!(on_disk.snapshots["222"].display_name, "Bình");

        let t2 = t1 + 1_000;
        let p_renamed = SocialUserProfile::from_json(
            "222",
            &json!({"userId": "222", "displayName": "Bình Mới", "avatar": "https://x/a.jpg"}),
        )
        .unwrap();
        let fresh2 = history.record(&[p_renamed], t2).await;
        assert_eq!(fresh2.len(), 1);
        assert_eq!(fresh2[0].kind, "display_name");
        assert_eq!(fresh2[0].old_value, "Bình");
        assert_eq!(fresh2[0].new_value, "Bình Mới");
    }

    #[tokio::test]
    async fn mobile_feed_fetches_profile_avatars_and_friends_and_caches() {
        let profile_hits = Arc::new(AtomicUsize::new(0));
        let contacts_hits = Arc::new(AtomicUsize::new(0));

        let (sock_port, fake_sock) = spawn_fake_mobile_socket(
            100,
            vec![
                FakeSocketReply::Json(json!({
                    "error_code": 0,
                    "data": {
                        "header": { "hasMore": 0, "lastPhotoId": 888 },
                        "layoutList": [{
                            "content": [
                                {
                                    "photoId": "888",
                                    "thumbUrl": "https://s120.ava.talk.zdn.vn/m_thumb.jxl",
                                    "srcUrl": "https://s120.ava.talk.zdn.vn/m_full.jxl",
                                    "width": 640,
                                    "height": 640
                                }
                            ]
                        }]
                    }
                })),
                FakeSocketReply::Json(json!({
                    "error_code": 0,
                    "data": {
                        "201": {
                            "userId": "201",
                            "displayName": "Bạn Di Động",
                            "avatar": "https://s120.ava.talk.zdn.vn/f201.jpg",
                            "cover": "https://s120.ava.talk.zdn.vn/c201.jpg",
                            "status": "Cà phê sáng",
                            "lastActionTime": 1_762_958_500_000_u64
                        }
                    }
                })),
                FakeSocketReply::Json(json!({
                    "error_code": 0,
                    "data": {
                        "header": { "hasMore": 0, "lastPhotoId": 888 },
                        "layoutList": [{
                            "content": [
                                {
                                    "photoId": "888",
                                    "thumbUrl": "https://s120.ava.talk.zdn.vn/m_thumb.jxl",
                                    "srcUrl": "https://s120.ava.talk.zdn.vn/m_full.jxl",
                                    "width": 640,
                                    "height": 640
                                }
                            ]
                        }]
                    }
                })),
                FakeSocketReply::Json(json!({
                    "error_code": 0,
                    "data": {
                        "201": {
                            "userId": "201",
                            "displayName": "Bạn Di Động",
                            "avatar": "https://s120.ava.talk.zdn.vn/f201.jpg",
                            "cover": "https://s120.ava.talk.zdn.vn/c201.jpg",
                            "status": "Cà phê sáng",
                            "lastActionTime": 1_762_958_500_000_u64
                        }
                    }
                })),
            ],
        )
        .await;

        let base_session = session_with_fake_socket_and_http(100, sock_port, None, &[]);
        let (fake_http, _http_calls) = spawn_fake_mobile_http(&base_session.zcid, {
            let profile_hits = profile_hits.clone();
            let contacts_hits = contacts_hits.clone();
            move |path: &str, _query: &BTreeMap<String, String>, _post: &Value| match path {
                "/api/contact/getProfile" => {
                    profile_hits.fetch_add(1, Ordering::Relaxed);
                    (
                        StatusCode::OK,
                        json!({
                            "error_code": 0,
                            "data": {
                                "profile": {
                                    "userId": "100",
                                    "displayName": "Tôi Mobile",
                                    "avatar": "https://s120.ava.talk.zdn.vn/me_mob.jxl",
                                    "status": "Đang dùng điện thoại",
                                    "lastActionTime": 1_762_958_400_000_u64
                                }
                            }
                        }),
                    )
                }
                "/api/friend/loginfriend" => {
                    contacts_hits.fetch_add(1, Ordering::Relaxed);
                    (
                        StatusCode::OK,
                        json!({
                            "error_code": 0,
                            "data": {
                                "friends": [
                                    { "userId": "201", "displayName": "" }
                                ]
                            }
                        }),
                    )
                }
                "/group/list" => (
                    StatusCode::OK,
                    json!({
                        "error_code": 0,
                        "data": {
                            "groups": [],
                            "hasMoreList": false
                        }
                    }),
                ),
                other => panic!("unexpected mobile HTTP path: {other}"),
            }
        })
        .await;

        let http_base = format!("http://{}", fake_http.addr);
        let session = session_with_fake_socket_and_http(100, sock_port, Some(&http_base), &["friend"]);

        let root = Fixture::new();
        seed_mobile_account(&root, session);
        let app = router(root.config(&[("ZALO_PC_WS", "0")]).unwrap());
        let cookie = login_ok(&app).await;

        let (code, _, body) = send(&app, "GET", "/api/feed", &cookie, "").await;
        assert_eq!(code, 200, "{body}");
        assert_eq!(body["ok"], true);
        assert_eq!(body["cached"], false);
        assert_eq!(body["stale"], false);
        assert_eq!(body["my_uid"], "100");
        assert_eq!(body["profiles_count"], 2);
        assert_eq!(
            body["note"],
            "Tổng hợp hoạt động hồ sơ mạng xã hội bạn bè và kho ảnh đại diện qua giao thức Điện thoại."
        );

        let my_avatars = body["my_avatars"].as_array().unwrap();
        assert_eq!(my_avatars.len(), 1);
        assert_eq!(
            my_avatars[0]["url"],
            proxy_image_url("https://s120.ava.talk.zdn.vn/m_full.jpg")
        );
        assert_eq!(
            my_avatars[0]["thumbnail"],
            proxy_image_url("https://s120.ava.talk.zdn.vn/m_thumb.jpg")
        );

        let items = body["items"].as_array().unwrap();
        assert_eq!(items.len(), 2);
        assert_eq!(items[0]["feed_id"], "profile_activity_201");
        assert_eq!(items[0]["kind"], "profile_activity");
        assert_eq!(items[0]["is_self"], false);
        assert_eq!(items[0]["author"]["display_name"], "Bạn Di Động");
        assert_eq!(items[0]["content"], "Cà phê sáng");
        assert_eq!(items[0]["status_badge"], "Tiểu sử & Ảnh bìa");
        assert_eq!(
            items[0]["media_list"][0]["url"],
            proxy_image_url("https://s120.ava.talk.zdn.vn/c201.jpg")
        );
        assert_eq!(items[1]["feed_id"], "my_album_100");
        assert_eq!(items[1]["kind"], "my_album");
        assert_eq!(items[1]["is_self"], true);
        assert_eq!(items[1]["author"]["display_name"], "Tôi Mobile");
        assert_eq!(
            items[1]["author"]["avatar_url"],
            proxy_image_url("https://s120.ava.talk.zdn.vn/me_mob.jpg")
        );
        assert_eq!(items[1]["content"], "Đang dùng điện thoại");

        assert_eq!(profile_hits.load(Ordering::Relaxed), 1);
        assert_eq!(contacts_hits.load(Ordering::Relaxed), 1);

        let (code2, _, body2) = send(&app, "GET", "/api/feed", &cookie, "").await;
        assert_eq!(code2, 200);
        assert_eq!(body2["cached"], true);
        assert_eq!(body2["stale"], false);
        assert_eq!(profile_hits.load(Ordering::Relaxed), 1);
        assert_eq!(contacts_hits.load(Ordering::Relaxed), 1);

        let (code3, _, body3) = send(&app, "GET", "/api/feed?force=1", &cookie, "").await;
        assert_eq!(code3, 200, "{body3}");
        assert_eq!(body3["cached"], false);
        assert_eq!(body3["stale"], false);
        assert_eq!(body3["items"].as_array().unwrap().len(), 2);
        assert_eq!(body3["items"][0]["feed_id"], "profile_activity_201");
        assert_eq!(body3["items"][0]["content"], "Cà phê sáng");
        assert_eq!(profile_hits.load(Ordering::Relaxed), 2);
        assert_eq!(contacts_hits.load(Ordering::Relaxed), 1);

        let (logout_code, _, logout_body) =
            send(&app, "POST", "/api/mobile/logout", &cookie, "{}").await;
        assert_eq!(logout_code, 200, "{logout_body}");
        tokio::time::timeout(Duration::from_secs(5), fake_sock.peer)
            .await
            .unwrap()
            .unwrap();

        let recorded = fake_sock.recorded.lock().unwrap();
        assert_eq!(recorded.len(), 4);
        assert_eq!(recorded[0].cmd, CMD_AVATAR_LIST);
        assert_eq!(recorded[0].sub_cmd, SUBCMD_AVATAR_LIST);
        assert_eq!(recorded[1].cmd, CMD_BATCH_PROFILES);
        assert_eq!(recorded[1].sub_cmd, SUBCMD_BATCH_PROFILES);
        assert_eq!(recorded[2].cmd, CMD_AVATAR_LIST);
        assert_eq!(recorded[2].sub_cmd, SUBCMD_AVATAR_LIST);
        assert_eq!(recorded[3].cmd, CMD_BATCH_PROFILES);
        assert_eq!(recorded[3].sub_cmd, SUBCMD_BATCH_PROFILES);
    }

    #[tokio::test]
    async fn mobile_feed_auth_gates_and_image_proxy() {
        const JPG_BYTES: &[u8] = b"\xff\xd8\xff\xe0mobile-jpg";
        const PNG_BYTES: &[u8] = b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR\0\0\0\x01\0\0\0\x01";

        let img_uri = "/api/feed/image?url=https%3A%2F%2Fs120.ava.talk.zdn.vn%2Fa.jpg";
        let root_expired = Fixture::new();
        let mut expired = sample_mobile_session(100);
        expired.expired_code = Some(102);
        expired.expired_reason = Some("expired".into());
        seed_mobile_account(&root_expired, expired);

        let app_expired = router(root_expired.config(&[("ZALO_PC_WS", "0")]).unwrap());
        let (c, _, b) = send(&app_expired, "GET", "/api/feed", "", "").await;
        assert_eq!((c, b), (401, json!({"error": "chua_dang_nhap_app"})));
        let (c, _, b) = send(&app_expired, "GET", img_uri, "", "").await;
        assert_eq!((c, b), (401, json!({"error": "chua_dang_nhap_app"})));

        let cookie_expired = login_ok(&app_expired).await;
        let (c, _, b) = send(&app_expired, "GET", "/api/feed", &cookie_expired, "").await;
        assert_eq!((c, b), (401, json!({"error": "chua_dang_nhap"})));
        let (c, _, b) = send(&app_expired, "GET", img_uri, &cookie_expired, "").await;
        assert_eq!((c, b), (401, json!({"error": "chua_dang_nhap"})));

        let fake = FakeZalo::spawn(
            Router::new()
                .route(
                    "/a.jpg",
                    get(|headers: HeaderMap| async move {
                        assert_eq!(headers[header::COOKIE], "session_key=sk_isolated_secret");
                        ([(header::CONTENT_TYPE, "image/jpeg")], JPG_BYTES).into_response()
                    }),
                )
                .route(
                    "/octet.png",
                    get(|| async {
                        ([(header::CONTENT_TYPE, "application/octet-stream")], PNG_BYTES)
                            .into_response()
                    }),
                )
                .route(
                    "/bad.svg",
                    get(|| async {
                        ([(header::CONTENT_TYPE, "image/svg+xml")], "<svg></svg>").into_response()
                    }),
                ),
        )
        .await;

        let root = Fixture::new();
        seed_mobile_account(&root, sample_mobile_session(100));
        let app = router_with_endpoints(
            root.config(&[("ZALO_PC_WS", "0")]).unwrap(),
            ZaloEndpoints::loopback(fake.addr),
        );
        let cookie = login_ok(&app).await;

        let jpg_uri = proxy_image_url(&format!("http://{}/a.jpg", fake.addr));
        assert_eq!(get_bytes(&app, &jpg_uri, "").await.0, StatusCode::UNAUTHORIZED);

        let (code, _, body) = send(&app, "GET", "/api/feed/image?url=", &cookie, "").await;
        assert_eq!((code, body), (400, json!({"error": "thieu_url"})));

        let foreign_uri = proxy_image_url("https://example.invalid/a.jpg");
        assert_eq!(send(&app, "GET", &foreign_uri, &cookie, "").await.0, 403);

        let svg_uri = proxy_image_url(&format!("http://{}/bad.svg", fake.addr));
        let (code, _, body) = send(&app, "GET", &svg_uri, &cookie, "").await;
        assert_eq!((code, body), (415, json!({"error": "khong_phai_anh"})));

        let (status, headers, data) = get_bytes(&app, &jpg_uri, &cookie).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(headers[header::CONTENT_TYPE], "image/jpeg");
        assert_eq!(headers[header::CONTENT_DISPOSITION], "inline");
        assert_eq!(headers[header::X_CONTENT_TYPE_OPTIONS], "nosniff");
        assert_eq!(headers[header::REFERRER_POLICY], "no-referrer");
        assert_eq!(headers[header::CACHE_CONTROL], "private, max-age=3600");
        assert_eq!(data.as_ref(), JPG_BYTES);

        let png_uri = proxy_image_url(&format!("http://{}/octet.png", fake.addr));
        let (status, headers, data) = get_bytes(&app, &png_uri, &cookie).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(headers[header::CONTENT_TYPE], "image/png");
        assert_eq!(data.as_ref(), PNG_BYTES);
    }

    #[tokio::test]
    async fn mobile_feed_falls_back_to_session_profile_when_user_info_fails() {
        let (sock_port, fake_sock) = spawn_fake_mobile_socket(
            100,
            vec![
                FakeSocketReply::Json(json!({
                    "error_code": -1,
                    "error_message": "fail"
                })),
                FakeSocketReply::Json(json!({
                    "error_code": 0,
                    "data": {
                        "photos": [
                            {
                                "photoId": "p1",
                                "url": "https://s120.ava.talk.zdn.vn/m1.jpg",
                                "thumbnail": "https://s120.ava.talk.zdn.vn/m1_t.jpg",
                                "width": 320,
                                "height": 320
                            }
                        ]
                    }
                })),
            ],
        )
        .await;

        let base_session = session_with_fake_socket_and_http(100, sock_port, None, &[]);
        let (fake_http, _calls) = spawn_fake_mobile_http(
            &base_session.zcid,
            |path: &str, _query: &BTreeMap<String, String>, _post: &Value| match path {
                "/api/contact/getProfile" => (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    json!({"error_code": 500, "error_message": "upstream error"}),
                ),
                "/api/friend/loginfriend" => (
                    StatusCode::OK,
                    json!({"error_code": 0, "data": {"friends": []}}),
                ),
                "/group/list" => (
                    StatusCode::OK,
                    json!({"error_code": 0, "data": {"groups": [], "hasMoreList": false}}),
                ),
                other => panic!("unexpected mobile HTTP path: {other}"),
            },
        )
        .await;

        let http_base = format!("http://{}", fake_http.addr);
        let session = session_with_fake_socket_and_http(100, sock_port, Some(&http_base), &["friend"]);

        let root = Fixture::new();
        seed_mobile_account(&root, session);
        let app = router(root.config(&[("ZALO_PC_WS", "0")]).unwrap());
        let cookie = login_ok(&app).await;

        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                let st = send(&app, "GET", "/api/mobile/status?account=100", &cookie, "")
                    .await
                    .2;
                if st["connected"] == true {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();

        let (code, _, body) = send(&app, "GET", "/api/feed", &cookie, "").await;
        assert_eq!(code, 200, "{body}");
        let items = body["items"].as_array().unwrap();
        assert_eq!(items.len(), 1);
        assert_eq!(items[0]["feed_id"], "my_album_100");
        assert_eq!(items[0]["author"]["display_name"], "Account Two");

        let (logout_code, _, logout_body) =
            send(&app, "POST", "/api/mobile/logout", &cookie, "{}").await;
        assert_eq!(logout_code, 200, "{logout_body}");
        tokio::time::timeout(Duration::from_secs(5), fake_sock.peer)
            .await
            .unwrap()
            .unwrap();

        let recorded = fake_sock.recorded.lock().unwrap();
        assert_eq!(recorded.len(), 2);
        assert_eq!(recorded[0].cmd, CMD_SINGLE_PROFILE);
        assert_eq!(recorded[0].sub_cmd, SUBCMD_SINGLE_PROFILE);
        assert_eq!(recorded[1].cmd, CMD_AVATAR_LIST);
        assert_eq!(recorded[1].sub_cmd, SUBCMD_AVATAR_LIST);
    }
}
