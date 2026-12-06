//! Native iOS 261002 Timeline ("Nhật ký") binary builders, response parsers, and cmd 600/601 push notifications.

use std::collections::HashSet;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::mobile::{constants::*, login::MobileError};

pub const CMD_TIMELINE_FEED: i16 = 1230;
pub const SUBCMD_TIMELINE_FEED: i8 = 6;
pub const CMD_FEED_DETAIL: i16 = 1232;
pub const SUBCMD_FEED_DETAIL: i8 = 0;
pub const CMD_FEED_COMMENT_LIST: i16 = 191;
pub const SUBCMD_FEED_COMMENT_LIST: i8 = 4;
pub const CMD_FEED_REACTIONS_LIST: i16 = 614;
pub const SUBCMD_FEED_REACTIONS_LIST: i8 = 0;
pub const CMD_FEED_REACTION: i16 = 189;
pub const SUBCMD_FEED_REACTION: i8 = 5;
pub const CMD_FEED_COMMENT: i16 = 188;
pub const SUBCMD_FEED_COMMENT: i8 = 5;
pub const CMD_FEED_POST_TEXT: i16 = 1233;
pub const SUBCMD_FEED_POST_TEXT: i8 = 4;
pub const CMD_FEED_POST_PHOTO: i16 = 1796;
pub const SUBCMD_FEED_POST_PHOTO: i8 = 1;
pub const CMD_FEED_DELETE: i16 = 296;
pub const SUBCMD_FEED_DELETE: i8 = 0;
pub const CMD_NOTIFICATION_ACK: i16 = 601;
pub const SUBCMD_NOTIFICATION_ACK: i8 = 0;

pub const DEFAULT_TIMELINE_RECORD: i32 = 20;
pub const FEED_SOURCE_TIMELINE: i16 = 101;
pub const MAX_COMMENT_UTF8_BYTES: usize = 8_000;
pub const MAX_POST_UTF8_BYTES: usize = 10_000;
const PHOTO_POST_TRACKING_SOURCE: i16 = 40;
const PHOTO_POST_TRACKING_PARAMS: &str = r#"{"btnType":1,"eventType":0}"#;
const MAX_PUSH_BODY_BYTES: usize = 1024 * 1024;
const MAX_PUSH_ENTRIES: usize = 256;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum PostPrivacy {
    Friends = 0,
    #[default]
    OnlyMe = 1,
}

impl PostPrivacy {
    pub fn as_i16(self) -> i16 {
        self as i16
    }

    pub fn from_str_or_default(raw: Option<&str>) -> Self {
        match raw.map(str::trim).map(str::to_ascii_lowercase).as_deref() {
            Some("friends" | "0" | "public") => Self::Friends,
            _ => Self::OnlyMe,
        }
    }

