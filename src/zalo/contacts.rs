use std::{sync::Arc,time::{Duration,Instant}};
use reqwest::{Url,StatusCode};
use serde_json::{Value,json};
use super::{crypto,http::{ZaloEndpoints,ZaloHttp},session::Session,cursor::text};
use crate::store::first;
mod profiles;
pub mod profile_names;
pub mod profile_sync;
pub use profile_names::{FILENAME as PROFILE_NAMES_FILE, ProfileNames, find_name as find_profile_name};
pub use profile_sync::ProfileSync;
pub(crate) use profiles::attach_name_aliases;

pub const PLACEHOLDER_STRANGER: &str = "Người lạ";
pub const PLACEHOLDER_USER: &str = "Người dùng Ralo";
pub const PLACEHOLDER_GROUP: &str = "Nhóm Ralo";
pub const PLACEHOLDER_GROUP_MEMBER: &str = "Thành viên nhóm";
pub const PLACEHOLDER_OA: &str = "Tài khoản OA";
pub const UNNAMED_GROUP_NAME: &str = "Nhóm (chưa có tên)";
pub const MY_DOCUMENTS_NAME: &str = "My Documents";
/// Tên giữ chỗ CŨ (trước khi đổi tên Ralo 27/11) còn trong DB — vẫn coi là «chưa biết tên» để được làm mới.
const LEGACY_PLACEHOLDERS: [&str; 2] = ["Người dùng Zalo", "Nhóm Zalo"];

pub fn is_placeholder_name(name: &str) -> bool {
    matches!(
        name.trim(),
        "" | "Tôi"
            | PLACEHOLDER_STRANGER
            | PLACEHOLDER_USER
            | PLACEHOLDER_GROUP
            | PLACEHOLDER_GROUP_MEMBER
            | PLACEHOLDER_OA
            | UNNAMED_GROUP_NAME
    ) || LEGACY_PLACEHOLDERS.contains(&name.trim())
}

pub fn is_valid_display_name(name: &str, id: &str) -> bool {
    let trimmed = name.trim();
    !trimmed.is_empty() && trimmed != id && !is_placeholder_name(trimmed)
}

pub fn placeholder_for(kind: &str, status: &str) -> &'static str {
    if kind == "group" || status == "group" {
        PLACEHOLDER_GROUP
    } else if status == "stranger" {
        PLACEHOLDER_STRANGER
    } else if status == "oa" {
        PLACEHOLDER_OA
    } else {
        PLACEHOLDER_USER
    }
}

