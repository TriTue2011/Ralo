// Chuyển logic giao thức đăng nhập QR Zalo Web (`id.zalo.me`) từ `zca-js` v2.1.2
// (`loginQR.js`, `login.js`, `utils.js`), giấy phép MIT,
// Copyright (c) 2024 - 2025 RFS-ADRENO, truong9c2208, JustKemForFun;
// viết lại bằng Rust, không chép nguyên văn tệp JS.

use std::{collections::BTreeMap, time::Duration};

use base64::{Engine as _, engine::general_purpose::STANDARD};
use reqwest::{StatusCode, Url};
use serde_json::{Value, json};

use super::{
    Error, LoginOptions, LoginResult, Progress, WEB_COMPUTER_NAME, code, now_ms, positive, text,
};
use crate::zalo::{
    crypto,
    http::{self, ZaloEndpoints, ZaloHttp},
};

const ID_HOST: &str = "https://id.zalo.me";
const JR_HOST: &str = "https://jr.chat.zalo.me";
const WPA_CHAT_HOST: &str = "https://wpa.chat.zalo.me";
const CONTINUE_CHAT: &str = "https://chat.zalo.me/";
const CONTINUE_PC_WEB: &str = "https://zalo.me/pc";
const REFERER_CHAT: &str = "https://chat.zalo.me/";
const REFERER_ID_PC: &str = "https://id.zalo.me/account?continue=https%3A%2F%2Fzalo.me%2Fpc";
const REFERER_ID_CHAT: &str = "https://id.zalo.me/account?continue=https%3A%2F%2Fchat.zalo.me%2F";
const WEB_QR_TIMEOUT_SECS: u64 = 100;
const WEB_POLL_TIMEOUT_SECS: u64 = 35;
const MAX_WAIT_POLLS: usize = 30;
const MAX_WEB_COOKIES: usize = 32;
const MAX_WEB_COOKIE_BYTES: usize = 4096;
pub(super) const ZALO_WEB_ZCID_KEY: &[u8] = b"3FC4F0D2AB50057BCE0D90D9187A22B1";

pub(super) fn extract_login_version(html: &str) -> Option<String> {
    const PREFIX: &str = "https://stc-zlogin.zdn.vn/main-";
    let mut rest = html;
    while let Some(pos) = rest.find(PREFIX) {
        let after = &rest[pos + PREFIX.len()..];
        let span = after
            .bytes()
            .take_while(|b| b.is_ascii_digit() || *b == b'.')
            .count();
        if span >= 2
            && after.as_bytes()[span - 1] == b'.'
            && after[span..].starts_with("js")
            && !after[span + 2..]
                .as_bytes()
                .first()
                .is_some_and(|b| b.is_ascii_alphanumeric() || *b == b'_' || *b == b'-')
        {
            let ver = &after[..span - 1];
            if ver.bytes().any(|b| b.is_ascii_digit()) {
                return Some(ver.to_owned());
            }
        }
        rest = after;
    }
    None
}

fn encode_form(pairs: &[(&str, &str)]) -> String {
    let mut url = Url::parse("https://id.zalo.me/").unwrap();
    url.query_pairs_mut().extend_pairs(pairs);
    url.query().unwrap_or("").to_owned()
}

fn sec_ch_ua_platform(user_agent: &str) -> Option<&'static str> {
    let is_chromium = user_agent.contains("Chrome/")
        || user_agent.contains("Chromium/")
        || user_agent.contains("Edg/")
        || user_agent.contains("OPR/");
    if !is_chromium {
        return None;
    }
    if user_agent.contains("Macintosh") || user_agent.contains("Mac OS X") {
        Some("\"macOS\"")
    } else if user_agent.contains("Linux") {
        Some("\"Linux\"")
    } else {
        Some("\"Windows\"")
    }
}

fn push_ch_ua_headers<'a>(headers: &mut Vec<(&'static str, &'a str)>, user_agent: &str) {
    if let Some(platform) = sec_ch_ua_platform(user_agent) {
        headers.push((
            "sec-ch-ua",
            "\"Chromium\";v=\"130\", \"Google Chrome\";v=\"130\", \"Not?A_Brand\";v=\"99\"",
        ));
        headers.push(("sec-ch-ua-mobile", "?0"));
        headers.push(("sec-ch-ua-platform", platform));
    }
}

