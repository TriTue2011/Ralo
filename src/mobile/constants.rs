//! Native iOS 261002 protocol constants and safety checks.

pub const CLIENT_TYPE_IOS: u8 = 2;
pub const CLIENT_VERSION_IOS: i32 = 261_002_802;
pub const DEFAULT_DEVICE_TYPE: i32 = 2;
pub const CHAT_ELEMENT_VERSION: i8 = 2;
pub const CHECKSUM_MAGIC: u32 = 0x6CE7_DAA0;
pub const API_VERSION_V3: &str = "3.0";

pub const UA_UX_HTTP: &str = "vng.com.vn.zalo.useragent";

pub const DEFAULT_API_KEY: &str = "3bb9d514148ca6dd16ba88d6bff387bf";
pub const DEFAULT_API_SECRET: &str = "ab7df2c3573d7f5d3727126670aad414";
pub const DEFAULT_IDENTITY_CIPHER_KEY: &str = "IXX3RM3GABH3NS0AED3VV04N9ABCDA1D";

pub const SOCKET_KEY_DATA: &[u8] = b"P1BL2G5I7NJD2H3JAUD554G7645PH54F";
pub const HTTP_KEY_DATA: &[u8] = b"SUB3RM4NXUY3NS0NTH3MH04N9M1NHT1N";
pub const PASSWORD_KEY_PREFIX: &str = "2c55197a0a52c30a16def06d5681b7b3";

pub const AUTHEN_V3_AES_STATIC16: [u8; 16] = [
    0x48, 0xED, 0x3A, 0x1F, 0x52, 0xF9, 0x39, 0x41,
    0xE3, 0x21, 0x0D, 0x3F, 0x2E, 0x5D, 0xE4, 0x10,
];
pub const AUTHEN_V3_AES_TAIL4: [u8; 4] = [0x1D, 0x1F, 0x5B, 0x30];

pub const ZDK_BASE_URL: &str = "https://centralized.zaloapp.com";
pub const ZDK_SECRET_KEY: &str = "@#centralize#@";
pub const ZDK_SDK_VERSION: &str = "4.3.0730";
pub const ZDK_BUNDLE_ID: &str = "vn.com.vng.zingalo";
pub const ZDK_APP_VERSION: &str = "261002";
pub const ZDK_APP_ID: &str = "0";

