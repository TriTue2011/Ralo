//! Native iOS 261002 Official Account (OA), Business Account, Product Catalog, and Auto-Reply wire builders and normalizers.

use serde_json::{Map, Value, json};

use crate::mobile::constants::{CLIENT_TYPE_IOS, CLIENT_VERSION_IOS, DEFAULT_DEVICE_TYPE};

// ---------------------------------------------------------------------------
// 1. Socket command constants (exact Java source references)
// ---------------------------------------------------------------------------

/// OA profile lookup (`tham-khao/apk-26-11-02/java-dex/sources/defpackage/g1v.java:7751-7793`).
pub const CMD_OA_PROFILE: i16 = 1911;
/// Subcommand for [`CMD_OA_PROFILE`] (`g1v.java:7780-7781`).
pub const SUBCMD_OA_PROFILE: i8 = 2;

/// OA detail lookup (`tham-khao/apk-26-11-02/java-dex5/sources/defpackage/cy9.java:355-397`).
pub const CMD_OA_DETAIL: i16 = 1330;
/// Subcommand for [`CMD_OA_DETAIL`] (`cy9.java:375-376`).
pub const SUBCMD_OA_DETAIL: i8 = 0;

/// Block Official Account (`tham-khao/apk-26-11-02/java-dex/sources/defpackage/g1v.java:5921-5959`).
pub const CMD_BLOCK_OA: i16 = 526;
/// Subcommand for [`CMD_BLOCK_OA`] (`g1v.java:5946-5947`).
pub const SUBCMD_BLOCK_OA: i8 = 0;

/// Unblock Official Account (`tham-khao/apk-26-11-02/java-dex/sources/defpackage/g1v.java:4464-4502`).
pub const CMD_UNBLOCK_OA: i16 = 527;
/// Subcommand for [`CMD_UNBLOCK_OA`] (`g1v.java:4489-4490`).
pub const SUBCMD_UNBLOCK_OA: i8 = 0;

/// Business single profile lookup (`tham-khao/apk-26-11-02/java-dex/sources/defpackage/g1v.java:7423-7464`).
pub const CMD_BIZ_SINGLE_PROFILE: i16 = 151;
/// Subcommand for [`CMD_BIZ_SINGLE_PROFILE`] (`g1v.java:7450-7451`).
pub const SUBCMD_BIZ_SINGLE_PROFILE: i8 = 4;

/// List product catalogs (`tham-khao/apk-26-11-02/java-dex4/sources/defpackage/cuj.java:249-298`).
pub const CMD_CATALOG_LIST: i16 = 2095;
/// Subcommand for [`CMD_CATALOG_LIST`] (`cuj.java:284-285`).
pub const SUBCMD_CATALOG_LIST: i8 = 0;

/// Create product catalog (`tham-khao/apk-26-11-02/java-dex4/sources/defpackage/wi3.java:248-300`).
pub const CMD_CATALOG_CREATE: i16 = 2100;
/// Subcommand for [`CMD_CATALOG_CREATE`] (`wi3.java:286-287`).
pub const SUBCMD_CATALOG_CREATE: i8 = 0;

/// Update product catalog (`tham-khao/apk-26-11-02/java-dex4/sources/defpackage/wi3.java:185-247`).
pub const CMD_CATALOG_UPDATE: i16 = 2101;
/// Subcommand for [`CMD_CATALOG_UPDATE`] (`wi3.java:233-234`).
pub const SUBCMD_CATALOG_UPDATE: i8 = 0;

/// Delete product catalog (`tham-khao/apk-26-11-02/java-dex4/sources/defpackage/cuj.java:33-83`).
pub const CMD_CATALOG_DELETE: i16 = 2102;
/// Subcommand for [`CMD_CATALOG_DELETE`] (`cuj.java:69-70`).
pub const SUBCMD_CATALOG_DELETE: i8 = 0;

/// List products in a catalog (`tham-khao/apk-26-11-02/java-dex4/sources/defpackage/cuj.java:307-358`).
pub const CMD_PRODUCT_LIST: i16 = 2096;
/// Subcommand for [`CMD_PRODUCT_LIST`] (`cuj.java:344-345`).
pub const SUBCMD_PRODUCT_LIST: i8 = 0;

/// Create product (`tham-khao/apk-26-11-02/java-dex4/sources/defpackage/atj.java:239-299`).
pub const CMD_PRODUCT_CREATE: i16 = 2097;
/// Subcommand for [`CMD_PRODUCT_CREATE`] (`atj.java:286-287`).
pub const SUBCMD_PRODUCT_CREATE: i8 = 0;

/// Update product (`tham-khao/apk-26-11-02/java-dex4/sources/defpackage/atj.java:364-431`).
pub const CMD_PRODUCT_UPDATE: i16 = 2098;
/// Subcommand for [`CMD_PRODUCT_UPDATE`] (`atj.java:418-419`).
pub const SUBCMD_PRODUCT_UPDATE: i8 = 0;

/// Delete product(s) (`tham-khao/apk-26-11-02/java-dex4/sources/defpackage/cuj.java:85-141`).
pub const CMD_PRODUCT_DELETE: i16 = 2099;
/// Subcommand for [`CMD_PRODUCT_DELETE`] (`cuj.java:127-128`).
pub const SUBCMD_PRODUCT_DELETE: i8 = 0;

/// List auto-reply rules (`tham-khao/apk-26-11-02/java-dex3/sources/defpackage/mm0.java:143-180`).
pub const CMD_AUTO_REPLY_LIST: i16 = 2090;
/// Subcommand for [`CMD_AUTO_REPLY_LIST`] (`mm0.java:166-167`).
pub const SUBCMD_AUTO_REPLY_LIST: i8 = 0;

/// Create auto-reply rule (`tham-khao/apk-26-11-02/java-dex5/sources/defpackage/d5.java:188-262`).
pub const CMD_AUTO_REPLY_CREATE: i16 = 2091;
/// Subcommand for [`CMD_AUTO_REPLY_CREATE`] (`d5.java:247-248`).
pub const SUBCMD_AUTO_REPLY_CREATE: i8 = 0;