/// Tên dự phòng trung tính khi nhóm chưa lấy được tên thật — không bao giờ lấy tên một thành viên hay danh sách thành viên làm tên nhóm.
pub fn fallback_group_name(_members_or_senders: &[String], _thread_id: &str) -> String {
    UNNAMED_GROUP_NAME.to_owned()
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ContactMeta {
    pub account_kind: String,
    pub is_cloud: bool,
    pub is_oa: bool,
    pub is_bot: bool,
    pub verified: bool,
    pub description: String,
}

impl ContactMeta {
    pub fn is_empty(&self) -> bool {
        self.account_kind.is_empty()
            && !self.is_cloud
            && !self.is_oa
            && !self.is_bot
            && !self.verified
            && self.description.is_empty()
    }

    pub fn cloud() -> Self {
        Self {
            account_kind: "cloud".into(),
            is_cloud: true,
            verified: true,
            ..Default::default()
        }
    }

    pub fn oa() -> Self {
        Self {
            account_kind: "oa".into(),
            is_oa: true,
            verified: true,
            ..Default::default()
        }
    }

    pub fn bot() -> Self {
        Self {
            account_kind: "bot".into(),
            is_oa: true,
            is_bot: true,
            verified: true,
            ..Default::default()
        }
    }

    pub fn merge(&mut self, other: &ContactMeta) {
        self.is_cloud |= other.is_cloud;
        self.is_oa |= other.is_oa;
        self.is_bot |= other.is_bot;
        self.verified |= other.verified;
        self.account_kind = if self.is_cloud {
            "cloud"
        } else if self.is_bot {
            "bot"
        } else if self.is_oa {
            "oa"
        } else if self.verified {
            "verified"
        } else {
            ""
        }
        .to_owned();
        if self.description.is_empty() && !other.description.is_empty() {
            self.description = other.description.clone();
        }
    }

    pub fn attach_to_object(&self, obj: &mut serde_json::Map<String, Value>) {
        if !self.account_kind.is_empty() {
            obj.insert("account_kind".to_owned(), json!(self.account_kind));
        }
        if self.is_cloud {
            obj.insert("is_cloud".to_owned(), json!(true));
        }
        if self.is_oa {
            obj.insert("is_oa".to_owned(), json!(true));
        }
        if self.is_bot {
            obj.insert("is_bot".to_owned(), json!(true));
        }
        if self.verified {
            obj.insert("verified".to_owned(), json!(true));
        }
        if !self.description.is_empty() {
            obj.insert("description".to_owned(), json!(self.description));
        }
    }

    pub fn attach_to_value(&self, val: &mut Value) {
        if let Some(obj) = val.as_object_mut() {
            self.attach_to_object(obj);
        }
    }
}

fn truthy(v: Option<&Value>) -> bool {
    match v {
        Some(Value::Bool(b)) => *b,
        Some(Value::Number(n)) => {
            if let Some(i) = n.as_i64() {
                i != 0
            } else if let Some(u) = n.as_u64() {
                u != 0
            } else if let Some(f) = n.as_f64() {
                f != 0.0 && f.is_finite()
            } else {
                false
            }
        }
        Some(Value::String(s)) => {
            let t = s.trim();
            t == "1" || t.eq_ignore_ascii_case("true") || t.eq_ignore_ascii_case("yes")
        }
        _ => false,
    }
}

fn pos_i64(v: Option<&Value>) -> bool {
    match v {
        Some(Value::Number(n)) => {
            n.as_i64().is_some_and(|i| i > 0) || n.as_u64().is_some_and(|u| u > 0)
        }
        Some(Value::String(s)) => s.trim().parse::<i64>().is_ok_and(|i| i > 0),
        _ => false,
    }
}

fn non_empty_id_or_pos(v: Option<&Value>) -> bool {
    match v {
        Some(Value::String(s)) => {
            let t = s.trim();
            !t.is_empty() && t != "0"
        }
        Some(Value::Number(n)) => {
            n.as_i64().is_some_and(|i| i > 0) || n.as_u64().is_some_and(|u| u > 0)
        }
        _ => false,
    }
}

pub fn classify_contact_meta(item: &Value, is_send2me: bool, from_page_msgs: bool) -> ContactMeta {
    let mut objs: Vec<&Value> = Vec::with_capacity(8);
    if item.is_object() {
        objs.push(item);
        for sub in ["oaInfo", "oa_info", "oa", "raw", "profile"] {
            if let Some(v) = item.get(sub).filter(|v| v.is_object()) {
                objs.push(v);
                if sub == "raw" || sub == "profile" {
                    for nested in ["oaInfo", "oa_info", "oa"] {
                        if let Some(nv) = v.get(nested).filter(|nv| nv.is_object()) {
                            objs.push(nv);
                        }
                    }
                }
            }
        }
    }

    let is_cloud = is_send2me
        || objs.iter().any(|o| {
            truthy(o.get("is_cloud"))
                || truthy(o.get("isCloud"))
                || o.get("account_kind")
                    .and_then(Value::as_str)
                    .is_some_and(|s| s.trim().eq_ignore_ascii_case("cloud"))
        });

    let is_bot = objs.iter().any(|o| {
        ["isZaloBot", "is_zalo_bot", "isBot", "is_bot"]
            .iter()
            .any(|k| truthy(o.get(*k)))
            || o.get("source")
                .and_then(Value::as_str)
                .is_some_and(|s| s.trim().eq_ignore_ascii_case("zalo_bot"))
            || o.get("account_kind")
                .and_then(Value::as_str)
                .is_some_and(|s| s.trim().eq_ignore_ascii_case("bot"))
            || ["oaType", "oa_type", "accountType", "account_type"]
                .iter()
                .any(|k| {
                    o.get(*k).and_then(Value::as_str).is_some_and(|s| {
                        let t = s.trim();
                        t.eq_ignore_ascii_case("bot") || t.eq_ignore_ascii_case("zalo_bot")
                    })
                })
    });

    let is_oa = from_page_msgs
        || is_bot
        || objs.iter().any(|o| {
            ["isOA", "is_oa", "isOfficialAccount", "is_official_account"]
                .iter()
                .any(|k| truthy(o.get(*k)))
                || ["oaInfo", "oa_info", "oa"]
                    .iter()
                    .any(|k| o.get(*k).and_then(Value::as_object).is_some_and(|m| !m.is_empty()))
                || ["oaId", "oaid", "oa_id"]
                    .iter()
                    .any(|k| non_empty_id_or_pos(o.get(*k)))
                || ["oaStatus", "oa_status"]
                    .iter()
                    .any(|k| pos_i64(o.get(*k)))
                || o.get("account_kind")
                    .and_then(Value::as_str)
                    .is_some_and(|s| s.trim().eq_ignore_ascii_case("oa"))
                || ["type", "userType", "user_type", "accountType", "account_type"]
                    .iter()
                    .any(|k| {
                        o.get(*k).and_then(Value::as_str).is_some_and(|s| {
                            matches!(
                                s.trim().to_ascii_lowercase().as_str(),
                                "oa" | "page" | "official" | "official_account"
                            )
                        })
                    })
        });

    let verified = is_cloud
        || is_bot
        || is_oa
        || objs.iter().any(|o| {
            ["isVerified", "is_verified", "verified", "verify", "isVerify", "is_verify"]
                .iter()
                .any(|k| truthy(o.get(*k)))
                || ["verifyStatus", "verify_status"]
                    .iter()
                    .any(|k| pos_i64(o.get(*k)))
        });

    let description = if is_oa || is_bot || (!is_cloud && verified) {
        let clean_desc = |v: Option<&Value>| -> Option<String> {
            let s = v?.as_str()?;
            let cleaned: String = s.chars().filter(|c| !c.is_control()).collect();
            let trimmed = cleaned.trim();
            if trimmed.is_empty() {
                None
            } else {
                Some(trimmed.chars().take(200).collect())
            }
        };
        let mut found = None;
        for parent in [item].into_iter().chain(
            ["raw", "profile"]
                .iter()
                .filter_map(|k| item.get(*k).filter(|v| v.is_object())),
        ) {
            for sub in ["oaInfo", "oa_info", "oa"] {
                if let Some(d) = clean_desc(parent.get(sub).and_then(|v| v.get("description"))) {
                    found = Some(d);
                    break;
                }
            }
            if found.is_some() {
                break;
            }
        }
        if found.is_none() {
            'outer: for key in ["description", "desc", "oaDesc", "status", "bio"] {
                for o in &objs {
                    if let Some(d) = clean_desc(o.get(key)) {
                        found = Some(d);
                        break 'outer;
                    }
                }
            }
        }
        found.unwrap_or_default()
    } else {
        String::new()
    };

    let account_kind = if is_cloud {
        "cloud"
    } else if is_bot {
        "bot"
    } else if is_oa {
        "oa"
    } else if verified {
        "verified"
    } else {
        ""
    }
    .to_owned();

    ContactMeta {
        account_kind,
        is_cloud,
        is_oa,
        is_bot,
        verified,
        description,
    }
}

