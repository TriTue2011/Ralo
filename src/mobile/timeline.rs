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
// Android 26.11.02 LikeDetailBusiness (p4e.java): `s1((short) 614, …, (byte) 5)`. subcmd 0 ⇒ máy chủ trả 1001.
pub const SUBCMD_FEED_REACTIONS_LIST: i8 = 5;
// Danh mục nền bài Nhật ký: Android tar.d() → g1v.W0(12) (BackgroundPickerView đọc danh sách nhóm 12);
// cmd 1413/0, tham số int32 LE số nhóm. Nhóm 15 là hiệu ứng động (đo 13/12: 4 mục, không phải nền).
pub const CMD_TYPO_CATALOG: i16 = 1413;
pub const SUBCMD_TYPO_CATALOG: i8 = 0;
pub const TYPO_CATALOG_GROUP_FEED: i32 = 12;
pub const CMD_FEED_REACTION: i16 = 189;
pub const SUBCMD_FEED_REACTION: i8 = 5;
// tham-khao/apk-26-11-02/java-dex2/sources/defpackage/co20.java:141-177
pub const CMD_FEED_UNREACT: i16 = 190;
pub const SUBCMD_FEED_UNREACT: i8 = 3;
pub const CMD_FEED_COMMENT: i16 = 188;
pub const SUBCMD_FEED_COMMENT: i8 = 5;
pub const CMD_FEED_POST_TEXT: i16 = 1233;
pub const SUBCMD_FEED_POST_TEXT: i8 = 4;
pub const CMD_FEED_POST_PHOTO: i16 = 1796;
pub const SUBCMD_FEED_POST_PHOTO: i8 = 1;
// tham-khao/apk-26-11-02/java-dex4/sources/defpackage/ggj.java:7-62
pub const CMD_FEED_POST_ALBUM: i16 = 1245;
pub const SUBCMD_FEED_POST_ALBUM: i8 = 11;
// tham-khao/apk-26-11-02/java-dex4/sources/defpackage/ggj.java:166-216
pub const CMD_FEED_POST_VIDEO: i16 = 1606;
pub const SUBCMD_FEED_POST_VIDEO: i8 = 3;
pub const CMD_FEED_DELETE: i16 = 296;
pub const SUBCMD_FEED_DELETE: i8 = 0;
pub const CMD_NOTIFICATION_ACK: i16 = 601;
pub const SUBCMD_NOTIFICATION_ACK: i8 = 0;
// tham-khao/apk-26-11-02/java-dex/sources/defpackage/g1v.java:4297-4329
pub const CMD_LINK_PREVIEW: i16 = 194;
pub const SUBCMD_LINK_PREVIEW: i8 = 1;
// tham-khao/apk-26-11-02/java-dex/sources/defpackage/g1v.java:3461-3483
pub const CMD_STICKER_CATES: i16 = 177;
pub const SUBCMD_STICKER_CATES: i8 = 0;
// tham-khao/apk-26-11-02/java-dex/sources/defpackage/g1v.java:623-657, kx7.java:40,47,63
pub const CMD_STICKER_ITEMS: i16 = 172;
pub const SUBCMD_STICKER_ITEMS: i8 = 4;
// tham-khao/apk-26-11-02/java-dex/sources/defpackage/g1v.java:5619-5656
pub const CMD_MUSIC_CATALOG: i16 = 1877;
pub const SUBCMD_MUSIC_CATALOG: i8 = 0;
// tham-khao/apk-26-11-02/java-dex/sources/defpackage/g1v.java:8152-8188
pub const CMD_MUSIC_SEARCH: i16 = 1875;
pub const SUBCMD_MUSIC_SEARCH: i8 = 0;
// tham-khao/apk-26-11-02/java-dex/sources/defpackage/g1v.java:8022-8056
pub const CMD_MUSIC_INFO: i16 = 1876;
pub const SUBCMD_MUSIC_INFO: i8 = 0;
// tham-khao/apk-26-11-02/java-dex4/sources/defpackage/kmb.java:68-83, LocationPickerView.java:381-399
pub const CMD_FEED_NEARBY_PLACES: i16 = 813;
pub const SUBCMD_FEED_NEARBY_PLACES: i8 = 0;
// tham-khao/apk-26-11-02/java-dex4/sources/com/zing/zalo/social/features/update_feed/post_feed/presentation/fpf/UpdateStatusView.java:961,986
pub const MAX_PRIVACY_IDS: usize = 100;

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
    Some = 2,
    Except = 3,
}

impl PostPrivacy {
    pub fn as_i16(self) -> i16 {
        self as i16
    }

    pub fn requires_list(self) -> bool {
        matches!(self, Self::Some | Self::Except)
    }

    pub fn from_str_or_default(raw: Option<&str>) -> Self {
        match raw.map(str::trim).map(str::to_ascii_lowercase).as_deref() {
            Some("friends" | "0" | "public") => Self::Friends,
            Some("some" | "2") => Self::Some,
            Some("except" | "3") => Self::Except,
            _ => Self::OnlyMe,
        }
    }