pub const DEFAULT_REGISTER_HOST: &str = "https://register.zaloapp.com";
pub const DEFAULT_UPLOAD_CONFIG_URL: &str = "https://photo.talk.zing.vn/api/v1/video/upload-config";
pub const DEFAULT_FEMC_HOST: &str = "https://fe-mc.chat.zalo.me";
pub const DEFAULT_MFETCH_HOST: &str = "https://fe-gr-chat.zalo.me";
pub const DEFAULT_GROUP_API_HOST: &str = "https://group.api.zaloapp.com";
pub const DEFAULT_TAPI_HOST: &str = "https://tapi.api.zaloapp.com";
pub const DEFAULT_FRIEND_HOST: &str = "https://friend.api.zaloapp.com";
pub const DEFAULT_SETTING_HOST: &str = "https://setting.api.zaloapp.com"; // Android d17.SYSTEM_SETTING_S (d17.java:35)
pub const DEFAULT_ALIAS_HOST: &str = "https://alias.api.zaloapp.com"; // Android d17.ALIAS_API (d17.java:38)
pub const DEFAULT_API_TALK_HOST: &str = "https://api-talk.api.zaloapp.com"; // Android d17.API_TALK (d17.java:18)
pub const DEFAULT_ZALO_CLOUD_HOST: &str = "https://zcld.chat.zalo.me"; // Android d17.ZALO_CLOUD (d17.java:58)
pub const DEFAULT_ZFML_HOST: &str = "https://zfml.chat.zalo.me"; // Android d17.ZFML (d17.java:68)
pub const DEFAULT_BKMSG_TALK_HOST: &str = "https://bkmsg-talk.zaloapp.com"; // Android d17.BKMSG_TALK (d17.java:29)
pub const DEFAULT_MEDIA_API_HOST: &str = "https://media.api.zaloapp.com"; // Android d17.MEDIA_API (d17.java:56)
pub const DEFAULT_ZALO_M_HOST: &str = "https://zalo.api.zaloapp.com"; // Android d17.ZALO_M (d17.java:22)
pub const DEFAULT_QR_WALLET_HOST: &str = "https://qrwallet.zalo.me"; // Android d17.QR_WALLET (d17.java:65)
pub const DEFAULT_PROFILE_USER_PLATFORM_HOST: &str = "https://profile-userplatform.zaloapp.com"; // Android d17.PROFILE_USER_PLATFORM (d17.java:71)
pub const DEFAULT_CALENDAR_HOST: &str = "https://calendar.api.zaloapp.com"; // Android d17.CALENDAR_API_S (d17.java:39)
pub const DEFAULT_SUGGEST_STICKER_HOST: &str = "https://stickers.zaloapp.com"; // Android d17.SUGGEST_STICKER (d17.java:28)
pub const DEFAULT_STICKERS_DOWNLOAD_HOST: &str = "https://zalo-api.zadn.vn"; // Android d17.STICKERS_DOWNLOAD (d17.java:55)
pub const DEFAULT_GOOGLE_TRANSLATION_HOST: &str = "https://translation.googleapis.com"; // Android d17.GOOGLE_TRANSLATION (d17.java:40)
pub const DEFAULT_FAILOVER_HOST: &str = "https://failover.zaloapp.com"; // Android d17.FAILOVER_ZALOAPP_S (d17.java:19)
pub const DEFAULT_FAILOVER_URL_E2EE: &str = "https://failover.zaloapp.com/api/e2e";
pub const DEFAULT_PHOTO_TALK_HOST: &str = "https://photo.api.zaloapp.com"; // Android d17.PHOTO_TALK (d17.java:14, legacy /api/photo? only; NEVER upload-config)
pub const UPLOAD_CONFIG_PATH: &str = "/api/v1/video/upload-config";
pub const DEFAULT_FAILOVER_ZALOAPP_HOST: &str = "https://failover.zaloapp.com"; // Android d17.FAILOVER_ZALOAPP_S (d17.java:19)
pub const DEFAULT_UPLOAD_TARGET_CACHE_TTL_MS: i64 = 86_400_000; // 24h: lựa chọn mặc định của Ralo khi upload-config không trả TTL/hạn (len.java:32 chỉ là chu kỳ đồng bộ service_map, không phải TTL listUrls trên Android)
pub const MAX_UPLOAD_TARGET_CACHE_TTL_MS: i64 = 7 * 86_400_000; // 7 ngày
pub const DEFAULT_SERVICE_MAP_SYNC_TTL_MS: i64 = 86_400_000; // Android len.java:32, qf0.java:143 (24h)
pub const SERVICE_MAP_RETRY_BACKOFF_MS: i64 = 60_000; // Android len.java:7 (60s)
pub const SERVICE_MAP_AES_PASSPHRASE: &str = "zalo@123ZALO"; // Android z0h.java:247
pub const SERVICE_MAP_BIN_MIRRORS: &[&str] = &[
    // Non-*.zing.vn mirrors first so DNS blockers on *.zing.vn do not block bootstrap.
    "https://srv.zmap.app/service_map_all.bin",
    "https://zaloapp.com/zdl/service_map_all.bin",
    "https://mp3.zing.vn/zdl/service_map_all.bin",
    "https://news.zing.vn/zdl/service_map_all.bin",
    "https://n.zing.vn/zdl/service_map_all.bin",
    "https://srv.mp3.zing.vn/zdl/service_map_all.bin",
];

pub const DEFAULT_SEND_TO_ME_ID: i64 = 204_278_670;
pub const DEFAULT_IDFA: &str = "5A0C1E2D-7B3F-4C11-9D2E-0123456789AB";
pub const DEFAULT_SHORT_MODEL: &str = "iP16Pro";
pub const DEFAULT_IOS_VERSION: &str = "26.3.1";