struct Cache { data:Option<Value>,at:Option<Instant>,fetched:u64,init:bool,retry:Option<Instant>,backoff:u64 }

#[derive(Default)]
struct BookInner {
    ready: bool,
    synced_at: f64,
    send2me_id: String,
    own_mobile_uid: String,
    friends: std::collections::HashMap<String, String>,
    groups: std::collections::HashMap<String, String>,
    profiles: std::collections::HashMap<String, String>,
    avatars: std::collections::HashMap<String, String>,
    meta: std::collections::HashMap<String, ContactMeta>,
    ensurer: Option<Arc<dyn Fn(&[String]) + Send + Sync>>,
    id_map: Option<Arc<crate::mobile::id_map::IdMapStore>>,
}

fn lookup_name_in_inner(inner: &BookInner, kind: &str, id: &str) -> Option<String> {
    if kind == "group" {
        return inner.groups.get(id).filter(|s| is_valid_display_name(s, id)).cloned();
    }
    inner.friends.get(id).filter(|s| is_valid_display_name(s, id))
        .or_else(|| inner.profiles.get(id).filter(|s| is_valid_display_name(s, id)))
        .cloned()
        .or_else(|| {
            if !inner.send2me_id.is_empty() && inner.send2me_id == id {
                Some(MY_DOCUMENTS_NAME.to_owned())
            } else {
                None
            }
        })
}

/// Bảng tra tên bạn/nhóm/hồ sơ và trạng thái kết bạn dùng chung trong phiên.
#[derive(Default)]
pub struct ContactBook(std::sync::RwLock<BookInner>);

impl ContactBook {
    pub fn ready(&self) -> bool { self.0.read().unwrap().ready }

    /// Xoá toàn bộ dữ liệu danh bạ/hồ sơ gắn với phiên đăng nhập hiện tại
    /// (khi đăng xuất / đổi tài khoản), đồng thời giữ nguyên hook cấu trúc `ensurer` và `id_map`.
    pub fn clear(&self) {
        let mut inner = self.0.write().unwrap_or_else(|e| e.into_inner());
        inner.ready = false;
        inner.synced_at = 0.0;
        inner.send2me_id.clear();
        inner.own_mobile_uid.clear();
        inner.friends.clear();
        inner.groups.clear();
        inner.profiles.clear();
        inner.avatars.clear();
        inner.meta.clear();
    }

    pub fn set_ensurer(&self, ensurer: Arc<dyn Fn(&[String]) + Send + Sync>) {
        self.0.write().unwrap().ensurer = Some(ensurer);
    }

    pub fn set_id_map(&self, id_map: Arc<crate::mobile::id_map::IdMapStore>) {
        self.0.write().unwrap().id_map = Some(id_map);
    }

    pub fn set_own_mobile_uid(&self, uid: &str) {
        self.0.write().unwrap().own_mobile_uid = uid.trim().to_owned();
    }

    pub fn canonicalize_user_id(&self, uid: &str, own: &str) -> String {
        let t = uid.trim();
        if t.is_empty() || t == "0" || t == "-1" {
            return t.to_owned();
        }
        let (own_mob, id_map) = {
            let inner = self.0.read().unwrap();
            (inner.own_mobile_uid.clone(), inner.id_map.clone())
        };
        if !own_mob.is_empty() && t == own_mob && !own.trim().is_empty() {
            return own.trim().to_owned();
        }
        if let Some(map) = id_map {
            let canon = map.canonical_id(crate::mobile::id_map::IdKind::User, t);
            if !canon.is_empty() {
                return canon;
            }
        }
        t.to_owned()
    }

    pub fn is_same_group_id(&self, candidate: &str, group_id: &str) -> bool {
        let c = candidate.trim();
        let g = group_id.trim();
        if c.is_empty() || g.is_empty() || c == "0" || c == "-1" || g == "0" || g == "-1" {
            return false;
        }
        if c == g {
            return true;
        }
        let id_map = self.0.read().unwrap().id_map.clone();
        if let Some(map) = id_map {
            let c_canon = map.canonical_id(crate::mobile::id_map::IdKind::Group, c);
            let g_canon = map.canonical_id(crate::mobile::id_map::IdKind::Group, g);
            if !c_canon.is_empty() && c_canon == g_canon {
                return true;
            }
            let aliases = map.alias_ids(crate::mobile::id_map::IdKind::Group, g);
            if aliases
                .iter()
                .any(|a| a.as_str() == c || a.as_str() == c_canon.as_str())
            {
                return true;
            }
        }
        false
    }