/// Update auto-reply rule (`tham-khao/apk-26-11-02/java-dex/sources/defpackage/g1v.java:5695-5743`).
pub const CMD_AUTO_REPLY_UPDATE: i16 = 2092;
/// Subcommand for [`CMD_AUTO_REPLY_UPDATE`] (`g1v.java:5729-5730`).
pub const SUBCMD_AUTO_REPLY_UPDATE: i8 = 0;

/// Delete auto-reply rule (`tham-khao/apk-26-11-02/java-dex5/sources/defpackage/mg0.java:83-134`).
pub const CMD_AUTO_REPLY_DELETE: i16 = 2093;
/// Subcommand for [`CMD_AUTO_REPLY_DELETE`] (`mg0.java:116-117`).
pub const SUBCMD_AUTO_REPLY_DELETE: i8 = 0;

/// Default daily RRULE JSON array for auto-reply rules (`dm0.java` recurrence payload).
pub const DEFAULT_RECURRENCE_JSON: &str = r#"["RRULE:FREQ=DAILY;"]"#;

// ---------------------------------------------------------------------------
// 2. Shared wire helpers
// ---------------------------------------------------------------------------

/// Writes a 32-bit little-endian byte length followed by raw UTF-8 string bytes
/// (`tham-khao/apk-26-11-02/java-dex2/sources/defpackage/nfx.java:647-661`).
pub fn write_str32(out: &mut Vec<u8>, s: &str) {
    out.extend_from_slice(&(s.len() as u32).to_le_bytes());
    out.extend_from_slice(s.as_bytes());
}

/// Writes the common business/catalog/auto-reply binary prefix:
/// `u8(CLIENT_TYPE_IOS) || i32LE(CLIENT_VERSION_IOS) || str32(extra_json) || u8(lang) || u8(0)`
/// (`tham-khao/zolakit/Sources/ZolaKit/ZolaChatTags.swift:15-24`, `cuj.java:53-57`, `wi3.java:216-220`,
/// `atj.java:268-272`, `mm0.java:152-156`, `d5.java:221-225`, `g1v.java:5695-5705`, `mg0.java:101-105`).
pub fn write_biz_common_prefix(out: &mut Vec<u8>, extra_json: &str, lang: u8) {
    out.push(CLIENT_TYPE_IOS);
    out.extend_from_slice(&CLIENT_VERSION_IOS.to_le_bytes());
    write_str32(out, extra_json);
    out.push(lang);
    out.push(0_u8);
}

// ---------------------------------------------------------------------------
// 3. OA & Business Account builders and normalizers
// ---------------------------------------------------------------------------

/// Builds the 18-byte `cmd = 1911/2` OA profile request payload
/// (`tham-khao/apk-26-11-02/java-dex/sources/defpackage/g1v.java:7751-7793`).
pub fn build_oa_profile_params(oa_id: i32, version_profile: i32) -> Vec<u8> {
    let mut out = Vec::with_capacity(18);
    out.extend_from_slice(&oa_id.to_le_bytes());
    out.extend_from_slice(&version_profile.to_le_bytes());
    out.extend_from_slice(&DEFAULT_DEVICE_TYPE.to_le_bytes());
    out.extend_from_slice(&0_i16.to_le_bytes());
    out.extend_from_slice(&0_i32.to_le_bytes());
    out
}

/// Builds the 6-byte `cmd = 1330/0` OA detail request payload
/// (`tham-khao/apk-26-11-02/java-dex5/sources/defpackage/cy9.java:355-397`).
pub fn build_oa_detail_params(oa_id: i32) -> Vec<u8> {
    let mut out = Vec::with_capacity(6);
    out.extend_from_slice(&oa_id.to_le_bytes());
    out.extend_from_slice(&(DEFAULT_DEVICE_TYPE as i16).to_le_bytes());
    out
}

fn build_oa_toggle_params(oa_id: i32) -> Vec<u8> {
    let mut out = Vec::with_capacity(9);
    out.push(CLIENT_TYPE_IOS);
    out.extend_from_slice(&CLIENT_VERSION_IOS.to_le_bytes());
    out.extend_from_slice(&oa_id.to_le_bytes());
    out
}

/// Builds the 9-byte `cmd = 526/0` block OA payload
/// (`tham-khao/apk-26-11-02/java-dex/sources/defpackage/g1v.java:5921-5959`).
pub fn build_block_oa_params(oa_id: i32) -> Vec<u8> {
    build_oa_toggle_params(oa_id)
}

/// Builds the 9-byte `cmd = 527/0` unblock OA payload
/// (`tham-khao/apk-26-11-02/java-dex/sources/defpackage/g1v.java:4464-4502`).
pub fn build_unblock_oa_params(oa_id: i32) -> Vec<u8> {
    build_oa_toggle_params(oa_id)
}

/// Builds the 13-byte `cmd = 151/4` business single-profile lookup payload
/// (`tham-khao/apk-26-11-02/java-dex/sources/defpackage/g1v.java:7423-7464`).
pub fn build_biz_profile_params(target_uid: i32) -> Vec<u8> {
    let mut out = Vec::with_capacity(13);
    out.extend_from_slice(&target_uid.to_le_bytes());
    out.extend_from_slice(&0_i32.to_le_bytes());
    out.extend_from_slice(&DEFAULT_DEVICE_TYPE.to_le_bytes());
    out.push(0_u8);
    out
}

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

fn val_bool(v: Option<&Value>) -> bool {
    match v {
        Some(Value::Bool(b)) => *b,
        Some(Value::Number(n)) => n.as_i64().is_some_and(|i| i != 0),
        Some(Value::String(s)) => {
            let t = s.trim();
            t == "1" || t.eq_ignore_ascii_case("true")
        }
        _ => false,
    }
}

fn val_str(v: Option<&Value>) -> String {
    match v {
        Some(Value::String(s)) => s.trim().to_owned(),
        Some(Value::Number(n)) => n.to_string(),
        _ => String::new(),
    }
}

fn first_non_empty(obj: &Map<String, Value>, keys: &[&str]) -> String {
    for &k in keys {
        let s = val_str(obj.get(k));
        if !s.is_empty() {
            return s;
        }
    }
    String::new()
}