    pub fn from_json_or_default(val: Option<&Value>) -> Self {
        match val {
            Some(Value::String(s)) => Self::from_str_or_default(Some(s)),
            Some(Value::Number(n)) => {
                if n.as_i64() == Some(0) {
                    Self::Friends
                } else {
                    Self::OnlyMe
                }
            }
            _ => Self::OnlyMe,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct TimelineCursor {
    pub page: i32,
    pub last_feed_id: i64,
    pub max_feed_id: i64,
    pub feed_version: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TypofeedInfo {
    pub typo_type: i32,
    pub bg_color: i32,
    pub text_color: i32,
    pub align: i32,
    pub ratio: f64,
    pub type_bg_render: i32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TimelinePhoto {
    pub photo_id: i64,
    pub thumb: String,
    pub origin: String,
    pub width: i32,
    pub height: i32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TimelineVideo {
    pub video_id: String,
    pub media_id: String,
    pub thumb: String,
    pub width: i32,
    pub height: i32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TimelineLink {
    pub title: String,
    pub href: String,
    pub image: String,
    pub source: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TimelineReactionCount {
    pub id: i32,
    pub count: i32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TimelineComment {
    pub cid: i64,
    pub author_uid: i64,
    pub author_name: String,
    pub author_avatar: String,
    pub text: String,
    pub created_at_ms: i64,
    pub reply_to_name: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TimelinePost {
    pub fid: i64,
    pub ftype: i32,
    pub author_uid: i64,
    pub author_name: String,
    pub author_avatar: String,
    pub created_at_ms: i64,
    pub caption: String,
    pub photos: Vec<TimelinePhoto>,
    pub video: Option<TimelineVideo>,
    pub link: Option<TimelineLink>,
    pub typofeed: i32,
    pub typofeed_info: Option<TypofeedInfo>,
    pub has_voice: bool,
    pub voice_url: String,
    pub privacy: Option<i32>,
    pub like_count: i32,
    pub comment_count: i32,
    pub is_liked: bool,
    pub current_reaction_id: i32,
    pub top_reactions: Vec<TimelineReactionCount>,
    pub group_title: String,
    pub latest_comment: Option<TimelineComment>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TimelineFeedPage {
    pub posts: Vec<TimelinePost>,
    pub next_cursor: Option<TimelineCursor>,
    pub has_more: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TimelineCommentsPage {
    pub comments: Vec<TimelineComment>,
    pub total: i32,
    pub next_cursor: i64,
    pub has_more: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TimelineReactor {
    pub uid: i64,
    pub dpn: String,
    pub avt: String,
    pub reaction_id: i32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TimelineReactionsPage {
    pub total_like: i32,
    pub has_more: bool,
    pub last_uid: i64,
    pub list: Vec<TimelineReactor>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TimelineNotification {
    pub id: i64,
    pub notif_type: i32,
    pub op_type: i32,
    pub act_id: i32,
    pub feed_id: i64,
    pub comment_id: i64,
    pub from_uid: i64,
    pub reaction_id: i32,
    pub body: String,
    pub time_label: String,
    pub created_at_ms: i64,
}

// ---------------------------------------------------------------------------
// Binary param builders (Little Endian)
// ---------------------------------------------------------------------------

pub fn build_timeline_feed_params(
    cursor: Option<&TimelineCursor>,
    record: i32,
    device_type: i32,
) -> Vec<u8> {
    let mut out = Vec::with_capacity(52);
    out.push(CLIENT_TYPE_IOS);
    out.extend_from_slice(&CLIENT_VERSION_IOS.to_le_bytes());
    out.extend_from_slice(&device_type.to_le_bytes());
    out.push(0_u8); // main timeline tab
    out.extend_from_slice(&cursor.map_or(0_i32, |c| c.page).to_le_bytes());
    out.extend_from_slice(&record.max(1).to_le_bytes());
    let last = cursor.map_or(0_i64, |c| c.last_feed_id);
    out.extend_from_slice(&last.to_le_bytes());
    out.extend_from_slice(&last.to_le_bytes());
    out.extend_from_slice(&cursor.map_or(0_i64, |c| c.max_feed_id).to_le_bytes());
    out.extend_from_slice(&cursor.map_or(0_i64, |c| c.feed_version).to_le_bytes());
    let load_type: i16 = if cursor.is_none() { 3 } else { 8 };
    out.extend_from_slice(&load_type.to_le_bytes());
    out
}

pub fn build_feed_detail_params(feed_id: i64) -> Vec<u8> {
    let payload = r#"{"actID":103,"feedSrcNotification":0,"appID":"1"}"#;
    let payload_bytes = payload.as_bytes();
    let mut out = Vec::with_capacity(18 + payload_bytes.len());
    out.extend_from_slice(&(feed_id as u64).to_le_bytes());
    out.extend_from_slice(&2_i32.to_le_bytes());
    out.extend_from_slice(&6_i32.to_le_bytes());
    out.extend_from_slice(&(payload_bytes.len() as u16).to_le_bytes());
    out.extend_from_slice(payload_bytes);
    out
}

pub fn build_comments_list_params(
    feed_id: i64,
    last_comment_id: i64,
    page_size: i32,
    device_type: i32,
) -> Vec<u8> {
    let size = if page_size > 0 { page_size } else { 10 };
    let mut out = Vec::with_capacity(48);
    out.extend_from_slice(&0_i16.to_le_bytes());
    out.push(CLIENT_TYPE_IOS);
    out.extend_from_slice(&CLIENT_VERSION_IOS.to_le_bytes());
    out.extend_from_slice(&0_i16.to_le_bytes());
    out.push((device_type & 0xFF) as u8);
    out.extend_from_slice(&feed_id.to_le_bytes());
    out.extend_from_slice(&last_comment_id.max(0).to_le_bytes());
    out.extend_from_slice(&size.to_le_bytes());
    out.extend_from_slice(&100_i32.to_le_bytes());
    out.extend_from_slice(&0_i16.to_le_bytes()); // sourceType = 0 on Timeline
    out.extend_from_slice(&0_i32.to_le_bytes());
    out.extend_from_slice(&0_i64.to_le_bytes()); // feedMemoryId = 0
    out
}

pub fn build_reactions_list_params(feed_id: i64, count: i32, last_uid: i64) -> Vec<u8> {
    let limit = if count > 0 { count } else { 100 };
    let mut out = Vec::with_capacity(26);
    out.extend_from_slice(&[0_u8, 0_u8]);
    out.extend_from_slice(&feed_id.to_le_bytes());
    out.extend_from_slice(&limit.to_le_bytes());
    out.extend_from_slice(&6_i32.to_le_bytes());
    out.extend_from_slice(&last_uid.max(0).to_le_bytes());
    out
}

pub fn build_react_params(
    feed_id: i64,
    new_reaction_id: i32,
    current_reaction_id: i32,
    source: i16,
) -> Vec<u8> {
    let json_str = format!(
        r#"{{"new_reaction_id":{new_reaction_id},"current_reaction_id":{current_reaction_id},"enable_reactions":true,"react_context":0}}"#
    );
    let json_bytes = json_str.as_bytes();
    let mut out = Vec::with_capacity(37 + json_bytes.len());
    out.extend_from_slice(&0_i16.to_le_bytes());
    out.push(CLIENT_TYPE_IOS);
    out.extend_from_slice(&CLIENT_VERSION_IOS.to_le_bytes());
    out.extend_from_slice(&0_i16.to_le_bytes());
    out.extend_from_slice(&feed_id.to_le_bytes());
    out.extend_from_slice(&source.to_le_bytes());
    out.extend_from_slice(&(json_bytes.len() as i32).to_le_bytes());
    out.extend_from_slice(json_bytes);
    out.extend_from_slice(&0_i16.to_le_bytes());
    out.extend_from_slice(&1_i32.to_le_bytes());
    out.extend_from_slice(&0_i64.to_le_bytes());
    out
}

pub fn build_post_comment_params(
    feed_id: i64,
    text: &str,
    timestamp_ms: i64,
    reply_to_uid: i64,
    reply_to_cid: i64,
    source: i32,
) -> Result<Vec<u8>, MobileError> {
    if feed_id <= 0 {
        return Err(MobileError::InvalidArgument("Mã bài viết không hợp lệ".into()));
    }
    if text.trim().is_empty() {
        return Err(MobileError::InvalidArgument("Nội dung bình luận trống".into()));
    }
    let text_bytes = text.as_bytes();
    if text_bytes.len() > MAX_COMMENT_UTF8_BYTES {
        return Err(MobileError::InvalidArgument(
            "Bình luận vượt quá 8000 byte".into(),
        ));
    }
    if timestamp_ms <= 0 {
        return Err(MobileError::InvalidArgument(
            "Thời điểm bình luận không hợp lệ".into(),
        ));
    }
    let mut out = Vec::with_capacity(79 + text_bytes.len());
    out.extend_from_slice(&0_i16.to_le_bytes());
    out.push(CLIENT_TYPE_IOS);
    out.extend_from_slice(&CLIENT_VERSION_IOS.to_le_bytes());
    out.extend_from_slice(&0_i16.to_le_bytes());
    out.extend_from_slice(&feed_id.to_le_bytes());
    out.extend_from_slice(&(source - 1).to_le_bytes());
    out.extend_from_slice(&(text_bytes.len() as i32).to_le_bytes());
    out.extend_from_slice(text_bytes);
    out.extend_from_slice(&reply_to_uid.max(0).to_le_bytes());
    out.extend_from_slice(&reply_to_cid.max(0).to_le_bytes());
    out.extend_from_slice(&0_i64.to_le_bytes());
    out.extend_from_slice(&timestamp_ms.to_le_bytes());
    out.extend_from_slice(&source.to_le_bytes());
    out.extend_from_slice(&[0_u8; 18]);
    Ok(out)
}

pub fn build_create_text_post_params(
    text: &str,
    privacy: PostPrivacy,
    typofeed: Option<&TypofeedInfo>,
    timestamp_ms: i64,
    device_type: i32,
) -> Result<Vec<u8>, MobileError> {
    if text.trim().is_empty() {
        return Err(MobileError::InvalidArgument("Bài viết đang trống".into()));
    }
    let text_bytes = text.as_bytes();
    if text_bytes.len() > MAX_POST_UTF8_BYTES {
        return Err(MobileError::InvalidArgument(
            "Bài viết vượt quá 10000 byte".into(),
        ));
    }
    if timestamp_ms <= 0 {
        return Err(MobileError::InvalidArgument(
            "Thời điểm đăng bài không hợp lệ".into(),
        ));
    }

    let mut out = Vec::with_capacity(89 + text_bytes.len());
    out.extend_from_slice(&0_i16.to_le_bytes());
    out.push(CLIENT_TYPE_IOS);
    out.extend_from_slice(&CLIENT_VERSION_IOS.to_le_bytes());
    out.extend_from_slice(&0_i16.to_le_bytes());
    out.extend_from_slice(&0_i32.to_le_bytes());
    out.extend_from_slice(&device_type.to_le_bytes());
    out.extend_from_slice(&timestamp_ms.to_le_bytes());
    out.extend_from_slice(&(text_bytes.len() as i32).to_le_bytes());
    out.extend_from_slice(text_bytes);
    out.push(0_u8); // no tagged friends
    out.extend_from_slice(&(-1.0_f64).to_le_bytes());
    out.extend_from_slice(&(-1.0_f64).to_le_bytes());
    out.extend_from_slice(&0_i16.to_le_bytes()); // empty location name
    out.extend_from_slice(&privacy.as_i16().to_le_bytes());
    out.extend_from_slice(&0_i16.to_le_bytes()); // no custom friend list
    out.push(0_u8); // addMutualTimeline

    if let Some(tf) = typofeed {
        out.extend_from_slice(&tf.typo_type.to_le_bytes());
        out.extend_from_slice(&tf.text_color.to_le_bytes());
        out.extend_from_slice(&tf.bg_color.to_le_bytes());
        out.extend_from_slice(&tf.ratio.to_le_bytes());
        out.extend_from_slice(&tf.align.to_le_bytes());
        out.extend_from_slice(&tf.type_bg_render.to_le_bytes());
    } else {
        out.extend_from_slice(&0_i32.to_le_bytes());
        out.extend_from_slice(&(-1_i32).to_le_bytes());
        out.extend_from_slice(&(-1_i32).to_le_bytes());
        out.extend_from_slice(&(-1.0_f64).to_le_bytes());
        out.extend_from_slice(&(-1_i32).to_le_bytes());
        out.extend_from_slice(&(-1_i32).to_le_bytes());
    }

    out.push(0_u8); // checkin
    out.extend_from_slice(&1_i16.to_le_bytes()); // tracking source
    out.extend_from_slice(&1_i32.to_le_bytes()); // tracking params len = 1
    out.push(0_u8); // empty C string
    Ok(out)
}

pub fn build_create_photo_post_params(
    photo_id: i64,
    caption: &str,
    privacy: PostPrivacy,
    width: i32,
    height: i32,
    timestamp_ms: i64,
    device_type: i32,
) -> Result<Vec<u8>, MobileError> {
    if photo_id <= 0 {
        return Err(MobileError::InvalidArgument("Mã ảnh không hợp lệ".into()));
    }
    if width <= 0 || height <= 0 {
        return Err(MobileError::InvalidArgument(
            "Kích thước ảnh không hợp lệ".into(),
        ));
    }
    if timestamp_ms <= 0 {
        return Err(MobileError::InvalidArgument(
            "Thời điểm đăng bài không hợp lệ".into(),
        ));
    }
    let caption_bytes = caption.as_bytes();
    if caption_bytes.len() > MAX_POST_UTF8_BYTES {
        return Err(MobileError::InvalidArgument(
            "Chú thích vượt quá 10000 byte".into(),
        ));
    }
    let params_bytes = PHOTO_POST_TRACKING_PARAMS.as_bytes();

    let mut out = Vec::with_capacity(101 + caption_bytes.len() + params_bytes.len());
    out.extend_from_slice(&0_i16.to_le_bytes());
    out.push(CLIENT_TYPE_IOS);
    out.extend_from_slice(&CLIENT_VERSION_IOS.to_le_bytes());
    out.extend_from_slice(&0_i16.to_le_bytes());
    out.extend_from_slice(&photo_id.to_le_bytes());
    out.extend_from_slice(&timestamp_ms.to_le_bytes());
    out.extend_from_slice(&(caption_bytes.len() as i32).to_le_bytes());
    out.extend_from_slice(caption_bytes);
    out.extend_from_slice(&0_i32.to_le_bytes()); // no tagged friends
    out.extend_from_slice(&device_type.to_le_bytes());
    out.extend_from_slice(&(-1.0_f64).to_le_bytes());
    out.extend_from_slice(&(-1.0_f64).to_le_bytes());
    out.extend_from_slice(&0_i32.to_le_bytes()); // empty location name
    out.extend_from_slice(&(privacy.as_i16() as i32).to_le_bytes());
    out.extend_from_slice(&0_i32.to_le_bytes()); // no custom friend list
    out.extend_from_slice(&width.to_le_bytes());
    out.extend_from_slice(&height.to_le_bytes());
    out.push(0_u8);
    out.extend_from_slice(&0_i32.to_le_bytes());
    out.extend_from_slice(&0_i32.to_le_bytes()); // typofeed = 0
    out.extend_from_slice(&PHOTO_POST_TRACKING_SOURCE.to_le_bytes());
    out.extend_from_slice(&(params_bytes.len() as i32).to_le_bytes());
    out.extend_from_slice(params_bytes);
    out.extend_from_slice(&0_i64.to_le_bytes());
    out.extend_from_slice(&0_i16.to_le_bytes());
    out.push(0_u8);
    out.extend_from_slice(&0_i16.to_le_bytes());
    Ok(out)
}

pub fn build_delete_post_params(feed_id: i64) -> Vec<u8> {
    feed_id.to_le_bytes().to_vec()
}

pub fn build_notification_ack_params(ids: &[i64]) -> Vec<u8> {
    let mut seen = HashSet::with_capacity(ids.len());
    let mut out = Vec::with_capacity(ids.len() * 8);
    for &id in ids {
        if id > 0 && seen.insert(id) {
            out.extend_from_slice(&id.to_le_bytes());
        }
    }
    out
}

// ---------------------------------------------------------------------------
// JSON & time parsing helpers
// ---------------------------------------------------------------------------

fn val_i64(v: Option<&Value>) -> i64 {
    match v {
        Some(Value::Number(n)) => n
            .as_i64()
            .or_else(|| n.as_u64().and_then(|u| i64::try_from(u).ok()))
            .or_else(|| n.as_f64().map(|f| f as i64))
            .unwrap_or(0),
        Some(Value::String(s)) => s.trim().parse::<i64>().unwrap_or(0),
        Some(Value::Bool(b)) => i64::from(*b),
        _ => 0,
    }
}

fn val_i32(v: Option<&Value>) -> i32 {
    val_i64(v) as i32
}

fn val_f64(v: Option<&Value>) -> Option<f64> {
    match v {
        Some(Value::Number(n)) => n.as_f64(),
        Some(Value::String(s)) => s.trim().parse::<f64>().ok(),
        _ => None,
    }
}

fn val_str(v: Option<&Value>) -> String {
    match v {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Number(n)) => n.to_string(),
        _ => String::new(),
    }
}

fn positive_i64(v: Option<&Value>) -> Option<i64> {
    let n = val_i64(v);
    if n > 0 { Some(n) } else { None }
}

fn first_pos_i64(obj: &serde_json::Map<String, Value>, keys: &[&str]) -> i64 {
    for k in keys {
        let n = val_i64(obj.get(*k));
        if n > 0 {
            return n;
        }
    }
    0
}

fn first_non_empty_str(obj: &serde_json::Map<String, Value>, keys: &[&str]) -> String {
    for k in keys {
        let s = val_str(obj.get(*k));
        if !s.is_empty() {
            return s;
        }
    }
    String::new()
}

/// Parses `"yyyy-MM-dd HH:mm:ss"` (Zalo VN local time UTC+7) into Unix epoch milliseconds.
pub fn parse_datetime_ms(raw: &str) -> Option<i64> {
    let s = raw.trim();
    let b = s.as_bytes();
    if b.len() != 19 || b[4] != b'-' || b[7] != b'-' || b[10] != b' ' || b[13] != b':' || b[16] != b':' {
        return None;
    }
    let year: i64 = s[0..4].parse().ok()?;
    let month: i64 = s[5..7].parse().ok()?;
    let day: i64 = s[8..10].parse().ok()?;
    let hour: i64 = s[11..13].parse().ok()?;
    let min: i64 = s[14..16].parse().ok()?;
    let sec: i64 = s[17..19].parse().ok()?;
    if !(1..=12).contains(&month)
        || !(1..=31).contains(&day)
        || !(0..=23).contains(&hour)
        || !(0..=59).contains(&min)
        || !(0..=59).contains(&sec)
    {
        return None;
    }
    // Howard Hinnant civil_to_days algorithm (days since 1970-01-01).
    let y = if month <= 2 { year - 1 } else { year };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let m_adj = month + if month > 2 { -3 } else { 9 };
    let doy = (153 * m_adj + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    let utc_secs = days * 86_400 + hour * 3_600 + min * 60 + sec - 7 * 3_600;
    Some(utc_secs * 1000)
}

fn normalize_ts_ms(ts: i64) -> i64 {
    if ts > 0 && ts < 100_000_000_000 {
        ts * 1000
    } else {
        ts
    }
}

// ---------------------------------------------------------------------------
// Response parsers
// ---------------------------------------------------------------------------

fn parse_photo(raw: &Value, dimension: Option<&Value>) -> Option<TimelinePhoto> {
    let obj = raw.as_object()?;
    let thumb = val_str(obj.get("thumb"));
    let origin = val_str(obj.get("origin"));
    if thumb.is_empty() && origin.is_empty() {
        return None;
    }
    let dim = dimension.and_then(Value::as_object);
    let width = dim
        .map(|d| val_i32(d.get("width")))
        .filter(|&w| w > 0)
        .unwrap_or_else(|| val_i32(obj.get("width")));
    let height = dim
        .map(|d| val_i32(d.get("height")))
        .filter(|&h| h > 0)
        .unwrap_or_else(|| val_i32(obj.get("height")));
    let resolved_thumb = if thumb.is_empty() { origin.clone() } else { thumb };
    let resolved_origin = if origin.is_empty() { resolved_thumb.clone() } else { origin };
    Some(TimelinePhoto {
        photo_id: val_i64(obj.get("photoid").or_else(|| obj.get("photo_id"))),
        thumb: resolved_thumb,
        origin: resolved_origin,
        width,
        height,
    })
}

fn parse_video(content: &serde_json::Map<String, Value>) -> Option<TimelineVideo> {
    let vid = content.get("video")?.as_object()?;
    let video_id = first_non_empty_str(vid, &["videoid", "video_id", "id"]);
    let media_id = first_non_empty_str(vid, &["media_id", "mediaId"]);
    let thumb = first_non_empty_str(vid, &["thumb", "thumbUrl", "poster"]);
    if video_id.is_empty() && media_id.is_empty() && thumb.is_empty() {
        return None;
    }
    let dim = content.get("video_dimension").and_then(Value::as_object);
    let width = dim.map_or(0, |d| val_i32(d.get("width")));
    let height = dim.map_or(0, |d| val_i32(d.get("height")));
    Some(TimelineVideo {
        video_id,
        media_id,
        thumb,
        width,
        height,
    })
}

fn parse_link(content: &serde_json::Map<String, Value>) -> Option<TimelineLink> {
    let title = val_str(content.get("link_title"));
    let href = val_str(content.get("link_href"));
    let image = val_str(content.get("link_image"));
    let source = val_str(content.get("link_source"));
    if title.is_empty() && href.is_empty() && image.is_empty() {
        return None;
    }
    Some(TimelineLink {
        title,
        href,
        image,
        source,
    })
}

fn parse_typofeed_info(content: &serde_json::Map<String, Value>) -> Option<TypofeedInfo> {
    let info = content.get("typofeed_info")?.as_object()?;
    Some(TypofeedInfo {
        typo_type: val_i32(info.get("typo_type")),
        bg_color: val_i32(info.get("bg_color")),
        text_color: val_i32(info.get("text_color")),
        align: val_i32(info.get("align")),
        ratio: val_f64(info.get("ratio")).unwrap_or(0.0),
        type_bg_render: val_i32(info.get("type_bg_render")),
    })
}

pub fn parse_comment(raw: &Value) -> Option<TimelineComment> {
    let obj = raw.as_object()?;
    let cid = first_pos_i64(obj, &["cid", "comment_id", "commentId", "cmtid", "cmt_id", "id"]);
    if cid <= 0 {
        return None;
    }
    let owner = obj
        .get("owner")
        .or_else(|| obj.get("user"))
        .and_then(Value::as_object);

    let time_raw = first_pos_i64(obj, &["cts", "createTime", "create_time", "ts", "time"]);
    let created_at_ms = if time_raw > 0 {
        normalize_ts_ms(time_raw)
    } else if let Some(s) = obj.get("tim").and_then(Value::as_str) {
        parse_datetime_ms(s).unwrap_or_else(|| normalize_ts_ms(val_i64(obj.get("tim"))))
    } else {
        normalize_ts_ms(val_i64(obj.get("tim")))
    };

    let author_uid = {
        let primary = first_pos_i64(obj, &["oid", "uid", "userId", "user_id", "ownerId"]);
        if primary > 0 {
            primary
        } else {
            owner.map_or(0, |o| first_pos_i64(o, &["uid", "userId", "id"]))
        }
    };
    let author_name = {
        let primary = first_non_empty_str(obj, &["fdn", "dpn", "displayName", "display_name", "name", "fun"]);
        if !primary.is_empty() {
            primary
        } else {
            owner.map_or_else(String::new, |o| first_non_empty_str(o, &["dpn", "displayName", "name"]))
        }
    };
    let author_avatar = {
        let primary = first_non_empty_str(obj, &["avt", "avatar", "avatarUrl"]);
        if !primary.is_empty() {
            primary
        } else {
            owner.map_or_else(String::new, |o| first_non_empty_str(o, &["avt", "avatar"]))
        }
    };
    let text = first_non_empty_str(obj, &["con", "comment", "content", "text", "msg"])
        .trim()
        .to_owned();
    let reply_to_name = val_str(obj.get("tdn"));

    Some(TimelineComment {
        cid,
        author_uid,
        author_name,
        author_avatar,
        text,
        created_at_ms,
        reply_to_name,
    })
}

fn parse_post_from_item(item: &Value, group_title: &str) -> Option<TimelinePost> {
    let obj = item.as_object()?;
    let ftype = obj
        .get("ftype")
        .map(|v| val_i32(Some(v)))
        .unwrap_or(-1);
    if ftype == 110 || obj.get("track_ads").is_some_and(|v| !v.is_null()) {
        return None;
    }
    let fid = positive_i64(obj.get("fid"))?;
    let header = obj.get("header")?.as_object()?;
    let author_uid = positive_i64(header.get("uid"))?;

    let content = obj.get("content").and_then(Value::as_object);
    let footer = obj.get("footer").and_then(Value::as_object);

    let mut photos = Vec::new();
    if let Some(c) = content {
        if let Some(list) = c.get("photos").and_then(Value::as_array) {
            for p in list {
                if let Some(parsed) = parse_photo(p, None) {
                    photos.push(parsed);
                }
            }
        } else if let Some(single) = c.get("photo") {
            if let Some(parsed) = parse_photo(single, c.get("photo_dimension")) {
                photos.push(parsed);
            }
        }
    }

    let video = content.and_then(parse_video);
    let link = content.and_then(parse_link);
    let typofeed = content.map_or(0, |c| val_i32(c.get("typofeed")));
    let typofeed_info = content.and_then(parse_typofeed_info);
    let voice_url = content.map_or_else(String::new, |c| val_str(c.get("voice_url")));
    let has_voice = !voice_url.is_empty();
    let caption = content
        .map_or_else(String::new, |c| val_str(c.get("caption")))
        .trim()
        .to_owned();

    let reaction_info = footer.and_then(|f| f.get("reaction_info")).and_then(Value::as_object);
    let current_reaction_id = reaction_info.map_or(0, |r| val_i32(r.get("current_reaction_id")));
    let mut top_reactions = Vec::new();
    if let Some(arr) = reaction_info
        .and_then(|r| r.get("top_reactions"))
        .and_then(Value::as_array)
    {
        for entry in arr {
            if let Some(e) = entry.as_object() {
                top_reactions.push(TimelineReactionCount {
                    id: val_i32(e.get("id")),
                    count: val_i32(e.get("count")),
                });
            }
        }
    }

    let privacy = obj.get("privacy").and_then(|v| {
        if v.is_null() {
            None
        } else {
            Some(val_i32(Some(v)))
        }
    });

    Some(TimelinePost {
        fid,
        ftype,
        author_uid,
        author_name: val_str(header.get("dpn")),
        author_avatar: val_str(header.get("avt")),
        created_at_ms: normalize_ts_ms(val_i64(obj.get("cts"))),
        caption,
        photos,
        video,
        link,
        typofeed,
        typofeed_info,
        has_voice,
        voice_url,
        privacy,
        like_count: footer.map_or(0, |f| val_i32(f.get("numlike")).max(0)),
        comment_count: footer.map_or(0, |f| val_i32(f.get("numcmt")).max(0)),
        is_liked: val_i32(obj.get("islike")) == 1 || current_reaction_id > 0,
        current_reaction_id,
        top_reactions,
        group_title: group_title.to_owned(),
        latest_comment: obj.get("comment").and_then(parse_comment),
    })
}

fn is_feed_entry(val: &Value) -> bool {
    let Some(obj) = val.as_object() else {
        return false;
    };
    obj.get("item").is_some_and(Value::is_object)
        || obj.get("items").is_some_and(Value::is_array)
        || obj.contains_key("fid")
}

fn find_feed_entries(data: &Value) -> Vec<Value> {
    if let Some(arr) = data.as_array() {
        return arr.clone();
    }
    let Some(obj) = data.as_object() else {
        return Vec::new();
    };
    for key in ["list", "feeds"] {
        if let Some(arr) = obj.get(key).and_then(Value::as_array) {
            if arr.is_empty() || arr.iter().any(is_feed_entry) {
                return arr.clone();
            }
        }
    }
    fn search(val: &Value, depth: usize) -> Option<Vec<Value>> {
        let obj = val.as_object()?;
        let mut keys: Vec<&String> = obj.keys().collect();
        keys.sort();
        for key in keys {
            let child = &obj[key];
            if let Some(arr) = child.as_array() {
                if arr.iter().any(is_feed_entry) {
                    return Some(arr.clone());
                }
            } else if depth < 2 && child.is_object() {
                if let Some(found) = search(child, depth + 1) {
                    return Some(found);
                }
            }
        }
        None
    }
    search(data, 0).unwrap_or_default()
}

pub fn parse_timeline_feed(data: &Value, previous: Option<&TimelineCursor>) -> TimelineFeedPage {
    let entries = find_feed_entries(data);
    let mut posts = Vec::new();
    let mut all_ids = Vec::new();
    let mut seen_ids = HashSet::new();

    let mut take_item = |item: &Value, group_title: &str| {
        if let Some(fid) = positive_i64(item.get("fid")) {
            all_ids.push(fid);
        }
        if let Some(post) = parse_post_from_item(item, group_title) {
            if seen_ids.insert(post.fid) {
                posts.push(post);
            }
        }
    };

    for entry in &entries {
        if let Some(obj) = entry.as_object() {
            if val_i32(obj.get("holder_type")) == 16 {
                continue;
            }
            if let Some(item) = obj.get("item").filter(|v| v.is_object()) {
                take_item(item, "");
            } else if let Some(items) = obj.get("items").and_then(Value::as_array) {
                let holder_title = val_str(obj.get("holder_title"));
                for it in items {
                    take_item(it, &holder_title);
                }
            } else {
                take_item(entry, "");
            }
        }
    }

    let server_last_id = positive_i64(data.get("last_feed_id"));
    let lmore_flag = data
        .get("lmore")
        .filter(|v| !v.is_null())
        .map(|v| val_i64(Some(v)) != 0);
    let feed_version = ["ver", "feedVersion", "feed_version", "version"]
        .iter()
        .find_map(|k| positive_i64(data.get(*k)))
        .or_else(|| previous.map(|p| p.feed_version))
        .unwrap_or(0);

    let last_id = server_last_id.or_else(|| all_ids.last().copied());
    let next_cursor = if lmore_flag != Some(false) {
        if let Some(lid) = last_id {
            if Some(lid) != previous.map(|p| p.last_feed_id) {
                let max_id = previous
                    .map_or(0, |p| p.max_feed_id)
                    .max(all_ids.iter().copied().max().unwrap_or(0));
                Some(TimelineCursor {
                    page: previous.map_or(0, |p| p.page) + 1,
                    last_feed_id: lid,
                    max_feed_id: max_id,
                    feed_version,
                })
            } else {
                None
            }
        } else {
            None
        }
    } else {
        None
    };

    let has_more = next_cursor.is_some();
    TimelineFeedPage {
        posts,
        next_cursor,
        has_more,
    }
}

pub fn parse_feed_detail(data: &Value) -> Option<TimelinePost> {
    if let Some(arr) = data.as_array() {
        if let Some(first) = arr.first() {
            return parse_feed_detail(first);
        }
        return None;
    }
    if let Some(feed) = data.get("feed") {
        if let Some(item) = feed.get("item") {
            if let Some(p) = parse_post_from_item(item, &val_str(feed.get("holder_title"))) {
                return Some(p);
            }
        }
        if let Some(p) = parse_post_from_item(feed, "") {
            return Some(p);
        }
    }
    if let Some(item) = data.get("item") {
        if let Some(p) = parse_post_from_item(item, &val_str(data.get("holder_title"))) {
            return Some(p);
        }
    }
    parse_post_from_item(data, "")
}

fn is_comment_entry(val: &Value) -> bool {
    let Some(obj) = val.as_object() else {
        return false;
    };
    for key in ["cid", "comment_id", "commentId", "cmtid", "cmt_id"] {
        if obj.get(key).is_some_and(|v| !v.is_null()) {
            return true;
        }
    }
    obj.get("id").is_some_and(|v| !v.is_null())
        && (obj.get("comment").is_some_and(Value::is_string)
            || obj.get("content").is_some_and(Value::is_string)
            || obj.get("con").is_some_and(Value::is_string))
}

fn decode_maybe_json(val: &Value) -> Value {
    if let Some(s) = val.as_str() {
        let trimmed = s.trim();
        if (trimmed.starts_with('{') || trimmed.starts_with('['))
            && let Ok(parsed) = serde_json::from_str::<Value>(trimmed)
        {
            return parsed;
        }
    }
    val.clone()
}

fn find_comment_array(val: &Value, depth: usize) -> Option<Vec<Value>> {
    if depth >= 5 {
        return None;
    }
    if let Some(arr) = val.as_array() {
        if arr.iter().any(is_comment_entry) {
            return Some(arr.iter().filter(|v| is_comment_entry(v)).cloned().collect());
        }
        for child in arr {
            let decoded = decode_maybe_json(child);
            if let Some(found) = find_comment_array(&decoded, depth + 1) {
                return Some(found);
            }
        }
        return None;
    }
    if let Some(obj) = val.as_object() {
        let preferred = [
            "comments",
            "listComment",
            "list_comment",
            "cmts",
            "data",
            "list",
            "items",
            "comment",
        ];
        for key in preferred {
            if let Some(child) = obj.get(key) {
                let decoded = decode_maybe_json(child);
                if let Some(found) = find_comment_array(&decoded, depth + 1) {
                    return Some(found);
                }
            }
        }
        let mut rest: Vec<&String> = obj
            .keys()
            .filter(|k| !preferred.contains(&k.as_str()))
            .collect();
        rest.sort();
        for key in rest {
            let decoded = decode_maybe_json(&obj[key]);
            if let Some(found) = find_comment_array(&decoded, depth + 1) {
                return Some(found);
            }
        }
    }
    None
}

pub fn parse_comments_list(data: &Value) -> TimelineCommentsPage {
    let entries = find_comment_array(data, 0).unwrap_or_default();
    let mut seen = HashSet::new();
    let mut comments = Vec::new();
    for entry in &entries {
        if let Some(c) = parse_comment(entry) {
            if seen.insert(c.cid) {
                comments.push(c);
            }
        }
    }
    comments.sort_by_key(|c| (c.created_at_ms, c.cid));

    let total = val_i32(data.get("tot"));
    let next_cursor = val_i64(data.get("last_cid"));
    let has_more = if let Some(flag) = ["lmore", "has_more", "hasMore", "more", "isMore"]
        .iter()
        .find_map(|k| data.get(*k).filter(|v| !v.is_null()))
    {
        val_i32(Some(flag)) == 1 || flag.as_bool() == Some(true)
    } else {
        next_cursor > 0 && total > comments.len() as i32
    };

    TimelineCommentsPage {
        comments,
        total,
        next_cursor,
        has_more,
    }
}

pub fn parse_reactions_list(data: &Value) -> TimelineReactionsPage {
    let total_like = val_i32(
        data.get("total_like")
            .or_else(|| data.get("tot_like"))
            .or_else(|| data.get("total")),
    );
    let last_uid = val_i64(data.get("last_uid").or_else(|| data.get("lastUid")));
    let has_more = data
        .get("lmore")
        .or_else(|| data.get("has_more"))
        .or_else(|| data.get("hasMore"))
        .is_some_and(|v| val_i32(Some(v)) == 1 || v.as_bool() == Some(true));

    let mut list = Vec::new();
    if let Some(arr) = data
        .get("list")
        .and_then(Value::as_array)
        .or_else(|| data.as_array())
    {
        for item in arr {
            let Some(obj) = item.as_object() else {
                continue;
            };
            let uid = val_i64(obj.get("uid"));
            if uid <= 0 {
                continue;
            }
            let reaction_id = obj
                .get("reaction_info")
                .and_then(|r| r.get("id"))
                .or_else(|| obj.get("reaction_id"))
                .or_else(|| obj.get("reactionId"))
                .map(|v| val_i32(Some(v)))
                .unwrap_or(1);
            list.push(TimelineReactor {
                uid,
                dpn: first_non_empty_str(obj, &["dpn", "displayName", "name"]),
                avt: first_non_empty_str(obj, &["avt", "avatar"]),
                reaction_id,
            });
        }
    }

    TimelineReactionsPage {
        total_like,
        has_more,
        last_uid,
        list,
    }
}

pub fn parse_posted_feed_id(data: &Value) -> Option<i64> {
    let candidates = [
        Some(data),
        data.get("item"),
        data.get("list").and_then(|l| l.get("item")),
        data.get("list"),
    ];
    for candidate in candidates.into_iter().flatten() {
        let Some(obj) = candidate.as_object() else {
            continue;
        };
        for key in ["fid", "feedId", "feedid", "feed_id", "id"] {
            if let Some(id) = positive_i64(obj.get(key)) {
                return Some(id);
            }
        }
    }
    None
}

fn positive_decimal_id(val: Option<&Value>) -> Option<i64> {
    match val? {
        Value::Number(n) => {
            let id = n.as_i64().or_else(|| n.as_u64().and_then(|u| i64::try_from(u).ok()))?;
            if id > 0 { Some(id) } else { None }
        }
        Value::String(s) => {
            if s.is_empty() || s.len() > 19 || !s.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            let id = s.parse::<i64>().ok()?;
            if id > 0 { Some(id) } else { None }
        }
        _ => None,
    }
}

/// Strips HTML tags such as `<a href="...">Name</a>` into clean plain text.
pub fn strip_html_tags(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut in_tag = false;
    for ch in raw.chars() {
        match ch {
            '<' => in_tag = true,
            '>' => in_tag = false,
            _ if !in_tag => out.push(ch),
            _ => {}
        }
    }
    let decoded = out
        .replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&nbsp;", " ");
    decoded.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Parses cmd 600 push notifications (`type == 1` social timeline notifications) and collects positive IDs for cmd 601 ACK.
pub fn parse_push_notifications(body: &[u8]) -> (Vec<TimelineNotification>, Vec<i64>) {
    if body.is_empty() || body.len() > MAX_PUSH_BODY_BYTES {
        return (Vec::new(), Vec::new());
    }
    let Ok(Value::Array(entries)) = serde_json::from_slice::<Value>(body) else {
        return (Vec::new(), Vec::new());
    };
    if entries.is_empty() || entries.len() > MAX_PUSH_ENTRIES {
        return (Vec::new(), Vec::new());
    }

    let mut notifs = Vec::new();
    let mut ack_ids = Vec::new();
    let mut seen_ack = HashSet::new();

    for entry in &entries {
        let Some(obj) = entry.as_object() else {
            continue;
        };
        let notif_type = val_i32(obj.get("type"));
        let id = positive_decimal_id(obj.get("id")).unwrap_or(0);
        if notif_type != 1 {
            continue;
        }
        let Some(item) = obj.get("item").and_then(Value::as_object) else {
            continue;
        };
        let op_type = val_i32(item.get("opType"));
        let act_id = val_i32(item.get("actId"));
        if !matches!((op_type, act_id), (1, 105) | (3, 103)) {
            continue;
        }
        let feed_id = first_pos_i64(item, &["fei", "obj", "fid"]);
        let comment_id = first_pos_i64(item, &["cid", "commentId"]);
        let from_uid = first_pos_i64(item, &["uidFrom", "uid"]);
        let reaction_id = val_i32(item.get("feedReactionId"));
        let raw_body = val_str(item.get("body"));
        let body_text = strip_html_tags(&raw_body);
        let time_label = val_str(item.get("tvb"));
        let created_at_ms = normalize_ts_ms(first_pos_i64(item, &["ts", "createdTime"]));

        if id > 0 && seen_ack.insert(id) {
            ack_ids.push(id);
        }
        notifs.push(TimelineNotification {
            id,
            notif_type,
            op_type,
            act_id,
            feed_id,
            comment_id,
            from_uid,
            reaction_id,
            body: body_text,
            time_label,
            created_at_ms,
        });
    }

    (notifs, ack_ids)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn hex_lower(bytes: &[u8]) -> String {
        let mut s = String::with_capacity(bytes.len() * 2);
        for b in bytes {
            use std::fmt::Write as _;
            let _ = write!(&mut s, "{b:02x}");
        }
        s
    }

    #[test]
    fn vector_1_timeline_feed_1230_6_exact_hex() {
        let cursor = TimelineCursor {
            page: 2,
            last_feed_id: 20_194_188_599,
            max_feed_id: 20_846_743_275,
            feed_version: 1_788_411_443_589_737,
        };
        let bytes = build_timeline_feed_params(Some(&cursor), 20, 4);
        assert_eq!(bytes.len(), 52);
        assert_eq!(
            hex_lower(&bytes),
            "0232968e0f0400000000020000001400000037ddaab30400000037ddaab304000000eb0e90da0400000069b2cefc8c5a06000800"
        );

        let initial = build_timeline_feed_params(None, 20, 2);
        assert_eq!(initial.len(), 52);
        assert_eq!(&initial[50..52], &[3, 0]);
    }

    #[test]
    fn vector_2_comments_list_191_4_exact_hex() {
        let bytes = build_comments_list_params(20_964_017_079, 0, 10, 4);
        assert_eq!(bytes.len(), 48);
        assert_eq!(
            hex_lower(&bytes),
            "00000232968e0f000004b7838de10400000000000000000000000a000000640000000000000000000000000000000000"
        );
    }

    #[test]
    fn vector_3_react_189_5_exact_hex() {
        let bytes = build_react_params(20_964_017_079, 1, 0, FEED_SOURCE_TIMELINE);
        assert_eq!(
            hex_lower(&bytes),
            "00000232968e0f0000b7838de1040000006500570000007b226e65775f7265616374696f6e5f6964223a312c2263757272656e745f7265616374696f6e5f6964223a302c22656e61626c655f7265616374696f6e73223a747275652c2272656163745f636f6e74657874223a307d0000010000000000000000000000"
        );
    }

    #[test]
    fn vector_4_post_comment_188_5_exact_hex() {
        let bytes = build_post_comment_params(20_964_017_079, "Aloo", 1_793_897_111_619, 0, 0, 101).unwrap();
        assert_eq!(bytes.len(), 79 + 4);
        assert_eq!(
            hex_lower(&bytes),
            "00000232968e0f0000b7838de1040000006400000004000000416c6f6f00000000000000000000000000000000000000000000000043a099aca101000065000000000000000000000000000000000000000000"
        );
    }

    #[test]
    fn vector_5_create_text_post_1233_4_exact_hex() {
        let ts: i64 = 0x0000_01a1_ace4_72f2;
        let bytes = build_create_text_post_params(
            "Test ZolaK dang bai",
            PostPrivacy::OnlyMe,
            None,
            ts,
            4,
        )
        .unwrap();
        assert_eq!(bytes.len(), 108);
        assert_eq!(
            hex_lower(&bytes),
            "00000232968e0f00000000000004000000f272e4aca10100001300000054657374205a6f6c614b2064616e672062616900000000000000f0bf000000000000f0bf0000010000000000000000ffffffffffffffff000000000000f0bfffffffffffffffff0001000100000000"
        );
    }

    #[test]
    fn vector_6_create_photo_post_1796_1_exact_hex() {
        let bytes = build_create_photo_post_params(
            50_000_000_001,
            "ZolaK test anh",
            PostPrivacy::OnlyMe,
            1080,
            1080,
            1_793_942_215_537,
            4,
        )
        .unwrap();
        assert_eq!(bytes.len(), 142);
        assert_eq!(
            hex_lower(&bytes),
            "00000232968e0f000001743ba40b00000071db49afa10100000e0000005a6f6c614b207465737420616e680000000004000000000000000000f0bf000000000000f0bf000000000100000000000000380400003804000000000000000000000028001b0000007b2262746e54797065223a312c226576656e7454797065223a307d00000000000000000000000000"
        );
    }

    #[test]
    fn vector_7_delete_post_296_0_exact_bytes() {
        assert_eq!(
            build_delete_post_params(20_964_100_352),
            vec![0x00, 0xc9, 0x8e, 0xe1, 0x04, 0, 0, 0]
        );
    }

    #[test]
    fn vector_8_notification_ack_601_0_exact_bytes() {
        let bytes = build_notification_ack_params(&[
            9_007_199_254_740_993,
            i64::MAX,
            9_007_199_254_740_993,
            0,
            -5,
        ]);
        assert_eq!(
            bytes,
            vec![1, 0, 0, 0, 0, 0, 0x20, 0, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0x7f]
        );
    }

    #[test]
    fn layout_1232_and_614() {
        let d = build_feed_detail_params(20_964_017_079);
        assert_eq!(&d[0..8], &20_964_017_079_u64.to_le_bytes());
        assert_eq!(&d[8..12], &2_i32.to_le_bytes());
        assert_eq!(&d[12..16], &6_i32.to_le_bytes());
        let json_len = u16::from_le_bytes([d[16], d[17]]) as usize;
        assert_eq!(&d[18..18 + json_len], br#"{"actID":103,"feedSrcNotification":0,"appID":"1"}"#);

        let r = build_reactions_list_params(20_964_017_079, 100, 555);
        assert_eq!(r.len(), 26);
        assert_eq!(&r[0..2], &[0, 0]);
        assert_eq!(&r[2..10], &20_964_017_079_i64.to_le_bytes());
        assert_eq!(&r[10..14], &100_i32.to_le_bytes());
        assert_eq!(&r[14..18], &6_i32.to_le_bytes());
        assert_eq!(&r[18..26], &555_i64.to_le_bytes());
    }

    #[test]
    fn privacy_default_is_only_me() {
        assert_eq!(PostPrivacy::default(), PostPrivacy::OnlyMe);
        assert_eq!(PostPrivacy::from_str_or_default(None), PostPrivacy::OnlyMe);
        assert_eq!(PostPrivacy::from_str_or_default(Some("")), PostPrivacy::OnlyMe);
        assert_eq!(PostPrivacy::from_str_or_default(Some("only_me")), PostPrivacy::OnlyMe);
        assert_eq!(PostPrivacy::from_str_or_default(Some("friends")), PostPrivacy::Friends);
        assert_eq!(PostPrivacy::from_str_or_default(Some("0")), PostPrivacy::Friends);
        assert_eq!(PostPrivacy::from_str_or_default(Some("public")), PostPrivacy::Friends);
    }

    #[test]
    fn parses_feed_posts_variants_and_skips_ads_and_oa() {
        let data = json!({
            "last_feed_id": 100,
            "ver": 9999,
            "lmore": 1,
            "list": [
                {
                    "holder_type": 0,
                    "item": {
                        "fid": 500, "ftype": 1, "cts": 1_793_886_000_000_i64, "privacy": 1,
                        "header": {"uid": 11, "dpn": "Typo Author", "avt": "https://a.zadn.vn/1.jpg"},
                        "content": {
                            "caption": "Hello Typo",
                            "typofeed": 15719,
                            "typofeed_info": {"typo_type": 12, "bg_color": -132877, "text_color": -12241621, "align": 1, "ratio": 0.85, "type_bg_render": 0}
                        },
                        "footer": {"numlike": 2, "numcmt": 1, "reaction_info": {"current_reaction_id": 1, "top_reactions": [{"id": 1, "count": 2}]}},
                        "comment": {"comment_id": 700, "uid": 22, "dpn": "CmtUser", "comment": "dep", "cts": 1_793_886_001_000_i64}
                    }
                },
                {
                    "holder_type": 0,
                    "item": {"fid": 499, "ftype": 110, "track_ads": {"id": 1}, "header": {"uid": 1}, "content": {}}
                },
                {
                    "holder_type": 16,
                    "item": {"fid": 498, "ftype": 1, "header": {"uid": 2}, "content": {"caption": "OA"}}
                },
                {
                    "holder_type": 0,
                    "item": {
                        "fid": 490, "ftype": 2, "cts": 1_793_885_000_000_i64,
                        "header": {"uid": 12, "dpn": "Photo Author", "avt": ""},
                        "content": {
                            "caption": "One photo",
                            "photo": {"photoid": 77, "thumb": "https://t.zadn.vn/t.jxl", "origin": "https://o.zadn.vn/o.jxl"},
                            "photo_dimension": {"width": 1080, "height": 1350}
                        },
                        "footer": {"numlike": 0, "numcmt": 0}
                    }
                },
                {
                    "holder_type": 2,
                    "holder_title": "Shared 2 activities",
                    "items": [
                        {
                            "fid": 480, "ftype": 3, "cts": 1_793_884_000_000_i64,
                            "header": {"uid": 13, "dpn": "Album Author", "avt": ""},
                            "content": {
                                "caption": "Album",
                                "photos": [
                                    {"photoid": 1, "thumb": "https://t.zadn.vn/1.jpg", "origin": "https://o.zadn.vn/1.jpg"},
                                    {"photoid": 2, "thumb": "https://t.zadn.vn/2.jpg", "origin": "https://o.zadn.vn/2.jpg"}
                                ]
                            },
                            "footer": {}
                        },
                        {
                            "fid": 470, "ftype": 7, "cts": 1_793_883_000_000_i64,
                            "header": {"uid": 14, "dpn": "Link Author", "avt": ""},
                            "content": {
                                "caption": "Check link",
                                "link_title": "Example",
                                "link_href": "https://example.com",
                                "link_image": "https://t.zadn.vn/link.jpg",
                                "link_source": "example.com"
                            },
                            "footer": {}
                        },
                        {
                            "fid": 460, "ftype": 17, "cts": 1_793_882_000_000_i64,
                            "header": {"uid": 15, "dpn": "Video Author", "avt": ""},
                            "content": {
                                "caption": "Clip",
                                "video": {"videoid": "v1", "media_id": "m1", "thumb": "https://t.zadn.vn/v.jpg"},
                                "video_dimension": {"width": 720, "height": 1280}
                            },
                            "footer": {}
                        }
                    ]
                }
            ]
        });

        let page = parse_timeline_feed(&data, None);
        assert_eq!(page.posts.iter().map(|p| p.fid).collect::<Vec<_>>(), vec![500, 490, 480, 470, 460]);
        assert!(page.has_more);
        assert_eq!(
            page.next_cursor,
            Some(TimelineCursor {
                page: 1,
                last_feed_id: 100,
                max_feed_id: 500,
                feed_version: 9999,
            })
        );
        assert_eq!(page.posts[0].typofeed, 15719);
        assert_eq!(page.posts[0].typofeed_info.as_ref().unwrap().typo_type, 12);
        assert_eq!(page.posts[0].latest_comment.as_ref().unwrap().cid, 700);
        assert_eq!(page.posts[1].photos[0].width, 1080);
        assert_eq!(page.posts[2].photos.len(), 2);
        assert_eq!(page.posts[2].group_title, "Shared 2 activities");
        assert_eq!(page.posts[3].link.as_ref().unwrap().href, "https://example.com");
        assert_eq!(page.posts[4].video.as_ref().unwrap().media_id, "m1");
    }

    #[test]
    fn parses_comments_reactions_and_push_notifications() {
        let cmts = parse_comments_list(&json!({
            "tot": 12,
            "last_cid": 700_001,
            "list": [
                {"cid": 700_002, "oid": 500_100, "tim": "2026-11-06 00:05:09", "con": "dep", "fdn": "Ban A", "tdn": "Ban B"},
                {"cid": 700_001, "oid": 500_200, "tim": "2026-11-05 23:45:00", "con": "Aloo", "fdn": "Ban B"},
                {"cid": 700_002, "oid": 500_100, "tim": "2026-11-06 00:05:09", "con": "dep", "fdn": "Ban A"}
            ]
        }));
        assert_eq!(cmts.comments.iter().map(|c| c.cid).collect::<Vec<_>>(), vec![700_001, 700_002]);
        assert_eq!(cmts.comments[1].created_at_ms - cmts.comments[0].created_at_ms, (20 * 60 + 9) * 1000);
        assert!(cmts.has_more);

        let reacts = parse_reactions_list(&json!({
            "total_like": 5,
            "lmore": 1,
            "last_uid": 99,
            "list": [
                {"uid": 88, "dpn": "Reactor 1", "avt": "https://a.zadn.vn/r1.jpg", "reaction_info": {"id": 2}}
            ]
        }));
        assert_eq!(reacts.total_like, 5);
        assert!(reacts.has_more);
        assert_eq!(reacts.last_uid, 99);
        assert_eq!(reacts.list[0].reaction_id, 2);

        let push_json = br#"[{"item":{"tvb":"0 second ago","opType":1,"actId":105,"fei":"20964017079","body":"<a href=\"zm://Profile/555\">Alice &amp; Bob</a> reacted to your <a href=\"zm://Comment/1/2/1\">status</a>","uidFrom":555,"feedReactionId":2,"ts":1793897111619},"id":"9007199254740993","type":1}]"#;
        let (notifs, ack_ids) = parse_push_notifications(push_json);
        assert_eq!(notifs.len(), 1);
        assert_eq!(notifs[0].body, "Alice & Bob reacted to your status");
        assert_eq!(notifs[0].feed_id, 20_964_017_079);
        assert_eq!(notifs[0].reaction_id, 2);
        assert_eq!(ack_ids, vec![9_007_199_254_740_993]);
    }

    #[test]
    fn parses_direct_array_feed_detail_and_reactions() {
        let arr_feed = json!([
            {
                "holder_type": 0,
                "item": {
                    "fid": 610,
                    "ftype": 1,
                    "cts": 1_793_886_000_000_i64,
                    "header": {"uid": 11, "dpn": "Author One", "avt": ""},
                    "content": {"caption": "Wrapped item"},
                    "footer": {"numlike": 1, "numcmt": 0}
                }
            },
            {
                "fid": 605,
                "ftype": 1,
                "cts": 1_793_885_000_000_i64,
                "header": {"uid": 12, "dpn": "Author Two", "avt": ""},
                "content": {"caption": "Direct item"},
                "footer": {"numlike": 0, "numcmt": 0}
            }
        ]);

        let page = parse_timeline_feed(&arr_feed, None);
        assert_eq!(page.posts.iter().map(|p| p.fid).collect::<Vec<_>>(), vec![610, 605]);
        assert!(page.has_more);
        assert_eq!(
            page.next_cursor,
            Some(TimelineCursor {
                page: 1,
                last_feed_id: 605,
                max_feed_id: 610,
                feed_version: 0,
            })
        );

        let detail = parse_feed_detail(&arr_feed).expect("detail from array");
        assert_eq!(detail.fid, 610);
        assert_eq!(detail.caption, "Wrapped item");

        let reacts = parse_reactions_list(&json!([
            {"uid": 88, "dpn": "Reactor 1", "avt": "", "reaction_id": 3}
        ]));
        assert_eq!(reacts.list.len(), 1);
        assert_eq!(reacts.list[0].uid, 88);
        assert_eq!(reacts.list[0].reaction_id, 3);
    }
}