    pub fn is_known_group_id(&self, id: &str) -> bool {
        let t = id.trim();
        if t.is_empty() || t == "0" || t == "-1" {
            return false;
        }
        let (has_direct, id_map) = {
            let inner = self.0.read().unwrap();
            (inner.groups.contains_key(t), inner.id_map.clone())
        };
        if has_direct {
            return true;
        }
        if let Some(map) = id_map {
            let aliases = map.alias_ids(crate::mobile::id_map::IdKind::Group, t);
            if aliases.len() > 1 {
                return true;
            }
            let inner = self.0.read().unwrap();
            return aliases.iter().any(|a| inner.groups.contains_key(a.as_str()));
        }
        false
    }

    pub fn ensure_profiles(&self, ids: &[String]) {
        if ids.is_empty() { return; }
        let ensurer = self.0.read().unwrap().ensurer.clone();
        if let Some(ensurer) = ensurer {
            ensurer(ids);
        }
    }

    pub fn set_send2me_id(&self, id: &str) {
        let id = id.trim();
        let mut inner = self.0.write().unwrap();
        inner.send2me_id = id.to_owned();
        if !id.is_empty() {
            inner.meta.entry(id.to_owned()).or_default().merge(&ContactMeta::cloud());
        }
    }

    pub fn send2me_id(&self) -> String {
        self.0.read().unwrap().send2me_id.clone()
    }

    pub fn is_send2me(&self, id: &str) -> bool {
        if id.is_empty() {
            return false;
        }
        let inner = self.0.read().unwrap();
        !inner.send2me_id.is_empty() && inner.send2me_id == id
    }

    pub fn remember_meta(&self, id: &str, meta: ContactMeta) {
        if !profiles::valid_id(id) || meta.is_empty() {
            return;
        }
        let mut inner = self.0.write().unwrap();
        if let Some(existing) = inner.meta.get_mut(id) {
            existing.merge(&meta);
        } else {
            if inner.meta.len() >= 10000 {
                if let Some(oldest) = inner.meta.keys().next().cloned() {
                    inner.meta.remove(&oldest);
                }
            }
            inner.meta.insert(id.to_owned(), meta);
        }
    }

    pub fn meta(&self, id: &str) -> Option<ContactMeta> {
        if id.is_empty() {
            return None;
        }
        let inner = self.0.read().unwrap();
        let stored = inner.meta.get(id).cloned();
        if !inner.send2me_id.is_empty() && inner.send2me_id == id {
            let mut m = ContactMeta::cloud();
            if let Some(s) = stored {
                m.merge(&s);
            }
            Some(m)
        } else {
            stored
        }
    }

    pub fn is_oa_or_bot(&self, id: &str) -> bool {
        self.meta(id).is_some_and(|m| m.is_oa || m.is_bot)
    }

    pub fn special_contacts(&self) -> Vec<(String, ContactMeta)> {
        let inner = self.0.read().unwrap();
        let mut out: Vec<(String, ContactMeta)> = inner
            .meta
            .iter()
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        if !inner.send2me_id.is_empty() && !inner.meta.contains_key(&inner.send2me_id) {
            out.push((inner.send2me_id.clone(), ContactMeta::cloud()));
        }
        out
    }