    pub fn from_json_or_default(val: Option<&Value>) -> Self {
        match val {
            Some(Value::String(s)) => Self::from_str_or_default(Some(s)),
            Some(Value::Number(n)) => match n.as_i64() {
                Some(0) => Self::Friends,
                Some(2) => Self::Some,
                Some(3) => Self::Except,
                _ => Self::OnlyMe,
            },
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
    #[serde(default)]
    pub layout: Option<Value>,
    pub photo_id: i64,
    pub thumb: String,
    #[serde(default)]
    pub origin: String,
    pub width: i32,
    pub height: i32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TimelineVideo {
    #[serde(default)]
    pub hls: String,
    #[serde(default)]
    pub origin: String,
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
    #[serde(default)]
    pub album: Option<Value>,
    #[serde(default)]
    pub items: Vec<Value>,
    #[serde(default)]
    pub photo_coordinates: Option<Value>,
    #[serde(default)]
    pub song: Option<Value>,
    #[serde(default)]
    pub location: Option<Value>,
    #[serde(default)]
    pub tags: Vec<Value>,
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
    #[serde(default)]
    pub sticker_id: i32,
    #[serde(default)]
    pub sticker_cate_id: i32,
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

/// Bố cục theo Android p4e.java + g620.a/b/c: đầu gói 9 byte (i16 0, loại máy, phiên bản i32,
/// i16 số lần thử lại = 0), feed_id i64, 100 i32 (Android ghi cứng), loại thiết bị i32,
/// lastUidLoaded dạng chuỗi (i16 độ dài + UTF-8, rỗng ở trang đầu), TrackingSource rỗng
/// (i16 0 + i32 0), sourceFeedMemoryId i64 = 0.
pub fn build_reactions_list_params(feed_id: i64, last_uid: i64, device_type: i32) -> Vec<u8> {
    let cursor = if last_uid > 0 { last_uid.to_string() } else { String::new() };
    let mut out = Vec::with_capacity(41 + cursor.len());
    out.extend_from_slice(&0_i16.to_le_bytes());
    out.push(CLIENT_TYPE_IOS);
    out.extend_from_slice(&CLIENT_VERSION_IOS.to_le_bytes());
    out.extend_from_slice(&0_i16.to_le_bytes());
    out.extend_from_slice(&feed_id.to_le_bytes());
    out.extend_from_slice(&100_i32.to_le_bytes());
    out.extend_from_slice(&device_type.to_le_bytes());
    out.extend_from_slice(&(cursor.len() as u16).to_le_bytes());
    out.extend_from_slice(cursor.as_bytes());
    out.extend_from_slice(&0_i16.to_le_bytes());
    out.extend_from_slice(&0_i32.to_le_bytes());
    out.extend_from_slice(&0_i64.to_le_bytes());
    out
}

pub fn build_react_params(
    feed_id: i64,
    new_reaction_id: i32,
    current_reaction_id: i32,
    source: i16,
) -> Vec<u8> {
    build_react_params_with_context(feed_id, new_reaction_id, current_reaction_id, source, 0)
}

/// tham-khao/apk-26-11-02/java-dex2/sources/defpackage/co20.java:17-22
pub fn build_react_params_with_context(
    feed_id: i64,
    new_reaction_id: i32,
    current_reaction_id: i32,
    source: i16,
    react_context: i32,
) -> Vec<u8> {
    let json_str = format!(
        r##"{{"new_reaction_id":{new_reaction_id},"current_reaction_id":{current_reaction_id},"enable_reactions":true,"react_context":{react_context}}}"##
    );
    let json_bytes = json_str.as_bytes();
    let reaction_field = if new_reaction_id > 0 { new_reaction_id } else { 1 };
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
    out.extend_from_slice(&reaction_field.to_le_bytes());
    out.extend_from_slice(&0_i64.to_le_bytes());
    out
}

/// tham-khao/apk-26-11-02/java-dex2/sources/defpackage/co20.java:141-177
pub fn build_unreact_params(
    feed_id: i64,
    current_reaction_id: i32,
    source: i16,
) -> Vec<u8> {
    let json_str = format!(
        r##"{{"new_reaction_id":0,"current_reaction_id":{current_reaction_id},"enable_reactions":true,"react_context":0}}"##
    );
    let json_bytes = json_str.as_bytes();
    let mut out = Vec::with_capacity(33 + json_bytes.len());
    out.extend_from_slice(&0_i16.to_le_bytes());
    out.push(CLIENT_TYPE_IOS);
    out.extend_from_slice(&CLIENT_VERSION_IOS.to_le_bytes());
    out.extend_from_slice(&0_i16.to_le_bytes());
    out.extend_from_slice(&feed_id.to_le_bytes());
    out.extend_from_slice(&source.to_le_bytes());
    out.extend_from_slice(&(json_bytes.len() as i32).to_le_bytes());
    out.extend_from_slice(json_bytes);
    out.extend_from_slice(&0_i16.to_le_bytes());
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

/// Wire layouts: ZolaFeedComposer.swift:7-11 (text), :18-20 (photo).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PostExtras {
    #[serde(default)]
    pub typofeed_id: i32,
    #[serde(default)]
    pub tags: Vec<i32>,
    #[serde(default)]
    pub privacy_ids: Vec<i32>,
    pub location: Option<PostLocation>,
    #[serde(default)]
    pub checkin: bool,
    #[serde(default)]
    pub sticker_id: i32,
    #[serde(default)]
    pub song: Option<PostSong>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PostSong {
    pub id: String,
    #[serde(default)]
    pub enable_lyric: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PostLocation {
    pub longitude: f64,
    pub latitude: f64,
    pub name: String,
}

pub fn validate_privacy(privacy: PostPrivacy, privacy_ids: &[i32]) -> Result<(), MobileError> {
    if privacy.requires_list() {
        if privacy_ids.is_empty() {
            return Err(MobileError::InvalidArgument("privacy_ids_trong".into()));
        }
        if privacy_ids.len() > MAX_PRIVACY_IDS {
            return Err(MobileError::InvalidArgument("privacy_ids_qua_100".into()));
        }
        if privacy_ids.iter().any(|id| *id <= 0) {
            return Err(MobileError::InvalidArgument("privacy_ids_khong_hop_le".into()));
        }
    } else if !privacy_ids.is_empty() {
        return Err(MobileError::InvalidArgument("privacy_ids_khong_ap_dung".into()));
    }
    Ok(())
}

impl PostExtras {
    pub fn validate(&self) -> Result<(), MobileError> {
        if self.typofeed_id < 0 {
            return Err(MobileError::InvalidArgument("typofeed_id_khong_hop_le".into()));
        }
        if self.sticker_id < 0 {
            return Err(MobileError::InvalidArgument("sticker_id_khong_hop_le".into()));
        }
        if let Some(s) = &self.song {
            if s.id.trim().is_empty() || s.id.len() > i16::MAX as usize {
                return Err(MobileError::InvalidArgument("song_khong_hop_le".into()));
            }
        }
        if self.tags.len() > 255 || self.tags.iter().any(|id| *id <= 0) {
            return Err(MobileError::InvalidArgument("tags_khong_hop_le".into()));
        }
        if self.privacy_ids.len() > MAX_PRIVACY_IDS {
            return Err(MobileError::InvalidArgument("privacy_ids_qua_100".into()));
        }
        if self.privacy_ids.iter().any(|id| *id <= 0) {
            return Err(MobileError::InvalidArgument("privacy_ids_khong_hop_le".into()));
        }
        if let Some(l) = &self.location {
            if !l.longitude.is_finite() || !l.latitude.is_finite()
                || !(-180.0..=180.0).contains(&l.longitude)
                || !(-90.0..=90.0).contains(&l.latitude) || l.name.len() > i16::MAX as usize {
                return Err(MobileError::InvalidArgument("location_khong_hop_le".into()));
            }
        } else if self.checkin {
            return Err(MobileError::InvalidArgument("checkin_thieu_location".into()));
        }
        Ok(())
    }

    fn append_location(&self, out: &mut Vec<u8>, wide: bool) {
        let (lon, lat, name) = self.location.as_ref()
            .map(|l| (l.longitude, l.latitude, l.name.as_str())).unwrap_or((-1.0, -1.0, ""));
        out.extend_from_slice(&lon.to_le_bytes());
        out.extend_from_slice(&lat.to_le_bytes());
        if wide { out.extend_from_slice(&(name.len() as i32).to_le_bytes()); }
        else { out.extend_from_slice(&(name.len() as i16).to_le_bytes()); }
        out.extend_from_slice(name.as_bytes());
    }

    /// Wire layout (APK 26.11.02 j620.java:216-255):
    /// - wide=false (1233/4 text/sticker/link, j620.r): privacy i16 LE, count i16 LE, uids i32 LE[]
    /// - wide=true  (1796/1, 1245/11, 1606/3, j620.q): privacy i32 LE, count i32 LE, uids i32 LE[]
    fn append_privacy(&self, out: &mut Vec<u8>, privacy: PostPrivacy, wide: bool) {
        if wide {
            out.extend_from_slice(&(privacy.as_i16() as i32).to_le_bytes());
            out.extend_from_slice(&(self.privacy_ids.len() as i32).to_le_bytes());
        } else {
            out.extend_from_slice(&privacy.as_i16().to_le_bytes());
            out.extend_from_slice(&(self.privacy_ids.len() as i16).to_le_bytes());
        }
        for id in &self.privacy_ids {
            out.extend_from_slice(&id.to_le_bytes());
        }
    }
}

fn append_client_header_9b(out: &mut Vec<u8>) {
    out.extend_from_slice(&0_i16.to_le_bytes());
    out.push(CLIENT_TYPE_IOS);
    out.extend_from_slice(&CLIENT_VERSION_IOS.to_le_bytes());
    out.extend_from_slice(&0_i16.to_le_bytes());
}

fn append_song_info(out: &mut Vec<u8>, song: Option<&PostSong>) {
    match song {
        None => {
            out.extend_from_slice(&0_i16.to_le_bytes());
            out.push(0_u8);
        }
        Some(s) => {
            let id_bytes = s.id.trim().as_bytes();
            out.extend_from_slice(&(id_bytes.len() as i16).to_le_bytes());
            out.extend_from_slice(id_bytes);
            out.push(u8::from(s.enable_lyric));
        }
    }
}

pub fn build_create_text_post_params(
    text: &str,
    privacy: PostPrivacy,
    typofeed: Option<&TypofeedInfo>,
    timestamp_ms: i64,
    device_type: i32,
) -> Result<Vec<u8>, MobileError> {
    build_create_text_post_with_extras(text, privacy, typofeed, timestamp_ms, device_type, &PostExtras::default())
}

pub fn build_create_text_post_with_extras(
    text: &str, privacy: PostPrivacy, typofeed: Option<&TypofeedInfo>,
    timestamp_ms: i64, device_type: i32, extras: &PostExtras,
) -> Result<Vec<u8>, MobileError> {
    extras.validate()?;
    validate_privacy(privacy, &extras.privacy_ids)?;
    if extras.sticker_id > 0 && (typofeed.is_some() || extras.typofeed_id > 0) {
        return Err(MobileError::InvalidArgument("chua_ho_tro:sticker.typofeed".into()));
    }
    if extras.song.is_some() {
        return Err(MobileError::InvalidArgument("chua_ho_tro:text.song".into()));
    }
    if typofeed.is_some() && extras.typofeed_id == 0 {
        return Err(MobileError::InvalidArgument("typofeed_thieu_id".into()));
    }
    if typofeed.is_some_and(|tf| !tf.ratio.is_finite() || tf.ratio <= 0.0) {
        return Err(MobileError::InvalidArgument("typofeed_ratio_khong_hop_le".into()));
    }
    if extras.sticker_id == 0 && text.trim().is_empty() {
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
    append_client_header_9b(&mut out);
    out.extend_from_slice(&extras.sticker_id.to_le_bytes());
    out.extend_from_slice(&device_type.to_le_bytes());
    out.extend_from_slice(&timestamp_ms.to_le_bytes());
    out.extend_from_slice(&(text_bytes.len() as i32).to_le_bytes());
    out.extend_from_slice(text_bytes);
    out.push(extras.tags.len() as u8);
    for id in &extras.tags { out.extend_from_slice(&id.to_le_bytes()); }
    extras.append_location(&mut out, false);
    extras.append_privacy(&mut out, privacy, false);
    out.push(0_u8); // addMutualTimeline

    out.extend_from_slice(&extras.typofeed_id.to_le_bytes());
    if let Some(tf) = typofeed {
        out.extend_from_slice(&tf.text_color.to_le_bytes());
        out.extend_from_slice(&tf.bg_color.to_le_bytes());
        out.extend_from_slice(&tf.ratio.to_le_bytes());
        out.extend_from_slice(&tf.align.to_le_bytes());
        out.extend_from_slice(&tf.type_bg_render.to_le_bytes());
    } else {
        out.extend_from_slice(&(-1_i32).to_le_bytes());
        out.extend_from_slice(&(-1_i32).to_le_bytes());
        out.extend_from_slice(&(-1.0_f64).to_le_bytes());
        out.extend_from_slice(&(-1_i32).to_le_bytes());
        out.extend_from_slice(&(-1_i32).to_le_bytes());
    }

    out.push(u8::from(extras.checkin)); // checkin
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
    build_create_photo_post_with_extras(photo_id, caption, privacy, width, height, timestamp_ms, device_type, &PostExtras::default())
}

pub fn build_create_photo_post_with_extras(
    photo_id: i64, caption: &str, privacy: PostPrivacy, width: i32, height: i32,
    timestamp_ms: i64, device_type: i32, extras: &PostExtras,
) -> Result<Vec<u8>, MobileError> {
    extras.validate()?;
    validate_privacy(privacy, &extras.privacy_ids)?;
    if extras.checkin {
        return Err(MobileError::InvalidArgument("chua_ho_tro:photo.checkin".into()));
    }
    if extras.sticker_id > 0 {
        return Err(MobileError::InvalidArgument("chua_ho_tro:photo.sticker_id".into()));
    }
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
    append_client_header_9b(&mut out);
    out.extend_from_slice(&photo_id.to_le_bytes());
    out.extend_from_slice(&timestamp_ms.to_le_bytes());
    out.extend_from_slice(&(caption_bytes.len() as i32).to_le_bytes());
    out.extend_from_slice(caption_bytes);
    out.extend_from_slice(&(extras.tags.len() as i32).to_le_bytes());
    for id in &extras.tags { out.extend_from_slice(&id.to_le_bytes()); }
    out.extend_from_slice(&device_type.to_le_bytes());
    extras.append_location(&mut out, true);
    extras.append_privacy(&mut out, privacy, true);
    out.extend_from_slice(&width.to_le_bytes());
    out.extend_from_slice(&height.to_le_bytes());
    out.push(0_u8);
    out.extend_from_slice(&0_i32.to_le_bytes());
    out.extend_from_slice(&extras.typofeed_id.to_le_bytes()); // server template ID
    out.extend_from_slice(&PHOTO_POST_TRACKING_SOURCE.to_le_bytes());
    out.extend_from_slice(&(params_bytes.len() as i32).to_le_bytes());
    out.extend_from_slice(params_bytes);
    out.extend_from_slice(&0_i64.to_le_bytes());
    append_song_info(&mut out, extras.song.as_ref());
    out.extend_from_slice(&0_i16.to_le_bytes());
    Ok(out)
}

/// tham-khao/apk-26-11-02/java-dex4/sources/defpackage/ggj.java:7-62, rt9.java:167-202
pub fn build_create_album_post_params(
    photos: &[(i64, i32, i32)],
    caption: &str,
    privacy: PostPrivacy,
    timestamp_ms: i64,
    device_type: i32,
    extras: &PostExtras,
) -> Result<Vec<u8>, MobileError> {
    extras.validate()?;
    validate_privacy(privacy, &extras.privacy_ids)?;
    if extras.checkin {
        return Err(MobileError::InvalidArgument("chua_ho_tro:album.checkin".into()));
    }
    if extras.sticker_id > 0 {
        return Err(MobileError::InvalidArgument("chua_ho_tro:album.sticker_id".into()));
    }
    if !(2..=20).contains(&photos.len()) {
        return Err(MobileError::InvalidArgument(
            "Số lượng ảnh album phải từ 2 đến 20".into(),
        ));
    }
    if photos.iter().any(|&(pid, w, h)| pid <= 0 || w <= 0 || h <= 0) {
        return Err(MobileError::InvalidArgument(
            "Thông tin ảnh album không hợp lệ".into(),
        ));
    }
    let caption_bytes = caption.as_bytes();
    if caption_bytes.len() > MAX_POST_UTF8_BYTES {
        return Err(MobileError::InvalidArgument(
            "Chú thích vượt quá 10000 byte".into(),
        ));
    }
    if timestamp_ms <= 0 {
        return Err(MobileError::InvalidArgument(
            "Thời điểm đăng bài không hợp lệ".into(),
        ));
    }
    let params_bytes = PHOTO_POST_TRACKING_PARAMS.as_bytes();

    let mut out = Vec::with_capacity(140 + photos.len() * 16 + caption_bytes.len() + params_bytes.len());
    out.extend_from_slice(&(photos.len() as i32).to_le_bytes());
    for &(pid, _, _) in photos {
        out.extend_from_slice(&pid.to_le_bytes());
    }
    out.extend_from_slice(&device_type.to_le_bytes());
    out.extend_from_slice(&(caption_bytes.len() as i32).to_le_bytes());
    out.extend_from_slice(caption_bytes);
    out.extend_from_slice(&(extras.tags.len() as i32).to_le_bytes());
    for id in &extras.tags {
        out.extend_from_slice(&id.to_le_bytes());
    }
    out.extend_from_slice(&timestamp_ms.to_le_bytes());
    extras.append_location(&mut out, true);
    extras.append_privacy(&mut out, privacy, true);
    for &(_, w, h) in photos {
        out.extend_from_slice(&w.to_le_bytes());
        out.extend_from_slice(&h.to_le_bytes());
    }
    out.push(0_u8); // addMutualTimeline
    out.extend_from_slice(&extras.typofeed_id.to_le_bytes());
    append_client_header_9b(&mut out);
    out.extend_from_slice(&PHOTO_POST_TRACKING_SOURCE.to_le_bytes());
    out.extend_from_slice(&(params_bytes.len() as i32).to_le_bytes());
    out.extend_from_slice(params_bytes);
    out.extend_from_slice(&0_i64.to_le_bytes()); // profileAlbumId
    append_song_info(&mut out, extras.song.as_ref());
    for _ in 0..6 {
        out.extend_from_slice(&0_i32.to_le_bytes()); // layoutType + 5 gradient/color fields
    }
    out.extend_from_slice(&1_i16.to_le_bytes()); // layoutSubType = 1
    out.extend_from_slice(&0_i16.to_le_bytes()); // hasGroupChatInfo = 0
    Ok(out)
}

/// tham-khao/apk-26-11-02/java-dex/sources/defpackage/g1v.java:4297-4329
pub fn build_link_preview_params(url: &str) -> Result<Vec<u8>, MobileError> {
    let trimmed = url.trim();
    if trimmed.is_empty() || trimmed.len() > i16::MAX as usize {
        return Err(MobileError::InvalidArgument("URL xem trước không hợp lệ".into()));
    }
    let bytes = trimmed.as_bytes();
    let mut out = Vec::with_capacity(7 + bytes.len());
    out.push(CLIENT_TYPE_IOS);
    out.extend_from_slice(&CLIENT_VERSION_IOS.to_le_bytes());
    out.extend_from_slice(&(bytes.len() as i16).to_le_bytes());
    out.extend_from_slice(bytes);
    Ok(out)
}

/// tham-khao/apk-26-11-02/java-dex/sources/defpackage/g1v.java:3461-3483
pub fn build_sticker_cates_params() -> Vec<u8> {
    let mut out = Vec::with_capacity(10);
    out.extend_from_slice(&1_i16.to_le_bytes());
    out.extend_from_slice(&0_i16.to_le_bytes());
    out.extend_from_slice(&0_i16.to_le_bytes());
    out.extend_from_slice(&0_i16.to_le_bytes());
    out.extend_from_slice(&0_i16.to_le_bytes());
    out
}

/// tham-khao/apk-26-11-02/java-dex/sources/defpackage/g1v.java:623-657, kx7.java:40,47,63
pub fn build_sticker_items_params(
    cate_id: i32,
    source: i32,
    order: i32,
) -> Result<Vec<u8>, MobileError> {
    if cate_id <= 0 {
        return Err(MobileError::InvalidArgument("Mã bộ sticker không hợp lệ".into()));
    }
    let mut out = Vec::with_capacity(12);
    out.extend_from_slice(&cate_id.to_le_bytes());
    out.extend_from_slice(&source.to_le_bytes());
    out.extend_from_slice(&order.to_le_bytes());
    Ok(out)
}

/// tham-khao/apk-26-11-02/java-dex/sources/defpackage/g1v.java:5619-5656
pub fn build_music_catalog_params(cate_id: i16, page_size: i16, page: i16, lang: u8) -> Vec<u8> {
    let mut out = Vec::with_capacity(16);
    append_client_header_9b(&mut out);
    out.extend_from_slice(&cate_id.to_le_bytes());
    out.extend_from_slice(&page_size.to_le_bytes());
    out.extend_from_slice(&page.to_le_bytes());
    out.push(lang);
    out
}

/// tham-khao/apk-26-11-02/java-dex/sources/defpackage/g1v.java:8152-8188
pub fn build_music_search_params(
    query: &str,
    count: i16,
    country_code: i16,
) -> Result<Vec<u8>, MobileError> {
    let q = query.trim();
    if q.is_empty() || q.len() > 1024 {
        return Err(MobileError::InvalidArgument("Từ khoá tìm nhạc không hợp lệ".into()));
    }
    let bytes = q.as_bytes();
    let mut out = Vec::with_capacity(17 + bytes.len());
    append_client_header_9b(&mut out);
    out.extend_from_slice(&(bytes.len() as i32).to_le_bytes());
    out.extend_from_slice(bytes);
    out.extend_from_slice(&count.to_le_bytes());
    out.extend_from_slice(&country_code.to_le_bytes());
    Ok(out)
}

/// tham-khao/apk-26-11-02/java-dex/sources/defpackage/g1v.java:8022-8056
pub fn build_music_info_params(song_id: &str) -> Result<Vec<u8>, MobileError> {
    let id = song_id.trim();
    if id.is_empty() || id.len() > 1024 {
        return Err(MobileError::InvalidArgument("Mã bài hát không hợp lệ".into()));
    }
    let bytes = id.as_bytes();
    let mut out = Vec::with_capacity(13 + bytes.len());
    append_client_header_9b(&mut out);
    out.extend_from_slice(&(bytes.len() as i32).to_le_bytes());
    out.extend_from_slice(bytes);
    Ok(out)
}

pub fn build_delete_post_params(feed_id: i64) -> Vec<u8> {
    feed_id.to_le_bytes().to_vec()
}

/// tham-khao/apk-26-11-02/java-dex4/sources/defpackage/ggj.java:166-216, jco.java:968-976
pub fn build_create_video_post_params(
    video_id: &str,
    caption: &str,
    privacy: PostPrivacy,
    width: i32,
    height: i32,
    timestamp_ms: i64,
    extras: &PostExtras,
) -> Result<Vec<u8>, MobileError> {
    extras.validate()?;
    validate_privacy(privacy, &extras.privacy_ids)?;
    if extras.checkin {
        return Err(MobileError::InvalidArgument("chua_ho_tro:video.checkin".into()));
    }
    if extras.sticker_id > 0 {
        return Err(MobileError::InvalidArgument("chua_ho_tro:video.sticker_id".into()));
    }
    if extras.song.is_some() {
        return Err(MobileError::InvalidArgument("chua_ho_tro:video.song".into()));
    }
    let vid_trimmed = video_id.trim();
    if vid_trimmed.is_empty() || vid_trimmed.len() > 1024 {
        return Err(MobileError::InvalidArgument("Mã video không hợp lệ".into()));
    }
    if width <= 0 || height <= 0 {
        return Err(MobileError::InvalidArgument(
            "Kích thước video không hợp lệ".into(),
        ));
    }
    let caption_bytes = caption.as_bytes();
    if caption_bytes.len() > MAX_POST_UTF8_BYTES {
        return Err(MobileError::InvalidArgument(
            "Chú thích vượt quá 10000 byte".into(),
        ));
    }
    if timestamp_ms <= 0 {
        return Err(MobileError::InvalidArgument(
            "Thời điểm đăng bài không hợp lệ".into(),
        ));
    }

    let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    {
        use std::io::Write as _;
        encoder
            .write_all(b"")
            .map_err(|e| MobileError::Crypto(format!("gzip cameraLog failed: {e}")))?;
    }
    let gzip_camera_log = encoder
        .finish()
        .map_err(|e| MobileError::Crypto(format!("gzip cameraLog finish failed: {e}")))?;

    let vid_bytes = vid_trimmed.as_bytes();
    let params_bytes = PHOTO_POST_TRACKING_PARAMS.as_bytes();
    let mut out = Vec::with_capacity(
        110 + vid_bytes.len() + caption_bytes.len() + gzip_camera_log.len() + params_bytes.len(),
    );
    out.push(CLIENT_TYPE_IOS);
    out.extend_from_slice(&CLIENT_VERSION_IOS.to_le_bytes());
    out.extend_from_slice(&1_i32.to_le_bytes());
    out.extend_from_slice(&(vid_bytes.len() as i32).to_le_bytes());
    out.extend_from_slice(vid_bytes);
    out.extend_from_slice(&(caption_bytes.len() as i32).to_le_bytes());
    out.extend_from_slice(caption_bytes);
    out.extend_from_slice(&(extras.tags.len() as i32).to_le_bytes());
    for id in &extras.tags {
        out.extend_from_slice(&id.to_le_bytes());
    }
    out.extend_from_slice(&timestamp_ms.to_le_bytes());
    extras.append_location(&mut out, true);
    extras.append_privacy(&mut out, privacy, true);
    out.extend_from_slice(&width.to_le_bytes());
    out.extend_from_slice(&height.to_le_bytes());
    out.push(0_u8); // addMutualTimeline
    out.extend_from_slice(&0_i32.to_le_bytes());
    out.extend_from_slice(&(gzip_camera_log.len() as i32).to_le_bytes());
    out.extend_from_slice(&gzip_camera_log);
    out.extend_from_slice(&extras.typofeed_id.to_le_bytes());
    out.extend_from_slice(&PHOTO_POST_TRACKING_SOURCE.to_le_bytes());
    out.extend_from_slice(&(params_bytes.len() as i32).to_le_bytes());
    out.extend_from_slice(params_bytes);
    out.extend_from_slice(&0_i64.to_le_bytes()); // profileAlbumId
    Ok(out)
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

/// Wire layout (APK 26.11.02 kmb.java:68-83, LocationPickerView.java:381-399):
/// 25 bytes LE: lon f64, lat f64, page i32 (1-indexed), limit i32 (1..=50), src_type u8.
pub fn build_nearby_places_params(
    longitude: f64,
    latitude: f64,
    page: i32,
    limit: i32,
    src_type: u8,
) -> Result<Vec<u8>, MobileError> {
    if !longitude.is_finite()
        || !latitude.is_finite()
        || !(-180.0..=180.0).contains(&longitude)
        || !(-90.0..=90.0).contains(&latitude)
    {
        return Err(MobileError::InvalidArgument("toa_do_khong_hop_le".into()));
    }
    if page < 1 || !(1..=50).contains(&limit) {
        return Err(MobileError::InvalidArgument(
            "tham_so_dia_diem_khong_hop_le".into(),
        ));
    }
    let mut out = Vec::with_capacity(25);
    out.extend_from_slice(&longitude.to_le_bytes());
    out.extend_from_slice(&latitude.to_le_bytes());
    out.extend_from_slice(&page.to_le_bytes());
    out.extend_from_slice(&limit.to_le_bytes());
    out.push(src_type);
    Ok(out)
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
        .map(|d| val_i32(d.get("w").or_else(|| d.get("width"))))
        .filter(|&w| w > 0)
        .unwrap_or_else(|| val_i32(obj.get("width")));
    let height = dim
        .map(|d| val_i32(d.get("h").or_else(|| d.get("height"))))
        .filter(|&h| h > 0)
        .unwrap_or_else(|| val_i32(obj.get("height")));
    let resolved_thumb = if thumb.is_empty() { origin.clone() } else { thumb };
    let resolved_origin = if origin.is_empty() { resolved_thumb.clone() } else { origin };
    Some(TimelinePhoto {
        layout: obj.get("layout").cloned(),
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
    if video_id.is_empty() && media_id.is_empty() && thumb.is_empty()
        && val_str(vid.get("origin")).is_empty() && val_str(vid.get("hls")).is_empty() {
        return None;
    }
    let dim = content.get("video_dimension").and_then(Value::as_object);
    let width = dim.map_or(0, |d| val_i32(d.get("w").or_else(|| d.get("width"))));
    let height = dim.map_or(0, |d| val_i32(d.get("h").or_else(|| d.get("height"))));
    Some(TimelineVideo {
        hls: val_str(vid.get("hls")),
        origin: val_str(vid.get("origin")),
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
    let image = first_non_empty_str(content, &["link_image_original", "link_image"]);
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
    let info: TypofeedInfo = serde_json::from_value(content.get("typofeed_info")?.clone()).ok()?;
    (info.ratio.is_finite() && info.ratio > 0.0).then_some(info)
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

    let sticker_id = content
        .map_or(0, |c| val_i32(c.get("stickerId").or_else(|| c.get("sticker_id"))))
        .max(0);
    let sticker_cate_id = content
        .map_or(0, |c| val_i32(c.get("cateId").or_else(|| c.get("cate_id"))))
        .max(0);

    Some(TimelinePost {
        album: content.and_then(|c| c.get("album")).cloned(),
        items: content.and_then(|c| c.get("items")).and_then(Value::as_array).cloned().unwrap_or_default(),
        photo_coordinates: content.and_then(|c| c.get("photo_coordinates")).cloned(),
        song: content.and_then(|c| c.get("song")).cloned(),
        location: content.and_then(|c| c.get("location")).cloned(),
        tags: content.and_then(|c| c.get("tags")).or_else(|| obj.get("tags")).and_then(Value::as_array).cloned().unwrap_or_default(),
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
        sticker_id,
        sticker_cate_id,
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

/// tham-khao/apk-26-11-02/java-dex4/sources/com/zing/zalo/control/LinkAttachment.java:19-65
pub fn parse_link_preview(data: &Value) -> Value {
    let empty = serde_json::Map::new();
    let obj = data.as_object().unwrap_or(&empty);
    let url = val_str(obj.get("url"));
    let title = val_str(obj.get("title"));
    let desc = first_non_empty_str(obj, &["link_desc", "desc"]);
    let source = first_non_empty_str(obj, &["src", "source"]);
    let thumb = obj
        .get("thumbs")
        .and_then(Value::as_array)
        .and_then(|a| a.first())
        .map(|v| val_str(Some(v)))
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| val_str(obj.get("thumb")));
    let width = val_i32(obj.get("tWidth").or_else(|| obj.get("width")));
    let height = val_i32(obj.get("tHeight").or_else(|| obj.get("height")));
    let icon = first_non_empty_str(obj, &["icon", "logo"]);
    serde_json::json!({
        "url": url,
        "title": title,
        "desc": desc,
        "source": source,
        "thumb": thumb,
        "width": width,
        "height": height,
        "icon": icon,
    })
}

/// tham-khao/apk-26-11-02/java-dex5/sources/defpackage/coo.java:31-150
pub fn parse_sticker_cates(data: &Value) -> Vec<Value> {
    let Some(arr) = data
        .get("cates")
        .and_then(Value::as_array)
        .or_else(|| data.get("data").and_then(|d| d.get("cates")).and_then(Value::as_array))
        .or_else(|| data.as_array())
    else {
        return Vec::new();
    };
    let mut out = Vec::with_capacity(arr.len());
    for entry in arr {
        let Some(obj) = entry.as_object() else {
            continue;
        };
        let id_i64 = first_pos_i64(obj, &["id", "cateId", "cate_id"]);
        let Ok(id) = i32::try_from(id_i64) else {
            continue;
        };
        if id <= 0 {
            continue;
        }
        let name = val_str(obj.get("name"));
        let desc = val_str(obj.get("desc"));
        let icon = first_non_empty_str(obj, &["iconPreview", "iconUrl", "icon"]);
        let thumb = first_non_empty_str(obj, &["thumbImg", "thumbUrl", "thumb"]);
        let total_image = val_i32(obj.get("totalImage").or_else(|| obj.get("total_image")));
        let source = val_str(obj.get("source"));
        out.push(serde_json::json!({
            "id": id,
            "name": name,
            "desc": desc,
            "icon": icon,
            "thumb": thumb,
            "total_image": total_image,
            "source": source,
        }));
    }
    out
}

/// tham-khao/apk-26-11-02/java-dex3/sources/defpackage/jx7.java:118-210, soo.java:14-60, d17.java:55
pub fn parse_sticker_items(data: &Value, fallback_cate_id: i32) -> Vec<Value> {
    let Some(arr) = data
        .get("list")
        .and_then(Value::as_array)
        .or_else(|| data.get("data").and_then(|d| d.get("list")).and_then(Value::as_array))
        .or_else(|| data.as_array())
    else {
        return Vec::new();
    };
    let mut out = Vec::with_capacity(arr.len());
    for entry in arr {
        let Some(obj) = entry.as_object() else {
            continue;
        };
        let id_i64 = first_pos_i64(obj, &["id", "stickerId", "sticker_id"]);
        let Ok(id) = i32::try_from(id_i64) else {
            continue;
        };
        if id <= 0 {
            continue;
        }
        let raw_cate = val_i32(obj.get("cateId").or_else(|| obj.get("cate_id")));
        let cate_id = if raw_cate > 0 { raw_cate } else { fallback_cate_id };
        let text = val_str(obj.get("text"));
        let st_type = val_i32(obj.get("type"));
        let thumb = first_non_empty_str(obj, &["thumbUrl", "uri", "url", "thumb"]);
        let url = if thumb.starts_with("https://") || thumb.starts_with("http://") {
            thumb.clone()
        } else {
            format!(
                "{}/api/emoticon/sticker?&eid={id}&size=130",
                crate::mobile::constants::DEFAULT_STICKERS_DOWNLOAD_HOST.trim_end_matches('/')
            )
        };
        let resolved_thumb = if thumb.is_empty() { url.clone() } else { thumb };
        out.push(serde_json::json!({
            "id": id,
            "cate_id": cate_id,
            "text": text,
            "type": st_type,
            "url": url,
            "thumb": resolved_thumb,
        }));
    }
    out
}

/// tham-khao/apk-26-11-02/java-dex4/sources/defpackage/rco.java:20-54, rf0.java:766-801, p3h.java:121-134
pub fn parse_music_songs(data: &Value) -> Vec<Value> {
    let entries: Vec<&Value> = if let Some(arr) = data
        .get("songs")
        .and_then(Value::as_array)
        .or_else(|| data.get("data").and_then(|d| d.get("songs")).and_then(Value::as_array))
        .or_else(|| data.as_array())
        .or_else(|| data.get("data").and_then(Value::as_array))
    {
        arr.iter().collect()
    } else if data
        .as_object()
        .is_some_and(|o| o.contains_key("id") || o.contains_key("song_id"))
    {
        vec![data]
    } else if let Some(inner) = data.get("data").filter(|d| {
        d.as_object()
            .is_some_and(|o| o.contains_key("id") || o.contains_key("song_id"))
    }) {
        vec![inner]
    } else {
        Vec::new()
    };

    let mut out = Vec::with_capacity(entries.len());
    for entry in entries {
        let Some(obj) = entry.as_object() else {
            continue;
        };
        let id = first_non_empty_str(obj, &["id", "song_id"]);
        if id.is_empty() {
            continue;
        }
        out.push(serde_json::json!({
            "id": id,
            "name": first_non_empty_str(obj, &["name", "title"]),
            "artist": first_non_empty_str(obj, &["artist", "singer"]),
            "thumb": first_non_empty_str(obj, &["thumb", "thumbRec", "cover"]),
            "url": first_non_empty_str(obj, &["url", "redirectUrl"]),
            "lyric": val_str(obj.get("lyric")),
            "cate": val_i32(obj.get("cate")),
        }));
    }
    out
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FeedReactionItem {
    pub id: i32,
    pub name_vi: String,
    pub name_en: String,
    pub effect_id: String,
    pub effect_text: String,
    pub enable_post: bool,
    pub text_color_light: i32,
    pub text_color_dark: i32,
    pub bg_color_light: i32,
    pub bg_color_dark: i32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FeedReactionsConfig {
    pub enabled: bool,
    pub items: Vec<FeedReactionItem>,
}

/// tham-khao/apk-26-11-02/java-dex4/sources/defpackage/ew9.java:15-36
pub fn default_android_feed_reactions() -> FeedReactionsConfig {
    FeedReactionsConfig {
        enabled: true,
        items: vec![
            FeedReactionItem {
                id: 1,
                name_vi: "Thích".to_owned(),
                name_en: "Like".to_owned(),
                effect_id: "16691".to_owned(),
                effect_text: "/-heart".to_owned(),
                enable_post: true,
                text_color_light: -9_764_864,
                text_color_dark: -14_393,
                bg_color_light: -9_253,
                bg_color_dark: -11_403_264,
            },
            FeedReactionItem {
                id: 2,
                name_vi: "Yêu".to_owned(),
                name_en: "Love".to_owned(),
                effect_id: "16719".to_owned(),
                effect_text: ":b".to_owned(),
                enable_post: true,
                text_color_light: -2_053_120,
                text_color_dark: -344_064,
                bg_color_light: -3_385,
                bg_color_dark: -11_387_136,
            },
            FeedReactionItem {
                id: 3,
                name_vi: "Haha".to_owned(),
                name_en: "Haha".to_owned(),
                effect_id: "16710".to_owned(),
                effect_text: ":>".to_owned(),
                enable_post: true,
                text_color_light: -2_053_120,
                text_color_dark: -344_064,
                bg_color_light: -3_385,
                bg_color_dark: -11_387_136,
            },
            FeedReactionItem {
                id: 4,
                name_vi: "Wow".to_owned(),
                name_en: "Wow".to_owned(),
                effect_id: "16550".to_owned(),
                effect_text: ":o".to_owned(),
                enable_post: true,
                text_color_light: -2_053_120,
                text_color_dark: -344_064,
                bg_color_light: -3_385,
                bg_color_dark: -11_387_136,
            },
            FeedReactionItem {
                id: 5,
                name_vi: "Huhu".to_owned(),
                name_en: "Huhu".to_owned(),
                effect_id: "16543".to_owned(),
                effect_text: ":-((".to_owned(),
                enable_post: true,
                text_color_light: -14_732_211,
                text_color_dark: -3_680_795,
                bg_color_light: -1_577_484,
                bg_color_dark: -14_732_211,
            },
            FeedReactionItem {
                id: 6,
                name_vi: "Giận".to_owned(),
                name_en: "Angry".to_owned(),
                effect_id: "16544".to_owned(),
                effect_text: ":-h".to_owned(),
                enable_post: true,
                text_color_light: -9_753_856,
                text_color_dark: -12_627,
                bg_color_light: -5_413,
                bg_color_dark: -11_394_816,
            },
        ],
    }
}

fn extract_feed_reactions_parts(raw: &Value) -> Option<(bool, Value, Value)> {
    let nested_candidates = [
        if raw.get("reaction_ids").is_some() && raw.get("reaction_info").is_some() {
            Some(raw)
        } else {
            None
        },
        raw.get("social").and_then(|s| s.get("feed_reactions")),
        raw.get("settings")
            .and_then(|s| s.get("social"))
            .and_then(|s| s.get("feed_reactions")),
        raw.get("data")
            .and_then(|d| d.get("settings"))
            .and_then(|s| s.get("social"))
            .and_then(|s| s.get("feed_reactions")),
        raw.get("data")
            .and_then(|d| d.get("social"))
            .and_then(|s| s.get("feed_reactions")),
        raw.get("social@feed_reactions"),
        raw.get("settings")
            .and_then(|s| s.get("social@feed_reactions")),
        raw.get("data")
            .and_then(|d| d.get("settings"))
            .and_then(|s| s.get("social@feed_reactions")),
        raw.get("data")
            .and_then(|d| d.get("social@feed_reactions")),
    ];
    for cand in nested_candidates.into_iter().flatten() {
        if let Some(fr) = cand.as_object() {
            if let (Some(ids), Some(info)) = (fr.get("reaction_ids"), fr.get("reaction_info")) {
                let enabled = fr
                    .get("enable")
                    .map(|v| v.as_bool().unwrap_or_else(|| val_i32(Some(v)) != 0))
                    .unwrap_or(true);
                return Some((enabled, ids.clone(), info.clone()));
            }
        }
    }

    let flat_candidates = [
        Some(raw),
        raw.get("settings"),
        raw.get("data").and_then(|d| d.get("settings")),
        raw.get("data"),
    ];
    for cand in flat_candidates.into_iter().flatten() {
        if let Some(obj) = cand.as_object() {
            if let (Some(ids), Some(info)) = (
                obj.get("social@feed_reactions@reaction_ids"),
                obj.get("social@feed_reactions@reaction_info"),
            ) {
                let enabled = obj
                    .get("social@feed_reactions@enable")
                    .map(|v| v.as_bool().unwrap_or_else(|| val_i32(Some(v)) != 0))
                    .unwrap_or(true);
                return Some((enabled, ids.clone(), info.clone()));
            }
        }
    }
    None
}

/// tham-khao/apk-26-11-02/java-dex3/sources/defpackage/kw7.java:271-341
pub fn parse_feed_reactions_config(raw: &Value) -> Option<FeedReactionsConfig> {
    let (enabled, ids_val, info_val) = extract_feed_reactions_parts(raw)?;
    let decoded_ids = decode_maybe_json(&ids_val);
    let ids_arr = decoded_ids.as_array()?;
    let decoded_info = decode_maybe_json(&info_val);
    let info_obj = decoded_info.as_object()?;
    let defaults = default_android_feed_reactions();

    let mut items = Vec::new();
    for id_val in ids_arr {
        let id = val_i32(Some(id_val));
        if id <= 0 {
            continue;
        }
        let Some(entry) = info_obj.get(&id.to_string()).and_then(Value::as_object) else {
            continue;
        };
        let fb = defaults.items.iter().find(|d| d.id == id);
        let rt = entry.get("reaction_text").and_then(Value::as_object);
        let tc = entry.get("text_color").and_then(Value::as_object);
        let bc = entry.get("background_color").and_then(Value::as_object);

        let name_vi = rt
            .map(|m| val_str(m.get("vi")))
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| fb.map_or_else(String::new, |d| d.name_vi.clone()));
        let name_en = rt
            .map(|m| val_str(m.get("en")))
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| fb.map_or_else(String::new, |d| d.name_en.clone()));
        let effect_id = Some(val_str(entry.get("effect_id")))
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| fb.map_or_else(String::new, |d| d.effect_id.clone()));
        let effect_text = Some(val_str(entry.get("effect_text")))
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| fb.map_or_else(String::new, |d| d.effect_text.clone()));
        let enable_post = entry
            .get("enable_post")
            .map(|v| v.as_bool().unwrap_or_else(|| val_i32(Some(v)) != 0))
            .unwrap_or(false);
        let text_color_light = tc
            .and_then(|m| m.get("l"))
            .map(|v| val_i32(Some(v)))
            .unwrap_or_else(|| fb.map_or(0, |d| d.text_color_light));
        let text_color_dark = tc
            .and_then(|m| m.get("d"))
            .map(|v| val_i32(Some(v)))
            .unwrap_or_else(|| fb.map_or(0, |d| d.text_color_dark));
        let bg_color_light = bc
            .and_then(|m| m.get("l"))
            .map(|v| val_i32(Some(v)))
            .unwrap_or_else(|| fb.map_or(0, |d| d.bg_color_light));
        let bg_color_dark = bc
            .and_then(|m| m.get("d"))
            .map(|v| val_i32(Some(v)))
            .unwrap_or_else(|| fb.map_or(0, |d| d.bg_color_dark));

        items.push(FeedReactionItem {
            id,
            name_vi,
            name_en,
            effect_id,
            effect_text,
            enable_post,
            text_color_light,
            text_color_dark,
            bg_color_light,
            bg_color_dark,
        });
    }

    if items.is_empty() {
        None
    } else {
        Some(FeedReactionsConfig { enabled, items })
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TimelinePlace {
    pub name: String,
    pub address: String,
    pub lat: f64,
    pub lng: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub place_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub src_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub distance: Option<i32>,
    pub is_current: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NearbyPlacesResult {
    pub places: Vec<TimelinePlace>,
    pub src_type: u8,
    pub has_more: bool,
}

fn clean_place_text(s: &str) -> String {
    s.chars()
        .filter(|c| !('\u{E000}'..='\u{F8FF}').contains(c))
        .collect::<String>()
        .trim()
        .to_owned()
}

fn parse_place_item(raw: &Value, is_current: bool) -> Option<TimelinePlace> {
    let obj = raw.as_object()?;
    let loc = obj.get("location").and_then(Value::as_object);
    let lng = val_f64(loc.and_then(|l| l.get("lon")))
        .or_else(|| val_f64(loc.and_then(|l| l.get("lng"))))?;
    let lat = val_f64(loc.and_then(|l| l.get("lat")))?;
    if !lng.is_finite()
        || !lat.is_finite()
        || !(-180.0..=180.0).contains(&lng)
        || !(-90.0..=90.0).contains(&lat)
    {
        return None;
    }
    let title = clean_place_text(&val_str(obj.get("title")));
    let address = clean_place_text(&val_str(obj.get("address")));
    let name = if !title.is_empty() {
        title
    } else {
        address.clone()
    };
    if name.is_empty() {
        return None;
    }
    let place_id = Some(val_str(obj.get("placeId")))
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty());
    let src_id = Some(val_str(obj.get("srcId")))
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty());
    let distance = obj.get("distance").and_then(|v| match v {
        Value::Number(_) => {
            let n = val_i64(Some(v));
            (n >= 0 && n <= i32::MAX as i64).then_some(n as i32)
        }
        Value::String(s) => s
            .trim()
            .parse::<i64>()
            .ok()
            .filter(|&n| n >= 0 && n <= i32::MAX as i64)
            .map(|n| n as i32),
        _ => None,
    });
    Some(TimelinePlace {
        name,
        address,
        lat,
        lng,
        place_id,
        src_id,
        distance,
        is_current,
    })
}

/// tham-khao/apk-26-11-02/java-dex4/sources/defpackage/k8b.java:668-715, rse.java:5-38, wpy.java:258-288
pub fn parse_nearby_places_response(data: &Value, limit: i32) -> NearbyPlacesResult {
    let d = data.get("data").filter(|v| v.is_object()).unwrap_or(data);
    let src_type = val_i64(d.get("srcType")).clamp(0, 255) as u8;
    let mut places = Vec::new();
    let mut seen_src_ids: HashSet<String> = HashSet::new();
    let mut seen_fallback: HashSet<(String, u64, u64)> = HashSet::new();

    let mut push_unique = |place: TimelinePlace| {
        if let Some(ref sid) = place.src_id {
            if !seen_src_ids.insert(sid.clone()) {
                return;
            }
        } else {
            let key = (
                place.name.to_lowercase(),
                (place.lat * 100_000.0).round() as i64 as u64,
                (place.lng * 100_000.0).round() as i64 as u64,
            );
            if !seen_fallback.insert(key) {
                return;
            }
        }
        places.push(place);
    };

    if let Some(current) = d.get("current_location").and_then(|v| parse_place_item(v, true)) {
        push_unique(current);
    }

    let entries = d.get("entries").and_then(Value::as_array);
    let entries_len = entries.map_or(0, Vec::len);
    if let Some(arr) = entries {
        for item in arr {
            if let Some(place) = parse_place_item(item, false) {
                push_unique(place);
            }
        }
    }

    NearbyPlacesResult {
        places,
        src_type,
        has_more: entries_len >= limit.max(1) as usize,
    }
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

        // Android p4e.java: g620.a đầu gói, feed i64, 100, loại thiết bị, chuỗi lastUid, tracking, memoryId.
        let r = build_reactions_list_params(20_964_017_079, 0, 2);
        assert_eq!(r.len(), 41);
        assert_eq!(&r[0..2], &[0, 0]);
        assert_eq!(r[2], CLIENT_TYPE_IOS);
        assert_eq!(&r[3..7], &CLIENT_VERSION_IOS.to_le_bytes());
        assert_eq!(&r[7..9], &[0, 0]);
        assert_eq!(&r[9..17], &20_964_017_079_i64.to_le_bytes());
        assert_eq!(&r[17..21], &100_i32.to_le_bytes());
        assert_eq!(&r[21..25], &2_i32.to_le_bytes());
        assert_eq!(&r[25..27], &[0, 0]);
        assert_eq!(&r[27..41], &[0u8; 14]);
        let r = build_reactions_list_params(20_964_017_079, 555, 2);
        assert_eq!(r.len(), 44);
        assert_eq!(&r[25..27], &3_u16.to_le_bytes());
        assert_eq!(&r[27..30], b"555");
    }

    #[test]
    fn text_extras_wire_layout_and_typo() {
        // Layout from ZolaFeedComposer.swift:7-12; non-default values are synthetic,
        // not claimed to be a captured packet. UTF-8 byte length differs from chars.
        let extras = PostExtras { typofeed_id: 15714, tags: vec![0x01020304], location: Some(PostLocation {
            longitude: 106.0, latitude: 10.0, name: "Huế".into(),
        }), checkin: true, ..Default::default() };
        let tf = TypofeedInfo { typo_type: 12, text_color: -1, bg_color: -132877,
            ratio: 0.85, align: 1, type_bg_render: 0 };
        let bytes = build_create_text_post_with_extras("x", PostPrivacy::OnlyMe, Some(&tf), 1, 4, &extras).unwrap();
        assert_eq!(&bytes[30..35], &[1,4,3,2,1]);
        assert_eq!(&bytes[35..43], &106.0_f64.to_le_bytes());
        assert_eq!(&bytes[43..51], &10.0_f64.to_le_bytes());
        assert_eq!(&bytes[51..53], &5_i16.to_le_bytes()); // độ dài BYTE UTF-8 («ế» = 3 byte), theo ZolaFeedComposer.swift:8
        assert_eq!(&bytes[53..58], "Huế".as_bytes());
        assert_eq!(&bytes[58..63], &[1,0,0,0,0]); // privacy, empty list, mutual
        assert_eq!(&bytes[63..67], &15714_i32.to_le_bytes());
        assert_eq!(&bytes[75..83], &0.85_f64.to_le_bytes());
        assert_eq!(&bytes[83..91], &[1,0,0,0,0,0,0,0]);
        assert_eq!(bytes[91], 1); // checkin
    }

    #[test]
    fn photo_extras_wire_layout_and_reject_invalid_options() {
        let extras = PostExtras { typofeed_id: 204737, tags: vec![7,8], location: Some(PostLocation {
            longitude: 1.0, latitude: 2.0, name: "A".into(),
        }), checkin: false, ..Default::default() };
        let bytes = build_create_photo_post_with_extras(9, "", PostPrivacy::Friends, 10, 20, 1, 4, &extras).unwrap();
        assert_eq!(&bytes[29..45], &[2,0,0,0,7,0,0,0,8,0,0,0,4,0,0,0]);
        assert_eq!(&bytes[45..53], &1.0_f64.to_le_bytes());
        assert_eq!(&bytes[61..70], &[1,0,0,0,b'A',0,0,0,0]);
        assert_eq!(&bytes[74..82], &[10,0,0,0,20,0,0,0]);
        assert_eq!(&bytes[87..91], &204737_i32.to_le_bytes());
        let invalid = PostExtras { tags: vec![1;256], ..Default::default() };
        assert!(build_create_text_post_with_extras("x", PostPrivacy::OnlyMe, None, 1, 4, &invalid).is_err());
        let invalid = PostExtras { checkin: true, ..extras };
        assert!(build_create_photo_post_with_extras(9, "", PostPrivacy::OnlyMe, 10, 20, 1, 4, &invalid).is_err());
        let tf = TypofeedInfo { typo_type:12, text_color:0, bg_color:1, ratio:f64::NAN, align:0, type_bg_render:0 };
        assert!(build_create_text_post_params("x", PostPrivacy::OnlyMe, Some(&tf), 1, 4).is_err());
    }

    #[test]
    fn typofeed_id_without_info_uses_sentinels() {
        let extras = PostExtras { typofeed_id: 204737, ..Default::default() };
        let bytes = build_create_text_post_with_extras("x", PostPrivacy::OnlyMe, None, 1, 4, &extras).unwrap();
        assert_eq!(&bytes[54..58], &204737_i32.to_le_bytes());
        assert_eq!(&bytes[58..66], &[255; 8]); // color sentinels, no invented metadata
        let invalid = PostExtras { typofeed_id: -1, ..Default::default() };
        assert!(build_create_photo_post_with_extras(9, "", PostPrivacy::OnlyMe, 10, 20, 1, 4, &invalid).is_err());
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

    #[test]
    fn album_1245_11_and_video_1606_3_wire_layouts() {
        let extras = PostExtras {
            typofeed_id: 111,
            tags: vec![9001],
            location: Some(PostLocation {
                longitude: 106.7,
                latitude: 10.8,
                name: "SG".into(),
            }),
            song: Some(PostSong {
                id: "ZSong1".into(),
                enable_lyric: true,
            }),
            ..Default::default()
        };
        let album = build_create_album_post_params(
            &[(101, 800, 600), (102, 1080, 1350)],
            "Album cap",
            PostPrivacy::Friends,
            1_793_942_215_537,
            4,
            &extras,
        )
        .unwrap();
        assert_eq!(&album[0..4], &2_i32.to_le_bytes());
        assert_eq!(&album[4..12], &101_i64.to_le_bytes());
        assert_eq!(&album[12..20], &102_i64.to_le_bytes());
        assert_eq!(&album[20..24], &4_i32.to_le_bytes());
        // Tail: 6 * 0_i32 (24B) + 1_i16 + 0_i16 (28B total)
        let tail_start = album.len() - 28;
        assert_eq!(&album[tail_start..tail_start + 24], &[0_u8; 24]);
        assert_eq!(&album[tail_start + 24..tail_start + 26], &1_i16.to_le_bytes());
        assert_eq!(&album[tail_start + 26..tail_start + 28], &0_i16.to_le_bytes());
        assert!(album.windows(6).any(|w| w == b"ZSong1"));
        assert!(build_create_album_post_params(&[(1, 10, 10)], "", PostPrivacy::OnlyMe, 1, 4, &PostExtras::default()).is_err());

        let video = build_create_video_post_params(
            "vid_999",
            "Clip",
            PostPrivacy::OnlyMe,
            720,
            1280,
            1_793_942_215_537,
            &PostExtras::default(),
        )
        .unwrap();
        assert_eq!(video[0], CLIENT_TYPE_IOS);
        assert_eq!(&video[1..5], &CLIENT_VERSION_IOS.to_le_bytes());
        assert_eq!(&video[5..9], &1_i32.to_le_bytes());
        assert_eq!(&video[9..13], &7_i32.to_le_bytes());
        assert_eq!(&video[13..20], b"vid_999");
        // Verify GZIP magic header 0x1f, 0x8b in cameraLog
        assert!(video.windows(2).any(|w| w == [0x1f, 0x8b]));
        assert!(build_create_video_post_params(
            "vid_999",
            "Clip",
            PostPrivacy::OnlyMe,
            720,
            1280,
            1,
            &PostExtras {
                song: Some(PostSong { id: "s1".into(), enable_lyric: false }),
                ..Default::default()
            }
        ).is_err());
    }

    #[test]
    fn sticker_song_react_unreact_and_catalog_builders() {
        let sticker_extras = PostExtras {
            sticker_id: 55_123,
            ..Default::default()
        };
        let st_bytes = build_create_text_post_with_extras(
            "",
            PostPrivacy::OnlyMe,
            None,
            1_793_942_215_537,
            4,
            &sticker_extras,
        )
        .unwrap();
        assert_eq!(&st_bytes[9..13], &55_123_i32.to_le_bytes());
        assert!(build_create_text_post_with_extras(
            "hi",
            PostPrivacy::OnlyMe,
            None,
            1,
            4,
            &PostExtras {
                sticker_id: 1,
                typofeed_id: 10,
                ..Default::default()
            },
        ).is_err());

        let photo_with_song = build_create_photo_post_with_extras(
            50_000_000_001,
            "with music",
            PostPrivacy::OnlyMe,
            1080,
            1080,
            1_793_942_215_537,
            4,
            &PostExtras {
                song: Some(PostSong {
                    id: "SONG123".into(),
                    enable_lyric: true,
                }),
                ..Default::default()
            },
        )
        .unwrap();
        let n = photo_with_song.len();
        assert_eq!(&photo_with_song[n - 12..n - 10], &7_i16.to_le_bytes());
        assert_eq!(&photo_with_song[n - 10..n - 3], b"SONG123");
        assert_eq!(photo_with_song[n - 3], 1_u8);
        assert_eq!(&photo_with_song[n - 2..n], &0_i16.to_le_bytes());

        let react3 = build_react_params(20_964_017_079, 3, 1, FEED_SOURCE_TIMELINE);
        let rn = react3.len();
        assert_eq!(&react3[rn - 12..rn - 8], &3_i32.to_le_bytes());
        assert_eq!(&react3[rn - 8..rn], &0_i64.to_le_bytes());

        let unreact = build_unreact_params(20_964_017_079, 3, FEED_SOURCE_TIMELINE);
        assert_eq!(unreact.len() + 4, react3.len());
        assert_eq!(&unreact[unreact.len() - 10..unreact.len() - 8], &0_i16.to_le_bytes());
        assert_eq!(&unreact[unreact.len() - 8..], &0_i64.to_le_bytes());

        let lp = build_link_preview_params("https://example.com").unwrap();
        assert_eq!(lp[0], CLIENT_TYPE_IOS);
        assert_eq!(&lp[1..5], &CLIENT_VERSION_IOS.to_le_bytes());
        assert_eq!(&lp[5..7], &19_i16.to_le_bytes());
        assert_eq!(&lp[7..], b"https://example.com");

        let parsed_lp = parse_link_preview(&json!({
            "url": "https://example.com",
            "title": "Ex",
            "link_desc": "Desc",
            "src": "example.com",
            "thumbs": ["https://t.zadn.vn/1.jpg"],
            "tWidth": 600,
            "tHeight": 315,
            "icon": "https://example.com/ico.png"
        }));
        assert_eq!(parsed_lp["desc"], "Desc");
        assert_eq!(parsed_lp["thumb"], "https://t.zadn.vn/1.jpg");
        assert_eq!(parsed_lp["width"], 600);

        let sc = build_sticker_cates_params();
        assert_eq!(sc, vec![1, 0, 0, 0, 0, 0, 0, 0, 0, 0]);

        let mc = build_music_catalog_params(1, 20, 2, 1);
        assert_eq!(mc.len(), 16);
        assert_eq!(&mc[9..11], &1_i16.to_le_bytes());
        assert_eq!(&mc[11..13], &20_i16.to_le_bytes());
        assert_eq!(&mc[13..15], &2_i16.to_le_bytes());
        assert_eq!(mc[15], 1);

        let ms = build_music_search_params("son tung", 20, 84).unwrap();
        assert_eq!(ms.len(), 17 + 8);
        assert_eq!(&ms[9..13], &8_i32.to_le_bytes());
        assert_eq!(&ms[13..21], b"son tung");
        assert_eq!(&ms[21..23], &20_i16.to_le_bytes());
        assert_eq!(&ms[23..25], &84_i16.to_le_bytes());

        let mi = build_music_info_params("ZW1234").unwrap();
        assert_eq!(mi.len(), 13 + 6);
        assert_eq!(&mi[9..13], &6_i32.to_le_bytes());
        assert_eq!(&mi[13..19], b"ZW1234");
    }

    #[test]
    fn parses_feed_reactions_config_nested_flat_and_fallback() {
        let nested = json!({
            "data": {
                "settings": {
                    "social": {
                        "feed_reactions": {
                            "enable": 1,
                            "reaction_ids": "[1, 3, 99]",
                            "reaction_info": r##"{"1":{"enable_post":1,"reaction_text":{"vi":"Thích","en":"Like"}},"3":{"enable_post":1,"effect_id":"16710","effect_text":":>","reaction_text":{"vi":"Haha","en":"Haha"},"text_color":{"l":-1,"d":-2},"background_color":{"l":-3,"d":-4}}}"##
                        }
                    }
                }
            }
        });
        let cfg = parse_feed_reactions_config(&nested).unwrap();
        assert!(cfg.enabled);
        assert_eq!(cfg.items.len(), 2);
        assert_eq!(cfg.items[0].id, 1);
        assert_eq!(cfg.items[0].effect_id, "16691"); // filled from default fallback
        assert_eq!(cfg.items[0].effect_text, "/-heart");
        assert_eq!(cfg.items[1].id, 3);
        assert_eq!(cfg.items[1].text_color_light, -1);
        assert_eq!(cfg.items[1].bg_color_dark, -4);

        let flat = json!({
            "social@feed_reactions@enable": 0,
            "social@feed_reactions@reaction_ids": [2],
            "social@feed_reactions@reaction_info": {
                "2": {
                    "enable_post": 1,
                    "reaction_text": {"vi": "Yêu", "en": "Love"}
                }
            }
        });
        let cfg2 = parse_feed_reactions_config(&flat).unwrap();
        assert!(!cfg2.enabled);
        assert_eq!(cfg2.items.len(), 1);
        assert_eq!(cfg2.items[0].effect_id, "16719");

        let defaults = default_android_feed_reactions();
        assert_eq!(defaults.items.len(), 6);
        assert_eq!(defaults.items[4].effect_text, ":-((");
        assert_eq!(defaults.items[5].effect_text, ":-h");

        let sticker_post = parse_post_from_item(&json!({
            "fid": 900,
            "ftype": 1,
            "cts": 1_793_886_000_000_i64,
            "header": {"uid": 11, "dpn": "U", "avt": ""},
            "content": {"caption": "", "stickerId": 4242, "cateId": 77},
            "footer": {}
        }), "").unwrap();
        assert_eq!(sticker_post.sticker_id, 4242);
        assert_eq!(sticker_post.sticker_cate_id, 77);
    }

    #[test]
    fn sticker_items_and_music_parsers_and_one_level_at_reactions() {
        let si = build_sticker_items_params(42, 9, -1).unwrap();
        assert_eq!(si.len(), 12);
        assert_eq!(&si[0..4], &42_i32.to_le_bytes());
        assert_eq!(&si[4..8], &9_i32.to_le_bytes());
        assert_eq!(&si[8..12], &(-1_i32).to_le_bytes());
        assert!(build_sticker_items_params(0, 9, -1).is_err());
        assert!(build_sticker_items_params(-5, 9, -1).is_err());

        let cates = parse_sticker_cates(&json!({
            "data": {
                "cates": [
                    {"id": 0, "name": "invalid"},
                    {
                        "cateId": 42,
                        "name": "Ami",
                        "desc": "Cute",
                        "iconPreview": "https://cdn.zalo/icon_p.png",
                        "thumbImg": "https://cdn.zalo/thumb_i.png",
                        "totalImage": 24,
                        "source": "zalo"
                    }
                ]
            }
        }));
        assert_eq!(cates.len(), 1);
        assert_eq!(cates[0]["id"], 42);
        assert_eq!(cates[0]["icon"], "https://cdn.zalo/icon_p.png");
        assert_eq!(cates[0]["thumb"], "https://cdn.zalo/thumb_i.png");
        assert_eq!(cates[0]["total_image"], 24);
        assert_eq!(cates[0]["source"], "zalo");

        let items = parse_sticker_items(
            &json!({
                "data": {
                    "list": [
                        {"id": 0, "text": "skip"},
                        {"id": 100, "cateId": 10, "text": "hi", "type": 1, "thumbUrl": "https://cdn.zalo/100.png"},
                        {"stickerId": 123, "text": "fb", "type": 2}
                    ]
                }
            }),
            42,
        );
        assert_eq!(items.len(), 2);
        assert_eq!(items[0]["id"], 100);
        assert_eq!(items[0]["cate_id"], 10);
        assert_eq!(items[0]["url"], "https://cdn.zalo/100.png");
        assert_eq!(items[0]["thumb"], "https://cdn.zalo/100.png");
        assert_eq!(items[1]["id"], 123);
        assert_eq!(items[1]["cate_id"], 42);
        assert_eq!(
            items[1]["url"],
            "https://zalo-api.zadn.vn/api/emoticon/sticker?&eid=123&size=130"
        );
        assert_eq!(items[1]["thumb"], items[1]["url"]);

        let songs_wrapped = parse_music_songs(&json!({
            "data": {
                "songs": [
                    {"id": "", "name": "empty"},
                    {"id": "S1", "name": "Bai 1", "artist": "Ca si", "thumbRec": "https://t/1.jpg", "redirectUrl": "https://m/1.mp3", "lyric": "la la", "cate": 3}
                ]
            }
        }));
        assert_eq!(songs_wrapped.len(), 1);
        assert_eq!(songs_wrapped[0]["id"], "S1");
        assert_eq!(songs_wrapped[0]["thumb"], "https://t/1.jpg");
        assert_eq!(songs_wrapped[0]["url"], "https://m/1.mp3");
        assert_eq!(songs_wrapped[0]["cate"], 3);

        let songs_arr = parse_music_songs(&json!([
            {"song_id": "S2", "title": "Bai 2", "singer": "A", "cover": "https://t/2.jpg", "url": "https://m/2.mp3"}
        ]));
        assert_eq!(songs_arr.len(), 1);
        assert_eq!(songs_arr[0]["id"], "S2");
        assert_eq!(songs_arr[0]["name"], "Bai 2");

        let song_obj = parse_music_songs(&json!({
            "data": {"id": "S3", "name": "Single", "artist": "B"}
        }));
        assert_eq!(song_obj.len(), 1);
        assert_eq!(song_obj[0]["id"], "S3");

        let one_level_at = json!({
            "data": {
                "settings": {
                    "social@feed_reactions": {
                        "enable": true,
                        "reaction_ids": "[1, 2]",
                        "reaction_info": {
                            "1": {"enable_post": 1, "reaction_text": {"vi": "Thích", "en": "Like"}},
                            "2": {"enable_post": 1, "reaction_text": {"vi": "Yêu", "en": "Love"}}
                        }
                    }
                }
            }
        });
        let cfg_at = parse_feed_reactions_config(&one_level_at).unwrap();
        assert!(cfg_at.enabled);
        assert_eq!(cfg_at.items.len(), 2);
        assert_eq!(cfg_at.items[0].id, 1);
        assert_eq!(cfg_at.items[1].id, 2);
    }

    #[test]
    fn privacy_some_and_except_wire_bytes_all_four_builders() {
        for (privacy, code) in [(PostPrivacy::Some, 2_i16), (PostPrivacy::Except, 3_i16)] {
            let extras = PostExtras {
                privacy_ids: vec![2001, 2002],
                ..Default::default()
            };

            // 1233/4 text: header(9) + sticker(4) + dev(4) + ts(8) + text_len(4) + "x"(1) + tags_cnt(1) + lon(8) + lat(8) + loc_len(2) = 49
            let text_bytes =
                build_create_text_post_with_extras("x", privacy, None, 1_i64, 4_i32, &extras)
                    .unwrap();
            assert_eq!(&text_bytes[49..51], &code.to_le_bytes());
            assert_eq!(&text_bytes[51..53], &2_i16.to_le_bytes());
            assert_eq!(&text_bytes[53..57], &2001_i32.to_le_bytes());
            assert_eq!(&text_bytes[57..61], &2002_i32.to_le_bytes());

            // 1796/1 photo: header(9) + photo_id(8) + ts(8) + cap_len(4) + ""(0) + tags_cnt(4) + dev(4) + lon(8) + lat(8) + loc_len(4) = 57
            let photo_bytes = build_create_photo_post_with_extras(
                9_i64, "", privacy, 10_i32, 20_i32, 1_i64, 4_i32, &extras,
            )
            .unwrap();
            assert_eq!(&photo_bytes[57..61], &(code as i32).to_le_bytes());
            assert_eq!(&photo_bytes[61..65], &2_i32.to_le_bytes());
            assert_eq!(&photo_bytes[65..69], &2001_i32.to_le_bytes());
            assert_eq!(&photo_bytes[69..73], &2002_i32.to_le_bytes());

            // 1245/11 album: count(4) + 2*pid(16) + dev(4) + cap_len(4) + ""(0) + tags_cnt(4) + ts(8) + lon(8) + lat(8) + loc_len(4) = 60
            let album_bytes = build_create_album_post_params(
                &[(101_i64, 800_i32, 600_i32), (102_i64, 800_i32, 600_i32)],
                "",
                privacy,
                1_i64,
                4_i32,
                &extras,
            )
            .unwrap();
            assert_eq!(&album_bytes[60..64], &(code as i32).to_le_bytes());
            assert_eq!(&album_bytes[64..68], &2_i32.to_le_bytes());
            assert_eq!(&album_bytes[68..72], &2001_i32.to_le_bytes());
            assert_eq!(&album_bytes[72..76], &2002_i32.to_le_bytes());

            // 1606/3 video: type(1) + ver(4) + const1(4) + vid_len(4) + "v1"(2) + cap_len(4) + ""(0) + tags_cnt(4) + ts(8) + lon(8) + lat(8) + loc_len(4) = 51
            let video_bytes = build_create_video_post_params(
                "v1", "", privacy, 720_i32, 1280_i32, 1_i64, &extras,
            )
            .unwrap();
            assert_eq!(&video_bytes[51..55], &(code as i32).to_le_bytes());
            assert_eq!(&video_bytes[55..59], &2_i32.to_le_bytes());
            assert_eq!(&video_bytes[59..63], &2001_i32.to_le_bytes());
            assert_eq!(&video_bytes[63..67], &2002_i32.to_le_bytes());
        }
    }

    #[test]
    fn privacy_validation_rejects_invalid_lists() {
        assert!(validate_privacy(PostPrivacy::Friends, &[]).is_ok());
        assert!(validate_privacy(PostPrivacy::OnlyMe, &[]).is_ok());
        assert!(validate_privacy(PostPrivacy::Some, &[2001]).is_ok());
        assert!(validate_privacy(PostPrivacy::Except, &[2001, 2002]).is_ok());

        for p in [PostPrivacy::Some, PostPrivacy::Except] {
            assert!(validate_privacy(p, &[]).is_err());
            let too_many: Vec<i32> = (1_i32..=101_i32).collect();
            assert!(validate_privacy(p, &too_many).is_err());
            assert!(validate_privacy(p, &[2001, 0]).is_err());
            assert!(validate_privacy(p, &[-1]).is_err());
        }

        for p in [PostPrivacy::OnlyMe, PostPrivacy::Friends] {
            assert!(validate_privacy(p, &[2001]).is_err());
        }

        let too_many_extras = PostExtras {
            privacy_ids: (1_i32..=101_i32).collect(),
            ..Default::default()
        };
        assert!(too_many_extras.validate().is_err());
        let bad_id_extras = PostExtras {
            privacy_ids: vec![2001, -3],
            ..Default::default()
        };
        assert!(bad_id_extras.validate().is_err());
    }

    #[test]
    fn nearby_places_813_exact_25_bytes_and_validation() {
        let bytes = build_nearby_places_params(106.7009_f64, 10.7769_f64, 2_i32, 30_i32, 1_u8)
            .unwrap();
        assert_eq!(bytes.len(), 25);
        assert_eq!(&bytes[0..8], &106.7009_f64.to_le_bytes());
        assert_eq!(&bytes[8..16], &10.7769_f64.to_le_bytes());
        assert_eq!(&bytes[16..20], &2_i32.to_le_bytes());
        assert_eq!(&bytes[20..24], &30_i32.to_le_bytes());
        assert_eq!(bytes[24], 1_u8);

        assert!(build_nearby_places_params(f64::NAN, 10.0, 1, 20, 0).is_err());
        assert!(build_nearby_places_params(106.0, f64::INFINITY, 1, 20, 0).is_err());
        assert!(build_nearby_places_params(180.1, 10.0, 1, 20, 0).is_err());
        assert!(build_nearby_places_params(-180.1, 10.0, 1, 20, 0).is_err());
        assert!(build_nearby_places_params(106.0, 90.1, 1, 20, 0).is_err());
        assert!(build_nearby_places_params(106.0, -90.1, 1, 20, 0).is_err());
        assert!(build_nearby_places_params(106.0, 10.0, 0, 20, 0).is_err());
        assert!(build_nearby_places_params(106.0, 10.0, 1, 0, 0).is_err());
        assert!(build_nearby_places_params(106.0, 10.0, 1, 51, 0).is_err());
    }

    #[test]
    fn parse_nearby_places_handles_current_dedup_pua_and_has_more() {
        let mut entries = vec![
            // Duplicate of current_location by srcId (must be skipped)
            json!({
                "title": "Quán Cà Phê Hiện Tại",
                "address": "1 Đường A",
                "placeId": "pl_1",
                "srcId": "src_cur",
                "distance": 10,
                "location": {"lat": 10.7769, "lon": 106.7009}
            }),
            // Uses lng fallback + PUA glyph + empty title falls back to address
            json!({
                "title": "\u{E001}   \u{F8FF}",
                "address": "  \u{E002}2 Đường B  ",
                "placeId": " ",
                "srcId": "",
                "distance": "120",
                "location": {"lat": 10.777, "lng": 106.701}
            }),
            // Duplicate fallback entry by normalized name + coords
            json!({
                "title": "2 Đường B",
                "address": "2 Đường B",
                "distance": -5,
                "location": {"lat": 10.777001, "lon": 106.701001}
            }),
            // Invalid coordinates (skipped)
            json!({
                "title": "Bad",
                "address": "Bad",
                "location": {"lat": 95.0, "lon": 106.7}
            }),
        ];
        while entries.len() < 20 {
            let idx = entries.len();
            entries.push(json!({
                "title": format!("Địa điểm {idx}"),
                "address": format!("Địa chỉ {idx}"),
                "srcId": format!("src_{idx}"),
                "distance": idx as i32 * 10,
                "location": {"lat": 10.77 + (idx as f64) * 0.001, "lon": 106.70}
            }));
        }
        let parsed = parse_nearby_places_response(
            &json!({
                "data": {
                    "srcType": 3,
                    "current_location": {
                        "title": "\u{E100}Quán Cà Phê Hiện Tại\u{E101}",
                        "address": " 1 Đường A ",
                        "placeId": "pl_1",
                        "srcId": "src_cur",
                        "distance": null,
                        "location": {"lat": 10.7769, "lon": 106.7009}
                    },
                    "entries": entries
                }
            }),
            20_i32,
        );
        assert_eq!(parsed.src_type, 3_u8);
        assert!(parsed.has_more);
        assert!(parsed.places[0].is_current);
        assert_eq!(parsed.places[0].name, "Quán Cà Phê Hiện Tại");
        assert_eq!(parsed.places[0].address, "1 Đường A");
        assert_eq!(parsed.places[0].place_id.as_deref(), Some("pl_1"));
        assert_eq!(parsed.places[0].src_id.as_deref(), Some("src_cur"));
        assert_eq!(parsed.places[0].distance, None);
        assert!(!parsed.places[1].is_current);
        assert_eq!(parsed.places[1].name, "2 Đường B");
        assert_eq!(parsed.places[1].place_id, None);
        assert_eq!(parsed.places[1].src_id, None);
        assert_eq!(parsed.places[1].distance, Some(120_i32));
        // 1 current + (20 - 3 skipped/dup) = 18 unique places
        assert_eq!(parsed.places.len(), 18);

        while entries.len() < 25 {
            let idx = entries.len();
            entries.push(json!({
                "title": format!("Địa điểm {idx}"),
                "address": format!("Địa chỉ {idx}"),
                "srcId": format!("src_{idx}"),
                "distance": idx as i32 * 10,
                "location": {"lat": 10.77 + (idx as f64) * 0.001, "lon": 106.70}
            }));
        }
        let under_limit = parse_nearby_places_response(
            &json!({
                "data": {
                    "srcType": 3,
                    "entries": entries
                }
            }),
            30_i32,
        );
        assert!(!under_limit.has_more);
        assert_eq!(under_limit.places.len(), 23);

        let small = parse_nearby_places_response(&json!({"entries": [], "srcType": 999}), 20_i32);
        assert_eq!(small.src_type, 255_u8);
        assert!(!small.has_more);
        assert!(small.places.is_empty());
    }
}