pub const DEFAULT_VERIFIED_ENDPOINTS: &[(&str, u16, &str)] = &[
    ("49.213.95.89", 443, "BR0HdKuunrwPLa0LE3hZo1JuticL3JhpuC8p+mNdLjE="),
    ("49.213.95.90", 443, "odUMIaXRIZ3lPeWVFh1PV2A3eOhhthwbExmPapxKegg="),
];

pub const ERR_SESSION_EXPIRED: i32 = 102;
pub const ERR_INVALID_SESSION_KEY: i32 = -67;
pub const ERR_FEMC_INVALID_SESSION: i32 = -96;

/// Rejects Zalo Web `*-wpa.chat.zalo.me` / `wpa.chat.zalo.me` hosts that trigger error 602 on iOS Native sessions.
pub fn is_forbidden_web_host(url_or_host: &str) -> bool {
    let raw = url_or_host.trim().to_ascii_lowercase();
    if raw.is_empty() {
        return false;
    }
    let normalized = if raw.starts_with("//") {
        format!("https:{raw}")
    } else {
        raw.clone()
    };
    let host = reqwest::Url::parse(&normalized)
        .ok()
        .and_then(|u| u.host_str().map(str::to_owned))
        .unwrap_or_else(|| {
            let trimmed_slash = raw.trim_start_matches('/');
            let no_scheme = trimmed_slash.split_once("://").map_or(trimmed_slash, |(_, rest)| rest);
            let authority = no_scheme.split(['/', '?', '#']).next().unwrap_or("");
            let without_user = authority.rsplit('@').next().unwrap_or("");
            without_user.split(':').next().unwrap_or("").to_owned()
        });
    let host = host.trim_end_matches('.');
    host == "wpa.chat.zalo.me"
        || host.ends_with("-wpa.chat.zalo.me")
        || host.ends_with(".wpa.chat.zalo.me")
        || host == "quickmessage.chat.zalo.me"
        || host == "auto-rep-msg.chat.zalo.me"
}

/// Builds the Zalo iOS Native HTTP User-Agent string matching `short_model` and `os_version`.
pub fn user_agent_for_platform(short_model: &str, os_version: &str) -> String {
    let clean_model = short_model.trim();
    let model = if clean_model.is_empty() { DEFAULT_SHORT_MODEL } else { clean_model };
    let clean_os = os_version.trim();
    let os = if clean_os.is_empty() { DEFAULT_IOS_VERSION } else { clean_os };
    let lower = model.to_ascii_lowercase();
    let is_pad = lower.starts_with("ipad");
    let family = if is_pad { "iPad" } else { "iPhone" };
    let two_x = matches!(
        lower.as_str(),
        "ipxr" | "ip11" | "ipse" | "ipse2" | "ipse3" | "ip6" | "ip6s" | "ip7" | "ip8"
    );
    let scale = if is_pad || two_x { "2.00" } else { "3.00" };
    format!("Zalo/261002 ({family}; iOS {os}; Scale/{scale})")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn forbidden_web_hosts_detected() {
        assert!(is_forbidden_web_host("https://s1-wpa.chat.zalo.me/api/login"));
        assert!(is_forbidden_web_host("wpa.chat.zalo.me"));
        assert!(is_forbidden_web_host("https://chat-wpa.chat.zalo.me:443"));
        assert!(!is_forbidden_web_host("https://fe-mc.chat.zalo.me"));
        assert!(!is_forbidden_web_host("https://friend.api.zaloapp.com"));
    }

    #[test]
    fn user_agent_formats_match_native() {
        assert_eq!(
            user_agent_for_platform("iP16Pro", "26.3.1"),
            "Zalo/261002 (iPhone; iOS 26.3.1; Scale/3.00)"
        );
        assert_eq!(
            user_agent_for_platform("iPadPro", "18.0"),
            "Zalo/261002 (iPad; iOS 18.0; Scale/2.00)"
        );
        assert_eq!(
            user_agent_for_platform("iP11", "17.5"),
            "Zalo/261002 (iPhone; iOS 17.5; Scale/2.00)"
        );
    }
}