fn first_uid_string(obj: &Map<String, Value>, keys: &[&str], fallback_uid: i64) -> String {
    for &k in keys {
        let raw = val_str(obj.get(k));
        if !raw.is_empty() && raw != "0" {
            return raw;
        }
    }
    if fallback_uid > 0 {
        fallback_uid.to_string()
    } else {
        String::new()
    }
}

/// Normalizes `cmd = 1911/2` OA profile and optional `cmd = 1330/0` OA detail payloads
/// (`g1v.java:7751-7793`, `cy9.java:355-397`, `l4i.java:13-65`, `rf0.java:831-836`).
pub fn normalize_oa_profile(profile_raw: &Value, detail_raw: Option<&Value>, oa_id: i32) -> Value {
    let prof_source = profile_raw
        .get("profile")
        .filter(|v| v.is_object())
        .unwrap_or(profile_raw);
    let prof_obj = prof_source.as_object();
    let detail_obj = detail_raw.and_then(Value::as_object);

    let uid = prof_obj
        .map(|o| first_uid_string(o, &["uid", "userId", "user_id", "oa_id", "id"], i64::from(oa_id)))
        .unwrap_or_else(|| {
            if oa_id > 0 {
                oa_id.to_string()
            } else {
                String::new()
            }
        });
    let resolved_oa_id = if oa_id > 0 {
        i64::from(oa_id)
    } else {
        uid.parse::<i64>().unwrap_or(0)
    };

    let display_name = prof_obj
        .map(|o| first_non_empty(o, &["dpn", "displayName", "display_name", "name"]))
        .unwrap_or_default();
    let username = prof_obj
        .map(|o| first_non_empty(o, &["usr", "username", "uname"]))
        .unwrap_or_default();
    let avatar = prof_obj
        .map(|o| first_non_empty(o, &["avt", "avatar", "avatarUrl", "avatar_url"]))
        .unwrap_or_default();
    let cover = prof_obj
        .map(|o| first_non_empty(o, &["cover", "bgavatar", "coverUrl", "cover_url"]))
        .unwrap_or_default();

    let detail_desc = detail_obj
        .map(|o| first_non_empty(o, &["description", "desc", "status", "bio"]))
        .unwrap_or_default();
    let prof_desc = prof_obj
        .map(|o| first_non_empty(o, &["description", "desc", "status", "bio"]))
        .unwrap_or_default();
    let description = if !detail_desc.is_empty() {
        detail_desc
    } else {
        prof_desc
    };

    let oa_type = prof_obj
        .and_then(|o| o.get("type"))
        .or_else(|| detail_obj.and_then(|o| o.get("type")))
        .map(|v| val_i64(Some(v)))
        .unwrap_or(0);
    let is_oa = (oa_type & 1) != 0;
    let verified = (oa_type & 4) != 0;

    let is_blocked = prof_obj
        .and_then(|o| {
            o.get("is_block")
                .or_else(|| o.get("is_blocked"))
                .or_else(|| o.get("isBlocked"))
        })
        .is_some_and(|v| val_bool(Some(v)));

    let subscribed = prof_obj
        .and_then(|o| {
            o.get("subcribe")
                .or_else(|| o.get("subscribe"))
                .or_else(|| o.get("subscribed"))
        })
        .is_some_and(|v| val_bool(Some(v)));

    let welcome_card = prof_obj
        .and_then(|o| o.get("welcome_card"))
        .or_else(|| detail_obj.and_then(|o| o.get("welcome_card")))
        .cloned()
        .unwrap_or(Value::Null);

    let mut out = Map::new();
    out.insert("oa_id".to_owned(), json!(resolved_oa_id));
    out.insert("uid".to_owned(), json!(uid));
    out.insert("displayName".to_owned(), json!(display_name));
    out.insert("username".to_owned(), json!(username));
    out.insert("avatar".to_owned(), json!(avatar));
    out.insert("cover".to_owned(), json!(cover));
    out.insert("description".to_owned(), json!(description));
    out.insert("type".to_owned(), json!(oa_type));
    out.insert("is_oa".to_owned(), json!(is_oa));
    out.insert("verified".to_owned(), json!(verified));
    out.insert("is_blocked".to_owned(), json!(is_blocked));
    out.insert("subscribed".to_owned(), json!(subscribed));
    out.insert("welcome_card".to_owned(), welcome_card);

    if let Some(d_obj) = detail_obj {
        for key in [
            "oainfoitem",
            "locations",
            "alias",
            "openlocation",
            "historymessage",
        ] {
            if let Some(val) = d_obj.get(key) {
                out.insert(key.to_owned(), val.clone());
            }
        }
    }

    out.insert(
        "raw".to_owned(),
        json!({
            "profile": profile_raw,
            "detail": detail_raw,
        }),
    );
    Value::Object(out)
}

/// Normalizes `cmd = 151/4` business account profile responses
/// (`tham-khao/apk-26-11-02/java-dex/sources/defpackage/g1v.java:7423-7464`, `j2s.java:301`).
pub fn normalize_biz_account(raw: &Value, target_uid: i32) -> Value {
    let source = raw
        .get("profile")
        .filter(|v| v.is_object())
        .unwrap_or(raw);
    let obj = source.as_object();

    let uid = obj
        .map(|o| first_uid_string(o, &["uid", "userId", "user_id", "id"], i64::from(target_uid)))
        .unwrap_or_else(|| {
            if target_uid > 0 {
                target_uid.to_string()
            } else {
                String::new()
            }
        });
    let account_type = obj
        .and_then(|o| o.get("account_type").or_else(|| o.get("accountType")))
        .map(|v| val_i64(Some(v)))
        .unwrap_or(0);
    let business_account = obj
        .and_then(|o| o.get("business_account"))
        .cloned()
        .unwrap_or(Value::Null);
    let is_biz = account_type == 2 || business_account.is_object();
    let biz = if business_account.is_object() {
        business_account.clone()
    } else {
        Value::Null
    };

    json!({
        "uid": uid,
        "account_type": account_type,
        "is_biz": is_biz,
        "business_account": business_account,
        "biz": biz,
        "raw": raw,
    })
}

// ---------------------------------------------------------------------------
// 4. Product Catalog (2095, 2100-2102)
// ---------------------------------------------------------------------------