fn warmup_headers<'a>(referer: &'a str, user_agent: &str) -> Vec<(&'static str, &'a str)> {
    let mut headers = vec![
        ("accept", "*/*"),
        (
            "accept-language",
            "vi-VN,vi;q=0.9,fr-FR;q=0.8,fr;q=0.7,en-US;q=0.6,en;q=0.5",
        ),
        ("origin", "https://chat.zalo.me"),
    ];
    push_ch_ua_headers(&mut headers, user_agent);
    headers.extend([
        ("sec-fetch-dest", "empty"),
        ("sec-fetch-mode", "cors"),
        ("sec-fetch-site", "same-origin"),
        ("referer", referer),
    ]);
    headers
}

async fn post_warmup(
    http: &ZaloHttp,
    url: Url,
    form: String,
    referer: &str,
    user_agent: &str,
) -> Result<(), Error> {
    match http
        .post_form_with_headers(
            url,
            form,
            &warmup_headers(referer, user_agent),
            Duration::from_secs(30),
        )
        .await
    {
        Ok(_) | Err(http::Error::InvalidJson) => Ok(()),
        Err(err) => Err(err.into()),
    }
}

fn valid_uid(value: &Value) -> Option<Value> {
    if text(value).is_some() || positive(value).is_some() {
        Some(value.clone())
    } else {
        None
    }
}

pub(super) async fn fetch_web_login_info(
    endpoints: &ZaloEndpoints,
    http: &ZaloHttp,
    identity: (i64, i64),
    device_id: &str,
    cipher_key: Option<&[u8]>,
) -> Result<serde_json::Map<String, Value>, Error> {
    let params = [
        ("computer_name", json!(WEB_COMPUTER_NAME)),
        ("imei", json!(device_id)),
        ("language", json!("vi")),
        ("ts", json!(now_ms())),
    ];
    let key = cipher_key.unwrap_or(ZALO_WEB_ZCID_KEY);
    let build_request = |cipher: Option<(&[u8], &str, u64)>| -> Result<(crypto::Envelope, Url), Error> {
        let envelope = crypto::envelope("getlogininfo", &params, identity, cipher)?;
        let query = format!(
            "{}&nretry=0&zpw_ver={}&zpw_type={}",
            envelope.query, identity.1, identity.0
        );
        let url = endpoints.web_url(WPA_CHAT_HOST, "/api/login/getLoginInfo", &query)?;
        Ok((envelope, url))
    };
    let headers = [
        ("accept", "application/json, text/plain, */*"),
        ("origin", "https://chat.zalo.me"),
        ("referer", REFERER_CHAT),
    ];

    let (mut envelope, url) = build_request(Some((key, device_id, now_ms())))?;
    let (mut status, mut payload) = http
        .get_json_with_headers(url, &headers, Duration::from_secs(30))
        .await?;
    if status == StatusCode::OK && code(&payload) == Some(19000) {
        let (plain_envelope, plain_url) = build_request(None)?;
        envelope = plain_envelope;
        (status, payload) = http
            .get_json_with_headers(plain_url, &headers, Duration::from_secs(30))
            .await?;
    }
    if status != StatusCode::OK {
        return Err(Error::HttpStatus("getlogininfo", status));
    }

    let mut data = envelope.decode(&payload)?;
    let data = data
        .as_object_mut()
        .ok_or(Error::Protocol("getLoginInfo_thieu_data"))?;
    let mut config = data
        .remove("config")
        .and_then(|v| v.as_object().cloned())
        .unwrap_or_default();
    config.extend(std::mem::take(data));
    Ok(config)
}