    pub fn remember_profile(&self, id: &str, name: &str) {
        let raw_id = id.trim();
        let name = name.trim();
        if raw_id.is_empty() || !is_valid_display_name(name, raw_id) {
            return;
        }
        let id_map = self.0.read().unwrap().id_map.clone();
        let key: std::borrow::Cow<'_, str> = if let Some(map) = id_map {
            std::borrow::Cow::Owned(map.canonical_id(crate::mobile::id_map::IdKind::User, raw_id))
        } else {
            std::borrow::Cow::Borrowed(raw_id)
        };
        let id = key.as_ref();
        if !profiles::valid_id(id) || !is_valid_display_name(name, id) { return; }
        let mut inner = self.0.write().unwrap();
        if inner.profiles.len() >= 10000 && !inner.profiles.contains_key(id) {
            if let Some(oldest) = inner.profiles.keys().next().cloned() { inner.profiles.remove(&oldest); }
        }
        inner.profiles.insert(id.to_owned(), name.to_owned());
    }

    pub fn avatar(&self, id: &str) -> Option<String> {
        if id.is_empty() {
            return None;
        }
        let id_map = {
            let inner = self.0.read().unwrap();
            if let Some(av) = inner.avatars.get(id).filter(|s| !s.is_empty()) {
                return Some(av.clone());
            }
            inner.id_map.clone()
        };
        let map = id_map?;
        let aliases = map.alias_ids(crate::mobile::id_map::IdKind::User, id);
        let inner = self.0.read().unwrap();
        for alias in &aliases {
            if alias == id {
                continue;
            }
            if let Some(av) = inner.avatars.get(alias.as_str()).filter(|s| !s.is_empty()) {
                return Some(av.clone());
            }
        }
        None
    }

    pub fn remember_avatar(&self, id: &str, avatar: &str) {
        let id_map = self.0.read().unwrap().id_map.clone();
        let key: std::borrow::Cow<'_, str> = if let Some(map) = id_map {
            std::borrow::Cow::Owned(map.canonical_id(crate::mobile::id_map::IdKind::User, id.trim()))
        } else {
            std::borrow::Cow::Borrowed(id)
        };
        let id = key.as_ref();
        let trimmed = avatar.trim();
        if !profiles::valid_id(id)
            || !(trimmed.starts_with("https://") || trimmed.starts_with("http://"))
        {
            return;
        }
        let mut inner = self.0.write().unwrap();
        if inner.avatars.len() >= 10000 && !inner.avatars.contains_key(id) {
            if let Some(oldest) = inner.avatars.keys().next().cloned() {
                inner.avatars.remove(&oldest);
            }
        }
        inner.avatars.insert(id.to_owned(), trimmed.to_owned());
    }

    pub fn update_contacts(&self, data: &Value) {
        let send2me_id = self.0.read().unwrap().send2me_id.clone();
        let mut friends = std::collections::HashMap::new();
        let mut friend_metas = Vec::new();
        let mut friend_avatars = Vec::new();
        for row in data["friends"]["rows"].as_array().into_iter().flatten() {
            let id = text(&row["id"]);
            if !id.is_empty() {
                friends.insert(id.clone(), text(&row["name"]));
                let av = text(&row["avatar"]);
                let av_trimmed = av.trim();
                if profiles::valid_id(&id)
                    && (av_trimmed.starts_with("https://") || av_trimmed.starts_with("http://"))
                {
                    friend_avatars.push((id.clone(), av_trimmed.to_owned()));
                }
                let meta = classify_contact_meta(row, !send2me_id.is_empty() && id == send2me_id, false);
                if !meta.is_empty() {
                    friend_metas.push((id, meta));
                }
            }
        }
        let mut groups = std::collections::HashMap::new();
        let mut top_member_names = Vec::new();
        for row in data["groups"]["rows"].as_array().into_iter().flatten() {
            let id = text(&row["id"]);
            if !id.is_empty() { groups.insert(id, text(&row["name"])); }
            for m in row["top_members"].as_array().into_iter().flatten() {
                let mid = text(&m["id"]);
                let mname = text(&m["name"]);
                if profiles::valid_id(&mid) && is_valid_display_name(&mname, &mid) {
                    top_member_names.push((mid, mname));
                }
            }
        }
        let mut inner = self.0.write().unwrap();
        inner.ready = true;
        inner.synced_at = crate::auth::now();
        inner.friends = friends;
        inner.groups = groups;
        for (fid, meta) in friend_metas {
            if let Some(existing) = inner.meta.get_mut(&fid) {
                existing.merge(&meta);
            } else if inner.meta.len() < 10000 {
                inner.meta.insert(fid, meta);
            }
        }
        for (fid, av) in friend_avatars {
            if inner.avatars.len() >= 10000 && !inner.avatars.contains_key(&fid) {
                if let Some(oldest) = inner.avatars.keys().next().cloned() {
                    inner.avatars.remove(&oldest);
                }
            }
            inner.avatars.insert(fid, av);
        }
        for (mid, mname) in top_member_names {
            if inner.profiles.len() >= 10000 && !inner.profiles.contains_key(&mid) { continue; }
            inner.profiles.entry(mid).or_insert(mname);
        }
    }

    pub fn update_profiles(&self, rows: &[Value]) {
        let mut inner = self.0.write().unwrap();
        for row in rows {
            let id = text(&row["id"]);
            let name = text(&row["name"]);
            if profiles::valid_id(&id) {
                let is_s2m = !inner.send2me_id.is_empty() && id == inner.send2me_id;
                let meta = classify_contact_meta(row, is_s2m, false);
                if !meta.is_empty() {
                    if let Some(existing) = inner.meta.get_mut(&id) {
                        existing.merge(&meta);
                    } else if inner.meta.len() < 10000 {
                        inner.meta.insert(id.clone(), meta);
                    }
                }
                let av = text(&row["avatar"]);
                let av_trimmed = av.trim();
                if av_trimmed.starts_with("https://") || av_trimmed.starts_with("http://") {
                    if inner.avatars.len() >= 10000 && !inner.avatars.contains_key(&id) {
                        if let Some(oldest) = inner.avatars.keys().next().cloned() {
                            inner.avatars.remove(&oldest);
                        }
                    }
                    inner.avatars.insert(id.clone(), av_trimmed.to_owned());
                }
            }
            if profiles::valid_id(&id) && is_valid_display_name(&name, &id) {
                if inner.profiles.len() >= 10000 && !inner.profiles.contains_key(&id) {
                    if let Some(oldest) = inner.profiles.keys().next().cloned() { inner.profiles.remove(&oldest); }
                }
                inner.profiles.insert(id, name);
            }
        }
    }

    pub fn contact_status(&self, kind: &str, id: &str, own: &str) -> &'static str {
        if kind == "group" { return "group"; }
        if id.is_empty() { return "unknown"; }
        let inner = self.0.read().unwrap();
        let meta = inner.meta.get(id);
        if (!inner.send2me_id.is_empty() && inner.send2me_id == id)
            || meta.is_some_and(|m| m.is_cloud)
        {
            return "cloud";
        }
        if meta.is_some_and(|m| m.is_bot) {
            return "bot";
        }
        if meta.is_some_and(|m| m.is_oa) {
            return "oa";
        }
        if !inner.ready { return "unknown"; }
        if id == own || inner.friends.contains_key(id) { "friend" } else { "stranger" }
    }

    pub fn friend_ids(&self) -> Option<std::collections::HashSet<String>> {
        let inner = self.0.read().unwrap();
        if !inner.ready { return None; }
        Some(inner.friends.keys().cloned().collect())
    }

    pub fn synced_at(&self) -> f64 { self.0.read().unwrap().synced_at }

    pub fn has_group(&self, id: &str) -> bool { self.0.read().unwrap().groups.contains_key(id) }

    pub fn remove_group(&self, id: &str) {
        self.0.write().unwrap().groups.remove(id);
    }

    pub fn add_group(&self, id: &str, name: &str) {
        if id.is_empty() { return; }
        let mut inner = self.0.write().unwrap();
        if is_valid_display_name(name, id) {
            inner.groups.insert(id.to_owned(), name.trim().to_owned());
        } else if inner.ready {
            inner.groups.entry(id.to_owned()).or_default();
        }
    }

    pub fn group_ids(&self) -> Option<std::collections::HashSet<String>> {
        let inner = self.0.read().unwrap();
        if !inner.ready { return None; }
        Some(inner.groups.keys().cloned().collect())
    }

    pub fn has_known_name(&self, kind: &str, id: &str) -> bool {
        self.name(kind, id).is_some()
    }

    pub fn name(&self, kind: &str, id: &str) -> Option<String> {
        if id.is_empty() { return None; }
        let id_map = {
            let inner = self.0.read().unwrap();
            if let Some(name) = lookup_name_in_inner(&inner, kind, id) {
                return Some(name);
            }
            inner.id_map.clone()
        };
        if let Some(map) = id_map {
            let id_kind = if kind == "group" {
                crate::mobile::id_map::IdKind::Group
            } else {
                crate::mobile::id_map::IdKind::User
            };
            let aliases = map.alias_ids(id_kind, id);
            let inner = self.0.read().unwrap();
            for alias in &aliases {
                if alias.as_str() == id {
                    continue;
                }
                if let Some(found) = lookup_name_in_inner(&inner, kind, alias) {
                    if is_valid_display_name(&found, id) {
                        return Some(found);
                    }
                }
            }
        }
        None
    }

    pub fn display_name(&self, kind: &str, id: &str, own: &str, candidate: &str) -> String {
        if is_valid_display_name(candidate, id) {
            return candidate.trim().to_owned();
        }
        if let Some(name) = self.name(kind, id) {
            return name;
        }
        let status = self.contact_status(kind, id, own);
        if kind != "group" && !id.is_empty() && id != own && id != "0" {
            self.ensure_profiles(&[id.to_owned()]);
        }
        placeholder_for(kind, status).to_owned()
    }

    /// Trả về tên hiển thị cho người gửi trong nhóm: ưu tiên tên hợp lệ có sẵn, sau đó tra danh bạ/hồ sơ thành viên (`friends` + `profiles` gồm `top_members`), không thấy thì dùng nhãn trung tính `"Thành viên nhóm"` thay vì `"Người lạ"`.
    pub fn group_sender_display_name(&self, id: &str, own: &str, candidate: &str) -> String {
        if is_valid_display_name(candidate, id) {
            return candidate.trim().to_owned();
        }
        if let Some(name) = self.name("user", id) {
            return name;
        }
        if !id.is_empty() && id != own && id != "0" {
            self.ensure_profiles(&[id.to_owned()]);
        }
        PLACEHOLDER_GROUP_MEMBER.to_owned()
    }

    pub fn display_name_cached(&self, kind: &str, id: &str, own: &str, candidate: &str) -> (String, bool) {
        if is_valid_display_name(candidate, id) {
            return (candidate.trim().to_owned(), false);
        }
        if let Some(name) = self.name(kind, id) {
            return (name, false);
        }
        let status = self.contact_status(kind, id, own);
        let needs = kind != "group" && !id.is_empty() && id != own && id != "0";
        (placeholder_for(kind, status).to_owned(), needs)
    }

    pub fn group_sender_display_name_cached(&self, id: &str, own: &str, candidate: &str) -> (String, bool) {
        if is_valid_display_name(candidate, id) {
            return (candidate.trim().to_owned(), false);
        }
        if let Some(name) = self.name("user", id) {
            return (name, false);
        }
        let needs = !id.is_empty() && id != own && id != "0";
        (PLACEHOLDER_GROUP_MEMBER.to_owned(), needs)
    }
}