/// Builds the `cmd = 2095/0` catalog list request payload
/// (`tham-khao/apk-26-11-02/java-dex4/sources/defpackage/cuj.java:249-298`).
pub fn build_catalog_list_params(version: i32, last_id: i64, limit: i32) -> Vec<u8> {
    let mut out = Vec::with_capacity(27);
    write_biz_common_prefix(&mut out, "", 0);
    out.extend_from_slice(&version.to_le_bytes());
    out.extend_from_slice(&last_id.to_le_bytes());
    out.extend_from_slice(&limit.to_le_bytes());
    out
}

/// Builds the `cmd = 2100/0` catalog create request payload
/// (`tham-khao/apk-26-11-02/java-dex4/sources/defpackage/wi3.java:248-300`).
pub fn build_catalog_create_params(version: i32, catalog_name: &str) -> Vec<u8> {
    let payload = json!({ "catalog_name": catalog_name }).to_string();
    let mut out = Vec::with_capacity(32 + payload.len());
    write_biz_common_prefix(&mut out, r#"{"src":0}"#, 0);
    out.extend_from_slice(&version.to_le_bytes());
    write_str32(&mut out, &payload);
    out
}

/// Builds the `cmd = 2101/0` catalog update request payload
/// (`tham-khao/apk-26-11-02/java-dex4/sources/defpackage/wi3.java:185-247`).
pub fn build_catalog_update_params(version: i32, catalog_id: i64, catalog_name: &str) -> Vec<u8> {
    let payload = json!({ "catalog_name": catalog_name }).to_string();
    let mut out = Vec::with_capacity(72 + payload.len());
    write_biz_common_prefix(&mut out, r#"{"src":0,"name_edited":1,"photo_edited":0}"#, 0);
    out.extend_from_slice(&version.to_le_bytes());
    out.extend_from_slice(&catalog_id.to_le_bytes());
    write_str32(&mut out, &payload);
    out
}

/// Builds the `cmd = 2102/0` catalog delete request payload
/// (`tham-khao/apk-26-11-02/java-dex4/sources/defpackage/cuj.java:33-83`).
pub fn build_catalog_delete_params(version: i32, catalog_id: i64) -> Vec<u8> {
    let mut out = Vec::with_capacity(32);
    write_biz_common_prefix(&mut out, r#"{"src":0}"#, 0);
    out.extend_from_slice(&version.to_le_bytes());
    out.extend_from_slice(&catalog_id.to_le_bytes());
    out
}

// ---------------------------------------------------------------------------
// 5. Product (2096-2099)
// ---------------------------------------------------------------------------

/// Builds the `cmd = 2096/0` product list request payload
/// (`tham-khao/apk-26-11-02/java-dex4/sources/defpackage/cuj.java:307-358`).
pub fn build_product_list_params(
    catalog_id: i64,
    version_catalog: i32,
    last_id: i64,
    limit: i32,
) -> Vec<u8> {
    let mut out = Vec::with_capacity(35);
    write_biz_common_prefix(&mut out, "", 0);
    out.extend_from_slice(&catalog_id.to_le_bytes());
    out.extend_from_slice(&version_catalog.to_le_bytes());
    out.extend_from_slice(&last_id.to_le_bytes());
    out.extend_from_slice(&limit.to_le_bytes());
    out
}

/// Builds the serialized JSON payload for creating/updating a catalog product
/// (`tham-khao/apk-26-11-02/java-dex2/sources/defpackage/vp20.java:213-244`).
pub fn build_product_json(name: &str, description: &str, price: &str, photos: &[String]) -> String {
    let mut obj = Map::new();
    obj.insert("product_name".to_owned(), json!(name));
    obj.insert("description".to_owned(), json!(description));
    let trimmed_price = price.trim();
    if !trimmed_price.is_empty() {
        obj.insert("price".to_owned(), json!(trimmed_price));
        let currency = if trimmed_price.bytes().all(|b| b.is_ascii_digit()) {
            "VNĐ"
        } else {
            ""
        };
        obj.insert("currency_unit".to_owned(), json!(currency));
    }
    if !photos.is_empty() {
        obj.insert("product_photos".to_owned(), json!(photos));
    }
    Value::Object(obj).to_string()
}

/// Builds the `cmd = 2097/0` product create request payload
/// (`tham-khao/apk-26-11-02/java-dex4/sources/defpackage/atj.java:239-299`).
pub fn build_product_create_params(
    catalog_id: i64,
    ver_cat: i32,
    ver_list: i32,
    product_json: &str,
) -> Vec<u8> {
    let mut out = Vec::with_capacity(40 + product_json.len());
    write_biz_common_prefix(&mut out, r#"{"src":0}"#, 0);
    out.extend_from_slice(&catalog_id.to_le_bytes());
    out.extend_from_slice(&ver_cat.to_le_bytes());
    out.extend_from_slice(&ver_list.to_le_bytes());
    write_str32(&mut out, product_json);
    out
}

/// Builds the `cmd = 2098/0` product update request payload
/// (`tham-khao/apk-26-11-02/java-dex4/sources/defpackage/atj.java:364-431`).
pub fn build_product_update_params(
    catalog_id: i64,
    ver_cat: i32,
    ver_list: i32,
    product_id: i64,
    product_json: &str,
    image_edited: bool,
) -> Vec<u8> {
    let extra_json = json!({
        "src": 0,
        "image_edited": i32::from(image_edited),
        "name_edited": 1,
        "price_edited": 1,
        "desc_edited": 1,
    })
    .to_string();
    let mut out = Vec::with_capacity(40 + extra_json.len() + product_json.len());
    write_biz_common_prefix(&mut out, &extra_json, 0);
    out.extend_from_slice(&catalog_id.to_le_bytes());
    out.extend_from_slice(&ver_cat.to_le_bytes());
    out.extend_from_slice(&ver_list.to_le_bytes());
    out.extend_from_slice(&product_id.to_le_bytes());
    write_str32(&mut out, product_json);
    out
}

/// Builds the `cmd = 2099/0` product delete request payload
/// (`tham-khao/apk-26-11-02/java-dex4/sources/defpackage/cuj.java:85-141`).
pub fn build_product_delete_params(
    catalog_id: i64,
    ver_cat: i32,
    ver_list: i32,
    product_ids: &[i64],
) -> Vec<u8> {
    let mut out = Vec::with_capacity(40 + product_ids.len() * 8);
    write_biz_common_prefix(&mut out, r#"{"src":0}"#, 0);
    out.extend_from_slice(&catalog_id.to_le_bytes());
    out.extend_from_slice(&ver_cat.to_le_bytes());
    out.extend_from_slice(&ver_list.to_le_bytes());
    out.extend_from_slice(&(product_ids.len() as i32).to_le_bytes());
    for &pid in product_ids {
        out.extend_from_slice(&pid.to_le_bytes());
    }
    out
}

/// Finds a product matching `product_id` (by `product_id` or `id`, numeric or string)
/// inside `items`, `data.items`, or a top-level JSON array.
pub fn find_product_in_list(list_raw: &Value, product_id: i64) -> Option<Value> {
    let items = list_raw
        .as_array()
        .or_else(|| list_raw.get("items").and_then(Value::as_array))
        .or_else(|| {
            list_raw.get("data").and_then(|d| {
                d.get("items")
                    .and_then(Value::as_array)
                    .or_else(|| d.as_array())
            })
        })?;

    for item in items {
        let matched = ["product_id", "id"].iter().any(|k| match item.get(*k) {
            Some(Value::Number(n)) => n.as_i64() == Some(product_id),
            Some(Value::String(s)) => s.trim().parse::<i64>().ok() == Some(product_id),
            _ => false,
        });
        if matched {
            return Some(item.clone());
        }
    }
    None
}

// ---------------------------------------------------------------------------
// 6. Auto-Reply (2090-2093)
// ---------------------------------------------------------------------------

/// Parses auto-reply receiver scope from numeric (`0..=3`) or string tokens
/// (`tham-khao/apk-26-11-02/java-dex3/sources/defpackage/dm0.java:150-182`).
pub fn parse_auto_reply_scope(val: &Value) -> Option<u8> {
    match val {
        Value::Number(n) => match n.as_i64() {
            Some(0) => Some(0),
            Some(1) => Some(1),
            Some(2) => Some(2),
            Some(3) => Some(3),
            _ => None,
        },
        Value::String(s) => match s.trim().to_ascii_lowercase().as_str() {
            "0" | "all" => Some(0),
            "1" | "stranger" => Some(1),
            "2" | "specific" => Some(2),
            "3" | "friend" | "except" | "exclude" => Some(3),
            _ => None,
        },
        _ => None,
    }
}

fn write_auto_reply_body(
    out: &mut Vec<u8>,
    start_time: i64,
    end_time: i64,
    content: &str,
    scope: u8,
    recurrence_json: &str,
    uids: &[i32],
) {
    out.extend_from_slice(&start_time.to_le_bytes());
    out.extend_from_slice(&end_time.to_le_bytes());
    write_str32(out, content);
    out.push(scope);
    write_str32(out, recurrence_json);
    out.extend_from_slice(&(uids.len() as i32).to_le_bytes());
    for &uid in uids {
        out.extend_from_slice(&uid.to_le_bytes());
    }
}

/// Builds the `cmd = 2090/0` auto-reply list request payload
/// (`tham-khao/apk-26-11-02/java-dex3/sources/defpackage/mm0.java:143-180`).
pub fn build_auto_reply_list_params(version: i64) -> Vec<u8> {
    let mut out = Vec::with_capacity(19);
    write_biz_common_prefix(&mut out, "", 0);
    out.extend_from_slice(&version.to_le_bytes());
    out
}

/// Builds the `cmd = 2091/0` auto-reply create request payload
/// (`tham-khao/apk-26-11-02/java-dex5/sources/defpackage/d5.java:188-262`).
pub fn build_auto_reply_create_params(
    start_time: i64,
    end_time: i64,
    content: &str,
    scope: u8,
    recurrence_json: &str,
    uids: &[i32],
) -> Vec<u8> {
    let mut out = Vec::with_capacity(40 + content.len() + recurrence_json.len() + uids.len() * 4);
    write_biz_common_prefix(&mut out, "", 0);
    write_auto_reply_body(
        &mut out,
        start_time,
        end_time,
        content,
        scope,
        recurrence_json,
        uids,
    );
    out
}

/// Builds the `cmd = 2092/0` auto-reply update request payload
/// (`tham-khao/apk-26-11-02/java-dex/sources/defpackage/g1v.java:5695-5743`).
#[allow(clippy::too_many_arguments)]
pub fn build_auto_reply_update_params(
    id: i64,
    enable: bool,
    start_time: i64,
    end_time: i64,
    content: &str,
    scope: u8,
    recurrence_json: &str,
    uids: &[i32],
) -> Vec<u8> {
    let mut out = Vec::with_capacity(49 + content.len() + recurrence_json.len() + uids.len() * 4);
    write_biz_common_prefix(&mut out, "", 0);
    out.extend_from_slice(&id.to_le_bytes());
    out.push(u8::from(enable));
    write_auto_reply_body(
        &mut out,
        start_time,
        end_time,
        content,
        scope,
        recurrence_json,
        uids,
    );
    out
}

/// Builds the `cmd = 2093/0` auto-reply delete request payload
/// (`tham-khao/apk-26-11-02/java-dex5/sources/defpackage/mg0.java:83-134`).
pub fn build_auto_reply_delete_params(id: i64) -> Vec<u8> {
    let mut out = Vec::with_capacity(19);
    write_biz_common_prefix(&mut out, "", 0);
    out.extend_from_slice(&id.to_le_bytes());
    out
}

// ---------------------------------------------------------------------------
// 7. Unit tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    fn expected_prefix(extra_json: &str, lang: u8) -> Vec<u8> {
        let mut out = Vec::new();
        out.push(CLIENT_TYPE_IOS);
        out.extend_from_slice(&CLIENT_VERSION_IOS.to_le_bytes());
        out.extend_from_slice(&(extra_json.len() as u32).to_le_bytes());
        out.extend_from_slice(extra_json.as_bytes());
        out.push(lang);
        out.push(0_u8);
        out
    }

    fn expected_str32(s: &str) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(&(s.len() as u32).to_le_bytes());
        out.extend_from_slice(s.as_bytes());
        out
    }

    #[test]
    fn shared_wire_helpers_encode_exact_le_bytes() {
        let mut buf = Vec::new();
        write_str32(&mut buf, "abc");
        assert_eq!(buf, vec![3, 0, 0, 0, b'a', b'b', b'c']);

        let mut empty = Vec::new();
        write_str32(&mut empty, "");
        assert_eq!(empty, vec![0, 0, 0, 0]);

        let mut prefix = Vec::new();
        write_biz_common_prefix(&mut prefix, r#"{"src":0}"#, 1);
        let mut want = vec![CLIENT_TYPE_IOS];
        want.extend_from_slice(&261_002_802_i32.to_le_bytes());
        want.extend_from_slice(&9_u32.to_le_bytes());
        want.extend_from_slice(br#"{"src":0}"#);
        want.push(1_u8);
        want.push(0_u8);
        assert_eq!(prefix, want);
    }

    #[test]
    fn oa_and_biz_command_builders_match_exact_wire_bytes() {
        assert_eq!(CMD_OA_PROFILE, 1911);
        assert_eq!(SUBCMD_OA_PROFILE, 2);
        let oa_prof = build_oa_profile_params(123_456, 7);
        assert_eq!(oa_prof.len(), 18);
        let mut want_oa_prof = Vec::new();
        want_oa_prof.extend_from_slice(&123_456_i32.to_le_bytes());
        want_oa_prof.extend_from_slice(&7_i32.to_le_bytes());
        want_oa_prof.extend_from_slice(&DEFAULT_DEVICE_TYPE.to_le_bytes());
        want_oa_prof.extend_from_slice(&0_i16.to_le_bytes());
        want_oa_prof.extend_from_slice(&0_i32.to_le_bytes());
        assert_eq!(oa_prof, want_oa_prof);

        assert_eq!(CMD_OA_DETAIL, 1330);
        assert_eq!(SUBCMD_OA_DETAIL, 0);
        let oa_detail = build_oa_detail_params(123_456);
        assert_eq!(oa_detail.len(), 6);
        let mut want_oa_detail = Vec::new();
        want_oa_detail.extend_from_slice(&123_456_i32.to_le_bytes());
        want_oa_detail.extend_from_slice(&(DEFAULT_DEVICE_TYPE as i16).to_le_bytes());
        assert_eq!(oa_detail, want_oa_detail);

        assert_eq!(CMD_BLOCK_OA, 526);
        assert_eq!(SUBCMD_BLOCK_OA, 0);
        let block = build_block_oa_params(99_001);
        assert_eq!(block.len(), 9);
        let mut want_toggle = vec![CLIENT_TYPE_IOS];
        want_toggle.extend_from_slice(&CLIENT_VERSION_IOS.to_le_bytes());
        want_toggle.extend_from_slice(&99_001_i32.to_le_bytes());
        assert_eq!(block, want_toggle);

        assert_eq!(CMD_UNBLOCK_OA, 527);
        assert_eq!(SUBCMD_UNBLOCK_OA, 0);
        assert_eq!(build_unblock_oa_params(99_001), want_toggle);

        assert_eq!(CMD_BIZ_SINGLE_PROFILE, 151);
        assert_eq!(SUBCMD_BIZ_SINGLE_PROFILE, 4);
        let biz = build_biz_profile_params(555_111);
        assert_eq!(biz.len(), 13);
        let mut want_biz = Vec::new();
        want_biz.extend_from_slice(&555_111_i32.to_le_bytes());
        want_biz.extend_from_slice(&0_i32.to_le_bytes());
        want_biz.extend_from_slice(&DEFAULT_DEVICE_TYPE.to_le_bytes());
        want_biz.push(0_u8);
        assert_eq!(biz, want_biz);
    }

    #[test]
    fn catalog_builders_match_exact_wire_bytes() {
        assert_eq!(CMD_CATALOG_LIST, 2095);
        assert_eq!(SUBCMD_CATALOG_LIST, 0);
        let list = build_catalog_list_params(3, 9_001_i64, 20);
        let mut want_list = expected_prefix("", 0);
        want_list.extend_from_slice(&3_i32.to_le_bytes());
        want_list.extend_from_slice(&9_001_i64.to_le_bytes());
        want_list.extend_from_slice(&20_i32.to_le_bytes());
        assert_eq!(list, want_list);

        assert_eq!(CMD_CATALOG_CREATE, 2100);
        assert_eq!(SUBCMD_CATALOG_CREATE, 0);
        let create = build_catalog_create_params(4, "Shoes");
        let mut want_create = expected_prefix(r#"{"src":0}"#, 0);
        want_create.extend_from_slice(&4_i32.to_le_bytes());
        want_create.extend_from_slice(&expected_str32(r#"{"catalog_name":"Shoes"}"#));
        assert_eq!(create, want_create);

        assert_eq!(CMD_CATALOG_UPDATE, 2101);
        assert_eq!(SUBCMD_CATALOG_UPDATE, 0);
        let update = build_catalog_update_params(5, 77_i64, "Boots");
        let mut want_update =
            expected_prefix(r#"{"src":0,"name_edited":1,"photo_edited":0}"#, 0);
        want_update.extend_from_slice(&5_i32.to_le_bytes());
        want_update.extend_from_slice(&77_i64.to_le_bytes());
        want_update.extend_from_slice(&expected_str32(r#"{"catalog_name":"Boots"}"#));
        assert_eq!(update, want_update);

        assert_eq!(CMD_CATALOG_DELETE, 2102);
        assert_eq!(SUBCMD_CATALOG_DELETE, 0);
        let delete = build_catalog_delete_params(6, 77_i64);
        let mut want_delete = expected_prefix(r#"{"src":0}"#, 0);
        want_delete.extend_from_slice(&6_i32.to_le_bytes());
        want_delete.extend_from_slice(&77_i64.to_le_bytes());
        assert_eq!(delete, want_delete);
    }

    #[test]
    fn product_builders_and_helpers_match_exact_wire_bytes() {
        assert_eq!(CMD_PRODUCT_LIST, 2096);
        assert_eq!(SUBCMD_PRODUCT_LIST, 0);
        let list = build_product_list_params(10_i64, 2, 500_i64, 20);
        let mut want_list = expected_prefix("", 0);
        want_list.extend_from_slice(&10_i64.to_le_bytes());
        want_list.extend_from_slice(&2_i32.to_le_bytes());
        want_list.extend_from_slice(&500_i64.to_le_bytes());
        want_list.extend_from_slice(&20_i32.to_le_bytes());
        assert_eq!(list, want_list);

        // build_product_json: numeric price -> "VNĐ"
        let json_num = build_product_json(
            "Tra sua",
            "Size L",
            "35000",
            &["https://img/1.jpg".to_owned()],
        );
        let parsed_num: Value = serde_json::from_str(&json_num).unwrap();
        assert_eq!(parsed_num["product_name"], "Tra sua");
        assert_eq!(parsed_num["description"], "Size L");
        assert_eq!(parsed_num["price"], "35000");
        assert_eq!(parsed_num["currency_unit"], "VNĐ");
        assert_eq!(parsed_num["product_photos"], json!(["https://img/1.jpg"]));

        // build_product_json: non-digit price -> "", empty photos omitted
        let json_custom = build_product_json("Combo", "Desc", "100 USD", &[]);
        let parsed_custom: Value = serde_json::from_str(&json_custom).unwrap();
        assert_eq!(parsed_custom["price"], "100 USD");
        assert_eq!(parsed_custom["currency_unit"], "");
        assert!(parsed_custom.get("product_photos").is_none());

        // build_product_json: blank price omitted
        let json_no_price = build_product_json("Free", "", "   ", &[]);
        let parsed_no_price: Value = serde_json::from_str(&json_no_price).unwrap();
        assert!(parsed_no_price.get("price").is_none());
        assert!(parsed_no_price.get("currency_unit").is_none());

        assert_eq!(CMD_PRODUCT_CREATE, 2097);
        assert_eq!(SUBCMD_PRODUCT_CREATE, 0);
        let create = build_product_create_params(10_i64, 2, 3, &json_num);
        let mut want_create = expected_prefix(r#"{"src":0}"#, 0);
        want_create.extend_from_slice(&10_i64.to_le_bytes());
        want_create.extend_from_slice(&2_i32.to_le_bytes());
        want_create.extend_from_slice(&3_i32.to_le_bytes());
        want_create.extend_from_slice(&expected_str32(&json_num));
        assert_eq!(create, want_create);

        assert_eq!(CMD_PRODUCT_UPDATE, 2098);
        assert_eq!(SUBCMD_PRODUCT_UPDATE, 0);
        let update = build_product_update_params(10_i64, 2, 3, 999_i64, &json_num, true);
        let expected_extra = json!({
            "src": 0,
            "image_edited": 1,
            "name_edited": 1,
            "price_edited": 1,
            "desc_edited": 1,
        })
        .to_string();
        let mut want_update = expected_prefix(&expected_extra, 0);
        want_update.extend_from_slice(&10_i64.to_le_bytes());
        want_update.extend_from_slice(&2_i32.to_le_bytes());
        want_update.extend_from_slice(&3_i32.to_le_bytes());
        want_update.extend_from_slice(&999_i64.to_le_bytes());
        want_update.extend_from_slice(&expected_str32(&json_num));
        assert_eq!(update, want_update);

        assert_eq!(CMD_PRODUCT_DELETE, 2099);
        assert_eq!(SUBCMD_PRODUCT_DELETE, 0);
        let delete = build_product_delete_params(10_i64, 2, 3, &[101_i64, 102_i64]);
        let mut want_delete = expected_prefix(r#"{"src":0}"#, 0);
        want_delete.extend_from_slice(&10_i64.to_le_bytes());
        want_delete.extend_from_slice(&2_i32.to_le_bytes());
        want_delete.extend_from_slice(&3_i32.to_le_bytes());
        want_delete.extend_from_slice(&2_i32.to_le_bytes());
        want_delete.extend_from_slice(&101_i64.to_le_bytes());
        want_delete.extend_from_slice(&102_i64.to_le_bytes());
        assert_eq!(delete, want_delete);

        // find_product_in_list across items, data.items, top-level array, string/number IDs
        let from_items = find_product_in_list(
            &json!({ "items": [{ "product_id": 42, "product_name": "A" }] }),
            42,
        )
        .unwrap();
        assert_eq!(from_items["product_name"], "A");

        let from_data_items = find_product_in_list(
            &json!({ "data": { "items": [{ "id": "84", "product_name": "B" }] } }),
            84,
        )
        .unwrap();
        assert_eq!(from_data_items["product_name"], "B");

        let from_top_array =
            find_product_in_list(&json!([{ "id": 99, "product_name": "C" }]), 99).unwrap();
        assert_eq!(from_top_array["product_name"], "C");
        assert!(find_product_in_list(&json!({ "items": [] }), 99).is_none());
    }

    #[test]
    fn auto_reply_builders_and_scope_parser_match_exact_wire_bytes() {
        assert_eq!(DEFAULT_RECURRENCE_JSON, r#"["RRULE:FREQ=DAILY;"]"#);

        assert_eq!(parse_auto_reply_scope(&json!(0)), Some(0));
        assert_eq!(parse_auto_reply_scope(&json!("all")), Some(0));
        assert_eq!(parse_auto_reply_scope(&json!(1)), Some(1));
        assert_eq!(parse_auto_reply_scope(&json!("stranger")), Some(1));
        assert_eq!(parse_auto_reply_scope(&json!(2)), Some(2));
        assert_eq!(parse_auto_reply_scope(&json!("specific")), Some(2));
        assert_eq!(parse_auto_reply_scope(&json!(3)), Some(3));
        assert_eq!(parse_auto_reply_scope(&json!("friend")), Some(3));
        assert_eq!(parse_auto_reply_scope(&json!("except")), Some(3));
        assert_eq!(parse_auto_reply_scope(&json!("exclude")), Some(3));
        assert_eq!(parse_auto_reply_scope(&json!("invalid")), None);
        assert_eq!(parse_auto_reply_scope(&json!(9)), None);

        assert_eq!(CMD_AUTO_REPLY_LIST, 2090);
        assert_eq!(SUBCMD_AUTO_REPLY_LIST, 0);
        let list = build_auto_reply_list_params(1_700_000_000_i64);
        let mut want_list = expected_prefix("", 0);
        want_list.extend_from_slice(&1_700_000_000_i64.to_le_bytes());
        assert_eq!(list, want_list);

        assert_eq!(CMD_AUTO_REPLY_CREATE, 2091);
        assert_eq!(SUBCMD_AUTO_REPLY_CREATE, 0);
        let create = build_auto_reply_create_params(
            100_i64,
            200_i64,
            "Busy",
            2,
            DEFAULT_RECURRENCE_JSON,
            &[11, 22],
        );
        let mut want_create = expected_prefix("", 0);
        want_create.extend_from_slice(&100_i64.to_le_bytes());
        want_create.extend_from_slice(&200_i64.to_le_bytes());
        want_create.extend_from_slice(&expected_str32("Busy"));
        want_create.push(2_u8);
        want_create.extend_from_slice(&expected_str32(DEFAULT_RECURRENCE_JSON));
        want_create.extend_from_slice(&2_i32.to_le_bytes());
        want_create.extend_from_slice(&11_i32.to_le_bytes());
        want_create.extend_from_slice(&22_i32.to_le_bytes());
        assert_eq!(create, want_create);

        assert_eq!(CMD_AUTO_REPLY_UPDATE, 2092);
        assert_eq!(SUBCMD_AUTO_REPLY_UPDATE, 0);
        let update = build_auto_reply_update_params(
            555_i64,
            true,
            100_i64,
            200_i64,
            "Busy",
            3,
            DEFAULT_RECURRENCE_JSON,
            &[],
        );
        let mut want_update = expected_prefix("", 0);
        want_update.extend_from_slice(&555_i64.to_le_bytes());
        want_update.push(1_u8);
        want_update.extend_from_slice(&100_i64.to_le_bytes());
        want_update.extend_from_slice(&200_i64.to_le_bytes());
        want_update.extend_from_slice(&expected_str32("Busy"));
        want_update.push(3_u8);
        want_update.extend_from_slice(&expected_str32(DEFAULT_RECURRENCE_JSON));
        want_update.extend_from_slice(&0_i32.to_le_bytes());
        assert_eq!(update, want_update);

        assert_eq!(CMD_AUTO_REPLY_DELETE, 2093);
        assert_eq!(SUBCMD_AUTO_REPLY_DELETE, 0);
        let delete = build_auto_reply_delete_params(555_i64);
        let mut want_delete = expected_prefix("", 0);
        want_delete.extend_from_slice(&555_i64.to_le_bytes());
        assert_eq!(delete, want_delete);
    }

    #[test]
    fn normalizers_extract_expected_oa_and_biz_fields() {
        let oa = normalize_oa_profile(
            &json!({
                "uid": 12345,
                "dpn": "Zalo OA",
                "usr": "zalooa",
                "avt": "https://img/oa.png",
                "cover": "https://img/cover.png",
                "description": "Profile desc",
                "type": 5,
                "is_block": 0,
                "subcribe": 1,
                "welcome_card": { "title": "Xin chao" }
            }),
            Some(&json!({
                "description": "Detail desc",
                "oainfoitem": [{ "label": "Web", "val": "https://zalo.me" }],
                "locations": [{ "lat": 10.7, "lon": 106.6 }],
                "alias": "zalo",
                "openlocation": 1,
                "historymessage": "ok"
            })),
            12345,
        );
        assert_eq!(oa["oa_id"], 12345);
        assert_eq!(oa["uid"], "12345");
        assert_eq!(oa["displayName"], "Zalo OA");
        assert_eq!(oa["username"], "zalooa");
        assert_eq!(oa["avatar"], "https://img/oa.png");
        assert_eq!(oa["cover"], "https://img/cover.png");
        assert_eq!(oa["description"], "Detail desc");
        assert_eq!(oa["type"], 5);
        assert_eq!(oa["is_oa"], true);
        assert_eq!(oa["verified"], true);
        assert_eq!(oa["is_blocked"], false);
        assert_eq!(oa["subscribed"], true);
        assert_eq!(oa["welcome_card"]["title"], "Xin chao");
        assert_eq!(oa["oainfoitem"][0]["label"], "Web");
        assert_eq!(oa["locations"][0]["lat"], 10.7);
        assert_eq!(oa["alias"], "zalo");
        assert_eq!(oa["openlocation"], 1);
        assert_eq!(oa["historymessage"], "ok");
        assert_eq!(oa["raw"]["profile"]["dpn"], "Zalo OA");
        assert_eq!(oa["raw"]["detail"]["alias"], "zalo");

        let oa_fallback_desc = normalize_oa_profile(
            &json!({
                "displayName": "OA 2",
                "username": "oa2",
                "avatar": "https://img/2.png",
                "description": "Fallback desc",
                "type": 1,
                "is_block": true,
                "subscribe": 0
            }),
            None,
            777,
        );
        assert_eq!(oa_fallback_desc["description"], "Fallback desc");
        assert_eq!(oa_fallback_desc["is_oa"], true);
        assert_eq!(oa_fallback_desc["verified"], false);
        assert_eq!(oa_fallback_desc["is_blocked"], true);
        assert_eq!(oa_fallback_desc["subscribed"], false);
        assert!(oa_fallback_desc.get("oainfoitem").is_none());

        let biz = normalize_biz_account(
            &json!({
                "account_type": 2,
                "business_account": { "category": "Retail", "verified": true }
            }),
            888,
        );
        assert_eq!(biz["uid"], "888");
        assert_eq!(biz["account_type"], 2);
        assert_eq!(biz["is_biz"], true);
        assert_eq!(biz["business_account"]["category"], "Retail");
        assert_eq!(biz["biz"]["category"], "Retail");
        assert_eq!(biz["raw"]["account_type"], 2);

        let non_biz = normalize_biz_account(&json!({ "uid": "999", "account_type": 0 }), 999);
        assert_eq!(non_biz["uid"], "999");
        assert_eq!(non_biz["is_biz"], false);
        assert_eq!(non_biz["business_account"], Value::Null);
        assert_eq!(non_biz["biz"], Value::Null);
    }
}