pub(super) async fn login(
    endpoints: &ZaloEndpoints,
    mut options: LoginOptions,
    mut progress: impl FnMut(Progress),
) -> Result<LoginResult, Error> {
    options.computer = WEB_COMPUTER_NAME.to_owned();
    let user_agent = options.effective_user_agent();
    let http = ZaloHttp::new(endpoints.clone(), &user_agent)?;

    // Bước 1: Tải trang đăng nhập id.zalo.me để lấy cookie phiên đầu và phiên bản main-*.js.
    let mut login_page_headers = vec![
        (
            "accept",
            "text/html,application/xhtml+xml,application/xml;q=0.9,image/avif,image/webp,image/apng,*/*;q=0.8,application/signed-exchange;v=b3;q=0.7",
        ),
        (
            "accept-language",
            "vi-VN,vi;q=0.9,fr-FR;q=0.8,fr;q=0.7,en-US;q=0.6,en;q=0.5",
        ),
        ("cache-control", "max-age=0"),
    ];
    push_ch_ua_headers(&mut login_page_headers, &user_agent);
    login_page_headers.extend([
        ("sec-fetch-dest", "document"),
        ("sec-fetch-mode", "navigate"),
        ("sec-fetch-site", "same-site"),
        ("sec-fetch-user", "?1"),
        ("upgrade-insecure-requests", "1"),
        ("referer", REFERER_CHAT),
    ]);
    let (status, html) = http
        .get_text_with_headers(
            endpoints.web_url(ID_HOST, "/account", "continue=https%3A%2F%2Fchat.zalo.me%2F")?,
            &login_page_headers,
            Duration::from_secs(30),
        )
        .await?;
    if status != StatusCode::OK {
        return Err(Error::HttpStatus("login_page", status));
    }
    let version = extract_login_version(&html)
        .ok_or(Error::Protocol("web_thieu_phien_ban_dang_nhap"))?;

    // Bước 2: Khởi động phiên với /account/logininfo.
    post_warmup(
        &http,
        endpoints.web_url(ID_HOST, "/account/logininfo", "")?,
        encode_form(&[("continue", CONTINUE_PC_WEB), ("v", &version)]),
        REFERER_ID_PC,
        &user_agent,
    )
    .await?;

    // Bước 3: Xác minh thiết bị với /account/verify-client.
    post_warmup(
        &http,
        endpoints.web_url(ID_HOST, "/account/verify-client", "")?,
        encode_form(&[
            ("type", "device"),
            ("continue", CONTINUE_PC_WEB),
            ("v", &version),
        ]),
        REFERER_ID_PC,
        &user_agent,
    )
    .await?;

    // Bước 4: Tạo mã QR trên id.zalo.me.
    let (status, payload) = http
        .post_form_with_headers(
            endpoints.web_url(ID_HOST, "/account/authen/qr/generate", "")?,
            encode_form(&[("continue", CONTINUE_PC_WEB), ("v", &version)]),
            &warmup_headers(REFERER_ID_PC, &user_agent),
            Duration::from_secs(30),
        )
        .await?;
    if status != StatusCode::OK {
        return Err(Error::HttpStatus("qr_generate", status));
    }
    if code(&payload) != Some(0) {
        if let Some(wait) = payload["data"].get("time_left").filter(|v| !v.is_null()) {
            let seconds = wait.as_f64().map_or(90, |ms| (ms / 1000.0).round_ties_even() as u64);
            return Err(Error::RateLimited(
                seconds.saturating_add(5 - seconds % 5).max(20),
            ));
        }
        return Err(Error::Code("qr_generate", code(&payload)));
    }
    let data = &payload["data"];
    let qr_code = text(&data["code"])
        .ok_or(Error::Protocol("qr_thieu_ma"))?
        .to_owned();
    let raw_image = text(&data["image"]).ok_or(Error::Protocol("thieu_anh_qr"))?;
    let encoded = raw_image
        .strip_prefix("data:image/png;base64,")
        .unwrap_or(raw_image);
    let bytes = STANDARD
        .decode(encoded)
        .map_err(|_| Error::Protocol("anh_qr_khong_hop_le"))?;
    if !bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        return Err(Error::Protocol("anh_qr_khong_hop_le"));
    }
    progress(Progress::Image {
        data_url: format!("data:image/png;base64,{encoded}"),
        countdown: WEB_QR_TIMEOUT_SECS,
    });
    let deadline = tokio::time::Instant::now() + Duration::from_secs(WEB_QR_TIMEOUT_SECS);

    // Bước 5: Chờ người dùng quét QR (waiting-scan).
    let scan_url = endpoints.web_url(ID_HOST, "/account/authen/qr/waiting-scan", "")?;
    let scan_form = encode_form(&[
        ("code", &qr_code),
        ("continue", CONTINUE_CHAT),
        ("v", &version),
    ]);
    let chat_headers = warmup_headers(REFERER_ID_CHAT, &user_agent);
    let mut display_name: Option<String> = None;
    for _ in 0..MAX_WAIT_POLLS {
        let now = tokio::time::Instant::now();
        if now >= deadline {
            return Err(Error::Expired);
        }
        let poll_timeout = deadline
            .saturating_duration_since(now)
            .min(Duration::from_secs(WEB_POLL_TIMEOUT_SECS));
        match http
            .post_form_with_headers(scan_url.clone(), scan_form.clone(), &chat_headers, poll_timeout)
            .await
        {
            Err(http::Error::Timeout) | Ok((StatusCode::REQUEST_TIMEOUT, _)) => continue,
            Ok((StatusCode::OK, payload)) => match code(&payload) {
                Some(8) => continue,
                Some(0) => {
                    if !payload["data"].is_object() {
                        return Err(Error::Protocol("wait_scan_thieu_data"));
                    }
                    let name = payload["data"]["display_name"]
                        .as_str()
                        .unwrap_or("")
                        .to_owned();
                    display_name = Some(name);
                    progress(Progress::Scanned);
                    break;
                }
                other => return Err(Error::Code("wait_scan", other)),
            },
            Ok((status, _)) => return Err(Error::HttpStatus("wait_scan", status)),
            Err(err) => return Err(err.into()),
        }
    }
    let display_name = display_name.ok_or(Error::Expired)?;

    // Bước 6: Chờ xác nhận trên điện thoại (waiting-confirm).
    let confirm_url = endpoints.web_url(ID_HOST, "/account/authen/qr/waiting-confirm", "")?;
    let confirm_form = encode_form(&[
        ("code", &qr_code),
        ("gToken", ""),
        ("gAction", "CONFIRM_QR"),
        ("continue", CONTINUE_CHAT),
        ("v", &version),
    ]);
    let mut confirmed = false;
    for _ in 0..MAX_WAIT_POLLS {
        let now = tokio::time::Instant::now();
        if now >= deadline {
            return Err(Error::Expired);
        }
        let poll_timeout = deadline
            .saturating_duration_since(now)
            .min(Duration::from_secs(WEB_POLL_TIMEOUT_SECS));
        match http
            .post_form_with_headers(
                confirm_url.clone(),
                confirm_form.clone(),
                &chat_headers,
                poll_timeout,
            )
            .await
        {
            Err(http::Error::Timeout) | Ok((StatusCode::REQUEST_TIMEOUT, _)) => continue,
            Ok((StatusCode::OK, payload)) => match code(&payload) {
                Some(8) => continue,
                Some(-13) => return Err(Error::Code("wait_confirm", Some(-13))),
                Some(0) => {
                    confirmed = true;
                    break;
                }
                other => return Err(Error::Code("wait_confirm", other)),
            },
            Ok((status, _)) => return Err(Error::HttpStatus("wait_confirm", status)),
            Err(err) => return Err(err.into()),
        }
    }
    if !confirmed {
        return Err(Error::Expired);
    }

    // Bước 7: Lấy cookie phiên qua checksession.
    let mut checksession_headers = vec![
        (
            "accept",
            "text/html,application/xhtml+xml,application/xml;q=0.9,image/avif,image/webp,image/apng,*/*;q=0.8,application/signed-exchange;v=b3;q=0.7",
        ),
        (
            "accept-language",
            "vi-VN,vi;q=0.9,fr-FR;q=0.8,fr;q=0.7,en-US;q=0.6,en;q=0.5",
        ),
    ];
    push_ch_ua_headers(&mut checksession_headers, &user_agent);
    checksession_headers.extend([
        ("sec-fetch-dest", "document"),
        ("sec-fetch-mode", "navigate"),
        ("sec-fetch-site", "same-origin"),
        ("upgrade-insecure-requests", "1"),
        ("referer", REFERER_ID_CHAT),
    ]);
    let status = http
        .get_status_with_headers(
            endpoints.web_url(
                ID_HOST,
                "/account/checksession",
                "continue=https%3A%2F%2Fchat.zalo.me%2Findex.html",
            )?,
            &checksession_headers,
            Duration::from_secs(30),
        )
        .await?;
    if !status.is_success() {
        return Err(Error::HttpStatus("checksession", status));
    }

    // Bước 8: Kiểm tra thông tin tài khoản qua jr/userinfo.
    let userinfo_url = endpoints.web_url(JR_HOST, "/jr/userinfo", "")?;
    http.apply_captured_cookies_to(&userinfo_url);
    let (status, payload) = http
        .get_json_with_headers(
            userinfo_url,
            &[
                ("accept", "*/*"),
                ("origin", "https://chat.zalo.me"),
                ("referer", REFERER_CHAT),
                ("sec-fetch-dest", "empty"),
                ("sec-fetch-mode", "cors"),
                ("sec-fetch-site", "same-site"),
            ],
            Duration::from_secs(30),
        )
        .await?;
    if status != StatusCode::OK {
        return Err(Error::HttpStatus("userinfo", status));
    }
    if payload["data"]["logged"].as_bool() != Some(true) {
        return Err(Error::Protocol("web_chua_dang_nhap"));
    }
    let user_info = payload["data"]["info"].clone();

    let initial_captured = http.captured_cookies();
    if !initial_captured
        .get(&options.cookie_name)
        .is_some_and(|v| http::valid_cookie_value(v))
    {
        return Err(Error::Protocol("confirm_thieu_zpw_sek"));
    }

    // Bước 9: Gọi getLoginInfo lấy zpw_enk, zpw_ws, zpw_chts_new, zpw_ctrs_new, zpw_service_map...
    let logininfo_probe = endpoints.web_url(WPA_CHAT_HOST, "/api/login/getLoginInfo", "")?;
    http.apply_captured_cookies_to(&logininfo_probe);
    let config = fetch_web_login_info(
        endpoints,
        &http,
        options.identity,
        &options.device_id,
        options.cipher_key.as_deref(),
    )
    .await?;

    // Bước 10: Gom cookie, uid, grant và cấu hình trả về.
    let captured = http.captured_cookies();
    let zpw_sek = captured
        .get(&options.cookie_name)
        .map(String::as_str)
        .filter(|v| http::valid_cookie_value(v))
        .or_else(|| {
            config
                .get("zpw_sek")
                .and_then(Value::as_str)
                .filter(|v| http::valid_cookie_value(v))
        })
        .ok_or(Error::Protocol("confirm_thieu_zpw_sek"))?
        .to_owned();

    let mut web_cookies = BTreeMap::new();
    let mut total_cookie_bytes = 0usize;
    for (k, v) in &captured {
        if k == &options.cookie_name || !http::valid_cookie_name(k) || !http::valid_cookie_value(v) {
            continue;
        }
        if web_cookies.len() >= MAX_WEB_COOKIES {
            break;
        }
        let pair_len = k.len().saturating_add(v.len());
        if total_cookie_bytes.saturating_add(pair_len) > MAX_WEB_COOKIE_BYTES {
            continue;
        }
        total_cookie_bytes += pair_len;
        web_cookies.insert(k.clone(), v.clone());
    }

    let uid = config
        .get("uid")
        .and_then(valid_uid)
        .or_else(|| user_info.get("uid").and_then(valid_uid))
        .or_else(|| user_info.get("userId").and_then(valid_uid))
        .ok_or(Error::Protocol("web_thieu_uid"))?;
    let phonenum = [
        config.get("phone_number"),
        config.get("phonenum"),
        config.get("profile").and_then(|p| p.get("phonenum")),
        user_info.get("phone_number"),
        user_info.get("phonenum"),
    ]
    .into_iter()
    .flatten()
    .find_map(text)
    .unwrap_or("")
    .to_owned();
    let dkey = config.get("dkey").cloned().unwrap_or_else(|| json!(""));
    let zpw_kt = config.get("zpw_kt").cloned().unwrap_or_else(|| json!(""));

    let grant = json!({
        "uid": uid,
        "dkey": dkey,
        "zpw_sek": zpw_sek,
        "zpw_kt": zpw_kt,
        "profile": {
            "phonenum": phonenum,
            "display_name": display_name,
        }
    });
    Ok(LoginResult {
        options,
        grant,
        config,
        web_cookies,
    })
}