pub struct Contacts {
    http:Arc<ZaloHttp>, endpoints:ZaloEndpoints, session:Session, identity:(i64,i64),cache:tokio::sync::Mutex<Cache>,
    profiles:tokio::sync::Mutex<profiles::ProfileCache>,
    book:Arc<ContactBook>,
}
#[derive(Debug)]
pub enum Error { RateLimited(u64),Upstream }

impl Contacts {
    pub fn new(http:Arc<ZaloHttp>,endpoints:ZaloEndpoints,session:Session,identity:(i64,i64))->Self {
        let book = Arc::new(ContactBook::default());
        book.set_send2me_id(session.send2me_id());
        Self {http,endpoints,session,identity,cache:tokio::sync::Mutex::new(Cache {data:None,at:None,fetched:0,init:true,retry:None,backoff:60}),profiles:Default::default(),book}
    }
    pub fn book(&self)->Arc<ContactBook> { self.book.clone() }
    pub async fn fetch_profile_v2(&self, uid: &str) -> Result<String, String> {
        let uid = uid.trim();
        if !profiles::valid_id(uid) { return Ok(String::new()); }
        let ver = if uid.contains('_') { uid.to_owned() } else { format!("{uid}_0") };
        let raw = self.fetch_profiles_v2_batch(&[ver], 0).await?;
        let fetched = profiles::rows(&raw);
        if !fetched.is_empty() {
            self.book.update_profiles(&fetched);
        }
        Ok(profile_names::find_name(&raw, uid))
    }
    /// Gọi thô `/api/social/friend/getprofiles/v2` cho một loạt `<uid>_<pversion>`, trả JSON
    /// gốc (`changed_profiles` / `unchanged_profiles` / `phonebook_version`) để
    /// `ProfileSync` xử lý. Thân request giống hệt `get_user_info` trong catalog.
    /// Lỗi: "rate_limited" (Zalo trả 429, chờ 60 giây như `RateLimited(60)`),
    /// "timeout", "upstream".
    pub async fn fetch_profiles_v2_batch(&self, versions: &[String], phonebook_version: u64) -> Result<Value, String> {
        let url = self.url("https://profile-wpa.zalo.me", "/api/social/friend/getprofiles/v2")
            .map_err(|_| "url_loi".to_owned())?;
        let body = json!({
            "phonebook_version": phonebook_version,
            "friend_pversion_map": versions,
            "avatar_size": 160,
            "language": "vi",
            "show_online_status": 1,
            "imei": self.session.device_id
        });
        let raw = tokio::time::timeout(Duration::from_secs(10), self.request(url, Some(body)))
            .await
            .map_err(|_| "timeout".to_owned())?;
        match raw {
            Ok(value) => Ok(value),
            Err(Error::RateLimited(_)) => Err("rate_limited".to_owned()),
            Err(Error::Upstream) => Err("upstream".to_owned()),
        }
    }
    pub fn profile_lookup_v2(self: &Arc<Self>) -> profile_names::LookupFn {
        let weak = Arc::downgrade(self);
        Arc::new(move |uid: String| {
            let weak = weak.clone();
            Box::pin(async move {
                let Some(contacts) = weak.upgrade() else { return Err("dropped".into()); };
                contacts.fetch_profile_v2(&uid).await
            })
        })
    }
    fn url(&self,host:&str,path:&str)->Result<Url,Error> {
        let mut url=self.endpoints.service_url(host,path).map_err(|_|Error::Upstream)?;
        url.query_pairs_mut().append_pair("zpw_ver",&self.identity.1.to_string()).append_pair("zpw_type",&self.identity.0.to_string());Ok(url)
    }
    async fn request(&self,url:Url,body:Option<Value>)->Result<Value,Error> {
        let result=if let Some(body)=body {
            let encrypted=crypto::session_encrypt(self.session.encryption_key(),&body).map_err(|_|Error::Upstream)?;
            let form=format!("params={}",percent_encoding::utf8_percent_encode(&encrypted,percent_encoding::NON_ALPHANUMERIC));
            self.http.post_form(url,form,Duration::from_secs(30)).await
        }else{self.http.get_json(url,Duration::from_secs(30)).await};
        let (status,payload)=result.map_err(|_|Error::Upstream)?;
        if status==StatusCode::TOO_MANY_REQUESTS || payload["error_code"]==429 {return Err(Error::RateLimited(60));}
        if status!=StatusCode::OK{return Err(Error::Upstream);}
        crypto::postlogin(&payload,self.session.encryption_key()).map_err(|_|Error::Upstream)
    }
    async fn fetch(&self,init:bool)->Result<Value,Error> {
        let mut url=self.url("https://profile-wpa.zalo.me","/api/social/friend/getfriends")?;
        let body=json!({"incInvalid":1,"page":1,"count":20000,"avatar_size":160,"actiontime":0,"imei":self.session.device_id});
        let encrypted=crypto::session_encrypt(self.session.encryption_key(),&body).map_err(|_|Error::Upstream)?;
        url.query_pairs_mut().append_pair("params",&encrypted);
        if init {url.query_pairs_mut().append_pair("init","1");}
        let friends=self.request(url,None).await?;
        let s2m_session = self.session.send2me_id();
        let s2m_book = self.book.send2me_id();
        let s2m = if !s2m_session.is_empty() { s2m_session } else { &s2m_book };
        let friend_rows=friend_rows(&friends, s2m);
        let groups=self.request(self.url("https://group-wpa.zalo.me","/api/group/getlg/v4")?,None).await?;
        let mut rows=Vec::new();let mut raw=groups.clone();
        if let Some(map)=groups["gridVerMap"].as_object().filter(|m|!m.is_empty()) {
            let versions:serde_json::Map<String,Value>=map.keys().map(|key|(key.clone(),json!(0))).collect();
            raw=self.request(self.url("https://group-wpa.zalo.me","/api/group/getmg-v2")?,Some(json!({"gridVerMap":serde_json::to_string(&versions).unwrap()}))).await?;
            for id in map.keys() {rows.push(group_row(id,&raw["gridInfoMap"][id]));}
        }
        Ok(json!({"friends":{"rows":friend_rows,"raw":friends},"groups":{"rows":rows,"raw":raw}}))
    }
    pub async fn get(&self,force:bool)->Result<Value,Error> {
        let mut cache=self.cache.lock().await;
        let retry=cache.retry.map(|t|t.saturating_duration_since(Instant::now()).as_secs()).unwrap_or(0);
        if retry>0 || (!force && cache.at.is_some_and(|t|t.elapsed()<Duration::from_secs(120))) {
            if let Some(data)=&cache.data{return Ok(metadata(data.clone(),true,cache.fetched,cache.at,retry,retry>0));}
            return Err(Error::RateLimited(retry));
        }
        match self.fetch(cache.init).await {
            Ok(data)=>{self.book.update_contacts(&data);cache.data=Some(data.clone());cache.at=Some(Instant::now());cache.fetched=crate::auth::now() as u64;cache.init=false;cache.retry=None;cache.backoff=60;
                Ok(metadata(data,false,cache.fetched,cache.at,0,false))}
            Err(error)=>{
                let limited=matches!(error,Error::RateLimited(_));let wait=if limited{cache.backoff}else{0};
                if limited{cache.retry=Some(Instant::now()+Duration::from_secs(wait));cache.backoff=(cache.backoff*2).min(300);}
                if let Some(data)=&cache.data{Ok(metadata(data.clone(),true,cache.fetched,cache.at,wait,true))}
                else if limited{Err(Error::RateLimited(wait))}else{Err(error)}
            }
        }
    }
}
fn metadata(mut data:Value,cached:bool,fetched:u64,at:Option<Instant>,retry:u64,stale:bool)->Value {
    data["cached"]=json!(cached);data["source"]=json!(if stale{"stale"}else if cached{"cache"}else{"fresh"});
    data["rate_limited"]=json!(retry>0);data["stale"]=json!(stale);data["fetched_at"]=json!(fetched);
    data["age_seconds"]=json!(at.map(|t|t.elapsed().as_secs()).unwrap_or(0));data["retry_after_seconds"]=json!(retry);data
}
fn friend_rows(raw:&Value, send2me_id:&str)->Vec<Value> {
    let items=raw.as_array().or_else(||["friends","items","list","data","rows"].iter().find_map(|key|raw[key].as_array()));
    let mut rows:Vec<Value>=items.into_iter().flatten().filter_map(|item|{
        let orig=item;
        let item=if item["profile"].is_object(){&item["profile"]}else{item};
        let id=first(item,&["userId","id","uid"]);let mut name=first(item,&["displayName","dName","zaloName","name","display_name","zalo_name"]);
        if id.is_empty()&&name.is_empty(){None}else{
            let is_send2me=!send2me_id.is_empty()&&id==send2me_id;
            if is_send2me && !is_valid_display_name(&name,&id) {
                name=MY_DOCUMENTS_NAME.to_owned();
            }
            let meta=classify_contact_meta(orig,is_send2me,false);
            let mut row=json!({"id":id,"name":name,"avatar":first(item,&["avatar","avt","fullAvt"])});
            profiles::attach_name_aliases(&mut row, item, &name);
            meta.attach_to_value(&mut row);
            Some(row)
        }
    }).collect();
    if !send2me_id.is_empty() && !rows.iter().any(|r| text(&r["id"]) == send2me_id) {
        let mut cloud_row = json!({"id":send2me_id,"name":MY_DOCUMENTS_NAME,"avatar":""});
        ContactMeta::cloud().attach_to_value(&mut cloud_row);
        rows.insert(0, cloud_row);
    }
    rows
}
fn group_row(id:&str,info:&Value)->Value {
    let member_id=|v:&Value|if v.is_object(){first(v,&["id","userId","uid"])}else{text(v)};
    let members:Vec<String>=info["topMember"].as_array().into_iter().flatten().map(member_id).filter(|s|!s.is_empty()).collect();
    let top_members:Vec<Value>=info["topMember"].as_array().into_iter().flatten().filter_map(|v|profiles::profile(v,"")).take(20).collect();
    let mut ids=members.clone();
    let mut truncated=false;
    for key in ["memberIds","currentMems","memVerList"] {
        for v in info[key].as_array().into_iter().flatten() {
            let mid=member_id(v);let mid=if key=="memVerList"{mid.split('_').next().unwrap_or("").to_owned()}else{mid};
            if !mid.is_empty()&&!ids.contains(&mid){
                if ids.len()<5000{ids.push(mid);}else{truncated=true;}
            }
        }
    }
    let explicit_count=info["totalMember"].as_u64().or_else(||info["totalMember"].as_str()?.parse::<u64>().ok()).filter(|n|*n>0);
    let count=explicit_count.unwrap_or_else(||info["memberIds"].as_array().filter(|v|!v.is_empty()).or_else(||info["currentMems"].as_array()).map_or(members.len(),Vec::len) as u64);
    let has_full_member_source=["memberIds","currentMems","memVerList"].iter().any(|k|info[*k].as_array().is_some_and(|v|!v.is_empty()));
    let member_ids_complete=!ids.is_empty()&&has_full_member_source&&!truncated&&explicit_count.map_or(true,|c|(ids.len() as u64)>=c);
    json!({"id":id,"name":first(info,&["name","groupName","title","displayName"]),"avatar":first(info,&["avt","avatar","fullAvt"]),"members":members,"member_ids":ids,"member_count":count,"member_ids_complete":member_ids_complete,"top_members":top_members})
}

#[cfg(test)]
mod tests;
